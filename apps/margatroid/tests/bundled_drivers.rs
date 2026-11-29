use std::path::Path;
#[test]
fn all_bundled_drivers_and_declared_resource_files_are_readable_with_the_new_contracts() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../resources");
    {
        let name = "assistant";
        let manifest = root
            .join("agent-drivers/margatroid")
            .join(name)
            .join("dev/main.lua");
        let driver = tool_resource_core::read_tool(&manifest.with_file_name("tool.toml")).unwrap();
        let resource = agent_driver_core::read_driver(
            &manifest.with_file_name("base.lua"),
            &Default::default(),
        )
        .unwrap();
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
        assert_eq!(settings["inference"]["model"], "default");
        assert!(settings["initialization"]["custom"]
            .as_array()
            .unwrap()
            .is_empty());
        for locator in settings["initialization"]["default"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|entry| entry["command"].as_str())
            .filter(|line| line.starts_with("IMPORT "))
            .filter_map(|line| line.split_whitespace().nth(2))
        {
            let parsed = address::ParsedAddress::parse(locator).unwrap();
            match parsed.kind.as_str() {
                "tool" => {
                    let path = address::resolve_file(&root.join("tools"), locator).unwrap();
                    let tool = tool_resource_core::read_tool(&path).unwrap();
                    mlua::Lua::new()
                        .load(&tool.program)
                        .into_function()
                        .unwrap();
                }
                "prompt" => {
                    let path = address::resolve_file(&root.join("prompts"), locator).unwrap();
                    prompt_resource_core::read_prompt(&path, &Default::default()).unwrap();
                }
                "sandbox" => {
                    let path = address::resolve_file(&root.join("sandboxes"), locator).unwrap();
                    sandbox_resource_core::read_sandbox(&path, &Default::default()).unwrap();
                }
                other => panic!("unexpected dependency kind: {other}"),
            }
        }
    }
}

