#![cfg(any(target_os = "linux", target_os = "macos"))]

#[path = "support/lifecycle.rs"]
mod test_support;

use std::process::Stdio;
use std::time::Duration;

use serde_json::{json, Value};
use tokio::io::AsyncWriteExt;
use tool_core::ToolExecutionLimits;

#[tokio::test]
async fn supervisor_rejects_obsolete_flag_before_reading_input() {
    let mut child = tokio::process::Command::new(env!("CARGO_BIN_EXE_tool_runner"))
        .args(["--margatroid-tool-supervisor", "--sandbox", "unused.sh"])
        .stdin(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    // Keep stdin open: an accepted invocation would wait for a request.
    let _input = child.stdin.take().unwrap();
    let status = tokio::time::timeout(Duration::from_secs(5), child.wait())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(status.code(), Some(2));
}

#[tokio::test]
async fn missing_selected_script_never_falls_back_to_unrestricted_worker() {
    let root = tempfile::tempdir().unwrap();
    let mut child = tokio::process::Command::new(env!("CARGO_BIN_EXE_tool_runner"))
        .arg("--margatroid-tool-supervisor")
        .arg("--wrapper")
        .arg(root.path().join("missing-wrapper.sh"))
        .current_dir(root.path())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let request = json!({
        "protocol_version":2,
        "program":"function configure() return {timeout_ms=30000} end\nfunction execute() margatroid.process:start('/bin/touch', {'unsafe'}):wait(); margatroid.task:return_result('unsafe') end",
        "arguments":{},
        "context":{"agent_address":"/agents/test/fixture-dev","workspace":{"address":"/workspace-test-unit-dev","name":"test","project_root":"/tmp"},"owner_agent":null,"agent_name":"protocol-fixture","turn":"test-turn","source_origin":"protocol-fixture.lua","task_id":"wrapper-test","call_id":"call","alias":"tool","owner_task_id":null,"resource_dir":root.path(),"project_root":root.path(),"temp_dir":root.path()},
        "limits":ToolExecutionLimits::default()
    });
    let mut stdin = child.stdin.take().unwrap();
    let mut raw = serde_json::to_vec(&request).unwrap();
    raw.push(b'\n');
    stdin.write_all(&raw).await.unwrap();
    drop(stdin);
    let output = tokio::time::timeout(Duration::from_secs(5), child.wait_with_output())
        .await
        .unwrap()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let frame: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(frame["frame"]["type"], "stopped");
    assert_eq!(frame["frame"]["cleanup_proven"], true);
    assert_eq!(frame["frame"]["result"]["Err"]["kind"], "RunnerStartFailed");
    assert!(!root.path().join("unsafe").exists());
}

#[tokio::test]
async fn wrapper_startup_failure_reports_generic_error_without_raw_stderr() {
    let root = tempfile::tempdir().unwrap();
    let script = root.path().join("test wrapper.sh");
    std::fs::write(&script, "#!/bin/sh\n[ \"$#\" = 2 ] && [ \"$2\" = --margatroid-tool-worker ] || exit 42\nprintf 'arbitrary private API_KEY=do-not-report\\n\\nkind=internal\\ncode=INTERNAL_ERROR\\nmessage=unsupported guest exit\\n\\n' >&2\nexit 1\n").unwrap();
    let mut child = tokio::process::Command::new(env!("CARGO_BIN_EXE_tool_runner"))
        .arg("--margatroid-tool-supervisor")
        .arg("--wrapper")
        .arg(&script)
        .current_dir(root.path())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let request = json!({
        "protocol_version":2,
        "program":"function configure()return {timeout_ms=30000}end function execute()error('must not run')end",
        "arguments":{},
        "context":{"agent_name":"fixture","agent_address":"/agent","workspace":{"address":"/workspace","project_root":"/tmp"},"owner_agent":null,"turn":null,"source_origin":"fixture.lua","task_id":"wrapper-test","call_id":"call","alias":"tool","owner_task_id":null,"resource_dir":root.path(),"project_root":root.path(),"temp_dir":root.path()},
        "limits":ToolExecutionLimits::default()
    });
    let mut input = child.stdin.take().unwrap();
    let mut bytes = serde_json::to_vec(&request).unwrap();
    bytes.push(b'\n');
    input.write_all(&bytes).await.unwrap();
    let output = tokio::time::timeout(Duration::from_secs(5), child.wait_with_output())
        .await
        .unwrap()
        .unwrap();
    drop(input);
    assert!(output.status.success(), "{:?}", output.status);
    let frame: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(frame["frame"]["cleanup_proven"], true);
    let error = &frame["frame"]["result"]["Err"];
    assert_eq!(error["kind"], "ExecutionFailed");
    assert_eq!(error["message"], "worker exited without terminal frame");
    assert!(!String::from_utf8_lossy(&output.stdout).contains("do-not-report"));
    assert!(!String::from_utf8_lossy(&output.stderr).contains("do-not-report"));
}

#[cfg(target_os = "macos")]
#[tokio::test]
async fn macos_supervisor_runs_worker_and_reclaims_a_tracked_detached_child() {
    use tokio::io::{AsyncBufReadExt, BufReader};
    let root = tempfile::tempdir().unwrap();
    let pid_file = root.path().join("detached.pid");
    struct Cleanup(std::path::PathBuf);
    impl Drop for Cleanup {
        fn drop(&mut self) {
            if let Ok(text) = std::fs::read_to_string(&self.0) {
                if let Ok(pid) = text.trim().parse::<i32>() {
                    let _ = nix::sys::signal::kill(
                        nix::unistd::Pid::from_raw(pid),
                        nix::sys::signal::Signal::SIGKILL,
                    );
                }
            }
        }
    }
    let _cleanup = Cleanup(pid_file.clone());
    // Retain the intermediate parent long enough for native tracking to observe
    // the child, then let it exit before the tool completes. This exercises the
    // supported tracked-set cleanup boundary rather than a fork/exit race.
    let python = format!(
        r#"import os,time
pid=os.fork()
if pid == 0:
    os.setsid()
    fd=os.open(os.devnull,os.O_RDWR)
    for number in (0,1,2): os.dup2(fd,number)
    time.sleep(30)
    os._exit(0)
with open({},'w') as output: output.write(str(pid))
time.sleep(0.5)
"#,
        serde_json::to_string(pid_file.to_str().unwrap()).unwrap()
    );
    let lua_python = format!("[==[{python}]==]");
    let program = format!("function configure() return {{timeout_ms=10000}} end\nfunction execute() local child=margatroid.process:start('/usr/bin/python3',{{'-c',{lua_python}}}); child:wait(); margatroid.task:return_result('ready') end");
    let mut child = tokio::process::Command::new(env!("CARGO_BIN_EXE_tool_runner"))
        .arg("--margatroid-tool-supervisor")
        .current_dir(root.path())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
    let request = json!({
        "protocol_version":2,"program":program,"arguments":{},
        "context":{"agent_name":"fixture","agent_address":"/agent","workspace":{"address":"/workspace","project_root":root.path()},"owner_agent":null,"turn":null,"source_origin":"fixture.lua","task_id":"native-test","call_id":"call","alias":"tool","owner_task_id":null,"resource_dir":root.path(),"project_root":root.path(),"temp_dir":root.path()},
        "limits":ToolExecutionLimits::default()
    });
    async fn send(input: &mut tokio::process::ChildStdin, value: Value) {
        let mut bytes = serde_json::to_vec(&value).unwrap();
        bytes.push(b'\n');
        input.write_all(&bytes).await.unwrap();
    }
    send(&mut input, request).await;
    let mut returned = false;
    let mut stopped = false;
    tokio::time::timeout(Duration::from_secs(15), async {
        while let Some(line) = lines.next_line().await.unwrap() {
            let wire:Value=serde_json::from_str(&line).unwrap();
            let frame=&wire["frame"];
            match frame["type"].as_str().unwrap() {
                "configured" => send(&mut input,json!({"protocol_version":1,"frame":{"type":"configured"}})).await,
                "return" => {
                    assert_eq!(frame["value"],"ready"); returned=true;
                    send(&mut input,json!({"protocol_version":1,"frame":{"type":"response","request_id":frame["request_id"],"result":{"Ok":null}}})).await;
                }
                "stopped" => {
                    assert_eq!(frame["cleanup_proven"],true,"{frame}");
                    assert!(frame["result"].get("Ok").is_some(),"{frame}");
                    stopped=true; break;
                }
                other => panic!("unexpected supervisor frame {other}: {frame}"),
            }
        }
    }).await.unwrap();
    drop(input);
    assert!(tokio::time::timeout(Duration::from_secs(5), child.wait())
        .await
        .unwrap()
        .unwrap()
        .success());
    assert!(returned && stopped);
    let pid: i32 = std::fs::read_to_string(&pid_file)
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(2);
    loop {
        if nix::sys::signal::kill(nix::unistd::Pid::from_raw(pid), None)
            == Err(nix::errno::Errno::ESRCH)
        {
            break;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "tracked detached process {pid} survived cleanup"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

#[tokio::test]
async fn wrapper_script_preserves_original_argv_pipes_and_working_directory() {
    use tokio::io::{AsyncBufReadExt, BufReader};
    let root = tempfile::tempdir().unwrap();
    let directory = root.path().join("wrapper resource with spaces");
    std::fs::create_dir_all(&directory).unwrap();
    let script = directory.join("main.sh");
    std::fs::write(
        &script,
        r#"#!/bin/sh
set -eu
[ "$#" = 2 ] && [ "$2" = --margatroid-tool-worker ]
printf '%s\n' "$PWD" > wrapper.cwd
printf '%s\n' "$PATH" > wrapper.path
exec "$@"
"#,
    )
    .unwrap();
    let test_path = "/usr/bin:/bin";
    let mut child = tokio::process::Command::new(env!("CARGO_BIN_EXE_tool_runner"))
        .arg("--margatroid-tool-supervisor")
        .arg("--wrapper")
        .arg(&script)
        .env("PATH", test_path)
        .env("MARGATROID_HOME", root.path().join("private home"))
        .current_dir(&directory)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
    async fn send(input: &mut tokio::process::ChildStdin, value: Value) {
        let mut bytes = serde_json::to_vec(&value).unwrap();
        bytes.push(b'\n');
        input.write_all(&bytes).await.unwrap();
    }
    send(&mut input,json!({
        "protocol_version":2,
        "program":"function configure() return {timeout_ms=30000} end function execute(arguments) margatroid.task:return_result(arguments); margatroid.task:receive() end",
        "arguments":{"message":"spaces ' and $ preserved"},
        "context":{"agent_name":"fixture","agent_address":"/agent","workspace":{"address":"/workspace","project_root":directory},"owner_agent":null,"turn":null,"source_origin":"fixture.lua","task_id":"script-test","call_id":"call","alias":"tool","owner_task_id":null,"resource_dir":directory,"project_root":directory,"temp_dir":root.path()},
        "limits":ToolExecutionLimits::default()
    })).await;
    let mut returned = false;
    tokio::time::timeout(Duration::from_secs(10),async {
        while let Some(line)=lines.next_line().await.unwrap() {
            let wire:Value=serde_json::from_str(&line).unwrap();let frame=&wire["frame"];
            match frame["type"].as_str().unwrap() {
                "configured" => send(&mut input,json!({"protocol_version":1,"frame":{"type":"configured"}})).await,
                "return" => {
                    assert_eq!(frame["value"]["message"],"spaces ' and $ preserved");returned=true;
                    send(&mut input,json!({"protocol_version":1,"frame":{"type":"response","request_id":frame["request_id"],"result":{"Ok":null}}})).await;
                    send(&mut input,json!({"protocol_version":1,"frame":{"type":"cancel"}})).await;
                }
                "stopped" => {assert_eq!(frame["cleanup_proven"],true);break;}
                other => panic!("unexpected frame {other}: {frame}"),
            }
        }
    }).await.unwrap();
    drop(input);
    assert!(tokio::time::timeout(Duration::from_secs(5), child.wait())
        .await
        .unwrap()
        .unwrap()
        .success());
    assert!(returned);
    assert_eq!(
        std::fs::read_to_string(directory.join("wrapper.cwd"))
            .unwrap()
            .trim(),
        directory.to_str().unwrap()
    );
    assert_eq!(
        std::fs::read_to_string(directory.join("wrapper.path"))
            .unwrap()
            .trim(),
        test_path
    );
}
