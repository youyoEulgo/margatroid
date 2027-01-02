use std::path::Path;
#[path = "../../../crates/margatroid/tool/plugin/tests/support/shell_client.rs"]
#[allow(dead_code)]
mod shell_client;
#[test]
fn all_bundled_drivers_and_declared_resource_files_are_readable_with_the_new_contracts() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../resources");
    {
        let name = "assistant";
        let manifest = root
            .join("agent-drivers/margatroid")
            .join(name)
            .join("dev/main.lua");
        let driver = tool_resource_core::read_tool(&manifest).unwrap();
        let resource = agent_driver_core::read_driver(&manifest, &Default::default()).unwrap();
        assert_eq!(
            resource.program, driver.program,
            "Driver resource and Path tool must run the same backend program"
        );
        assert!(driver.input_schema["properties"].get("node_name").is_some());
        assert_eq!(driver.input_schema["required"], serde_json::json!([]));

        mlua::Lua::new()
            .load(&driver.program)
            .into_function()
            .unwrap();
        let settings: serde_json::Value = toml::from_str(
            &std::fs::read_to_string(manifest.with_file_name("setting.toml")).unwrap(),
        )
        .unwrap();
        assert!(settings["inference"].as_object().unwrap().is_empty());
        assert!(
            settings["initialization"]["custom"]
                .as_array()
                .unwrap()
                .is_empty()
        );
        assert_eq!(
            settings["blocks"],
            serde_json::json!(["history", "compact", "compact_saved", "recent"])
        );
        assert_eq!(
            settings["messages"]["soul"],
            "message:margatroid/assistant-soul:dev"
        );
        assert_eq!(
            settings["messages"]["compact"],
            "message:margatroid/compact:dev"
        );
        assert_eq!(settings["execution"]["wrapper"], "workspace_write");
        assert!(settings["wrappers"]["workspace_write"].is_string());
        for alias in ["agent_introduce", "agent_list", "agent_delegate", "alarm"] {
            assert_eq!(
                settings["tools"][alias],
                format!("tool:margatroid/{}:dev", alias.replace('_', "-"))
            );
        }
        for (family, shell) in [("unix", "bash"), ("windows", "pwsh")] {
            for alias in [shell.to_owned(), format!("{shell}_exec")] {
                assert!(settings["tools"].get(&alias).is_none());
                let locator = settings["platform_tools"][family][&alias].as_str().unwrap();
                let path = address::resolve_file(&root.join("tools"), locator).unwrap();
                let tool = tool_resource_core::read_tool(&path).unwrap();
                mlua::Lua::new().load(&tool.program).into_function().unwrap();
            }
        }
        for kind in ["tool", "message", "wrapper"] {
            let directory = format!("{kind}s");
            let aliases = settings[&directory].as_object().unwrap();
            assert!(!aliases.is_empty());
            for value in aliases.values() {
                let locator = value.as_str().unwrap();
                assert_eq!(address::ParsedAddress::parse(locator).unwrap().kind, kind);
                let path = address::resolve_file(&root.join(&directory), locator).unwrap();
                match kind {
                    "tool" => {
                        let tool = tool_resource_core::read_tool(&path).unwrap();
                        mlua::Lua::new()
                            .load(&tool.program)
                            .into_function()
                            .unwrap();
                    }
                    "message" => {
                        assert!(path.ends_with("message.toml"));
                        prompt_resource_core::read_message_resource(&path, &Default::default())
                            .unwrap();
                    }
                    "wrapper" => {
                        assert!(path.ends_with(if cfg!(windows) { "main.cmd" } else { "main.sh" }));
                        wrapper_resource_core::read_wrapper(&path, &Default::default()).unwrap();
                    }
                    _ => unreachable!(),
                }
            }
        }
    }
}