#[cfg(unix)]
mod mailbox_compaction {
    use super::*;
    use futures_util::{SinkExt, StreamExt};
    use serde_json::{json, Value};
    use std::{
        io::{Read, Write},
        sync::{
            atomic::{AtomicBool, Ordering},
            Arc,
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
                        assert_eq!(value["success"], true, "{value}");
                        return value;
                    }
                }
            }
        })
        .await
        .unwrap()
    }
    #[tokio::test]
    async fn task_send_triggers_shipped_driver_compaction_without_agent_wake_or_turn() {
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
            for directory in ["tools", "prompts", "sandboxes", "skills"] {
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
                while !stopped.load(Ordering::Acquire) {
                    let (mut socket, _) = match listener.accept() {
                        Ok(value) => value,
                        Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                            std::thread::sleep(Duration::from_millis(1));
                            continue;
                        }
                        Err(error) => panic!("{error}"),
                    };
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
                    if attempt == 0 {
                        socket.write_all(b"HTTP/1.1 503 Service Unavailable\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}").unwrap();
                        continue;
                    }
                    let messages = body["messages"].as_array().unwrap();
                    let last = messages.last().unwrap();
                    let is_parent = body["tools"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .any(|tool| tool["function"]["name"] == "subagent");
                    if last["content"] == "child failure" {
                        observed_child_failures.fetch_add(1, Ordering::AcqRel);
                        socket.write_all(b"HTTP/1.1 503 Service Unavailable\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}").unwrap();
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
                "tool.toml",
            ] {
                std::fs::copy(
                    resources.join(format!("agent-drivers/margatroid/{name}/dev/{metadata}")),
                    driver.join(metadata),
                )
                .unwrap();
            }
            std::fs::write(driver.join("setting.toml"),format!("sandbox=[]\n[inference]\nmodel='offline'\n[compaction]\nthreshold=0.8\nkeep_messages=2\n[initialization]{}",std::fs::read_to_string(resources.join(format!("agent-drivers/margatroid/{name}/dev/setting.toml"))).unwrap().split_once("[initialization]").unwrap().1)).unwrap();

            let settings_file = driver.join("setting.toml");
            let text=std::fs::read_to_string(&settings_file).unwrap().replace("custom = []","custom = [{command='IMPORT TOOL tool:margatroid/bash-exec:dev AS init_exec',arguments=[]}, {command='CREATE TEMP BLOCK user_setup (messages)',arguments=[]}, {command='INJECT soul TO user_setup.messages',arguments=[]}, {command='EFFECT tool_call ?', arguments=[[{id='init-tool',tool_name='init_exec',arguments='{\"cmd\":\"printf initialized > initialization-result.txt\"}'}]]}]");
            std::fs::write(&settings_file, text).unwrap();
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
            request(&mut socket,"agent.start","start",json!({"mode":"new","workspace":"/probe","tool_path":driver.join("tool.toml"),"arguments":{"node_name":name,"path":"."}}),&mut seen).await;
            let address = format!("/probe/{name}");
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
                    .join("tool.toml")
                    .canonicalize()
                    .unwrap()
                    .to_str()
                    .unwrap()
            );
            assert_eq!(
                record["tool_arguments"],
                json!({"node_name":name,"path":"."})
            );

            let persistent_setup=request(&mut socket,"mcl.execute","persistent-import",json!({"address":address,"command":"IMPORT TOOL tool:margatroid/bash:dev AS restart_probe","arguments":[]}),&mut seen).await;
            assert_eq!(persistent_setup["success"], true);
            let started=request(&mut socket,"mcl.execute","persistent-start",json!({"address":address,"command":"EFFECT tool_call ?","arguments":[[{"id":"persistent-before-restart","tool_name":"restart_probe","arguments":"{}"}]]}),&mut seen).await;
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
            assert!(after["tasks"]
                .as_array()
                .unwrap()
                .iter()
                .all(|task| task["task_id"] != old_task));
            let config = request(
                &mut socket,
                "mcl.execute",
                "config",
                json!({"address":address,"command":"CONFIG GET","arguments":[]}),
                &mut seen,
            )
            .await;
            let custom = request(
                &mut socket,
                "mcl.execute",
                "custom-initialized",
                json!({"address":address,"command":"GET user_setup.messages","arguments":[]}),
                &mut seen,
            )
            .await;
            assert!(!custom["data"]["value"].as_array().unwrap().is_empty());
            assert_eq!(
                std::fs::read_to_string(project.join("initialization-result.txt")).unwrap(),
                "initialized"
            );
            let target = config["data"]["value"]["driver_task"].clone();
            assert!(target["agent"] == "/probe");
            assert!(!target["task_id"].as_str().unwrap().is_empty());
            let original = json!([{"type":"user","content":"old question"},{"type":"assistant","content":"old answer"},{"type":"user","content":"recent question"},{"type":"assistant","content":"recent answer"}]);
            request(&mut socket,"mcl.execute","context",json!({"address":address,"command":"INJECT ? TO session.conversation","arguments":[original]}),&mut seen).await;
            let baseline = request(
                &mut socket,
                "mcl.execute",
                "baseline-context",
                json!({"address":address,"command":"GET session.conversation","arguments":[]}),
                &mut seen,
            )
            .await;
            let delivered = request(&mut socket,"mcl.execute","trigger",json!({"address":address,"command":"EFFECT tool_call ?","arguments":[[{"id":"compact-send","tool_name":"task_send","arguments":json!({"task_id":target,"value":{"type":"compact"}}).to_string()}]]}),&mut seen).await;
            assert!(
                delivered["data"]["value"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .all(|value| value["failed"] == false),
                "{delivered}"
            );
            let failed = tokio::time::timeout(Duration::from_secs(15), async {
                loop {
                    if let Some(value) = seen.iter().find(|value| {
                        value["type"] == "agent.message.full.sync"
                            && value["message"]["type"] == "error"
                            && value["generation"].as_str().is_some()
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
            .unwrap_or_else(|error| {
                panic!(
                    "{error:?}; model attempts={}; daemon log: {}",
                    attempts.load(Ordering::Acquire),
                    std::fs::read_to_string(&daemon_log).unwrap_or_default()
                )
            });
            assert!(failed["message"]["message"]
                .as_str()
                .unwrap()
                .contains("503"));
            tokio::time::timeout(Duration::from_secs(10), async {
                loop {
                    let history = request(
                        &mut socket,
                        "agent.history.req",
                        "failed-history",
                        json!({"address":address}),
                        &mut seen,
                    )
                    .await;
                    if history["records"].as_array().unwrap().iter().any(|row| {
                        row["payload"]["type"] == "error"
                            && row["payload"]["request_id"] == failed["message"]["request_id"]
                    }) {
                        break;
                    }
                    tokio::time::sleep(Duration::from_millis(5)).await;
                }
            })
            .await
            .unwrap();
            let unchanged = request(
                &mut socket,
                "mcl.execute",
                "failed-context",
                json!({"address":address,"command":"GET session.conversation","arguments":[]}),
                &mut seen,
            )
            .await;
            assert_eq!(unchanged["data"]["value"], baseline["data"]["value"]);
            let snapshots=request(&mut socket,"mcl.execute","failed-snapshots",json!({"address":address,"command":"EFFECT block_snapshots ?","arguments":["session"]}),&mut seen).await;
            assert!(snapshots["data"]["value"]["snapshots"]
                .as_array()
                .unwrap()
                .is_empty());
            let agents = request(
                &mut socket,
                "agent.req",
                "still-running",
                json!({}),
                &mut seen,
            )
            .await;
            assert_eq!(agents["agents"][0]["status"], "running");
            assert_eq!(
                attempts.load(Ordering::Acquire),
                1,
                "failed compaction must not retry itself"
            );
            request(&mut socket,"mcl.execute","second-trigger",json!({"address":address,"command":"EFFECT tool_call ?","arguments":[[{"id":"compact-send-again","tool_name":"task_send","arguments":json!({"task_id":target,"value":{"type":"compact"}}).to_string()}]]}),&mut seen).await;
            let compact = tokio::time::timeout(Duration::from_secs(15), async {
                loop {
                    if let Some(value) = seen.iter().find(|value| {
                        value["type"] == "agent.message.full.sync"
                            && value["message"]["type"] == "compact"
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
            assert_eq!(compact["message"]["content"], "manual summary");
            assert!(compact["message"]["sequence"].as_u64().unwrap() > 0);
            assert!(compact["generation"].is_null());
            tokio::time::timeout(Duration::from_secs(10),async{loop{let context=request(&mut socket,"mcl.execute","result-context",json!({"address":address,"command":"GET session.conversation","arguments":[]}),&mut seen).await;if context["data"]["value"][0]["content"]=="Conversation checkpoint:\nmanual summary"{break;}tokio::time::sleep(Duration::from_millis(5)).await;}}).await.unwrap();
            let state = request(
                &mut socket,
                "agent.turn.req",
                "turn",
                json!({"address":address}),
                &mut seen,
            )
            .await;
            assert!(state["state"]["turn"].is_null());
            request(&mut socket,"mcl.execute","normal-inject",json!({"address":address,"command":"INJECT ? TO entry.pending[-1]","arguments":[[{"type":"inject","messages":[{"type":"user","content":"after-mailbox"}]}]]}),&mut seen).await;
            request(
                &mut socket,
                "mcl.execute",
                "normal-wake",
                json!({"address":address,"command":"EFFECT wake","arguments":[]}),
                &mut seen,
            )
            .await;
            tokio::time::timeout(Duration::from_secs(10),async{loop{let context=request(&mut socket,"mcl.execute","post-mailbox-context",json!({"address":address,"command":"GET session.conversation","arguments":[]}),&mut seen).await;if context["data"]["value"].as_array().unwrap().last().unwrap()["content"]=="after-mailbox"{break;}tokio::time::sleep(Duration::from_millis(5)).await;}}).await.unwrap();
            request(&mut socket,"mcl.execute","inherited-config",json!({"address":address,"command":"CONFIG SET ? ?","arguments":["inheritance_marker","from-parent"]}),&mut seen).await;
            let parent_inference = json!({"model":"offline","temperature":0.65,"top_p":0.85,"max_output_tokens":321,"stop":["CHILD_STOP"]});
            let configured = request(&mut socket,"mcl.execute","parent-inference-config",json!({"address":address,"command":"CONFIG SET ? ?","arguments":["inference",parent_inference]}),&mut seen).await;
            assert_eq!(configured["success"], true);
            let child_defaults = std::fs::read_to_string(&settings_file)
                .unwrap()
                .replace("model='offline'", "model='unavailable-child-template'");
            std::fs::write(&settings_file, child_defaults).unwrap();
            request(&mut socket,"mcl.execute","spawn-user",json!({"address":address,"command":"INJECT ? TO entry.pending[-1]","arguments":[[{"type":"user","content":"spawn subagent"}]]}),&mut seen).await;
            request(
                &mut socket,
                "mcl.execute",
                "spawn-wake",
                json!({"address":address,"command":"EFFECT wake","arguments":[]}),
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
            assert!(child_state["creator"]["task_id"]
                .as_str()
                .unwrap()
                .starts_with("tool:"));
            let parent_state = agents["agents"]
                .as_array()
                .unwrap()
                .iter()
                .find(|agent| agent["address"] == address)
                .unwrap();
            assert_eq!(parent_state["creator"]["address"], "/probe");
            assert!(parent_state["creator"]["task_id"]
                .as_str()
                .unwrap()
                .starts_with("tool-path:"));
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
            let child_config: Value =
                toml::from_str(&std::fs::read_to_string(child_settings).unwrap()).unwrap();
            assert!(child_config.get("inheritance_marker").is_none());
            assert_eq!(child_config["inference"], parent_inference);
            let history = request(
                &mut socket,
                "agent.history.req",
                "child-history",
                json!({"address":child_agent}),
                &mut seen,
            )
            .await;
            let child_history = history["records"].as_array().unwrap();
            assert_eq!(child_history.len(), 1);
            assert_eq!(child_history[0]["payload"]["type"], "user");
            assert_eq!(child_history[0]["payload"]["content"], "child objective");
            assert!(child_history[0]["sequence"].as_u64().is_some());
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
            let read=request(&mut socket,"mcl.execute","read-completed-child",json!({"address":address,"command":"EFFECT tool_call ?","arguments":[[{"id":"read-child-output","tool_name":"task_read","arguments":json!({"task_id":child_task_id}).to_string()}]]}),&mut seen).await;
            assert_eq!(read["data"]["value"][0]["failed"], false, "{read}");
            assert!(
                read["data"]["value"][0]["content"]
                    .as_str()
                    .unwrap()
                    .contains("child completed"),
                "{read}"
            );
            let finish=request(&mut socket,"mcl.execute","finish-completed-child",json!({"address":address,"command":"EFFECT tool_call ?","arguments":[[{"id":"finish-child","tool_name":"task_finish","arguments":json!({"task_id":child_task_id}).to_string()}]]}),&mut seen).await;
            assert_eq!(finish["data"]["value"][0]["failed"], false, "{finish}");
            let agents = request(
                &mut socket,
                "agent.req",
                "child-explicitly-stopped",
                json!({}),
                &mut seen,
            )
            .await;
            assert!(agents["agents"]
                .as_array()
                .unwrap()
                .iter()
                .all(|agent| agent["address"] != child_agent));
            let tasks = request(
                &mut socket,
                "agent.task.req",
                "after-child-cleanup",
                json!({"address":address}),
                &mut seen,
            )
            .await;
            assert!(tasks["tasks"]
                .as_array()
                .unwrap()
                .iter()
                .all(|task| task["task_id"] != child_task_id));
            assert!(attempts.load(Ordering::Acquire) >= 4);
            request(&mut socket,"mcl.execute","spawn-failure-user",json!({"address":address,"command":"INJECT ? TO entry.pending[-1]","arguments":[[{"type":"user","content":"spawn failing subagent"}]]}),&mut seen).await;
            request(
                &mut socket,
                "mcl.execute",
                "spawn-failure-wake",
                json!({"address":address,"command":"EFFECT wake","arguments":[]}),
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
            let read=request(&mut socket,"mcl.execute","read-failed-child",json!({"address":address,"command":"EFFECT tool_call ?","arguments":[[{"id":"read-child-error","tool_name":"task_read","arguments":json!({"task_id":failed_child_id}).to_string()}]]}),&mut seen).await;
            assert_eq!(read["data"]["value"][0]["failed"], false, "{read}");
            assert!(read["data"]["value"][0]["content"]
                .as_str()
                .unwrap()
                .contains("[subagent error]"));
            let finish=request(&mut socket,"mcl.execute","finish-failed-child",json!({"address":address,"command":"EFFECT tool_call ?","arguments":[[{"id":"finish-child-error","tool_name":"task_finish","arguments":json!({"task_id":failed_child_id}).to_string()}]]}),&mut seen).await;
            assert_eq!(finish["data"]["value"][0]["failed"], false, "{finish}");
            let skill_dir = project.join("persisted-skill");
            std::fs::create_dir(&skill_dir).unwrap();
            std::fs::write(
                skill_dir.join("SKILL.md"),
                "---\nname: persisted-skill\ndescription: Startup registration fixture.\n---\nFixture instructions.\n",
            )
            .unwrap();
            let register_arguments = json!({"path":skill_dir.join("SKILL.md")});
            for iteration in 0..2 {
                let registered=request(&mut socket,"mcl.execute",&format!("persist-skill-{iteration}"),json!({"address":address,"command":"EFFECT tool_call ?","arguments":[[{"id":format!("register-{iteration}"),"tool_name":"skill_register","arguments":register_arguments.to_string()}]]}),&mut seen).await;
                assert_eq!(
                    registered["data"]["value"][0]["failed"],
                    iteration == 1,
                    "duplicate live registration retains existing AliasConflict semantics: {registered}"
                );
            }
            let registered_config = request(
                &mut socket,
                "mcl.execute",
                "registration-config",
                json!({"address":address,"command":"CONFIG GET","arguments":[]}),
                &mut seen,
            )
            .await;
            let startup = registered_config["data"]["value"]["initialization"]["custom"]
                .as_array()
                .unwrap();
            let persisted = startup
                .iter()
                .filter(|entry| {
                    entry["command"] == "EFFECT tool_call ?"
                        && entry["arguments"][0][0]["tool_name"] == "skill_register"
                })
                .collect::<Vec<_>>();
            assert_eq!(persisted.len(), 1);
            assert_eq!(
                persisted[0]["arguments"][0][0]["tool_name"],
                "skill_register"
            );
            let settings = data.join(format!(
                "workspaces/probe/agents/normal/{name}/setting.toml"
            ));
            let before_restart = std::fs::read_to_string(&settings).unwrap();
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
            assert!(restored["tools"]
                .as_array()
                .unwrap()
                .iter()
                .any(|tool| tool["alias"] == "persisted-skill"));
            let after_config: Value =
                toml::from_str(&std::fs::read_to_string(&settings).unwrap()).unwrap();
            let before_config: Value = toml::from_str(&before_restart).unwrap();
            assert_eq!(
                after_config["initialization"]["custom"],
                before_config["initialization"]["custom"]
            );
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
                    .filter(|value| value["type"] == "agent.message.full.sync"
                        && value["message"]["type"] == "error"
                        && value["message"]["request_id"] == failed["message"]["request_id"])
                    .count(),
                1,
                "one failed inference must deliver exactly one error full"
            );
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
            "prompts",
            "sandboxes",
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
ctx={kind="tool",resource_dir="/driver",project_root="/project",task_id="task",arguments={instructions="delegated objective",path="src",alias="Child"}}
margatroid={agent={}}
function margatroid.agent:create(options)
 assert(options.node_name==nil and options.alias=="Child" and options.project_root=="/project/src" and options.config_path=="/driver/setting.toml" and options.ui_path=="/driver/subagent-ui")
 return {address="/probe/assistant/~temporary-task"}
end
"#).exec().unwrap();
        let prefix = source.split("    local active_model").next().unwrap();
        lua.load(format!(
            "{prefix}\nreturn agent\nend\nreturn execute(ctx.arguments,ctx)"
        ))
        .eval::<mlua::Value>()
        .unwrap();
        assert!(!source
            .contains("GET session.conversation")
            .then_some(())
            .is_some_and(|_| source.contains("inherited")));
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
ctx={kind="tool",resource_dir="/driver",project_root="/project",task_id="task",arguments={node_name="assistant",alias="Assistant",path="src"}}
margatroid={agent={}}
function margatroid.agent:create(options)
 assert(options.node_name=="assistant" and options.alias=="Assistant" and options.project_root=="/project/src")
 assert(options.ui_path=="/driver/ui" and options.config_path=="/driver/setting.toml")
 assert(options.owner==nil and options.creator==nil)
 return {address="/probe/assistant"}
end
"#).exec().unwrap();
        let prefix = source.split("    local active_model").next().unwrap();
        lua.load(format!(
            "{prefix}\nreturn agent\nend\nreturn execute(ctx.arguments,ctx)"
        ))
        .eval::<mlua::Value>()
        .unwrap();
        lua.load("ctx.arguments.path='../outside'").exec().unwrap();
        assert!(lua
            .load("return execute(ctx.arguments,ctx)")
            .eval::<mlua::Value>()
            .is_err());
    }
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
        assert!(source.contains("/subagent.schema.json"));
        assert!(!source.contains("subagent_schema.required ="));
        assert_eq!(
            source,
            std::fs::read_to_string(root.join("base.lua")).unwrap()
        );
    }
}

#[test]
fn absent_and_empty_initialization_never_read_resource_defaults() {
    {
        let name = "assistant";
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../resources/agent-drivers/margatroid")
            .join(name)
            .join("dev/main.lua");
        let source = std::fs::read_to_string(path).unwrap();
        let initialize = source
            .split("    local function initialize()\n")
            .nth(1)
            .unwrap()
            .split("\n    initialize()\n")
            .next()
            .unwrap();
        for initialization in ["nil", "{}", "{default={},custom={}}"] {
            let lua = mlua::Lua::new();
            lua.load(format!(r#"
local subdriver=true
local agent={{address='/demo/~temporary-test'}}
local context={{workspace={{address='/demo'}},agent_info={{address='/demo/parent'}},task_id='test'}}
local config={{inference={{model='test'}},sandbox={{}},initialization={initialization}}}
local function settings()return config end
local function execute_command(address,text)
 assert(address=='/demo/parent' and text=='CONFIG GET')
 return {{Config={{inference={{model='parent-route',temperature=0.35}}}}}}
end
local function command(text,args)
 assert(text=='EFFECT model_set ?' or text=='EFFECT sandbox_use ?' or text=='CONFIG SET ? ?' or text=='EFFECT ready','unexpected initialization: '..text)
 return {{Config={{}}}}
end
margatroid={{files={{read=function()error('resource fallback must not be read')end}}}}
local function initialize()
{initialize}
initialize()
"#)).exec().unwrap();
        }
    }
}

#[test]
fn subdriver_copies_only_parent_inference_at_each_initialization() {
    let source = include_str!("../../../resources/agent-drivers/margatroid/assistant/dev/main.lua");
    let initialize = source
        .split("    local function initialize()\n")
        .nth(1)
        .unwrap()
        .split("\n    initialize()\n")
        .next()
        .unwrap();
    let lua = mlua::Lua::new();
    lua.load(format!(r#"
local parent={{inference={{model='parent-one',temperature=0.7,top_p=0.8,max_output_tokens=4096,stop={{'END'}}}},private_marker='parent-only'}}
local subdriver=true
local agent={{address='/demo/~temporary-child'}}
local context={{agent_info={{address='/demo/parent'}},workspace={{address='/demo'}},task_id='child-task'}}
local child
local calls
local function settings()return child end
local function execute_command(address,text,args)
 assert(address=='/demo/parent' and text=='CONFIG GET')
 calls[#calls+1]='parent-read'
 return {{Config=parent}}
end
local function command(text,args)
 if text=='CONFIG SET ? ?' and args[1]=='inference' then
  assert(calls[#calls]=='parent-read')
  calls[#calls+1]='child-copy'
  child.inference=args[2]
 elseif text=='EFFECT model_set ?' then
  assert(calls[#calls]=='child-copy')
  assert(args[1]==parent.inference)
  calls[#calls+1]='model-set'
 elseif text=='EFFECT sandbox_use ?' then
  assert(args[1][1]=='child-policy')
 elseif text=='CONFIG SET ? ?' then
  assert(args[1]=='driver_task')
 elseif text~='EFFECT ready' then error(text) end
 return {{Config={{}}}}
end
margatroid={{files={{read=function()error('unexpected resource read')end}}}}
local function initialize()
{initialize}
for _,route in ipairs({{'parent-one','parent-two'}}) do
 parent.inference={{model=route,temperature=0.7,top_p=0.8,max_output_tokens=4096,stop={{'END'}}}}
 child={{inference={{model='resource-default'}},sandbox={{'child-policy'}},child_marker='keep'}}
 calls={{}}
 initialize()
 assert(child.inference.model==route and child.inference.temperature==0.7 and child.inference.top_p==0.8)
 assert(child.inference.max_output_tokens==4096 and child.inference.stop[1]=='END')
 assert(child.private_marker==nil and child.child_marker=='keep')
 local snapshot=child.inference
 parent.inference={{model='later-parent-change'}}
 assert(snapshot.model==route)
end
"#)).exec().unwrap();
}