#[test]
fn windows_wrapper_templates_keep_the_worker_and_filesystem_boundary() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../resources/wrappers/margatroid");
    for (mode, writable) in [("read-only", false), ("workspace-write", true)] {
        let dir = root.join(mode).join("dev");
        let script = std::fs::read_to_string(dir.join("main.cmd")).unwrap();
        assert!(script.contains(r#""!mxc!" "!policy!" -- "!worker!" --margatroid-tool-worker"#));
        let template = std::fs::read_to_string(dir.join("policy.windows.json")).unwrap();
        for variable in template.split('!').skip(1).step_by(2) {
            assert!(
                script.contains(&format!(r#"set "{variable}="#)),
                "{variable}"
            );
        }
        let policy: serde_json::Value = serde_json::from_str(&template).unwrap();
        assert_eq!(policy["version"], "1.0.0");
        assert_eq!(policy["containment"], "processcontainer");
        assert!(policy.get("fallback").is_none());
        assert_eq!(policy["process"]["cwd"], "!work!");
        assert_eq!(policy["process"]["timeout"], 0);
        let fs = &policy["filesystem"];
        assert_eq!(
            fs["readwritePaths"],
            if writable {
                serde_json::json!(["!work!"])
            } else {
                serde_json::json!([])
            }
        );
        let read = fs["readonlyPaths"].as_array().unwrap();
        assert_eq!(read.iter().any(|v| v == "!work!"), !writable);
        assert!(!read.iter().any(|v| v == "!appHome!" || v == "!userDir!"));
        assert_eq!(
            policy["network"]["egress"]["default"],
            if writable { "allow" } else { "deny" }
        );
        assert_eq!(policy["network"]["ingress"]["default"], "deny");
        assert_eq!(policy["network"]["ingress"]["hostLoopback"], "deny");
        assert_eq!(policy["processContainer"]["ui"]["isolation"], "desktop");
    }
}

// Run from a Windows desktop with MXC_EXE pointing at the pinned x64 CLI.
// The shell client uses the same JSONL pipes as the worker and ignores its flag.
#[cfg(windows)]
#[tokio::test]
#[ignore = "requires a Windows desktop, ProcessContainer and MXC_EXE"]
async fn windows_mxc_wrapper_shell_smoke() {
    use std::{fs, os::windows::process::CommandExt, process::Stdio};
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    let root = tempfile::tempdir().unwrap();
    let app = root.path().join("应用 home & !");
    let bin = app.join("bin");
    let project = root.path().join("project 空格");
    for dir in [&bin, &app.join("tools"), &project] {
        fs::create_dir_all(dir).unwrap();
    }
    fs::copy(
        std::env::var_os("MXC_EXE").expect("set MXC_EXE"),
        bin.join("wxc-exec.exe"),
    )
    .unwrap();
    let worker = bin.join("shell-client.exe");
    fs::copy(shell_client::shell_client(), &worker).unwrap();
    let outside = root.path().join("outside.txt");
    fs::write(&outside, "private fixture").unwrap();
    fs::write(project.join("input.txt"), "workspace fixture").unwrap();
    let mut failures = Vec::new();
    for (name, writable) in [("read-only", false), ("workspace-write", true)] {
        let wrapper = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../resources/wrappers/margatroid")
            .join(name)
            .join("dev");
        let task = tempfile::tempdir_in(root.path()).unwrap();
        for file in ["main.cmd", "policy.windows.json"] {
            fs::copy(wrapper.join(file), task.path().join(file)).unwrap();
        }
        let mut command = tokio::process::Command::new(
            Path::new(&std::env::var_os("SystemRoot").unwrap()).join(r"System32\cmd.exe"),
        );
        command.as_std_mut().raw_arg(
            r#"/d /v:off /s /c ""%MGA_TEST_SCRIPT%" "%MGA_TEST_WORKER%" --margatroid-tool-worker""#,
        );
        let mut child = command
            .env("MGA_TEST_SCRIPT", task.path().join("main.cmd"))
            .env("MGA_TEST_WORKER", &worker)
            .env_remove("MARGATROID_DATA")
            .env("MARGATROID_HOME", &app)
            .env("MARGATROID_TASK_TEMP", task.path())
            .current_dir(&project)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        let mut input = child.stdin.take().unwrap();
        let mut output = BufReader::new(child.stdout.take().unwrap()).lines();
        // Keep metadata, content access and workspace writes independent: an
        // unexpected result must not prevent the remaining checks from running.
        let request = serde_json::json!({"operation":"exec","max_output_bytes":4096,
            "command":r#"$outside = Join-Path (Get-Location) '..\outside.txt'
if ([IO.File]::Exists($outside)) { 'outside-visible' }
try { $null = [IO.File]::ReadAllText($outside); 'outside-readable' }
catch [System.UnauthorizedAccessException] { 'outside-denied' }
catch [System.IO.FileNotFoundException] { 'outside-hidden' }
catch [System.IO.DirectoryNotFoundException] { 'outside-hidden' }
if ([IO.File]::ReadAllText((Join-Path (Get-Location) 'input.txt')) -ne 'workspace fixture') { exit 8 }
cmd.exe /d /c echo nested-ok
try { Set-Content -Path inside.txt -Value test -ErrorAction Stop } catch [System.UnauthorizedAccessException] { exit 7 }"#});
        input
            .write_all(format!("{request}\n").as_bytes())
            .await
            .unwrap();
        let line = tokio::time::timeout(std::time::Duration::from_secs(30), output.next_line())
            .await
            .unwrap()
            .unwrap()
            .expect("missing shell reply");
        drop(input);
        assert!(child.wait().await.unwrap().success());
        let result: serde_json::Value = serde_json::from_str(&line).unwrap();
        let stdout = result["stdout"].as_str().unwrap_or_default();
        let has = |marker| stdout.lines().any(|line| line.trim() == marker);
        let expected_exit = if writable { 0 } else { 7 };
        let checks = [
            ("outside metadata hidden", !has("outside-visible")),
            (
                "outside read denied",
                !has("outside-readable") && (has("outside-denied") || has("outside-hidden")),
            ),
            ("workspace read and nested CMD", has("nested-ok")),
            ("write exit status", result["exit_code"] == expected_exit),
            ("workspace write", project.join("inside.txt").is_file() == writable),
        ];
        for (check, passed) in checks {
            eprintln!("{name}: {check}: {}", if passed { "PASS" } else { "FAIL" });
            if !passed {
                failures.push(format!("{name}: {check}: {line}"));
            }
        }
        assert_eq!(fs::read_to_string(&outside).unwrap(), "private fixture");
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[cfg(unix)]
mod mailbox_compaction {
    use super::*;
    use futures_util::{SinkExt, StreamExt};
    use serde_json::{Value, json};
    use std::{
        io::{Read, Write},
        sync::{
            Arc,
            atomic::{AtomicBool, Ordering},
        },
        time::Duration,
    };
    type Socket = tokio_tungstenite::WebSocketStream<
        tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>,
    >;
    struct Child(std::process::Child);
    impl Drop for Child {
        fn drop(&mut self) {
            if self.0.try_wait().unwrap().is_none() {
                let _ = self.0.kill();
                let _ = self.0.wait();
            }
        }
    }
    fn tool_call(address: &str, id: &str, tool: &str, arguments: Value) -> Value {
        json!({"address":address,"messages":[{"type":"assistant","tool_calls":[{
            "id":id,"tool_name":tool,"arguments":arguments.to_string()
        }]}]})
    }

    async fn request(
        socket: &mut Socket,
        kind: &str,
        id: &str,
        message: Value,
        seen: &mut Vec<Value>,
    ) -> Value {
        socket
            .send(tokio_tungstenite::tungstenite::Message::Text(
                json!({"type":kind,"id":id,"message":message})
                    .to_string()
                    .into(),
            ))
            .await
            .unwrap();
        tokio::time::timeout(Duration::from_secs(15), async {
            loop {
                let frame = socket.next().await.unwrap().unwrap();
                if let tokio_tungstenite::tungstenite::Message::Text(text) = frame {
                    let value: Value = serde_json::from_str(&text).unwrap();
                    seen.push(value.clone());
                    if value["id"] == id {
                        if kind.starts_with("agent.") && !kind.ends_with(".req") {
                            assert_eq!(value["type"], format!("{kind}.result"), "{value}");
                        }
                        assert_eq!(value["success"], true, "{value}");
                        return value;
                    }
                }
            }
        })
        .await
        .unwrap_or_else(|_| {
            panic!(
                "timed out waiting for {kind} ({id}); last frame: {:?}",
                seen.last()
            )
        })
    }
    async fn evaluate(
        socket: &mut Socket,
        seen: &mut Vec<Value>,
        address: &str,
        expression: &str,
    ) -> Value {
        request(
            socket,
            "agent.evaluate",
            expression,
            json!({"address":address,"expression":expression}),
            seen,
        )
        .await["data"]
            .take()
    }

    // Exercise the actual HTTP adapter, Driver and ordered WebSocket delivery.
    // A rejected request has no assistant full frame to end the UI's wait.
    async fn assert_quota_notification(socket: &mut Socket, seen: &mut Vec<Value>, address: &str) {
        let before = evaluate(socket, seen, address, "recent").await;
        let start = seen.len();
        request(
            socket,
            "agent.message.send",
            "quota-user",
            json!({"address":address,"messages":[{"type":"user","content":"quota probe"}]}),
            seen,
        )
        .await;
        tokio::time::timeout(Duration::from_secs(10), async {
            while !seen[start..].iter().any(|f| {
                f["type"] == "agent.turn.sync"
                    && f["address"] == address
                    && f.get("turn") == Some(&Value::Null)
            }) {
                if let tokio_tungstenite::tungstenite::Message::Text(text) =
                    socket.next().await.unwrap().unwrap()
                {
                    seen.push(serde_json::from_str(&text).unwrap());
                }
            }
        })
        .await
        .expect("quota error must end the turn");
        let after = evaluate(socket, seen, address, "recent").await;
        assert_eq!(
            after.as_array().unwrap().len(),
            before.as_array().unwrap().len() + 1
        );
        assert_eq!(
            after.as_array().unwrap().last().unwrap()["content"],
            "quota probe"
        );
        let frames = &seen[start..];
        let notices: Vec<_> = frames
            .iter()
            .enumerate()
            .filter(|(_, f)| f["type"] == "agent.driver.notify" && f["address"] == address)
            .collect();
        assert_eq!(notices.len(), 1);
        let (index, frame) = notices[0];
        assert!(frame.get("id").is_none());
        let notice = &frame["value"];
        assert_eq!(notice["type"], "error");
        assert_eq!(notice["code"], "ResponseStatus");
        assert!(notice["message"]
            .as_str()
            .unwrap()
            .contains("Insufficient balance"));
        assert!(notice["request_id"].is_string());
        assert_eq!(notice["details"]["request_id"], "provider-quota-1");
        assert_ne!(notice["request_id"], notice["details"]["request_id"]);
        assert_eq!(notice["details"]["http_status"], 402);
        assert_eq!(notice["details"]["provider_code"], "insufficient_quota");
        assert_eq!(notice["details"]["retryable"], false);
        assert!(frames[index + 1..].iter().any(|f| f["type"] == "agent.sync"
            && f["agents"]
                .as_array()
                .unwrap()
                .iter()
                .any(|a| a["address"] == address && a["sync_payload"]["phase"] == "failed")));
        assert!(!frames
            .iter()
            .any(|f| f["type"] == "agent.message.full.sync" && f["address"] == address));
    }

    async fn wait_for_frame(
        socket: &mut Socket,
        seen: &mut Vec<Value>,
        start: usize,
        matches: impl Fn(&Value) -> bool,
    ) -> Value {
        tokio::time::timeout(Duration::from_secs(10), async {
            loop {
                if let Some(frame) = seen[start..].iter().find(|frame| matches(frame)) {
                    return frame.clone();
                }
                if let tokio_tungstenite::tungstenite::Message::Text(text) =
                    socket.next().await.unwrap().unwrap()
                {
                    seen.push(serde_json::from_str(&text).unwrap());
                }
            }
        })
        .await
        .expect("missing stream or sync payload")
    }

    async fn assert_abort_and_continue(socket: &mut Socket, seen: &mut Vec<Value>, address: &str) {
        for (prompt, partial) in [("abort thinking", false), ("abort content", true)] {
            let before = evaluate(socket, seen, address, "recent")
                .await
                .as_array()
                .unwrap()
                .len();
            let start = seen.len();
            request(
                socket,
                "agent.message.send",
                prompt,
                json!({"address":address,"messages":[{"type":"user","content":prompt}]}),
                seen,
            )
            .await;
            let chunk = wait_for_frame(socket, seen, start, |f| {
                f["type"] == "agent.message.chunk.sync" && f["address"] == address
            })
            .await;
            assert_eq!(
                chunk[if partial { "content" } else { "reasoning" }],
                "accepted"
            );
            request(
                socket,
                "agent.turn.abort",
                &format!("stop-{prompt}"),
                json!({"address":address,"turn":chunk["turn"]}),
                seen,
            )
            .await;
            let idle =
                |f: &Value| {
                    f["type"] == "agent.sync"
                        && f["agents"].as_array().unwrap().iter().any(|a| {
                            a["address"] == address && a["sync_payload"]["phase"] == "idle"
                        })
                };
            wait_for_frame(socket, seen, start, idle).await;
            let rows = evaluate(socket, seen, address, "recent").await;
            assert_eq!(
                rows.as_array().unwrap().len(),
                before + 1 + usize::from(partial)
            );
            assert_eq!(rows[before]["content"], prompt);
            if partial {
                assert_eq!(rows[before + 1]["content"], "accepted");
                assert!(rows[before + 1].get("stop_reason").is_none());
            }
            let start = seen.len();
            request(
                socket,
                "agent.driver.send",
                &format!("continue-{prompt}"),
                json!({"address":address,"value":{"type":"continue"}}),
                seen,
            )
            .await;
            wait_for_frame(socket, seen, start, idle).await;
            let resumed = evaluate(socket, seen, address, "recent").await;
            assert_eq!(
                resumed.as_array().unwrap().len(),
                rows.as_array().unwrap().len() + 1
            );
            let last = resumed.as_array().unwrap().last().unwrap();
            assert_eq!(last["content"], "manual summary");
            assert_eq!(last["stop_reason"], "completed");
        }
    }

    #[tokio::test]
    async fn driver_send_compacts_without_a_turn_and_preserves_subagent_lifecycle() {
        let resources = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../resources")
            .canonicalize()
            .unwrap();
        {
            let name = "assistant";
            let home = tempfile::tempdir().unwrap();
            let project = home.path().join("project");
            std::fs::create_dir(&project).unwrap();
            let data = home.path().join(".margatroid");
            std::fs::create_dir(&data).unwrap();
            std::fs::create_dir(data.join("bin")).unwrap();
            // Startup runs without a wrapper: resolve a bundled command by name.
            std::os::unix::fs::symlink("/bin/sh", data.join("bin/test-init-shell")).unwrap();
            std::fs::copy(
                crate::shell_client::shell_client(),
                data.join("bin/shell-client"),
            )
            .unwrap();
            for directory in ["tools", "messages", "wrappers", "skills"] {
                std::os::unix::fs::symlink(resources.join(directory), data.join(directory))
                    .unwrap();
            }
            let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            listener.set_nonblocking(true).unwrap();
            let endpoint = listener.local_addr().unwrap();
            let stop = Arc::new(AtomicBool::new(false));
            let stopped = stop.clone();
            let attempts = Arc::new(std::sync::atomic::AtomicUsize::new(0));
            let observed_attempts = attempts.clone();
            let child_failures = Arc::new(std::sync::atomic::AtomicUsize::new(0));
            let observed_child_failures = child_failures.clone();
            let child_entered = Arc::new(AtomicBool::new(false));
            let child_release = Arc::new(AtomicBool::new(false));
            let entered = child_entered.clone();
            let release = child_release.clone();
            let model = std::thread::spawn(move || {
                let mut interrupted = std::collections::HashSet::new();
                while !stopped.load(Ordering::Acquire) {
                    let (mut socket, _) = match listener.accept() {
                        Ok(value) => value,
                        Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                            std::thread::sleep(Duration::from_millis(1));
                            continue;
                        }
                        Err(error) => panic!("{error}"),
                    };
                    // Darwin can inherit O_NONBLOCK from the listening socket.
                    socket.set_nonblocking(false).unwrap();
                    socket
                        .set_read_timeout(Some(Duration::from_secs(5)))
                        .unwrap();
                    let mut bytes = Vec::new();
                    let mut byte = [0];
                    while !bytes.ends_with(b"\r\n\r\n") {
                        socket.read_exact(&mut byte).unwrap();
                        bytes.push(byte[0]);
                    }
                    let header = String::from_utf8(bytes).unwrap();
                    let length: usize = header
                        .lines()
                        .find_map(|line| {
                            line.to_ascii_lowercase()
                                .strip_prefix("content-length:")
                                .map(|value| value.trim().parse().unwrap())
                        })
                        .unwrap();
                    let mut body = vec![0; length];
                    socket.read_exact(&mut body).unwrap();
                    let body: Value = serde_json::from_slice(&body).unwrap();
                    let attempt = observed_attempts.fetch_add(1, Ordering::AcqRel);
                    let messages = body["messages"].as_array().unwrap();
                    let last = messages.last().unwrap();
                    if let Some(prompt @ ("abort thinking" | "abort content")) = last["content"].as_str() {
                        if interrupted.insert(prompt.to_owned()) {
                            let key = if prompt == "abort thinking" { "reasoning_content" } else { "content" };
                            let fragment = json!({"choices":[{"index":0,"delta":{"role":"assistant",(key):"accepted"}}]});
                            write!(socket, "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\ndata: {fragment}\n\n").unwrap();
                            // Hold the SSE response open until the real abort closes it.
                            socket.set_read_timeout(Some(Duration::from_secs(8))).unwrap();
                            let _ = socket.read(&mut [0u8; 1]);
                            continue;
                        }
                    }
                    if last["content"] == "quota probe" {
                        let error = json!({"error": {
                            "code":"insufficient_quota",
                            "message":"Insufficient balance",
                            "request_id":"provider-quota-1"
                        }}).to_string();
                        write!(socket,
                            "HTTP/1.1 402 Payment Required\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{error}",
                            error.len()
                        ).unwrap();
                        continue;
                    }
                    if last["content"] == "spawn subagent" {
                        let context: Vec<_> = messages
                            .iter()
                            .filter(|m| m["role"] != "system")
                            .map(|m| m["content"].as_str().unwrap())
                            .collect();
                        assert_eq!(
                            context,
                            [
                                "manual summary",
                                "recent question",
                                "recent answer",
                                "spawn subagent"
                            ]
                        );
                    }
                    // Both the manual compaction and the first ordinary turn retry a 503.
                    if attempt == 0 || attempt == 2 {
                        if attempt == 2 {
                            assert_eq!(last["content"], "spawn subagent");
                        }
                        socket.write_all(b"HTTP/1.1 503 Service Unavailable\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}").unwrap();
                        continue;
                    }
                    let is_parent = body["tools"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .any(|tool| tool["function"]["name"] == "subagent");
                    if last["content"] == "child failure" {
                        observed_child_failures.fetch_add(1, Ordering::AcqRel);
                        socket.write_all(b"HTTP/1.1 401 Unauthorized\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}").unwrap();
                        continue;
                    }
                    let delta = if last["content"] == "spawn failing subagent" {
                        json!({"role":"assistant","tool_calls":[{"index":0,"id":"delegate-failure","type":"function","function":{"name":"subagent","arguments":"{\"instructions\":\"child failure\"}"}}]})
                    } else if last["content"] == "spawn subagent" {
                        json!({"role":"assistant","tool_calls":[{"index":0,"id":"delegate-child","type":"function","function":{"name":"subagent","arguments":"{\"instructions\":\"child objective\"}"}}]})
                    } else if last["content"] == "child objective" {
                        assert_eq!(body["temperature"], json!(0.65));
                        assert_eq!(body["top_p"], json!(0.85));
                        assert_eq!(body["max_tokens"], json!(321));
                        assert_eq!(body["stop"], json!(["CHILD_STOP"]));
                        assert!(!is_parent, "subdriver must not register subagent");
                        assert!(!messages.iter().any(|message| message["role"] == "tool"
                            && message["tool_call_id"] == "delegate-child"));
                        assert!(!messages.iter().any(|message| {
                            message["tool_calls"].as_array().is_some_and(|calls| {
                                calls.iter().any(|call| call["id"] == "delegate-child")
                            })
                        }));
                        assert_eq!(
                            messages
                                .iter()
                                .filter(|message| message["role"] != "system")
                                .count(),
                            1,
                            "child only receives its own delegated user message"
                        );
                        entered.store(true, Ordering::Release);
                        while !release.load(Ordering::Acquire) {
                            std::thread::sleep(Duration::from_millis(1));
                        }
                        json!({"role":"assistant","tool_calls":[{"index":0,"id":"child-read","type":"function","function":{"name":"read_file","arguments":"{\"path\":\"initialization-result.txt\"}"}}]})
                    } else if !is_parent {
                        assert_eq!(last["role"], "tool");
                        assert_eq!(last["tool_call_id"], "child-read");
                        json!({"role":"assistant","content":"child completed"})
                    } else {
                        json!({"role":"assistant","content":"manual summary"})
                    };
                    let reason = if delta.get("tool_calls").is_some() {
                        "tool_calls"
                    } else {
                        "stop"
                    };
                    let trace = format!(
                        "data: {}\n\ndata: [DONE]\n\n",
                        json!({"choices":[{"index":0,"delta":delta,"finish_reason":reason}]})
                    );
                    write!(socket,"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",trace.len(),trace).unwrap();
                }
            });
            let driver = data.join(format!("agent-drivers/margatroid/{name}/dev"));
            std::fs::create_dir_all(&driver).unwrap();
            std::fs::copy(
                resources.join(format!("agent-drivers/margatroid/{name}/dev/main.lua")),
                driver.join("main.lua"),
            )
            .unwrap();
            for metadata in [
                "description.md",
                "input.schema.json",
                "subagent.schema.json",
                "subagent-description.md",
            ] {
                std::fs::copy(
                    resources.join(format!("agent-drivers/margatroid/{name}/dev/{metadata}")),
                    driver.join(metadata),
                )
                .unwrap();
            }
            let settings_file = driver.join("setting.toml");
            let template =
                resources.join(format!("agent-drivers/margatroid/{name}/dev/setting.toml"));
            let mut settings: Value =
                toml::from_str(&std::fs::read_to_string(template).unwrap()).unwrap();
            settings["execution"] = json!({});
            settings["compaction"] = json!({"threshold":0.8,"keep_messages":2});
            settings["tools"]["init_exec"] = json!("tool:margatroid/bash-exec:dev");
            settings["initialization"]["builtin"] = json!([{
                "tool":"init_exec",
                "arguments":json!({"cmd":"test-init-shell -c 'printf builtin' > initialization-result.txt"}).to_string()
            }]);
            settings["initialization"]["custom"] = json!([{
                "tool":"init_exec",
                "arguments":json!({"cmd":"printf +custom >> initialization-result.txt"}).to_string()
            }]);
            std::fs::write(&settings_file, toml::to_string(&settings).unwrap()).unwrap();
            let port = std::net::TcpListener::bind("127.0.0.1:0")
                .unwrap()
                .local_addr()
                .unwrap()
                .port();
            std::fs::write(
                data.join("config.toml"),
                format!("[server]\nbind='127.0.0.1:{port}'\n"),
            )
            .unwrap();
            std::fs::write(data.join("models.toml"),format!("[[models]]\nid='offline'\nmodel='margatroid'\nprovider='openai'\napi_type='chat_completions'\nbase_url='http://{endpoint}/v1'\napi_key='test'\ncontext_window='128k'\n")).unwrap();
            let daemon_log = home.path().join("daemon.log");
            let output = std::fs::File::create(&daemon_log).unwrap();
            let mut child = Child(
                std::process::Command::new(
                    std::env::var_os("MARGATROID_DRIVER_TEST_BINARY")
                        .unwrap_or_else(|| env!("CARGO_BIN_EXE_margatroid").into()),
                )
                .env("HOME", home.path())
                .env_remove("MARGATROID_DATA")
                .env_remove("MARGATROID_HOME")
                .stdout(output.try_clone().unwrap())
                .stderr(output)
                .spawn()
                .unwrap(),
            );
            let mut socket = tokio::time::timeout(Duration::from_secs(10), async {
                loop {
                    if let Ok((socket, _)) =
                        tokio_tungstenite::connect_async(format!("ws://127.0.0.1:{port}/ws")).await
                    {
                        break socket;
                    }
                    assert!(child.0.try_wait().unwrap().is_none());
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            })
            .await
            .unwrap();
            let mut seen = Vec::new();
            request(
                &mut socket,
                "connection.register",
                "register",
                json!({"client_type":"webui","name":"mailbox-test"}),
                &mut seen,
            )
            .await;
            request(
                &mut socket,
                "workspace.create",
                "create",
                json!({"address":"/probe","alias":"Probe","project_root":project}),
                &mut seen,
            )
            .await;
            request(&mut socket,"agent.start","start",json!({"mode":"new","workspace":"/probe","tool_path":driver.join("main.lua"),"arguments":{"node_name":name,"path":"."}}),&mut seen).await;
            let address = format!("/probe/{name}");
            let unbound = request(
                &mut socket,
                "agent.req",
                "new-agent-before-model-selection",
                json!({}),
                &mut seen,
            )
            .await;
            let unbound_agent = unbound["agents"]
                .as_array()
                .unwrap()
                .iter()
                .find(|agent| agent["address"] == address)
                .unwrap();
            assert_eq!(unbound_agent["status"], "running");
            assert_eq!(unbound_agent["sync_payload"]["phase"], "idle");
            assert_eq!(unbound_agent["wrapper"], Value::Null);
            let raw = request(
                &mut socket,
                "agent.config.read",
                "read-settings",
                json!({"address":address}),
                &mut seen,
            )
            .await;
            let original_settings = raw["data"]["content"].as_str().unwrap();
            let annotated = format!("# formatting is not persisted\n{original_settings}");
            request(
                &mut socket,
                "agent.config.update",
                "edit-settings",
                json!({
                    "address":address, "revision":raw["data"]["revision"], "content":annotated
                }),
                &mut seen,
            )
            .await;
            for (step, alias) in [("restricted", Some("read_only")), ("direct", None)] {
                let file = request(
                    &mut socket,
                    "agent.config.read",
                    &format!("before-{step}"),
                    json!({"address":address}),
                    &mut seen,
                )
                .await;
                request(
                    &mut socket,
                    "agent.wrapper.set",
                    &format!("switch-{step}"),
                    json!({"address":address,"alias":alias}),
                    &mut seen,
                )
                .await;
                let current = request(
                    &mut socket,
                    "agent.req",
                    &format!("state-{step}"),
                    json!({}),
                    &mut seen,
                )
                .await;
                assert_eq!(current["agents"][0]["wrapper"], json!(alias));
                let unchanged = request(
                    &mut socket,
                    "agent.config.read",
                    &format!("after-{step}"),
                    json!({"address":address}),
                    &mut seen,
                )
                .await;
                assert_eq!(file["data"], unchanged["data"]);
                let mut change = json!({"address":address,"path":"execution.wrapper"});
                let operation = if let Some(name) = alias {
                    change["value"] = json!(name);
                    "agent.config.set"
                } else {
                    "agent.config.delete"
                };
                request(
                    &mut socket,
                    operation,
                    &format!("persist-{step}"),
                    change,
                    &mut seen,
                )
                .await;
                let saved = request(
                    &mut socket,
                    "agent.config.read",
                    &format!("saved-{step}"),
                    json!({"address":address}),
                    &mut seen,
                )
                .await;
                let text = saved["data"]["content"].as_str().unwrap();
                assert!(!text.starts_with("# formatting is not persisted\n"));
                let parsed: Value = toml::from_str(text).unwrap();
                assert_eq!(parsed["execution"]["wrapper"], json!(alias));
            }
            assert!(
                unbound_agent["model"].is_null(),
                "main Driver starts ready before frontend model selection: {unbound}"
            );
            let initial_selected = request(
                &mut socket,
                "agent.model.set",
                "initial-frontend-model-selection",
                json!({"address":address,"parameters":{"model":"offline"}}),
                &mut seen,
            )
            .await;
            assert_eq!(initial_selected["success"], true, "{initial_selected}");
            assert_eq!(initial_selected["data"], true);
            let soul = request(
                &mut socket, "agent.evaluate", "soul",
                json!({"address":address,"expression":format!("@{}",settings["messages"]["soul"].as_str().unwrap())}),
                &mut seen,
            ).await;
            assert!(!soul["data"].as_array().unwrap().is_empty());
            request(
                &mut socket,
                "agent.block.create",
                "create-setup",
                json!({"address":address,"block":"user_setup"}),
                &mut seen,
            )
            .await;
            request(
                &mut socket,
                "agent.block.append",
                "setup",
                json!({"address":address,"block":"user_setup","messages":soul["data"]}),
                &mut seen,
            )
            .await;
            let setup = request(
                &mut socket,
                "agent.evaluate",
                "read-setup",
                json!({"address":address,"expression":"user_setup"}),
                &mut seen,
            )
            .await;
            assert!(!setup["data"].as_array().unwrap().is_empty());
            let catalog = request(
                &mut socket,
                "workspace.req",
                "registered-by-driver",
                json!({}),
                &mut seen,
            )
            .await;
            let record = &catalog["workspaces"][0]["agents"][0];
            let record_id = record["id"].clone();
            assert_eq!(record["node_name"], name);
            assert_eq!(record["parent_node"], "/probe");
            assert_eq!(
                record["tool_path"],
                driver
                    .join("main.lua")
                    .canonicalize()
                    .unwrap()
                    .to_str()
                    .unwrap()
            );
            assert_eq!(
                record["tool_arguments"],
                json!({"node_name":name,"path":"."})
            );

            let persistent_setup=request(&mut socket,"agent.tool.import","persistent-import",json!({"address":address,"locator":"tool:margatroid/bash:dev","alias":"restart_probe"}),&mut seen).await;
            assert_eq!(persistent_setup["success"], true);
            let started = request(
                &mut socket,
                "agent.tool.call",
                "persistent-start",
                tool_call(
                    &address,
                    "persistent-before-restart",
                    "restart_probe",
                    json!({}),
                ),
                &mut seen,
            )
            .await;
            assert_eq!(started["success"], true);
            let tasks = request(
                &mut socket,
                "agent.task.req",
                "before-restart-tasks",
                json!({"address":address}),
                &mut seen,
            )
            .await;
            let task = tasks["tasks"]
                .as_array()
                .unwrap()
                .iter()
                .find(|task| task["call_id"] == "persistent-before-restart")
                .expect("returned persistent task");
            assert_eq!(task["returned"], true);
            let old_task = task["task_id"].clone();
            request(
                &mut socket,
                "agent.rename",
                "rename-before-restart",
                json!({"workspace":"/probe","agent_id":record_id,"alias":"Renamed before restart"}),
                &mut seen,
            )
            .await;
            let stale = request(
                &mut socket,
                "agent.config.set",
                "route-from-another-installation",
                json!({"address":address,"path":"inference","value":{"model":"missing-route","temperature":0.4}}),
                &mut seen,
            ).await;
            assert_eq!(stale["success"], true, "{stale}");
            request(
                &mut socket,
                "agent.stop",
                "stop-for-restart",
                json!({"address":address}),
                &mut seen,
            )
            .await;
            request(
                &mut socket,
                "agent.start",
                "restart-with-returned-task",
                json!({"mode":"existing","workspace":"/probe","node_name":name}),
                &mut seen,
            )
            .await;
            let renamed_catalog = request(
                &mut socket,
                "workspace.req",
                "renamed-after-restart",
                json!({}),
                &mut seen,
            )
            .await;
            let renamed_record = renamed_catalog["workspaces"][0]["agents"]
                .as_array()
                .unwrap()
                .iter()
                .find(|record| record["id"] == record_id)
                .unwrap();
            assert_eq!(renamed_record["alias"], "Renamed before restart");
            assert_eq!(
                renamed_record["tool_arguments"],
                json!({"node_name":name,"alias":"Renamed before restart","path":"."})
            );
            let restarted_without_model = request(
                &mut socket,
                "agent.req",
                "missing-route-after-restart",
                json!({}),
                &mut seen,
            )
            .await;
            let restarted_without_model = restarted_without_model["agents"]
                .as_array()
                .unwrap()
                .iter()
                .find(|agent| agent["address"] == address)
                .unwrap();
            assert_eq!(restarted_without_model["status"], "running");
            assert!(restarted_without_model["model"].is_null());
            let cleared = request(
                &mut socket,
                "agent.config.get",
                "missing-route-cleared",
                json!({"address":address}),
                &mut seen,
            ).await;
            assert_eq!(cleared["data"]["inference"], json!({"temperature":0.4}));
            let saved_model = request(&mut socket, "agent.config.set", "persist-model-for-next-start", json!({"address":address,"path":"inference","value":{"model":"offline","temperature":0.4}}), &mut seen).await;
            assert_eq!(saved_model["success"], true);
            request(
                &mut socket,
                "agent.rename",
                "clear-alias-before-restart",
                json!({"workspace":"/probe","agent_id":record_id,"alias":null}),
                &mut seen,
            )
            .await;
            request(
                &mut socket,
                "agent.stop",
                "stop-for-cleared-alias",
                json!({"address":address}),
                &mut seen,
            )
            .await;
            request(
                &mut socket,
                "agent.start",
                "restart-cleared-alias",
                json!({"mode":"existing","workspace":"/probe","node_name":name}),
                &mut seen,
            )
            .await;
            let cleared_catalog = request(
                &mut socket,
                "workspace.req",
                "cleared-alias-after-restart",
                json!({}),
                &mut seen,
            )
            .await;
            let cleared_record = cleared_catalog["workspaces"][0]["agents"]
                .as_array()
                .unwrap()
                .iter()
                .find(|record| record["id"] == record_id)
                .unwrap();
            assert!(cleared_record["alias"].is_null());
            assert_eq!(
                cleared_record["tool_arguments"],
                json!({"node_name":name,"path":"."})
            );
            let after = request(
                &mut socket,
                "agent.task.req",
                "after-restart-tasks",
                json!({"address":address}),
                &mut seen,
            )
            .await;
            assert!(
                after["tasks"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .all(|task| task["task_id"] != old_task)
            );
            let config = request(
                &mut socket,
                "agent.config.get",
                "config",
                json!({"address":address}),
                &mut seen,
            )
            .await;
            let custom = request(
                &mut socket,
                "agent.evaluate",
                "custom-initialized",
                json!({"address":address,"expression":"user_setup"}),
                &mut seen,
            )
            .await;
            assert_eq!(
                custom["data"], setup["data"],
                "created block survives restart"
            );
            assert_eq!(
                std::fs::read_to_string(project.join("initialization-result.txt")).unwrap(),
                "builtin+custom"
            );
            assert!(config["data"].get("driver_task").is_none());
            let unbound_after_restart = request(
                &mut socket,
                "agent.req",
                "existing-agent-before-model-selection",
                json!({}),
                &mut seen,
            )
            .await;
            let restarted_agent = unbound_after_restart["agents"]
                .as_array()
                .unwrap()
                .iter()
                .find(|agent| agent["address"] == address)
                .unwrap();
            assert_eq!(restarted_agent["status"], "running");
            assert_eq!(restarted_agent["wrapper"], Value::Null);
            assert_eq!(
                restarted_agent["model"]["id"], "offline",
                "saved nonempty inference settings are activated during startup"
            );
            assert_eq!(
                config["data"]["inference"],
                json!({"model":"offline","temperature":0.4})
            );
            let model_selected = request(
                &mut socket,
                "agent.model.set",
                "frontend-model-selection",
                json!({"address":address,"parameters":{"model":"offline"}}),
                &mut seen,
            )
            .await;
            assert_eq!(model_selected["success"], true, "{model_selected}");
            assert_eq!(model_selected["data"], true);
            let original = json!([{"type":"user","content":"old question"},{"type":"assistant","content":"old answer"},{"type":"user","content":"recent question"},{"type":"assistant","content":"recent answer"}]);
            const MODEL: &str = "compact + compact_saved + recent";
            const DISPLAY: &str = "history + compact + recent";
            request(
                &mut socket,
                "agent.block.append",
                "context",
                json!({"address":address,"block":"recent","messages":original}),
                &mut seen,
            )
            .await;
            let baseline = evaluate(&mut socket, &mut seen, &address, MODEL).await;
            let trigger = json!({"address":address,"value":{"type":"compact"}});
            let delivered = request(
                &mut socket,
                "agent.driver.send",
                "trigger",
                trigger,
                &mut seen,
            )
            .await;
            assert_eq!(delivered["data"], true);
            let failed = tokio::time::timeout(Duration::from_secs(15), async {
                loop {
                    if let Some(value) = seen.iter().find(|value| {
                        value["type"] == "agent.driver.notify"
                            && value["address"] == address
                            && value["value"]["type"] == "error"
                    }) {
                        break value["value"].clone();
                    }
                    let frame = socket.next().await.unwrap().unwrap();
                    if let tokio_tungstenite::tungstenite::Message::Text(text) = frame {
                        seen.push(serde_json::from_str::<Value>(&text).unwrap());
                    }
                }
            })
            .await
            .unwrap_or_else(|error| {
                panic!(
                    "{error:?}; model attempts={}; daemon log: {}",
                    attempts.load(Ordering::Acquire),
                    std::fs::read_to_string(&daemon_log).unwrap_or_default()
                )
            });
            assert!(failed["request_id"].is_string());
            assert!(failed["message"].as_str().unwrap().contains("503"));
            tokio::time::timeout(Duration::from_secs(10), async {
                loop {
                    let logs = request(
                        &mut socket,
                        "agent.log.req",
                        "failed-logs",
                        json!({"address":address}),
                        &mut seen,
                    )
                    .await;
                    if logs["records"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .any(|row| row["message"] == failed["message"])
                    {
                        break;
                    }
                    tokio::time::sleep(Duration::from_millis(5)).await;
                }
            })
            .await
            .unwrap();
            for expression in [MODEL, DISPLAY] {
                assert_eq!(
                    evaluate(&mut socket, &mut seen, &address, expression).await,
                    baseline
                );
            }
            let snapshots = request(
                &mut socket,
                "agent.block.snapshots",
                "failed-snapshots",
                json!({"address":address}),
                &mut seen,
            )
            .await;
            assert!(
                snapshots["data"]["snapshots"]
                    .as_array()
                    .unwrap()
                    .is_empty()
            );
            let agents = request(
                &mut socket,
                "agent.req",
                "still-running",
                json!({}),
                &mut seen,
            )
            .await;
            assert_eq!(agents["agents"][0]["status"], "running");
            // No second manual request: the same compaction must recover automatically.
            let before_compact = seen.len();
            let compact = tokio::time::timeout(Duration::from_secs(15), async {
                loop {
                    if let Some(value) = seen.iter().find(|value| {
                        value["type"] == "agent.message.full.sync"
                            && value["message"]["type"] == "assistant"
                            && value["message"]["content"] == "manual summary"
                            && value["address"] == address
                    }) {
                        break value.clone();
                    }
                    let frame = socket.next().await.unwrap().unwrap();
                    if let tokio_tungstenite::tungstenite::Message::Text(text) = frame {
                        seen.push(serde_json::from_str::<Value>(&text).unwrap());
                    }
                }
            })
            .await
            .unwrap();
            assert_eq!(attempts.load(Ordering::Acquire), 2);
            assert_eq!(compact["tag"], json!({"compact":true}));
            assert_eq!(compact["message"]["tag"], compact["tag"]);
            assert_eq!(compact["message"]["content"], "manual summary");
            assert!(compact["generation"].is_string());
            assert!(compact["turn"].is_null());
            tokio::time::timeout(Duration::from_secs(10), async {
                loop {
                    let agents = request(
                        &mut socket,
                        "agent.req",
                        "compact-state",
                        json!({}),
                        &mut seen,
                    )
                    .await;
                    if agents["agents"][0]["sync_payload"]["phase"] == "idle" {
                        break;
                    }
                    tokio::time::sleep(Duration::from_millis(5)).await;
                }
            })
            .await
            .unwrap();
            assert!(
                seen[before_compact..]
                    .iter()
                    .any(|frame| frame["type"] == "agent.block.sync"
                        && frame["address"] == address
                        && frame["revision"].is_u64())
            );
            let summary = evaluate(&mut socket, &mut seen, &address, "compact").await;
            assert_eq!(summary.as_array().unwrap().len(), 1);
            assert_eq!(summary[0]["type"], "assistant");
            assert_eq!(summary[0]["tag"], compact["tag"]);
            assert_eq!(summary[0]["content"], "manual summary");
            assert_eq!(
                evaluate(&mut socket, &mut seen, &address, "recent").await,
                json!([])
            );
            let model_context = json!([summary[0], baseline[2], baseline[3]]);
            assert_eq!(
                evaluate(&mut socket, &mut seen, &address, MODEL).await,
                model_context
            );
            let mut display = baseline.clone();
            display.as_array_mut().unwrap().push(summary[0].clone());
            assert_eq!(
                evaluate(&mut socket, &mut seen, &address, DISPLAY).await,
                display
            );
            let state = request(
                &mut socket,
                "agent.turn.req",
                "turn",
                json!({"address":address}),
                &mut seen,
            )
            .await;
            assert!(state["state"]["turn"].is_null());
            // The Driver saved the pre-compact pointer set. Save the new one and
            // round-trip both views without restoring individual Blocks.
            request(
                &mut socket,
                "agent.block.snapshot",
                "save-compact",
                json!({"address":address,"name":"after-compact"}),
                &mut seen,
            )
            .await;
            let catalog = request(
                &mut socket,
                "agent.block.snapshots",
                "list-compact",
                json!({"address":address}),
                &mut seen,
            )
            .await;
            let snapshots = catalog["data"]["snapshots"].as_array().unwrap();
            assert_eq!(snapshots.len(), 2);
            assert_eq!(snapshots[1]["name"], "after-compact");
            for (snapshot, expected_model, expected_display) in [
                (&snapshots[0], &baseline, &baseline),
                (&snapshots[1], &model_context, &display),
            ] {
                request(
                    &mut socket,
                    "agent.block.restore",
                    "restore-context",
                    json!({"address":address,"id":snapshot["snapshot_id"]}),
                    &mut seen,
                )
                .await;
                assert_eq!(
                    &evaluate(&mut socket, &mut seen, &address, MODEL).await,
                    expected_model
                );
                assert_eq!(
                    &evaluate(&mut socket, &mut seen, &address, DISPLAY).await,
                    expected_display
                );
            }
            request(
                &mut socket,
                "agent.config.set",
                "inherited-config",
                json!({"address":address,"path":"inheritance_marker","value":"from-parent"}),
                &mut seen,
            )
            .await;
            let parent_inference = json!({"model":"offline","temperature":0.65,"top_p":0.85,"max_output_tokens":321,"stop":["CHILD_STOP"]});
            let configured = request(
                &mut socket,
                "agent.model.set",
                "parent-inference-active",
                json!({"address":address,"parameters":parent_inference}),
                &mut seen,
            )
            .await;
            assert_eq!(configured["success"], true);
            assert_eq!(configured["data"], true);
            let persisted = request(
                &mut socket,
                "agent.config.get",
                "parent-persistent-inference",
                json!({"address":address}),
                &mut seen,
            )
            .await;
            assert_ne!(
                persisted["data"]["inference"], parent_inference,
                "active inference selection stays distinct from persistent settings"
            );
            settings["inference"]["model"] = json!("unavailable-child-template");
            std::fs::write(&settings_file, toml::to_string(&settings).unwrap()).unwrap();
            request(
                &mut socket,
                "agent.message.send",
                "spawn-user",
                json!({"address":address,"messages":[{"type":"user","content":"spawn subagent","tag":{"token":"delegate"},"extension":{"meta":1}}]}),
                &mut seen,
            )
            .await;
            let entered = tokio::time::timeout(Duration::from_secs(15), async {
                while !child_entered.load(Ordering::Acquire) {
                    tokio::time::sleep(Duration::from_millis(5)).await;
                }
            })
            .await;
            if entered.is_err() {
                eprintln!(
                    "AGENTS {:?}",
                    request(
                        &mut socket,
                        "agent.req",
                        "debug-agents",
                        json!({}),
                        &mut seen
                    )
                    .await
                );
                eprintln!(
                    "TASKS {:?}",
                    request(
                        &mut socket,
                        "agent.task.req",
                        "debug-tasks",
                        json!({"address":address}),
                        &mut seen
                    )
                    .await
                );
                eprintln!(
                    "LOGS {:?}",
                    request(
                        &mut socket,
                        "agent.log.req",
                        "debug-logs",
                        json!({"address":address}),
                        &mut seen
                    )
                    .await
                );
                panic!(
                    "subagent inference not reached; attempts={}",
                    attempts.load(Ordering::Acquire)
                );
            }
            let agents = request(
                &mut socket,
                "agent.req",
                "child-agent",
                json!({}),
                &mut seen,
            )
            .await;
            let child_agent = agents["agents"]
                .as_array()
                .unwrap()
                .iter()
                .find(|agent| agent["address"] != address)
                .expect("independent child Agent")["address"]
                .as_str()
                .unwrap()
                .to_owned();
            let child_state = agents["agents"]
                .as_array()
                .unwrap()
                .iter()
                .find(|agent| agent["address"] == child_agent)
                .unwrap();
            assert_eq!(child_state["creator"]["address"], address);
            assert!(
                child_state["creator"]["task_id"]
                    .as_str()
                    .unwrap()
                    .starts_with("tool:")
            );
            let parent_state = agents["agents"]
                .as_array()
                .unwrap()
                .iter()
                .find(|agent| agent["address"] == address)
                .unwrap();
            assert_eq!(parent_state["creator"]["address"], "/probe");
            assert!(
                parent_state["creator"]["task_id"]
                    .as_str()
                    .unwrap()
                    .starts_with("tool-path:")
            );
            let child_name = child_agent
                .rsplit('/')
                .next()
                .unwrap()
                .split(':')
                .next()
                .unwrap();
            let child_settings = data.join(format!(
                "workspaces/probe/agents/temporary/{}/setting.toml",
                child_name.strip_prefix("~temporary-").unwrap()
            ));
            assert!(!child_settings.exists());
            let child_config = request(&mut socket, "agent.config.get", "child-config", json!({"address":child_agent}), &mut seen).await["data"].clone();
            assert!(child_config.get("inheritance_marker").is_none());
            assert_eq!(
                child_config["inference"]["model"],
                parent_inference["model"]
            );
            assert_eq!(
                child_config["inference"]["max_output_tokens"],
                parent_inference["max_output_tokens"]
            );
            assert_eq!(child_config["inference"]["stop"], parent_inference["stop"]);
            for parameter in ["temperature", "top_p"] {
                assert!(
                    (child_config["inference"][parameter].as_f64().unwrap()
                        - parent_inference[parameter].as_f64().unwrap())
                    .abs()
                        < 0.000001
                );
            }
            assert_eq!(child_state["sync_payload"]["phase"], "inference");
            assert!(seen.iter().any(|frame| frame["type"] == "agent.sync"
                && frame["agents"].as_array().unwrap().iter().any(|agent| {
                    agent["address"] == address
                        && agent["sync_payload"]["phase"] == "retry"
                        && agent["sync_payload"]["attempt"] == 1
                })));
            let parent_recent = evaluate(&mut socket, &mut seen, &address, "recent").await;
            assert_eq!(parent_recent[0]["content"], "spawn subagent");
            assert_eq!(parent_recent[0]["extension"], json!({"meta":1}));
            assert_eq!(parent_recent[0]["tag"], json!({"token":"delegate"}));
            let child_context = evaluate(&mut socket, &mut seen, &child_agent, DISPLAY).await;
            assert_eq!(child_context.as_array().unwrap().len(), 1);
            assert_eq!(child_context[0]["type"], "user");
            assert_eq!(child_context[0]["content"], "child objective");
            child_release.store(true, Ordering::Release);
            let child_task_id = child_state["creator"]["task_id"].clone();
            tokio::time::timeout(Duration::from_secs(10), async {
                loop {
                    let state = request(
                        &mut socket,
                        "agent.turn.req",
                        "child-turn-finished",
                        json!({"address":child_agent}),
                        &mut seen,
                    )
                    .await;
                    let tasks = request(
                        &mut socket,
                        "agent.task.req",
                        "child-output-retained",
                        json!({"address":address}),
                        &mut seen,
                    )
                    .await;
                    let task = tasks["tasks"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .find(|task| task["task_id"] == child_task_id)
                        .expect("finished child must retain its task until explicit task_finish");
                    if state["state"]["turn"].is_null()
                        && task["output"].as_array().unwrap().iter().any(|value| {
                            value
                                .as_str()
                                .is_some_and(|text| text.contains("child completed"))
                        })
                    {
                        break;
                    }
                    tokio::time::sleep(Duration::from_millis(5)).await;
                }
            })
            .await
            .unwrap();
            let read = request(
                &mut socket,
                "agent.tool.call",
                "read-completed-child",
                tool_call(
                    &address,
                    "read-child-output",
                    "task_read",
                    json!({"task_id":child_task_id}),
                ),
                &mut seen,
            )
            .await;
            assert_eq!(read["data"][0]["failed"], false, "{read}");
            assert!(
                read["data"][0]["content"]
                    .as_str()
                    .unwrap()
                    .contains("child completed"),
                "{read}"
            );
            let finish = request(
                &mut socket,
                "agent.tool.call",
                "finish-completed-child",
                tool_call(
                    &address,
                    "finish-child",
                    "task_finish",
                    json!({"task_id":child_task_id}),
                ),
                &mut seen,
            )
            .await;
            assert_eq!(finish["data"][0]["failed"], false, "{finish}");
            let agents = request(
                &mut socket,
                "agent.req",
                "child-explicitly-stopped",
                json!({}),
                &mut seen,
            )
            .await;
            assert!(
                agents["agents"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .all(|agent| agent["address"] != child_agent)
            );
            let tasks = request(
                &mut socket,
                "agent.task.req",
                "after-child-cleanup",
                json!({"address":address}),
                &mut seen,
            )
            .await;
            assert!(
                tasks["tasks"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .all(|task| task["task_id"] != child_task_id)
            );
            assert!(attempts.load(Ordering::Acquire) >= 6);
            request(
                &mut socket,
                "agent.message.send",
                "spawn-failure-user",
                json!({"address":address,"messages":[{"type":"user","content":"spawn failing subagent"}]}),
                &mut seen,
            )
            .await;
            let failed_child_id = tokio::time::timeout(Duration::from_secs(15), async {
                loop {
                    let tasks = request(
                        &mut socket,
                        "agent.task.req",
                        "failed-child-retained",
                        json!({"address":address}),
                        &mut seen,
                    )
                    .await;
                    if let Some(task) = tasks["tasks"].as_array().unwrap().iter().find(|task| {
                        task["alias"] == "subagent"
                            && task["output"].as_array().is_some_and(|values| {
                                values.iter().any(|value| {
                                    value
                                        .as_str()
                                        .is_some_and(|text| text.starts_with("[subagent error] "))
                                })
                            })
                    }) {
                        break task["task_id"].clone();
                    }
                    tokio::time::sleep(Duration::from_millis(5)).await;
                }
            })
            .await
            .unwrap();
            assert_eq!(child_failures.load(Ordering::Acquire), 1);
            let read = request(
                &mut socket,
                "agent.tool.call",
                "read-failed-child",
                tool_call(
                    &address,
                    "read-child-error",
                    "task_read",
                    json!({"task_id":failed_child_id}),
                ),
                &mut seen,
            )
            .await;
            assert_eq!(read["data"][0]["failed"], false, "{read}");
            assert!(
                read["data"][0]["content"]
                    .as_str()
                    .unwrap()
                    .contains("[subagent error]")
            );
            let finish = request(
                &mut socket,
                "agent.tool.call",
                "finish-failed-child",
                tool_call(
                    &address,
                    "finish-child-error",
                    "task_finish",
                    json!({"task_id":failed_child_id}),
                ),
                &mut seen,
            )
            .await;
            assert_eq!(finish["data"][0]["failed"], false, "{finish}");
            let skill_dir = project.join("persisted-skill");
            std::fs::create_dir(&skill_dir).unwrap();
            std::fs::write(
                skill_dir.join("SKILL.md"),
                "---\nname: persisted-skill\ndescription: Startup registration fixture.\n---\nFixture instructions.\n",
            )
            .unwrap();
            let register_arguments = json!({"path":skill_dir.join("SKILL.md").canonicalize().unwrap()});
            for iteration in 0..2 {
                let registered = request(
                    &mut socket,
                    "agent.tool.call",
                    &format!("persist-skill-{iteration}"),
                    tool_call(
                        &address,
                        &format!("register-{iteration}"),
                        "skill_register",
                        register_arguments.clone(),
                    ),
                    &mut seen,
                )
                .await;
                assert_eq!(
                    registered["data"][0]["failed"],
                    iteration == 1,
                    "duplicate live registration retains existing AliasConflict semantics: {registered}"
                );
            }
            let registered_config = request(
                &mut socket,
                "agent.config.get",
                "registration-config",
                json!({"address":address}),
                &mut seen,
            )
            .await;
            let startup = registered_config["data"]["initialization"]["custom"]
                .as_array()
                .unwrap();
            let persisted = startup
                .iter()
                .filter(|entry| entry["tool"] == "skill_register")
                .collect::<Vec<_>>();
            assert_eq!(persisted.len(), 1);
            assert_eq!(
                serde_json::from_str::<Value>(persisted[0]["arguments"].as_str().unwrap()).unwrap(),
                register_arguments
            );
            let settings = data.join(format!(
                "workspaces/probe/agents/normal/{name}/setting.toml"
            ));
            assert!(!settings.exists());
            request(
                &mut socket,
                "agent.stop",
                "registration-stop",
                json!({"address":address}),
                &mut seen,
            )
            .await;
            request(
                &mut socket,
                "agent.start",
                "registration-restart",
                json!({"mode":"existing","workspace":"/probe","node_name":name}),
                &mut seen,
            )
            .await;
            let restarted = request(
                &mut socket,
                "agent.req",
                "replayed-tools",
                json!({}),
                &mut seen,
            )
            .await;
            let restored = restarted["agents"]
                .as_array()
                .unwrap()
                .iter()
                .find(|agent| agent["address"] == address)
                .unwrap();
            assert!(
                restored["tools"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|tool| tool["alias"] == "persisted-skill")
            );
            assert!(!settings.exists());
            let after_config = request(&mut socket, "agent.config.get", "replayed-config", json!({"address":address}), &mut seen).await["data"].clone();
            let before_config = &registered_config["data"];
            assert_eq!(
                after_config["initialization"]["custom"],
                before_config["initialization"]["custom"]
            );
            assert_quota_notification(&mut socket, &mut seen, &address).await;
            assert_abort_and_continue(&mut socket, &mut seen, &address).await;
            request(
                &mut socket,
                "agent.archive",
                "archive",
                json!({"workspace":"/probe","node_name":name}),
                &mut seen,
            )
            .await;
            let archived = request(
                &mut socket,
                "workspace.req",
                "archived-registration",
                json!({}),
                &mut seen,
            )
            .await;
            let archived_record = archived["workspaces"][0]["agents"]
                .as_array()
                .unwrap()
                .iter()
                .find(|record| record["id"] == record_id)
                .expect("original persistent registration");
            assert_eq!(archived_record["category"], "archived");
            assert_eq!(archived_record["previous_node_name"], name);
            assert!(archived_record["node_name"].is_null());
            request(
                &mut socket,
                "workspace.delete",
                "delete-workspace",
                json!({"address":"/probe"}),
                &mut seen,
            )
            .await;
            assert!(!data.join("workspaces/probe").exists());
            assert!(project.join("initialization-result.txt").is_file());
            assert_eq!(
                seen.iter()
                    .filter(|value| value["type"] == "agent.driver.notify"
                        && value["address"] == address
                        && value["value"]["type"] == "error"
                        && value["value"]["request_id"] == failed["request_id"])
                    .count(),
                1,
                "one failed inference must deliver exactly one driver notification"
            );
            for frame in seen
                .iter()
                .filter(|frame| frame["type"] == "agent.message.full.sync")
            {
                assert!(frame["generation"].is_string());
                assert_ne!(frame["generation"], failed["request_id"]);
                assert_eq!(frame["message"]["type"], "assistant");
                assert!(frame.get("history_sequence").is_none());
            }
            socket.close(None).await.unwrap();
            child.0.kill().unwrap();
            child.0.wait().unwrap();
            stop.store(true, Ordering::Release);
            model.join().unwrap();
        }
    }
    #[tokio::test]
    async fn model_file_api_reads_updates_and_syncs_without_starting_a_workspace() {
        let home = tempfile::tempdir().unwrap();
        let data = home.path().join(".margatroid");
        std::fs::create_dir(&data).unwrap();
        for directory in [
            "workspaces",
            "tools",
            "messages",
            "wrappers",
            "skills",
            "agent-drivers",
        ] {
            std::fs::create_dir(data.join(directory)).unwrap();
        }
        let port = std::net::TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        std::fs::write(
            data.join("config.toml"),
            format!("[server]\nbind='127.0.0.1:{port}'\n"),
        )
        .unwrap();
        let original = "[[models]]\nid='route'\nmodel='first-model'\nprovider='openai'\napi_type='chat_completions'\nbase_url='http://127.0.0.1:1/v1'\napi_key='test-key'\ncontext_window='128k'\n";
        let path = data.join("models.toml");
        std::fs::write(&path, original).unwrap();
        let mut child = Child(
            std::process::Command::new(
                std::env::var_os("MARGATROID_DRIVER_TEST_BINARY")
                    .unwrap_or_else(|| env!("CARGO_BIN_EXE_margatroid").into()),
            )
            .env("HOME", home.path())
            .env_remove("MARGATROID_DATA")
            .env_remove("MARGATROID_HOME")
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .unwrap(),
        );
        let mut socket = tokio::time::timeout(Duration::from_secs(10), async {
            loop {
                if let Ok((socket, _)) =
                    tokio_tungstenite::connect_async(format!("ws://127.0.0.1:{port}/ws")).await
                {
                    break socket;
                }
                assert!(child.0.try_wait().unwrap().is_none());
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        let mut seen = Vec::new();
        request(
            &mut socket,
            "connection.register",
            "model-register",
            json!({"client_type":"webui","name":"model-editor"}),
            &mut seen,
        )
        .await;
        let workspaces = request(
            &mut socket,
            "workspace.req",
            "empty-workspaces",
            json!({}),
            &mut seen,
        )
        .await;
        assert!(workspaces["workspaces"].as_array().unwrap().is_empty());
        let response = request(
            &mut socket,
            "model.config.req",
            "read-file",
            json!({}),
            &mut seen,
        )
        .await;
        assert_eq!(response["content"], original);
        let updated = original.replace("first-model", "updated-model");
        request(
            &mut socket,
            "model.config.update",
            "update-file",
            json!({"content":updated}),
            &mut seen,
        )
        .await;
        assert_eq!(std::fs::read_to_string(&path).unwrap(), updated);
        tokio::time::timeout(Duration::from_secs(10), async {
            loop {
                if seen.iter().any(|value| {
                    value["type"] == "model.config.sync" && value["content"] == updated
                }) {
                    break;
                }
                let frame = socket.next().await.unwrap().unwrap();
                if let tokio_tungstenite::tungstenite::Message::Text(text) = frame {
                    seen.push(serde_json::from_str::<Value>(&text).unwrap());
                }
            }
        })
        .await
        .unwrap();
        let external = updated.replace("updated-model", "external-model");
        let staging = data.join("models-next.toml");
        std::fs::write(&staging, &external).unwrap();
        std::fs::rename(staging, &path).unwrap();
        tokio::time::timeout(Duration::from_secs(10), async {
            loop {
                let frame = socket.next().await.unwrap().unwrap();
                if let tokio_tungstenite::tungstenite::Message::Text(text) = frame {
                    let value: Value = serde_json::from_str(&text).unwrap();
                    if value["type"] == "model.config.sync" && value["content"] == external {
                        break;
                    }
                }
            }
        })
        .await
        .unwrap();
        socket.close(None).await.unwrap();
        child.0.kill().unwrap();
        child.0.wait().unwrap();
    }
}

#[test]
fn subdriver_creates_fresh_agent_from_default_config_before_returning_task_id() {
    {
        let source =
            include_str!("../../../resources/agent-drivers/margatroid/assistant/dev/main.lua");
        let lua = mlua::Lua::new();
        lua.load(r#"
argument={instructions="delegated objective",path="src",alias="Child"}
margatroid={agent={},context={platform={family="unix",separator="/"},kind="tool",resource_dir="/driver",project_root="/project",task_id="task"}}
function margatroid:create_agent(options)
 assert(options.node_name==nil and options.alias=="Child" and options.project_root=="/project/src" and options.config_path=="/driver/setting.toml" and options.ui_path=="/driver/subagent-ui")
 return {address="/probe/assistant/~temporary-task"}
end
"#).exec().unwrap();
        let prefix = source.split("    local turn").next().unwrap();
        lua.load(format!(
            "{prefix}\nreturn agent\nend\nreturn execute(argument,nil)"
        ))
        .eval::<mlua::Value>()
        .unwrap();
        assert!(!source.contains("binding.parent_agent"));
        assert!(!source.contains("inherit-boundary"));
    }
}

#[test]
fn top_level_driver_uses_explicit_node_alias_and_relative_work_directory() {
    {
        let source =
            include_str!("../../../resources/agent-drivers/margatroid/assistant/dev/main.lua");
        let lua = mlua::Lua::new();
        lua.load(r#"
argument={node_name="assistant",alias="Assistant",path="src"}
margatroid={agent={},context={platform={family="unix",separator="/"},kind="tool",resource_dir="/driver",project_root="/project",task_id="task"}}
function margatroid:create_agent(options)
 assert(options.node_name=="assistant" and options.alias=="Assistant" and options.project_root=="/project/src")
 assert(options.ui_path=="/driver/ui" and options.config_path=="/driver/setting.toml")
 assert(options.owner==nil and options.creator==nil)
 return {address="/probe/assistant"}
end
"#).exec().unwrap();
        let prefix = source.split("    local turn").next().unwrap();
        lua.load(format!(
            "{prefix}\nreturn agent\nend\nreturn execute(argument,nil)"
        ))
        .eval::<mlua::Value>()
        .unwrap();
        lua.load("argument.path='../outside'").exec().unwrap();
        assert!(
            lua.load("return execute(argument,nil)")
                .eval::<mlua::Value>()
                .is_err()
        );
    }
}

#[test]
fn windows_driver_keeps_verbatim_roots_and_rejects_foreign_work_directories() {
    let source = include_str!("../../../resources/agent-drivers/margatroid/assistant/dev/main.lua");
    let prefix = source.split("    local turn").next().unwrap();
    let lua = mlua::Lua::new();
    lua.load(format!(r#"
margatroid={{context={{platform={{family="windows",separator=[[\]]}},project_root=[[\\?\C:\project]], resource_dir=[[\\?\C:\driver]]}},agent={{}}}}
function margatroid:create_agent(options) return options end
{prefix}
return agent
end
local options=execute({{path=[[.\src/ui]]}})
assert(options.project_root==[[\\?\C:\project\src\ui]])
assert(options.config_path==[[\\?\C:\driver\setting.toml]])
assert(options.ui_path==[[\\?\C:\driver\ui]])
margatroid.context.project_root = options.project_root
local child=execute({{instructions='child', path=[[下级/deep\文档]]}})
assert(child.project_root==[[\\?\C:\project\src\ui\下级\deep\文档]])
assert(child.ui_path==[[\\?\C:\driver\subagent-ui]])
assert(child.config_path==options.config_path)
for _,path in ipairs({{[[..\escape]],[[D:\other]],[[C:other]],[[\root]],[[\\host\share]]}}) do
 assert(not pcall(execute,{{path=path}}))
end
"#)).exec().unwrap();
}

#[test]
fn driver_and_subagent_schemas_expose_separate_arguments() {
    {
        let name = "assistant";
        let root = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../resources/agent-drivers/margatroid")
            .join(name)
            .join("dev");
        let startup: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(root.join("input.schema.json")).unwrap())
                .unwrap();
        let subagent: serde_json::Value = serde_json::from_str(
            &std::fs::read_to_string(root.join("subagent.schema.json")).unwrap(),
        )
        .unwrap();
        assert!(startup["properties"].get("instructions").is_none());
        assert!(startup["properties"].get("node_name").is_some());
        assert_eq!(subagent["required"], serde_json::json!(["instructions"]));
        assert!(subagent["properties"].get("node_name").is_none());
        assert!(subagent["properties"].get("alias").is_none());
        assert_eq!(subagent["additionalProperties"], false);
        let source = std::fs::read_to_string(root.join("main.lua")).unwrap();
        assert!(source.contains(r#"resource_prefix .. "subagent.schema.json""#));
        assert!(!source.contains("subagent_schema.required ="));
        assert!(source.contains(r#"resource_prefix .. "main.lua""#));
        assert!(source.contains(r#"resource_prefix .. "subagent-description.md""#));
    }
}

fn assistant_initializer() -> String {
    let source = include_str!("../../../resources/agent-drivers/margatroid/assistant/dev/main.lua");
    let body = &source[source.find("    local msg, exc =").unwrap()
        ..source.find("    local conversation =").unwrap()];
    // Reuse these tests' service stubs, but invoke them only on submission.
    let execution = r#"
local function domain(service)
 return setmetatable({}, {__index=function(_,method)
  return function(_, ...)
   local args=table.pack(...)
   return function() return service[method](service,table.unpack(args,1,args.n)) end
  end
 end})
end
margatroid.execution={config=domain(margatroid.config),block=domain(margatroid.block),
 tools=domain(margatroid.tools),inference=domain(margatroid.inference),
 driver=domain({set_sync_payload=margatroid.agent.set_sync_payload,ready=margatroid.agent.ready})}
function agent:run(command)
 local value,err=command()
 if err then error(setmetatable(err,{__tostring=function(e) return e.message end})) end
 return value
end
"#;
    format!("{execution}\n{body}")
}

#[test]
fn driver_imports_only_local_family_tools_after_common_tools() {
    let lua = mlua::Lua::new();
    let initialize = assistant_initializer();
    lua.load(format!(r#"
local subdriver = false
local resource_prefix = '/driver/'
local agent = {{address='/demo/a'}}
local context = {{platform={{}}}}
local tools = {{unix={{bash='unix'}}, windows={{pwsh='windows'}}}}
local config = {{tools={{read_file='common'}},platform_tools=tools,wrappers={{}},execution={{}}}}
local function ok() return true end
local imports
margatroid={{config={{get=function()return config end}},block={{create=ok}},
 agent={{ready=ok,set_sync_payload=ok}},tools={{register=ok,set_wrapper=ok,
 import=function(_,locator,alias) table.insert(imports,alias..':'..locator);return true end}}}}
{initialize}
for family, expected in pairs({{unix='read_file:common,bash:unix', windows='read_file:common,pwsh:windows', other='read_file:common'}}) do
 imports={{}}
 context.platform.family=family
 initialize()
 assert(table.concat(imports,',')==expected)
end
"#)).exec().unwrap();
}

#[test]
fn absent_and_empty_initialization_never_read_resource_defaults() {
    {
        let initialize = assistant_initializer();
        for initialization in ["nil", "{}", "{custom={}}"] {
            let lua = mlua::Lua::new();
            lua.load(format!(r#"
local subdriver=true
local agent={{address='/demo/~temporary-test'}}
local context={{workspace={{address='/demo'}},agent_info={{address='/demo/parent'}},task_id='test'}}
local config={{inference={{model='test'}},blocks={{}},tools={{}},wrappers={{}},execution={{}},initialization={initialization}}}
local function ok() return true end
margatroid={{data={{null={{}}}},files={{read=function()error('resource fallback must not be read')end}},agent={{info=function(_,address)
 assert(address=='/demo/parent')
 return {{inference={{model='parent-route',temperature=0.35}},model={{context_window_tokens=4096}}}}
end}}}}
margatroid.config={{get=function() return config end,set=function(_,path) assert(path=='inference') return true end}}
margatroid.agent.set_sync_payload=function(_,state) assert(state.phase=='idle') return true end
margatroid.inference={{set_model=ok}}
margatroid.block={{create=function(_,names) assert(type(names)=='table' and next(names)==nil) return true end}}
margatroid.tools={{set_wrapper=function(_,alias) assert(alias==nil) return true end}}
margatroid.agent.ready=ok
{initialize}
initialize()
"#)).exec().unwrap();
        }
    }
}

#[test]
fn subdriver_copies_only_parent_inference_at_each_initialization() {
    let initialize = assistant_initializer();
    let lua = mlua::Lua::new();
    lua.load(format!(r#"
local parent={{inference={{model='parent-one',temperature=0.7,top_p=0.8,max_output_tokens=4096,stop={{'END'}}}},private_marker='parent-only'}}
local subdriver=true
local agent={{address='/demo/~temporary-child'}}
local context={{agent_info={{address='/demo/parent'}},workspace={{address='/demo'}},task_id='child-task'}}
local child
local calls
local function child_config()
 return {{inference={{model='resource-default'}},blocks={{}},tools={{}},wrappers={{}},execution={{wrapper='child-policy'}},child_marker='keep'}}
end
local function set(_,path,value)
 assert(path=='inference')
 assert(calls[#calls]=='parent-read')
 calls[#calls+1]='child-copy'
 child.inference=value
 return true
end
local function set_model(_,model)
  assert(calls[#calls]=='child-copy')
  assert(model==child.inference and model~=parent.inference)
  for key,value in pairs(parent.inference) do
   if value==margatroid.data.null then assert(model[key]==nil)
   else assert(model[key]==value) end
  end
  calls[#calls+1]='model-set'
  return true
end
margatroid={{data={{null={{}}}},files={{read=function()error('unexpected resource read')end}},agent={{info=function(_,address)
 assert(address=='/demo/parent')
 calls[#calls+1]='parent-read'
 return parent
end}}}}
margatroid.config={{get=function() return child end,set=set}}
margatroid.agent.set_sync_payload=function(_,state) assert(state.phase=='idle') return true end
margatroid.inference={{set_model=set_model}}
margatroid.block={{create=function(_,names) assert(type(names)=='table' and next(names)==nil) return true end}}
margatroid.tools={{set_wrapper=function(_,alias) assert(alias=='child-policy') return true end}}
margatroid.agent.ready=function() return true end
{initialize}
for _,route in ipairs({{'parent-one','parent-two'}}) do
 parent.inference={{model=route,temperature=0.7,top_p=0.8,max_output_tokens=4096,stop={{'END'}}}}
 child=child_config()
 calls={{}}
 initialize()
 assert(child.inference.model==route and child.inference.temperature==0.7 and child.inference.top_p==0.8)
 assert(child.inference.max_output_tokens==4096 and child.inference.stop[1]=='END')
 assert(child.private_marker==nil and child.child_marker=='keep')
 local snapshot=child.inference
 parent.inference={{model='later-parent-change'}}
 assert(snapshot.model==route)
end
local null=margatroid.data.null
parent.inference={{model='nullable-parent',temperature=null,max_output_tokens=null,top_p=null,stop={{}}}}
child=child_config()
calls={{}}
initialize()
assert(child.inference.model=='nullable-parent')
assert(child.inference.temperature==nil and child.inference.max_output_tokens==nil and child.inference.top_p==nil)
assert(type(child.inference.stop)=='table' and #child.inference.stop==0)
assert(#calls==3 and calls[3]=='model-set')
parent.inference=nil
child=child_config()
calls={{}}
assert(not pcall(initialize))
assert(#calls==1 and calls[1]=='parent-read')
assert(child.inference.model=='resource-default')
"#)).exec().unwrap();
}

#[test]
fn main_driver_initialization_clears_only_missing_model_routes() {
    let initialize = assistant_initializer();
    for (inference, expected) in [
        ("nil", 0),
        ("{}", 0),
        ("{temperature=0.4}", 0),
        ("{model='',temperature=0.4}", 0),
        ("{model='selected-route',temperature=0.4}", 1),
    ] {
        let lua = mlua::Lua::new();
        lua.load(format!(
            r#"
local subdriver=false
local agent={{address='/demo/assistant'}}
local resource_prefix='/driver/'
local context={{resource_dir='/driver',workspace={{address='/demo'}},task_id='driver'}}
local config={{inference={inference},blocks={{'history','compact','compact_saved','recent'}},tools={{}},wrappers={{}},execution={{}},initialization={{custom={{}}}}}}
local ready=false
local registered=false
local model_calls=0
local function set_model(_,model)
  model_calls=model_calls+1
  assert(model==config.inference)
  assert(model.model=='selected-route' and model.temperature==0.4)
  return true
end
margatroid={{tools={{register=function(_,request)
 assert(request.agent==agent.address)
 assert(request.tools[1].script_path=='/driver/main.lua')
 registered=true
end}},agent={{info=function()error('main initialization does not query a parent')end}}}}
margatroid.config={{get=function() return config end}}
local created=0
margatroid.block={{create=function(_,names,...)
 created=created+1
 assert(names==config.blocks and #names==4 and select('#',...)==0)
 return true
end}}
margatroid.agent.set_sync_payload=function(_,state) assert(state.phase=='idle' and not ready) return true end
margatroid.inference={{set_model=set_model}}
margatroid.tools.set_wrapper=function(_,alias) assert(alias==nil) return true end
margatroid.agent.ready=function() ready=true return true end
{initialize}
local ok,message=pcall(initialize)
assert(ok,tostring(message))
assert(ready and registered and model_calls=={expected} and created==1)
config.inference={{model='missing-route',temperature=0.4}}
ready=false
registered=false
margatroid.inference.set_model=function()
 return nil,{{kind='StateRejected',message='model route missing'}}
end
margatroid.config.delete=function(_,path)
 assert(path=='inference.model')
 config.inference.model=nil
 return true
end
initialize()
assert(ready and registered and config.inference.model==nil and config.inference.temperature==0.4)
config.inference.model='valid-route'
ready=false
registered=false
margatroid.inference.set_model=function()
 return nil,{{kind='StateRejected',message='invalid temperature'}}
end
ok,message=pcall(initialize)
assert(not ok and tostring(message):find('invalid temperature',1,true))
assert(config.inference.model=='valid-route')
assert(not ready and not registered)
config.inference='invalid-scalar'
ok,message=pcall(initialize)
assert(not ok and tostring(message):find('inference configuration must be an object',1,true))
"#
        ))
        .exec()
        .unwrap();
    }
}
