mod common;
#[path = "common/plan.rs"]
mod plan;
use sekaio::Entity;

use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use address::WorldAddressExt;
use agent_core::AgentState;
use inference_core::{
    ActiveInference, InferenceError, InferenceErrorKind as Kind, InferenceImage, InferenceMessage,
    InferenceParameters, InferenceRequest, InferenceResponse, InferenceStopReason,
    InferenceToolCall,
};
use inference_plugin::InferencePlugin;
use serde_json::{Value, json};
use tokio::sync::oneshot;
use tokio_util::sync::CancellationToken;
use tool_resource_core::Tools;

struct HttpServer {
    url: String,
    received: mpsc::Receiver<(String, String, Value)>,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl HttpServer {
    fn new(trace: impl Into<Vec<u8>>) -> Self {
        Self::with_content_type(trace, "text/event-stream")
    }

    fn with_content_type(trace: impl Into<Vec<u8>>, content_type: &'static str) -> Self {
        let trace = trace.into();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let url = format!("http://{}/v1", listener.local_addr().unwrap());
        let (sender, received) = mpsc::channel();
        let stop = Arc::new(AtomicBool::new(false));
        let shutdown = stop.clone();
        let thread = std::thread::spawn(move || {
            while !shutdown.load(Ordering::Acquire) {
                let (mut stream, _) = match listener.accept() {
                    Ok(connection) => connection,
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                        std::thread::sleep(Duration::from_millis(1));
                        continue;
                    }
                    Err(_) => return,
                };
                // Windows inherits the listener's nonblocking mode on accept.
                // The fixture below uses blocking read_exact and write_all.
                stream.set_nonblocking(false).unwrap();
                stream.set_write_timeout(Some(Duration::from_secs(3))).unwrap();
                stream
                    .set_read_timeout(Some(Duration::from_secs(3)))
                    .unwrap();
                let mut header = Vec::new();
                let mut byte = [0];
                while !header.ends_with(b"\r\n\r\n") && header.len() < 65536 {
                    if stream.read_exact(&mut byte).is_err() {
                        return;
                    }
                    header.push(byte[0]);
                }
                let header = String::from_utf8(header).unwrap();
                let length = header
                    .to_ascii_lowercase()
                    .lines()
                    .find_map(|line| {
                        line.strip_prefix("content-length:")
                            .and_then(|value| value.trim().parse::<usize>().ok())
                    })
                    .unwrap_or(0);
                let mut body = vec![0; length];
                if stream.read_exact(&mut body).is_err() {
                    return;
                }
                let path = header
                    .lines()
                    .next()
                    .unwrap()
                    .split_whitespace()
                    .nth(1)
                    .unwrap()
                    .to_owned();
                let _ = sender.send((path, header, serde_json::from_slice(&body).unwrap()));
                let response = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    trace.len()
                );
                let _ = stream.write_all(response.as_bytes());
                let _ = stream.write_all(&trace);
            }
        });
        Self {
            url,
            received,
            stop,
            thread: Some(thread),
        }
    }
}

impl Drop for HttpServer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(thread) = self.thread.take() {
            thread.join().unwrap();
        }
    }
}

fn trace(format: &str) -> String {
    let events = match format {
        "messages" => vec![
            json!({"type":"message_start","message":{"role":"assistant","content":[],"usage":{"input_tokens":1,"output_tokens":0}}}),
            json!({"type":"content_block_start","index":0,"content_block":{"type":"text","text":""}}),
            json!({"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"ok"}}),
            json!({"type":"content_block_stop","index":0}),
            json!({"type":"message_delta","delta":{"stop_reason":"end_turn"},"usage":{"output_tokens":2}}),
            json!({"type":"message_stop"}),
        ],
        "responses" => vec![
            json!({"type":"response.created"}),
            json!({"type":"response.output_item.added","output_index":0,"item":{"type":"message","content":[]}}),
            json!({"type":"response.output_text.delta","output_index":0,"delta":"ok"}),
            json!({"type":"response.output_item.done","output_index":0,"item":{"type":"message","content":[{"type":"output_text","text":"ok"}]}}),
            json!({"type":"response.completed","response":{"status":"completed","usage":{"input_tokens":1,"output_tokens":2}}}),
        ],
        _ => {
            return format!(
                "data: {}\n\ndata: [DONE]\n\n",
                json!({"choices":[{"index":0,"delta":{"content":"ok"},"finish_reason":"stop"}],"usage":{"prompt_tokens":1,"completion_tokens":2}})
            );
        }
    };
    events
        .into_iter()
        .map(|event| {
            format!(
                "event: {}\ndata: {event}\n\n",
                event["type"].as_str().unwrap()
            )
        })
        .collect()
}

struct Fixture {
    app: plan::Host,
    agent: Entity,
    root: tempfile::TempDir,
    frames: client_core::ClientReceiver,
}

impl Fixture {
    fn new(url: &str, provider: &str, api_type: &str) -> Self {
        Self::build(url, provider, api_type, false)
    }

    fn with_dto(url: &str) -> Self {
        Self::build(url, "openai", "chat_completions", true)
    }

    fn build(url: &str, provider: &str, api_type: &str, dto: bool) -> Self {
        Self::build_with_provider_config(url, provider, api_type, dto, "")
    }

    fn build_with_provider_config(
        url: &str,
        provider: &str,
        api_type: &str,
        dto: bool,
        provider_config: &str,
    ) -> Self {
        let root = tempfile::tempdir().unwrap();
        let config = root.path().join("models.toml");
        let api_key = if provider == "bedrock" {
            ""
        } else {
            "private-test-key"
        };
        std::fs::write(&config, format!("[[models]]\nid='route'\nmodel='upstream-model'\nprovider='{provider}'\napi_type='{api_type}'\nbase_url='{url}'\napi_key='{api_key}'\ncontext_window='128k'\n{provider_config}\n")).unwrap();
        let mut app = plan::Plan::new();
        app.inference(&config);
        if dto {
            app.startup.add_system(axum_plugin::start_axum_system);
            app.update
                .add_system(axum_plugin::axum_result_system)
                .add_system(client_plugin::client_registration_system)
                .add_system(client_plugin::client_disconnect_system);
            let clients = client_core::Clients::default();
            let bindings = dto_plugin::sync_bindings(clients.clone());
            let world = app.world_mut();
            world.insert_resource(clients);
            world.insert_resource(bindings.workspace_binding);
            world.insert_resource(bindings.workspace);
            world.insert_resource(bindings.agent);
            world.insert_resource(bindings.models);
            world.insert_resource(bindings.wrappers);
            world.insert_resource(dto_plugin::TaskSyncInstaller(bindings.tasks));
            app.world_mut().insert_resource(
                config_core::MargatroidConfig::new(
                    "127.0.0.1:0".parse().unwrap(),
                    config_core::LogLevel::Info,
                    None,
                )
                .unwrap(),
            );
        }
        app.execution();
        if dto {
            app.http(false);
        }
        let (frames_sender, frames) = client_core::ClientSender::channel(256);
        if !dto {
            let clients = client_core::Clients::default();
            let id = client_core::ConnectionId::new(1);
            clients.adopt(id, frames_sender).unwrap();
            let identity = std::sync::Arc::new(client_core::ClientIdentity {
                connection_id: id,
                client_type: "webui".into(),
                name: "inference-fixture".into(),
            });
            clients.commit_registration(id, identity.clone()).unwrap();
            app.world_mut().insert_resource(clients);
        }
        let workspace = app.world_mut().spawn();
        let address = app
            .world_mut()
            .register_address(workspace, "/demo")
            .unwrap();
        app.world_mut().insert_component(workspace, address);
        app.world_mut().insert_component(
            workspace,
            workspace_core::Workspace::new(root.path().to_owned(), test_database(root.path())),
        );
        let agent = app.world_mut().spawn();
        app.world_mut().insert_component(
            agent,
            agent_core::Agent::new(
                workspace,
                workspace,
                "fixture-driver".into(),
                root.path().to_owned(),
            ),
        );
        use agent_core::WorldAgentExt;
        app.world_mut().agent_ready(agent).unwrap();
        app.world_mut()
            .agent_set_turn(agent, Some("turn".into()))
            .unwrap();
        let address = app
            .world_mut()
            .register_address(agent, "/demo/agent")
            .unwrap();
        app.world_mut().insert_component(agent, address);
        install_vm(app.world_mut(), agent, "driver-fixture");
        app.world_mut()
            .insert_component(agent, ActiveInference::default());
        Self {
            app: app.finish(),
            agent,
            root,
            frames,
        }
    }

    fn request(
        &self,
        id: &str,
    ) -> (
        InferenceRequest,
        oneshot::Receiver<Result<InferenceResponse, InferenceError>>,
    ) {
        let (sender, receiver) = oneshot::channel();
        (
            InferenceRequest {
                id: id.into(),
                agent: self.agent,
                turn: Some("turn".into()),
                tag: None,
                messages: vec![InferenceMessage::User {
                    extension: None,
                    content: "hello".into(),
                    images: vec![],
                }],
                config: InferenceParameters {
                    model: "route".into(),
                    temperature: None,
                    max_output_tokens: Some(100),
                    top_p: None,
                    stop: vec![],
                },
                cancel: CancellationToken::new(),
                reply: Arc::new(Mutex::new(Some(sender))),
            },
            receiver,
        )
    }

    fn run(
        &mut self,
        request: InferenceRequest,
        reply: oneshot::Receiver<Result<InferenceResponse, InferenceError>>,
    ) -> Result<InferenceResponse, InferenceError> {
        self.app.world().emit_event(request);
        self.response(reply)
    }

    fn response(
        &mut self,
        mut reply: oneshot::Receiver<Result<InferenceResponse, InferenceError>>,
    ) -> Result<InferenceResponse, InferenceError> {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            self.app.tick();
            match reply.try_recv() {
                Ok(result) => return result,
                Err(oneshot::error::TryRecvError::Empty) => {}
                Err(error) => panic!("inference reply closed: {error}"),
            }
            assert!(Instant::now() < deadline, "inference reply timed out");
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    fn idle(&self) {
        let deadline = Instant::now() + Duration::from_secs(3);
        while self
            .app
            .world()
            .get_component::<ActiveInference>(self.agent)
            .unwrap()
            .current
            .as_ref()
            .is_some_and(|handle| !handle.is_finished())
        {
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    fn tool(&mut self, description: &str) {
        let directory = self.root.path().join("tool");
        std::fs::create_dir_all(&directory).unwrap();
        std::fs::write(directory.join("description.md"), description).unwrap();
        std::fs::write(directory.join("input.schema.json"), "{\"type\":\"object\"}").unwrap();
        std::fs::write(directory.join("main.lua"), "function configure() return {timeout_ms=30000} end\nfunction execute() end").unwrap();
        let mut tools = Tools::new();
        tools
            .insert("visible".into(), common::tool(directory.join("main.lua")))
            .unwrap();
        self.app.world_mut().insert_component(self.agent, tools);
    }
}

#[test]
fn typed_inference_reaches_streaming_provider_without_text_commands() {
    use execution_core::{Invocation, ExecutionSource, MessageAction, ExecutionGateway};
    let server = HttpServer::new(trace("chat_completions"));
    let mut fixture = Fixture::new(&server.url, "openai", "chat_completions");
    let target = fixture.agent;
    let config = fixture.request("params").0.config;
    let storage = storage_core::open_storage(
        &fixture.root.path().join("typed.sqlite"),
        &fixture.root.path().join("setting.toml"),
        "enabled=true",
    )
    .unwrap();
    fixture
        .app
        .world_mut()
        .insert_component(target, storage.clone());
    fixture.app.world_mut().insert_component(
        target,
        inference_core::AgentInferenceConfig::new(config, Arc::new(|_| {})),
    );
    let gateway = fixture
        .app
        .world()
        .get_resource::<ExecutionGateway>()
        .unwrap()
        .clone();
    let input = serde_json::from_value(json!([{"type":"user","content":"typed input"}])).unwrap();
    let step = Invocation::Inference {
        turn: Some("turn".into()),
        tag: Some(serde_json::Map::from_iter([("trace".into(), json!(42))])),
    };
    let (tx, mut rx) = oneshot::channel();
    fixture
        .app
        .world()
        .get_resource::<sekaio_async_runtime_core::AsyncRuntimeHandle>()
        .unwrap()
        .spawn(async move {
            let source = ExecutionSource::Entity {
                entity: target,
                address: "/demo/agent".into(),
                instance: Some("driver-fixture".into()),
            };
            let result = gateway
                .call(
                    source,
                    target,
                    CancellationToken::new(),
                    MessageAction::Execute(Arc::new(step), input),
                )
                .await;
            let _ = tx.send(result);
        })
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    let value = loop {
        fixture.app.tick();
        match rx.try_recv() {
            Ok(result) => {
                break serde_json::to_value(result.unwrap().materialize().unwrap()).unwrap();
            }
            Err(oneshot::error::TryRecvError::Empty) => {}
            Err(e) => panic!("typed request lost: {e}"),
        }
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(1));
    };
    assert_eq!(value[0]["content"], "ok");
    assert_eq!(value[0]["tag"]["trace"], 42);
    assert_eq!(value[0]["usage"]["output_tokens"], 2);
    assert_eq!(value[0]["stop_reason"], "completed");
    let usage = storage_core::token_usage(&storage);
    assert_eq!(usage.inference_count, 1);
    assert_eq!(usage.output_tokens, 2);
    let (_, _, body) = server
        .received
        .recv_timeout(Duration::from_secs(1))
        .unwrap();
    assert!(body.to_string().contains("typed input"));
    fixture.idle();
    storage_core::close_storage(&storage).unwrap();
}

#[test]
fn all_nine_provider_api_combinations_use_explicit_auth_endpoints_and_strict_streams() {
    for (provider, format) in [
        ("openai", "chat_completions"),
        ("openai", "responses"),
        ("anthropic", "messages"),
        ("deepseek", "chat_completions"),
        ("deepseek", "messages"),
        ("deepseek", "responses"),
        ("openrouter", "chat_completions"),
        ("openrouter", "responses"),
        ("openrouter", "messages"),
    ] {
        let server = HttpServer::new(trace(format));
        let mut fixture = Fixture::new(&server.url, provider, format);
        let (request, reply) = fixture.request("request");
        let response = fixture.run(request, reply).unwrap();
        assert_eq!(
            response.content.as_deref(),
            Some("ok"),
            "{provider}/{format}"
        );
        assert_eq!(response.stop_reason, InferenceStopReason::Completed);
        assert_eq!(response.usage.unwrap().output_tokens, 2);
        let mut frames = Vec::new();
        while let Ok(frame) = fixture.frames.try_recv() {
            let client_core::ClientFrame::Text(text) = frame else {
                panic!("inference must emit text frames")
            };
            frames.push(serde_json::from_str::<Value>(&text).unwrap());
        }
        assert!(
            frames.iter().any(
                |frame| frame["type"] == "agent.message.chunk.sync" && frame["content"] == "ok"
            )
        );
        assert_eq!(frames.last().unwrap()["type"], "agent.message.full.sync");
        assert!(frames.iter().all(|frame| frame["generation"] == "request"
            && frame.get("instance").is_none()
            && frame.get("agent_instance").is_none()));
        let (path, headers, body) = server
            .received
            .recv_timeout(Duration::from_secs(1))
            .unwrap();
        assert_eq!(
            path,
            format!(
                "/v1/{}",
                if format == "chat_completions" {
                    "chat/completions"
                } else {
                    format
                }
            )
        );
        assert_eq!(body["model"], "upstream-model");
        assert_eq!(body["stream"], true);
        if format == "messages" {
            assert!(
                headers
                    .to_ascii_lowercase()
                    .contains("x-api-key: private-test-key")
            );
            assert!(
                headers
                    .to_ascii_lowercase()
                    .contains("anthropic-version: 2023-06-01")
            );
        } else {
            assert!(
                headers
                    .to_ascii_lowercase()
                    .contains("authorization: bearer private-test-key")
            );
        }
        if format == "responses" {
            assert_eq!(body["store"], false);
            assert!(body.get("previous_response_id").is_none());
        }
        if provider == "openrouter" && format != "chat_completions" {
            let headers = headers.to_ascii_lowercase();
            let session = headers
                .lines()
                .find_map(|line| line.strip_prefix("x-session-id:").map(str::trim))
                .expect("OpenRouter session affinity header");
            assert_eq!(session.len(), 64);
            assert!(
                session
                    .bytes()
                    .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
            );
            if format == "responses" {
                assert_eq!(body["prompt_cache_key"], session);
            }
        }
    }
}

#[test]
fn responses_metadata_is_consumed_only_by_the_openai_adapter_over_http() {
    let metadata = json!({"type":"response.metadata","response_id":"response-test","metadata":{"openai_chatgpt_moderation_metadata":{"private":"adapter-only-metadata"}}});
    let marker = "event: response.output_item.done\n";
    let response_trace = trace("responses").replace(
        marker,
        &format!("event: response.metadata\ndata: {metadata}\n\n{marker}"),
    );
    assert!(response_trace.contains("adapter-only-metadata"));
    for provider in ["openai", "deepseek"] {
        let server = HttpServer::new(response_trace.clone());
        let mut fixture = Fixture::new(&server.url, provider, "responses");
        let storage = storage_core::open_storage(
            &fixture.root.path().join("state.sqlite"),
            &fixture.root.path().join("setting.toml"),
            "",
        )
        .unwrap();
        fixture
            .app
            .world_mut()
            .insert_component(fixture.agent, storage.clone());
        let (request, reply) = fixture.request("metadata-request");
        let result = fixture.run(request, reply);
        let response = result.unwrap();
        assert_eq!(response.content.as_deref(), Some("ok"));
        assert_eq!(response.stop_reason, InferenceStopReason::Completed);
        assert_eq!(response.usage.as_ref().unwrap().output_tokens, 2);
        assert!(
            !serde_json::to_string(&response)
                .unwrap()
                .contains("metadata")
        );
        let logs = storage_core::read_agent_logs(&storage, None, 100).unwrap();
        assert_eq!(logs.len(), usize::from(provider != "openai"));
        if provider != "openai" {
            assert!(logs[0].record.message.contains("response.metadata"));
        }
        fixture.idle();
        let mut frames = Vec::new();
        while let Ok(frame) = fixture.frames.try_recv() {
            let client_core::ClientFrame::Text(text) = frame else {
                panic!("inference must emit text frames")
            };
            assert!(!text.contains("adapter-only-metadata"));
            assert!(!text.contains("moderation_metadata"));
            frames.push(serde_json::from_str::<Value>(&text).unwrap());
        }
        let full = frames.last().unwrap();
        assert_eq!(full["type"], "agent.message.full.sync");
        assert_eq!(full["generation"], "metadata-request");
        assert_eq!(
            frames
                .iter()
                .filter(|frame| frame["type"] == "agent.message.full.sync")
                .count(),
            1
        );
        assert_eq!(full["message"]["content"], "ok");
        assert_eq!(full["message"]["stop_reason"], "completed");
        assert!(full.get("error").is_none());
        assert!(full.get("history_sequence").is_none());
        let (path, _, body) = server
            .received
            .recv_timeout(Duration::from_secs(1))
            .unwrap();
        assert_eq!(path, "/v1/responses");
        assert_eq!(body["model"], "upstream-model");
    }
}

#[test]
fn queued_responses_handoff_reports_the_decision_even_on_failure() {
    for (status, action) in [("queued", "queued_handoff"), ("in_progress", "reject")] {
        let mut stream = String::new();
        for event in [
            json!({"type":"response.created","response":{"id":"resp_queue","status":status}}),
            json!({"type":"response.queued"}),
            json!({"type":"response.audio.delta","sequence_number":2,"delta":"private-audio"}),
            json!({"type":"response.created","response":{"id":"resp_real","status":"in_progress"}}),
        ] {
            stream.push_str(&format!("data: {event}\n\n"));
        }
        let trace = trace("responses");
        stream.push_str(trace.split_once("\n\n").unwrap().1);
        let server = HttpServer::new(stream);
        let mut fixture = Fixture::new(&server.url, "openai", "responses");
        let storage = storage_core::open_storage(
            &fixture.root.path().join("state.sqlite"),
            &fixture.root.path().join("setting.toml"),
            "",
        )
        .unwrap();
        fixture
            .app
            .world_mut()
            .insert_component(fixture.agent, storage.clone());
        let (request, reply) = fixture.request("queued-request");
        let result = fixture.run(request, reply);
        if action == "reject" {
            assert_eq!(result.unwrap_err().kind, Kind::ResponseInvalid);
        } else {
            assert_eq!(result.unwrap().content.as_deref(), Some("ok"));
        }
        fixture.idle();
        let logs = storage_core::read_agent_logs(&storage, None, 100).unwrap();
        assert!(logs.iter().any(|log| {
            log.record.stage == "inference.decode"
                && log.record.message.contains(&format!("action={action}"))
                && log.record.context_json.as_ref().unwrap()["request_id"] == "queued-request"
        }));
        assert!(!serde_json::to_string(&logs).unwrap().contains("private-audio"));
    }
}

#[test]
fn unknown_responses_audio_events_report_to_agent_logs_and_preserve_successful_full() {
    let audio = json!({"type":"response.audio.delta","delta":"private-audio-payload"});
    let marker = "event: response.output_item.done\n";
    let response_trace = trace("responses").replace(marker,
        &format!("event: response.audio.delta\ndata: {audio}\n\nevent: response.audio.done\ndata: {{\"type\":\"response.audio.done\"}}\n\n{marker}"));
    let server = HttpServer::new(response_trace);
    let mut fixture = Fixture::new(&server.url, "openai", "responses");
    let storage = storage_core::open_storage(
        &fixture.root.path().join("state.sqlite"),
        &fixture.root.path().join("setting.toml"),
        "",
    )
    .unwrap();
    fixture
        .app
        .world_mut()
        .insert_component(fixture.agent, storage.clone());
    let changes = storage_core::subscribe_record_changes(&storage);
    let (request, reply) = fixture.request("unknown-audio-request");
    let response = fixture.run(request, reply).unwrap();
    assert_eq!(response.content.as_deref(), Some("ok"));
    assert_eq!(response.stop_reason, InferenceStopReason::Completed);
    fixture.idle();
    let logs = storage_core::read_agent_logs(&storage, None, 100).unwrap();
    assert_eq!(logs.len(), 2);
    assert!(changes.has_changed().unwrap());
    assert!(logs.iter().all(|log| log.record.stage == "inference.decode"
        && log.record.level == storage_core::AgentLogLevel::Warn));
    assert_eq!(
        logs[0].record.context_json.as_ref().unwrap()["request_id"],
        "unknown-audio-request"
    );
    assert!(
        !serde_json::to_string(&logs)
            .unwrap()
            .contains("private-audio-payload")
    );
    let mut full_count = 0;
    while let Ok(client_core::ClientFrame::Text(text)) = fixture.frames.try_recv() {
        assert!(!text.contains("private-audio-payload"));
        let value: Value = serde_json::from_str(&text).unwrap();
        if value["type"] == "agent.message.full.sync" {
            full_count += 1;
            assert_eq!(value["message"]["content"], "ok");
            assert!(value.get("error").is_none());
        }
    }
    assert_eq!(full_count, 1);
}

#[test]
fn tool_entries_are_read_fresh_and_inference_uses_cached_definitions() {
    let server = HttpServer::new(trace("chat_completions"));
    let mut fixture = Fixture::new(&server.url, "openai", "chat_completions");
    for (id, description) in [
        ("first", "first-description"),
        ("second", "changed-description"),
    ] {
        fixture.tool(description);
        let (request, reply) = fixture.request(id);

        fixture.run(request, reply).unwrap();
        let (_, _, body) = server
            .received
            .recv_timeout(Duration::from_secs(1))
            .unwrap();
        assert_eq!(body["tools"][0]["function"]["name"], "visible");
        assert_eq!(body["tools"][0]["function"]["description"], description);
        fixture.idle();
    }
    let path = fixture.root.path().join("tool/main.lua");
    assert_eq!(
        path.parent(),
        Some(fixture.root.path().join("tool").as_path())
    );
    std::fs::remove_file(path).unwrap();
    let (request, reply) = fixture.request("deleted");

    fixture.run(request, reply).unwrap();
    let (_, _, body) = server
        .received
        .recv_timeout(Duration::from_secs(1))
        .unwrap();
    assert_eq!(body["tools"][0]["function"]["name"], "visible");
    assert_eq!(
        body["tools"][0]["function"]["description"],
        "changed-description"
    );
}

#[test]
fn every_inference_uses_all_current_tool_entries() {
    let server = HttpServer::new(trace("chat_completions"));
    let mut fixture = Fixture::new(&server.url, "openai", "chat_completions");
    let (request, reply) = fixture.request("registered-after-request");
    fixture.tool("first tool");
    let tools = fixture
        .app
        .world_mut()
        .get_component_mut::<Tools>(fixture.agent)
        .unwrap();
    let mut second = tools.get("visible").unwrap().clone();
    second.description = "second tool".into();
    second.owner_task_id = Some("dynamic-owner".into());
    tools.insert("second".into(), second.clone()).unwrap();
    assert_eq!(
        tools.insert("second".into(), second).unwrap_err().kind,
        tool_resource_core::ToolResourceErrorKind::AliasConflict
    );
    fixture.run(request, reply).unwrap();
    let (_, _, body) = server
        .received
        .recv_timeout(Duration::from_secs(1))
        .unwrap();
    let definitions = body["tools"].as_array().unwrap();
    assert_eq!(definitions.len(), 2);
    assert_eq!(definitions[0]["function"]["name"], "second");
    assert_eq!(definitions[0]["function"]["description"], "second tool");
    assert_eq!(definitions[1]["function"]["name"], "visible");
    fixture.idle();

    let (request, reply) = fixture.request("removed-after-request");
    fixture
        .app
        .world_mut()
        .get_component_mut::<Tools>(fixture.agent)
        .unwrap()
        .remove("second");
    fixture.run(request, reply).unwrap();
    let (_, _, body) = server
        .received
        .recv_timeout(Duration::from_secs(1))
        .unwrap();
    let definitions = body["tools"].as_array().unwrap();
    assert_eq!(definitions.len(), 1);
    assert_eq!(definitions[0]["function"]["name"], "visible");
}

#[test]
fn tool_result_images_keep_each_formats_native_or_deferred_layout() {
    for (provider, format) in [
        ("openai", "chat_completions"),
        ("anthropic", "messages"),
        ("openai", "responses"),
    ] {
        let server = HttpServer::new(trace(format));
        let mut fixture = Fixture::new(&server.url, provider, format);
        let (mut request, reply) = fixture.request("images");
        request.messages.push(InferenceMessage::Assistant {
            extension: None,
            content: None,
            reasoning: None,
            tool_calls: vec![InferenceToolCall {
                id: "call".into(),
                name: "echo".into(),
                arguments: json!({}),
            }],
        });
        request.messages.push(InferenceMessage::Tool {
            extension: None,
            call_id: "call".into(),
            content: "result".into(),
            images: vec![InferenceImage {
                media_type: "image/png".into(),
                data: "iVBORw0KGgo=".into(),
            }],
            failed: false,
        });
        fixture.run(request, reply).unwrap();
        let (_, _, body) = server
            .received
            .recv_timeout(Duration::from_secs(1))
            .unwrap();
        match format {
            "chat_completions" => {
                assert_eq!(body["messages"][2]["role"], "tool");
                assert_eq!(body["messages"][3]["role"], "user");
                assert_eq!(body["messages"][3]["content"][1]["type"], "image_url");
            }
            "messages" => {
                assert_eq!(body["messages"][2]["content"][0]["type"], "tool_result");
                assert_eq!(
                    body["messages"][2]["content"][0]["content"][1]["type"],
                    "image"
                );
            }
            "responses" => {
                assert_eq!(body["input"][2]["type"], "function_call_output");
                assert_eq!(body["input"][2]["output"][1]["type"], "input_image");
            }
            _ => unreachable!(),
        }
    }
}

#[test]
fn invalid_turn_and_stale_entity_never_find_a_replacement_by_address() {
    let mut fixture = Fixture::new("http://127.0.0.1:1/v1", "openai", "chat_completions");
    let (mut request, reply) = fixture.request("wrong-turn");
    request.turn = Some("old".into());
    assert_eq!(
        fixture.run(request, reply).unwrap().stop_reason,
        InferenceStopReason::Completed
    );
    assert!(
        fixture
            .app
            .world()
            .get_component::<ActiveInference>(fixture.agent)
            .unwrap()
            .current
            .is_none()
    );
    let (request, reply) = fixture.request("old-instance");
    let original = fixture.agent;
    fixture.app.world_mut().despawn(original);
    let replacement = fixture.app.world_mut().spawn();
    assert_eq!(original.index(), replacement.index());
    assert_ne!(original.generation(), replacement.generation());
    let address = fixture
        .app
        .world_mut()
        .register_address(replacement, "/demo/agent")
        .unwrap();
    fixture
        .app
        .world_mut()
        .insert_component(replacement, address);
    assert_eq!(
        fixture.run(request, reply).unwrap_err().kind,
        Kind::AgentMissing
    );
    assert!(
        !fixture
            .app
            .world()
            .contains_component::<ActiveInference>(replacement)
    );
}

#[test]
fn toml_provider_configuration_reaches_http_adapter_without_entering_domain_or_body_auth() {
    for (provider, format, config, expected_path, expected_auth, expected_field, expected_value) in [
        (
            "azure",
            "responses",
            "[models.provider_config]\ndeployment='configured-deployment'\napi_version='2025-04-01-preview'\nauth_mode='api_key'",
            "/v1/responses?api-version=2025-04-01-preview",
            "api-key: private-test-key",
            "model",
            json!("configured-deployment"),
        ),
        (
            "codex",
            "responses",
            "[models.provider_config]\naccount_id='private-configured-account'",
            "/v1/responses",
            "chatgpt-account-id: private-configured-account",
            "model",
            json!("upstream-model"),
        ),
        (
            "mistral",
            "chat_completions",
            "[models.provider_config]\nprompt_mode='reasoning'",
            "/v1/chat/completions",
            "authorization: bearer private-test-key",
            "prompt_mode",
            json!("reasoning"),
        ),
    ] {
        let server = HttpServer::new(trace(format));
        let base = if provider == "mistral" {
            server.url.strip_suffix("/v1").unwrap()
        } else {
            &server.url
        };
        let mut fixture =
            Fixture::build_with_provider_config(base, provider, format, false, config);
        let route = fixture
            .app
            .world()
            .get_resource::<inference_core::ModelRoutes>()
            .unwrap()
            .get("route")
            .unwrap();
        assert!(route.provider_config.is_some());
        let (request, reply) = fixture.request("provider-config");
        let domain = serde_json::to_string(&inference_core::DomainRequest {
            messages: request.messages.clone(),
            tools: vec![],
            config: request.config.clone(),
            session_identity: "fixture-session".into(),
            session_extension: None,
        })
        .unwrap();
        assert!(!domain.contains("provider_config"));
        assert!(!domain.contains("private-configured-account"));
        assert!(!domain.contains("private-test-key"));
        assert_eq!(
            fixture.run(request, reply).unwrap().content.as_deref(),
            Some("ok")
        );
        let (path, headers, body) = server
            .received
            .recv_timeout(Duration::from_secs(1))
            .unwrap();
        assert_eq!(path, expected_path, "{provider}");
        assert!(
            headers.to_ascii_lowercase().contains(expected_auth),
            "{provider}: {headers}"
        );
        assert_eq!(body[expected_field], expected_value, "{provider}");
        let body = body.to_string();
        for private in [
            "provider_config",
            "private-test-key",
            "private-configured-account",
            "api_version",
            "auth_mode",
        ] {
            assert!(!body.contains(private), "{provider}: unexpected {private}");
        }
    }
}

#[test]
fn google_vertex_bedrock_and_pi_complete_real_http_with_their_native_wire_protocols() {
    let google = format!(
        "data: {}\n\n",
        json!({
            "candidates":[{"content":{"parts":[{"text":"ok"}]},"finishReason":"STOP"}],
            "usageMetadata":{"promptTokenCount":1,"candidatesTokenCount":2}
        })
    )
    .into_bytes();
    let pi = [
        json!({"type":"start"}),
        json!({"type":"text_start","contentIndex":0}),
        json!({"type":"text_delta","contentIndex":0,"delta":"ok"}),
        json!({"type":"text_end","contentIndex":0,"content":"ok"}),
        json!({"type":"done","reason":"stop","usage":{"input":1,"output":2,"cacheRead":0,"cacheWrite":0,"totalTokens":3,"cost":{"input":0,"output":0,"cacheRead":0,"cacheWrite":0,"total":0}}}),
    ].into_iter().map(|event| format!("data: {event}\n\n")).collect::<String>().into_bytes();
    let bedrock = [
        ("messageStart", json!({"role":"assistant"})),
        (
            "contentBlockDelta",
            json!({"contentBlockIndex":0,"delta":{"text":"ok"}}),
        ),
        ("contentBlockStop", json!({"contentBlockIndex":0})),
        ("messageStop", json!({"stopReason":"end_turn"})),
        (
            "metadata",
            json!({"usage":{"inputTokens":1,"outputTokens":2},"metrics":{"latencyMs":5}}),
        ),
    ]
    .into_iter()
    .flat_map(|(kind, body)| aws_event_frame(kind, body))
    .collect::<Vec<_>>();
    for (provider, format, config, trace, content_type, path, auth) in [
        (
            "google",
            "generate_content",
            "[models.provider_config]",
            google.clone(),
            "text/event-stream",
            "/v1/models/upstream-model:streamGenerateContent?alt=sse",
            "x-goog-api-key: private-test-key",
        ),
        (
            "vertex",
            "generate_content",
            "[models.provider_config]\nendpoint_scope='collection'\nauth='api_key'",
            google,
            "text/event-stream",
            "/v1/publishers/google/models/upstream-model:streamGenerateContent?alt=sse",
            "x-goog-api-key: private-test-key",
        ),
        (
            "bedrock",
            "converse",
            "[models.provider_config]\nregion='us-east-1'\n[models.provider_config.auth]\ntype='bearer'\ntoken='private-bedrock-token'",
            bedrock,
            "application/vnd.amazon.eventstream",
            "/v1/model/upstream-model/converse-stream",
            "authorization: bearer private-bedrock-token",
        ),
        (
            "pi",
            "pi_messages",
            "[models.provider_config]\ndebug=true",
            pi,
            "text/event-stream",
            "/v1/messages?debug=1",
            "authorization: bearer private-test-key",
        ),
    ] {
        let server = HttpServer::with_content_type(trace, content_type);
        let mut fixture =
            Fixture::build_with_provider_config(&server.url, provider, format, false, config);
        let (request, reply) = fixture.request("native-wire");
        let response = fixture.run(request, reply).unwrap();
        assert_eq!(response.content.as_deref(), Some("ok"), "{provider}");
        assert_eq!(
            response.stop_reason,
            InferenceStopReason::Completed,
            "{provider}"
        );
        assert_eq!(response.usage.unwrap().output_tokens, 2, "{provider}");
        let (actual_path, headers, body) = server
            .received
            .recv_timeout(Duration::from_secs(1))
            .unwrap();
        assert_eq!(actual_path, path, "{provider}");
        let headers = headers.to_ascii_lowercase();
        assert!(headers.contains(auth), "{provider}: {headers}");
        let accept = if provider == "bedrock" {
            "application/vnd.amazon.eventstream"
        } else {
            "text/event-stream"
        };
        assert!(
            headers.contains(&format!("accept: {accept}")),
            "{provider}: {headers}"
        );
        assert!(!body.to_string().contains("provider_config"), "{provider}");
        assert!(!body.to_string().contains("private-test-key"), "{provider}");
        assert!(
            !body.to_string().contains("private-bedrock-token"),
            "{provider}"
        );
        match provider {
            "google" | "vertex" => assert_eq!(body["contents"][0]["parts"][0]["text"], "hello"),
            "bedrock" => assert_eq!(body["messages"][0]["content"][0]["text"], "hello"),
            "pi" => assert_eq!(body["context"]["messages"][0]["content"], "hello"),
            _ => unreachable!(),
        }
        let mut full = false;
        while let Ok(frame) = fixture.frames.try_recv() {
            let client_core::ClientFrame::Text(text) = frame else {
                panic!("expected text frame")
            };
            let frame: Value = serde_json::from_str(&text).unwrap();
            if frame["type"] == "agent.message.full.sync" {
                full = true;
                assert_eq!(frame["message"]["content"], "ok", "{provider}");
                assert!(frame.get("error").is_none(), "{provider}");
            }
            assert!(!text.contains("private-test-key"), "{provider}");
            assert!(!text.contains("private-bedrock-token"), "{provider}");
        }
        assert!(full, "{provider}");
    }
}

fn aws_event_frame(kind: &str, body: Value) -> Vec<u8> {
    fn crc32(bytes: &[u8]) -> u32 {
        let mut crc = !0u32;
        for byte in bytes {
            crc ^= u32::from(*byte);
            for _ in 0..8 {
                crc = (crc >> 1) ^ (0xedb88320 & (0u32.wrapping_sub(crc & 1)));
            }
        }
        !crc
    }
    let mut headers = Vec::new();
    for (name, value) in [
        (":message-type", "event"),
        (":event-type", kind),
        (":content-type", "application/json"),
    ] {
        headers.push(name.len() as u8);
        headers.extend_from_slice(name.as_bytes());
        headers.push(7); // AWS EventStream string header type.
        headers.extend_from_slice(&(value.len() as u16).to_be_bytes());
        headers.extend_from_slice(value.as_bytes());
    }
    let body = serde_json::to_vec(&body).unwrap();
    let mut frame = Vec::new();
    frame.extend_from_slice(&((16 + headers.len() + body.len()) as u32).to_be_bytes());
    frame.extend_from_slice(&(headers.len() as u32).to_be_bytes());
    frame.extend_from_slice(&crc32(&frame).to_be_bytes());
    frame.extend(headers);
    frame.extend(body);
    frame.extend_from_slice(&crc32(&frame).to_be_bytes());
    frame
}

#[test]
fn route_config_keeps_original_api_keys_required_and_accepts_explicit_bedrock_auth_without_one() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("models.toml");
    for (provider, format) in [
        ("openai", "chat_completions"),
        ("openai", "responses"),
        ("anthropic", "messages"),
        ("deepseek", "chat_completions"),
        ("deepseek", "messages"),
        ("deepseek", "responses"),
        ("openrouter", "chat_completions"),
        ("openrouter", "responses"),
        ("openrouter", "messages"),
    ] {
        for key in ["", "api_key=''\n", "api_key='   '\n"] {
            std::fs::write(&path, format!("[[models]]\nid='route'\nmodel='model'\nprovider='{provider}'\napi_type='{format}'\nbase_url='http://127.0.0.1:1/v1'\n{key}")).unwrap();
            let error = InferencePlugin::open(&path).err().unwrap();
            assert_eq!(error.kind, Kind::InvalidModelRoute, "{provider}/{format}");
        }
    }
    for auth in [
        "type='bearer'\ntoken='fixture-bedrock-token'",
        "type='sig_v4'\naccess_key_id='AKIDFIXTUREONLY'\nsecret_access_key='fixture-secret-access-key'\nsession_token='fixture-session-token'",
    ] {
        std::fs::write(&path, format!("[[models]]\nid='route'\nmodel='model'\nprovider='bedrock'\napi_type='converse'\nbase_url='http://127.0.0.1:1/v1'\n[models.provider_config]\nregion='us-east-1'\n[models.provider_config.auth]\n{auth}\n")).unwrap();
        assert!(InferencePlugin::open(&path).is_ok(), "{auth}");
    }
}

#[test]
fn route_provider_config_validation_rejects_wrong_shapes_and_missing_explicit_controls() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("models.toml");
    for (provider, format, config) in [
        (
            "openai",
            "responses",
            "provider_config={unexpected='private-provider-value'}",
        ),
        (
            "google",
            "generate_content",
            "provider_config='private-provider-value'",
        ),
        (
            "google",
            "generate_content",
            "provider_config={unexpected='private-provider-value'}",
        ),
        (
            "vertex",
            "generate_content",
            "provider_config={auth='access_token'}",
        ),
        (
            "azure",
            "responses",
            "provider_config={deployment='private-provider-value'}",
        ),
        ("codex", "responses", "provider_config={account_id=''}"),
        (
            "bedrock",
            "converse",
            "provider_config={region='us-east-1'}",
        ),
        (
            "mistral",
            "chat_completions",
            "provider_config={unexpected='private-provider-value'}",
        ),
    ] {
        std::fs::write(&path, format!("[[models]]\nid='route'\nmodel='model'\nprovider='{provider}'\napi_type='{format}'\nbase_url='http://127.0.0.1:1/v1'\napi_key='private-test-key'\n{config}\n")).unwrap();
        let error = InferencePlugin::open(&path).err().unwrap();
        let encoded = serde_json::to_string(&error).unwrap();
        assert_eq!(error.kind, Kind::InvalidModelRoute, "{provider}");
        assert!(!encoded.contains("private-provider-value"), "{provider}");
        assert!(!encoded.contains("private-test-key"), "{provider}");
    }
}

#[test]
fn route_configuration_rejects_unknown_combinations_options_and_secret_urls() {
    let root = tempfile::tempdir().unwrap();
    let path: PathBuf = root.path().join("models.toml");
    for (provider, format, extra) in [
        ("openai", "messages", ""),
        ("anthropic", "responses", ""),
        ("openrouter", "unknown", ""),
        ("unknown", "chat_completions", ""),
        ("openai", "chat_completions", "unknown_option=true"),
        (
            "openai",
            "chat_completions",
            "thinking='enabled'\nreasoning_effort='unsupported'",
        ),
    ] {
        std::fs::write(&path, format!("[[models]]\nid='route'\nmodel='model'\nprovider='{provider}'\napi_type='{format}'\nbase_url='http://127.0.0.1:1/v1'\napi_key='SECRET-KEY'\n{extra}\n")).unwrap();
        let error = InferencePlugin::open(&path).err().unwrap();
        assert_eq!(error.kind, Kind::InvalidModelRoute);
        assert!(!error.message.contains("SECRET-KEY"));
    }
    std::fs::write(&path, "[[models]]\nid='route'\nmodel='model'\nprovider='openai'\napi_type='chat_completions'\nbase_url='https://username:SECRET-PASSWORD@example.invalid/v1'\napi_key='SECRET-KEY'\n").unwrap();
    let error = InferencePlugin::open(&path).err().unwrap();
    assert_eq!(error.kind, Kind::InvalidModelRoute);
    assert!(!error.message.contains("SECRET-PASSWORD"));
}

fn install_vm(world: &mut sekaio::World, owner: Entity, start_id: &str) {
    world.insert_component(
        owner,
        lua_runtime_core::DriverLuaVm {
            instance: lua_runtime_core::DriverLuaVmInstance {
                owner,
                start_id: start_id.into(),
            },
            wake: lua_runtime_core::DriverWakeSlot::shared(),
            ready: Arc::new(Mutex::new(None)),
            ended: None,
            cancel: CancellationToken::new(),
        },
    );
}

type Socket =
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

fn next_ws(
    fixture: &mut Fixture,
    runtime: &tokio::runtime::Runtime,
    socket: &mut Socket,
    expected: impl Fn(&Value) -> bool,
) -> Value {
    use futures_util::StreamExt;
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        fixture.app.tick();
        if let Ok(Some(Ok(tokio_tungstenite::tungstenite::Message::Text(text)))) = runtime
            .block_on(async { tokio::time::timeout(Duration::from_millis(5), socket.next()).await })
        {
            let value: Value = serde_json::from_str(&text).unwrap();
            if expected(&value) {
                return value;
            }
        }
        assert!(
            Instant::now() < deadline,
            "expected DTO or inference websocket frame did not arrive"
        );
    }
}

#[test]
fn address_only_state_and_streams_preserve_target_through_vm_restart() {
    use futures_util::SinkExt;
    use tokio_tungstenite::tungstenite::Message;

    let trace = format!(
        "data: {}\n\ndata: [DONE]\n\n",
        json!({"choices":[{"index":0,"delta":{"reasoning_content":"thinking","content":"answer"},"finish_reason":"stop"}]})
    );
    let server = HttpServer::new(trace);
    let mut fixture = Fixture::with_dto(&server.url);
    let storage = storage_core::open_storage(
        &fixture.root.path().join("state.sqlite"),
        &fixture.root.path().join("settings.toml"),
        "",
    )
    .unwrap();
    fixture
        .app
        .world_mut()
        .insert_component(fixture.agent, storage);
    let updates = fixture
        .app
        .world()
        .get_resource::<agent_core::AgentUpdateContext>()
        .unwrap()
        .clone();
    let waits = updates.notify(
        fixture.app.world_mut(),
        fixture.agent,
        agent_core::AgentUpdateKind::SourcesInstalled { ui_path: None },
    );
    assert!(waits.is_empty());
    let deadline = Instant::now() + Duration::from_secs(5);
    let address = loop {
        fixture.app.tick();
        if let Some(address) = fixture
            .app
            .world()
            .get_resource::<axum_core::AxumHandle>()
            .and_then(axum_core::AxumHandle::local_address)
        {
            break address;
        }
        assert!(
            Instant::now() < deadline,
            "websocket listener did not start"
        );
        std::thread::sleep(Duration::from_millis(1));
    };
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let (mut socket, _) = runtime
        .block_on(tokio_tungstenite::connect_async(format!(
            "ws://{address}/ws"
        )))
        .unwrap();
    runtime.block_on(socket.send(Message::Text(json!({"type":"connection.register","id":"register","message":{"client_type":"webui","name":"browser"}}).to_string().into()))).unwrap();
    next_ws(&mut fixture, &runtime, &mut socket, |frame| {
        frame["type"] == "connection.register.result" && frame["success"] == true
    });
    let mut expected_instance = "driver-fixture";
    for (request_id, instance) in [
        ("first-stream", "driver-fixture"),
        ("after-vm-restart", "driver-restarted"),
    ] {
        if instance != expected_instance {
            install_vm(fixture.app.world_mut(), fixture.agent, instance);
            expected_instance = instance;
        }
        if request_id == "first-stream" {
            let state = next_ws(&mut fixture, &runtime, &mut socket, |frame| {
                frame["type"] == "agent.sync"
            });
            assert!(
                state["agents"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .all(|agent| agent.get("instance").is_none())
            );
        }
        let (request, reply) = fixture.request(request_id);
        fixture.app.world().emit_event(request);
        fixture.app.tick();
        let response = fixture.response(reply).unwrap();
        assert_eq!(response.content.as_deref(), Some("answer"));
        let reasoning = next_ws(&mut fixture, &runtime, &mut socket, |frame| {
            frame["generation"] == request_id
                && frame["type"] == "agent.message.chunk.sync"
                && frame["reasoning"] == "thinking"
        });
        let content = next_ws(&mut fixture, &runtime, &mut socket, |frame| {
            frame["generation"] == request_id
                && frame["type"] == "agent.message.chunk.sync"
                && frame["content"] == "answer"
        });
        let finished = next_ws(&mut fixture, &runtime, &mut socket, |frame| {
            frame["generation"] == request_id && frame["type"] == "agent.message.full.sync"
        });
        for frame in [&reasoning, &content, &finished] {
            assert!(frame.get("instance").is_none());
            assert_eq!(frame["address"], "/demo/agent");
            serde_json::from_value::<margatroid_protocol::ServerMessage>(frame.clone()).unwrap();
        }
        assert_eq!(reasoning["reasoning"], "thinking");
        assert_eq!(reasoning["sequence"], 1);
        assert_eq!(content["content"], "answer");
        assert_eq!(content["sequence"], 2);
        assert!(content.get("delta").is_none());
        assert_eq!(content["reasoning"], "thinking");
        assert!(finished.get("sequence").is_none());
        assert!(finished.get("history_sequence").is_none());
        assert!(finished.get("error").is_none());
        assert!(finished["message"].get("sequence").is_none());
        assert_eq!(finished["message"]["type"], "assistant");
        assert_eq!(finished["message"]["request_id"], request_id);
        assert_eq!(finished["message"]["content"], content["content"]);
        assert_eq!(finished["message"]["reasoning"], content["reasoning"]);
        fixture.idle();
    }
    runtime.block_on(socket.close(None)).unwrap();
}

#[test]
fn inference_uses_agent_lifetime_without_requiring_or_interpreting_a_driver_vm() {
    let server = HttpServer::new(format!(
        "data: {}\n\ndata: [DONE]\n\n",
        json!({"choices":[{"index":0,"delta":{"content":"independent"},"finish_reason":"stop"}]})
    ));
    let mut fixture = Fixture::new(&server.url, "openai", "chat_completions");
    for variant in ["no-vm", "unrelated-vm"] {
        fixture
            .app
            .world_mut()
            .remove_component::<lua_runtime_core::DriverLuaVm>(fixture.agent);
        if variant == "unrelated-vm" {
            install_vm(fixture.app.world_mut(), fixture.agent, "not-the-owner");
            let other = fixture.app.world_mut().spawn();
            fixture
                .app
                .world_mut()
                .get_component_mut::<lua_runtime_core::DriverLuaVm>(fixture.agent)
                .unwrap()
                .instance
                .owner = other;
        }
        let (request, reply) = fixture.request(variant);
        assert_eq!(
            fixture.run(request, reply).unwrap().content.as_deref(),
            Some("independent")
        );
        fixture.idle();
    }
}

fn historical_reasoning_fixture() -> Vec<InferenceMessage> {
    vec![
        InferenceMessage::User {
            extension: None,
            content: "previous question".into(),
            images: vec![],
        },
        InferenceMessage::Assistant {
            extension: None,
            reasoning: Some("local historical reasoning stays intact".into()),
            content: Some("previous answer".into()),
            tool_calls: vec![InferenceToolCall {
                id: "prior-call".into(),
                name: "visible".into(),
                arguments: json!({}),
            }],
        },
        InferenceMessage::Tool {
            extension: None,
            call_id: "prior-call".into(),
            content: "previous tool result".into(),
            images: vec![],
            failed: false,
        },
        InferenceMessage::User {
            extension: None,
            content: "continue".into(),
            images: vec![],
        },
    ]
}

#[test]
fn historical_reasoning_is_format_adapted_without_rewriting_local_messages() {
    for (provider, format) in [
        ("openai", "chat_completions"),
        ("openai", "responses"),
        ("anthropic", "messages"),
        ("deepseek", "chat_completions"),
        ("deepseek", "messages"),
        ("deepseek", "responses"),
        ("openrouter", "chat_completions"),
        ("openrouter", "responses"),
        ("openrouter", "messages"),
    ] {
        let server = HttpServer::new(trace(format));
        let mut fixture = Fixture::new(&server.url, provider, format);
        fixture.tool("historical visible tool");
        for index in 0..3 {
            let messages = historical_reasoning_fixture();
            let snapshot = messages.clone();
            let (mut request, reply) = fixture.request(&format!("history-{index}"));
            request.messages = messages.clone();

            let response = fixture
                .run(request, reply)
                .unwrap_or_else(|e| panic!("{provider}/{format}: {e}"));
            assert_eq!(response.content.as_deref(), Some("ok"));
            fixture.idle();
            let (_, _, body) = server
                .received
                .recv_timeout(Duration::from_secs(1))
                .unwrap();
            let encoded = body.to_string();
            assert!(encoded.contains("previous answer"), "{body}");
            assert!(encoded.contains("previous tool result"), "{body}");
            assert!(encoded.contains("prior-call"), "{body}");
            assert!(encoded.contains("continue"), "{body}");
            assert_eq!(messages, snapshot);
            assert!(!encoded.contains("signature"));
            assert!(!encoded.contains("\"encrypted_content\":"));
            if format != "chat_completions" || provider == "openai" {
                assert!(!encoded.contains("local historical reasoning stays intact"));
            } else {
                assert!(encoded.contains("local historical reasoning stays intact"));
            }
        }
    }
}

#[test]
fn native_response_extensions_survive_storage_replay_at_source_and_do_not_cross_accounts_or_apis() {
    for (provider, format, events, marker) in [
        (
            "anthropic",
            "messages",
            vec![
                json!({"type":"message_start","message":{"role":"assistant","content":[],"usage":{"input_tokens":1,"output_tokens":0}}}),
                json!({"type":"content_block_start","index":0,"content_block":{"type":"thinking","thinking":"thought"}}),
                json!({"type":"content_block_delta","index":0,"delta":{"type":"signature_delta","signature":"roundtrip-signature"}}),
                json!({"type":"content_block_stop","index":0}),
                json!({"type":"content_block_start","index":1,"content_block":{"type":"text","text":"answer"}}),
                json!({"type":"content_block_stop","index":1}),
                json!({"type":"message_delta","delta":{"stop_reason":"end_turn"},"usage":{"output_tokens":2}}),
                json!({"type":"message_stop"}),
            ],
            "roundtrip-signature",
        ),
        (
            "openai",
            "responses",
            vec![
                json!({"type":"response.created"}),
                json!({"type":"response.output_item.added","output_index":0,"item":{"type":"reasoning","id":"roundtrip-reason","summary":[],"encrypted_content":"roundtrip-encrypted"}}),
                json!({"type":"response.reasoning_summary_text.delta","output_index":0,"delta":"thought"}),
                json!({"type":"response.output_item.done","output_index":0,"item":{"type":"reasoning","id":"roundtrip-reason","summary":[{"type":"summary_text","text":"thought"}]}}),
                json!({"type":"response.output_item.added","output_index":1,"item":{"type":"message","content":[]}}),
                json!({"type":"response.output_text.delta","output_index":1,"delta":"answer"}),
                json!({"type":"response.output_item.done","output_index":1,"item":{"type":"message","content":[{"type":"output_text","text":"answer"}]}}),
                json!({"type":"response.completed","response":{"status":"completed","usage":{"input_tokens":1,"output_tokens":2}}}),
            ],
            "roundtrip-encrypted",
        ),
    ].into_iter().flat_map(|(provider, format, events, marker)| [
        (provider, format, events.clone(), marker),
        ("openrouter", format, events, marker),
    ]) {
        let response_trace: String = events
            .into_iter()
            .map(|v| format!("event: {}\ndata: {v}\n\n", v["type"].as_str().unwrap()))
            .collect();
        let first_server = HttpServer::new(response_trace);
        let mut first = Fixture::new(&first_server.url, provider, format);
        let (request, reply) = first.request("first-round");
        let result = first.run(request, reply).unwrap();
        first.idle();
        assert_eq!(result.reasoning.as_deref(), Some("thought"));
        let opaque = serde_json::to_string(&result.extension).unwrap();
        assert!(opaque.contains(marker));
        assert!(!opaque.contains("thought"));
        assert!(!opaque.contains("answer"));
        let original = InferenceMessage::Assistant {
            extension: result.extension,
            reasoning: result.reasoning,
            content: result.content,
            tool_calls: result.tool_calls,
        };
        let serialized = serde_json::to_string(&original).unwrap();
        let storage_root = tempfile::tempdir().unwrap();
        let storage = storage_core::open_storage(
            &storage_root.path().join("messages.sqlite"),
            &storage_root.path().join("settings.toml"),
            "",
        )
        .unwrap();
        storage_core::execute_storage(
            &storage,
            storage_core::StorageOperation::CreateBlock {
                name: "conversation".into(),
            },
        )
        .unwrap();
        let selector = storage_core::MessageSelector {
            block: "conversation".into(),
            selection: storage_core::MessageSelection::All,
        };
        storage_core::execute_storage(
            &storage,
            storage_core::StorageOperation::ReplaceMessages {
                sources: vec![storage_core::MessageSource::Literal(vec![
                    serde_json::to_value(&original).unwrap(),
                ])],
                target: selector.clone(),
            },
        )
        .unwrap();
        let storage_core::StorageValue::Messages(stored) = storage_core::execute_storage(
            &storage,
            storage_core::StorageOperation::ReadMessages {
                selectors: vec![selector],
            },
        )
        .unwrap() else {
            panic!("stored message")
        };
        let restored: InferenceMessage = serde_json::from_value(stored[0].clone()).unwrap();
        assert_eq!(original, restored);
        let _ = first_server.received.recv_timeout(Duration::from_secs(1)).unwrap();
        let (mut request, reply) = first.request("same-source-replay");
        request.messages.push(restored.clone());
        first.run(request, reply).unwrap();
        first.idle();
        let (_, _, body) = first_server.received.recv_timeout(Duration::from_secs(1)).unwrap();
        assert!(body.to_string().contains(marker));
        assert_eq!(body.to_string().matches("thought").count(), 1);
        assert!(body.to_string().contains("answer"));
        if format == "responses" {
            assert_eq!(body["input"][1]["id"], "roundtrip-reason");
            assert_eq!(body["input"][1]["summary"], json!([{"type":"summary_text","text":"thought"}]));
            assert_eq!(body["store"], false);
        } else {
            assert_eq!(body["messages"][1]["content"][0], json!({"type":"thinking","thinking":"thought","signature":"roundtrip-signature"}));
        }
        for target in [
            format,
            if format == "messages" {
                "responses"
            } else {
                "messages"
            },
        ] {
            let server = HttpServer::new(trace(target));
            let target_provider = if target == "messages" { "anthropic" } else { "openai" };
            let mut second = Fixture::new(&server.url, target_provider, target);
            let (mut request, reply) = second.request("second-round");
            request.messages.push(restored.clone());
            request.messages.push(InferenceMessage::User {
                extension: None,
                content: "next".into(),
                images: vec![],
            });
            second.run(request, reply).unwrap();
            second.idle();
            let (_, _, body) = server
                .received
                .recv_timeout(Duration::from_secs(1))
                .unwrap();
            assert!(body.to_string().contains("answer"));
            assert!(!body.to_string().contains(marker));
            assert!(!body.to_string().contains("thought"));
            assert_eq!(serde_json::to_string(&original).unwrap(), serialized);
        }
    }
}

fn test_database(root: &std::path::Path) -> workspace_core::WorkspaceDatabase {
    for kind in ["normal", "temporary", "archived"] {
        std::fs::create_dir_all(root.join("agents").join(kind)).unwrap();
    }
    workspace_core::WorkspaceDatabase::create(
        root.join("workspace.sqlite"),
        workspace_core::WorkspaceMetadata {
            address: "/demo".into(),
            alias: "Demo".into(),
            project_root: root.to_owned(),
        },
    )
    .unwrap()
}
trait FixtureAgentState {
    fn fixture_state(
        &mut self,
        entity: Entity,
        state: AgentState,
        turn: Option<String>,
    ) -> Result<(), agent_core::AgentError>;
}
impl FixtureAgentState for sekaio::World {
    fn fixture_state(
        &mut self,
        entity: Entity,
        state: AgentState,
        turn: Option<String>,
    ) -> Result<(), agent_core::AgentError> {
        use agent_core::WorldAgentExt;
        if state == AgentState::Starting {
            let old = self.get_component::<agent_core::Agent>(entity).unwrap();
            let new = agent_core::Agent::new(
                old.workspace(),
                old.parent(),
                old.task_id().to_owned(),
                old.project_root().to_owned(),
            );
            self.insert_component(entity, new);
            return Ok(());
        }
        if state == AgentState::Closing {
            return self.agent_begin_close(entity);
        }
        self.agent_ready(entity)?;
        self.agent_set_turn(entity, turn)
    }
}

#[test]
fn free_inference_executes_without_a_turn_in_starting_and_running_and_never_inherits_one() {
    for (state, current) in [
        (AgentState::Starting, None),
        (AgentState::Running, None),
        (AgentState::Running, Some("unrelated-turn".to_owned())),
    ] {
        let server = HttpServer::new(trace("chat_completions"));
        let mut fixture = Fixture::new(&server.url, "openai", "chat_completions");
        fixture
            .app
            .world_mut()
            .fixture_state(fixture.agent, state, current.clone())
            .unwrap();
        let (mut request, reply) = fixture.request("free-inference");
        request.turn = None;
        let result = fixture.run(request, reply).unwrap();
        assert!(result.content.is_some());
        fixture.idle();
        assert!(server.received.recv_timeout(Duration::from_secs(1)).is_ok());
        let handle = fixture
            .app
            .world()
            .get_component::<ActiveInference>(fixture.agent)
            .unwrap()
            .current
            .as_ref()
            .unwrap();
        assert_eq!(handle.turn, None);
        assert_eq!(
            fixture
                .app
                .world()
                .get_component::<agent_core::Agent>(fixture.agent)
                .unwrap()
                .turn(),
            &current
        );
    }
}
#[test]
fn free_inference_still_rejects_closing_and_precancelled_requests() {
    for (state, cancelled) in [(AgentState::Closing, false), (AgentState::Starting, true)] {
        let server = HttpServer::new(trace("chat_completions"));
        let mut fixture = Fixture::new(&server.url, "openai", "chat_completions");
        fixture
            .app
            .world_mut()
            .fixture_state(fixture.agent, state, None)
            .unwrap();
        let (mut request, reply) = fixture.request("rejected-free");
        request.turn = None;
        if cancelled {
            request.cancel.cancel();
        }
        fixture.run(request, reply).unwrap();
        assert!(server.received.try_recv().is_err());
        assert!(
            fixture
                .app
                .world()
                .get_component::<ActiveInference>(fixture.agent)
                .unwrap()
                .current
                .is_none()
        );
    }
}

#[test]
fn each_inference_reads_the_model_file_instead_of_the_startup_routes() {
    let first = HttpServer::new(trace("chat_completions"));
    let mut fixture = Fixture::new(&first.url, "openai", "chat_completions");
    let file = fixture.root.path().join("models.toml");
    let (request, reply) = fixture.request("before-edit");
    fixture.run(request, reply).unwrap();
    fixture.idle();
    let (_, headers, body) = first.received.recv_timeout(Duration::from_secs(1)).unwrap();
    assert_eq!(body["model"], "upstream-model");
    assert!(headers.contains("private-test-key"));
    let second = HttpServer::new(trace("chat_completions"));
    std::fs::write(&file,format!("[[models]]\nid='route'\nmodel='updated-model'\nprovider='openai'\napi_type='chat_completions'\nbase_url='{}'\napi_key='updated-key'\ncontext_window='256k'\n",second.url)).unwrap();
    let (request, reply) = fixture.request("after-edit");
    fixture.run(request, reply).unwrap();
    fixture.idle();
    let (_, headers, body) = second
        .received
        .recv_timeout(Duration::from_secs(1))
        .unwrap();
    assert_eq!(body["model"], "updated-model");
    assert!(headers.contains("updated-key"));
    assert!(!headers.contains("private-test-key"));
    std::fs::write(&file, "invalid toml [").unwrap();
    let (request, reply) = fixture.request("malformed-file");
    let failed = fixture.run(request, reply).unwrap_err();
    assert_eq!(failed.kind, Kind::InvalidModelRoute);
    fixture.idle();
    std::fs::write(&file,format!("[[models]]\nid='different-id'\nmodel='other-model'\nprovider='openai'\napi_type='chat_completions'\nbase_url='{}'\napi_key='key'\n",second.url)).unwrap();
    let (request, reply) = fixture.request("removed-model-id");
    assert_eq!(
        fixture.run(request, reply).unwrap_err().kind,
        Kind::ModelRouteMissing
    );
    fixture.idle();
    std::fs::remove_file(&file).unwrap();
    let (request, reply) = fixture.request("missing-model-file");
    assert_eq!(
        fixture.run(request, reply).unwrap_err().kind,
        Kind::InvalidModelRoute
    );
}

fn model_frame(
    fixture: &mut Fixture,
    runtime: &tokio::runtime::Runtime,
    socket: &mut Socket,
    seen: &mut Vec<Value>,
    expected: impl Fn(&Value) -> bool,
) -> Value {
    use futures_util::StreamExt;
    if let Some(value) = seen.iter().find(|value| expected(value)) {
        return value.clone();
    }
    let deadline = Instant::now() + Duration::from_secs(8);
    loop {
        fixture.app.tick();
        if let Ok(Some(Ok(tokio_tungstenite::tungstenite::Message::Text(text)))) = runtime
            .block_on(async { tokio::time::timeout(Duration::from_millis(5), socket.next()).await })
        {
            let value: Value = serde_json::from_str(&text).unwrap();
            seen.push(value.clone());
            if expected(&value) {
                return value;
            }
        }
        assert!(
            Instant::now() < deadline,
            "model configuration update did not arrive: {seen:?}"
        );
    }
}
#[test]
fn model_configuration_api_reads_replaces_and_syncs_external_edits_without_agent_or_turn() {
    use futures_util::SinkExt;
    use tokio_tungstenite::tungstenite::Message;
    let mut fixture = Fixture::with_dto("http://127.0.0.1:1/v1");
    let file = fixture.root.path().join("models.toml");
    let original = std::fs::read_to_string(&file).unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    let address = loop {
        fixture.app.tick();
        if let Some(address) = fixture
            .app
            .world()
            .get_resource::<axum_core::AxumHandle>()
            .unwrap()
            .local_address()
        {
            break address;
        }
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(1));
    };
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let (mut socket, _) = runtime
        .block_on(tokio_tungstenite::connect_async(format!(
            "ws://{address}/ws"
        )))
        .unwrap();
    let mut seen = Vec::new();
    let send = |socket: &mut Socket, kind: &str, id: &str, message: Value| {
        runtime
            .block_on(
                socket.send(Message::Text(
                    json!({"type":kind,"id":id,"message":message})
                        .to_string()
                        .into(),
                )),
            )
            .unwrap()
    };
    send(
        &mut socket,
        "model.config.update",
        "unregistered",
        json!({"content":"invalid"}),
    );
    let denied = model_frame(&mut fixture, &runtime, &mut socket, &mut seen, |v| {
        v["id"] == "unregistered"
    });
    assert_eq!(denied["success"], false);
    assert_eq!(std::fs::read_to_string(&file).unwrap(), original);
    send(
        &mut socket,
        "connection.register",
        "register-models",
        json!({"client_type":"webui","name":"models-editor"}),
    );
    assert_eq!(
        model_frame(&mut fixture, &runtime, &mut socket, &mut seen, |v| v["id"]
            == "register-models")["success"],
        true
    );
    send(&mut socket, "model.config.req", "read-models", json!({}));
    assert_eq!(
        model_frame(&mut fixture, &runtime, &mut socket, &mut seen, |v| v["id"]
            == "read-models")["content"],
        original
    );
    send(
        &mut socket,
        "model.config.update",
        "invalid-models",
        json!({"content":"[broken"}),
    );
    assert_eq!(
        model_frame(&mut fixture, &runtime, &mut socket, &mut seen, |v| v["id"]
            == "invalid-models")["success"],
        false
    );
    assert_eq!(std::fs::read_to_string(&file).unwrap(), original);
    let replacement = original
        .replace("upstream-model", "configured-model")
        .replace("private-test-key", "new-secret");
    send(
        &mut socket,
        "model.config.update",
        "replace-models",
        json!({"content":replacement}),
    );
    assert_eq!(
        model_frame(&mut fixture, &runtime, &mut socket, &mut seen, |v| v["id"]
            == "replace-models")["success"],
        true
    );
    assert_eq!(std::fs::read_to_string(&file).unwrap(), replacement);
    model_frame(&mut fixture, &runtime, &mut socket, &mut seen, |v| {
        v["type"] == "model.config.sync" && v["content"] == replacement
    });
    assert_eq!(
        fixture
            .app
            .world()
            .get_resource::<inference_core::ModelRoutes>()
            .unwrap()
            .get("route")
            .unwrap()
            .model,
        "configured-model"
    );
    let external = replacement.replace("configured-model", "externally-edited-model");
    let temporary = file.with_file_name("models-edited.toml");
    std::fs::write(&temporary, &external).unwrap();
    std::fs::rename(&temporary, &file).unwrap();
    model_frame(&mut fixture, &runtime, &mut socket, &mut seen, |v| {
        v["type"] == "model.config.sync" && v["content"] == external
    });
    std::fs::write(&file, "malformed external file [").unwrap();
    model_frame(&mut fixture, &runtime, &mut socket, &mut seen, |v| {
        v["type"] == "model.config.sync" && v["content"] == "malformed external file ["
    });
    send(&mut socket, "model.config.req", "read-malformed", json!({}));
    assert_eq!(
        model_frame(&mut fixture, &runtime, &mut socket, &mut seen, |v| v["id"]
            == "read-malformed")["content"],
        "malformed external file ["
    );
    std::fs::remove_file(&file).unwrap();
    model_frame(&mut fixture, &runtime, &mut socket, &mut seen, |v| {
        v["type"] == "model.config.sync" && v["content"].is_null() && v["error"].is_object()
    });
    std::fs::write(&file, &external).unwrap();
    send(&mut socket, "model.config.req", "restored", json!({}));
    assert_eq!(
        model_frame(&mut fixture, &runtime, &mut socket, &mut seen, |v| v["id"]
            == "restored")["content"],
        external
    );
    runtime.block_on(socket.close(None)).unwrap();
}

#[test]
fn responses_unsigned_reasoning_only_history_fails_before_http_without_mutating_messages() {
    for content in [None, Some(String::new())] {
        let server = HttpServer::new(trace("responses"));
        let mut fixture = Fixture::new(&server.url, "openai", "responses");
        let config_path = fixture.root.path().join("models.toml");
        let config = std::fs::read_to_string(&config_path).unwrap();
        let history = vec![
            InferenceMessage::User {
                extension: None,
                content: "start reasoning".into(),
                images: vec![],
            },
            InferenceMessage::Assistant {
                extension: None,
                reasoning: Some("reasoning accepted before interruption".into()),
                content,
                tool_calls: vec![],
            },
            InferenceMessage::User {
                extension: None,
                content: "continue after interruption".into(),
                images: vec![],
            },
        ];
        let original = serde_json::to_value(&history).unwrap();
        for (index, provider) in ["openai", "deepseek", "openrouter"].into_iter().enumerate() {
            std::fs::write(
                &config_path,
                config.replace("provider='openai'", &format!("provider='{provider}'")),
            )
            .unwrap();
            let (mut request, reply) = fixture.request(&format!("continued-{index}"));
            request.messages = history.clone();
            let observed = request.clone();
            let error = fixture.run(request, reply).unwrap_err();
            assert_eq!(error.kind, Kind::InvalidParameters);
            fixture.idle();
            assert!(server.received.try_recv().is_err());
            assert_eq!(serde_json::to_value(&observed.messages).unwrap(), original);
            assert_eq!(serde_json::to_value(&history).unwrap(), original);
        }
    }
}

#[test]
fn upstream_413_is_a_recoverable_request_body_error() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/v1", listener.local_addr().unwrap());
    let server = std::thread::spawn(move || {
        let (mut socket, _) = listener.accept().unwrap();
        socket
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let mut headers = Vec::new();
        let mut byte = [0];
        while !headers.ends_with(b"\r\n\r\n") {
            socket.read_exact(&mut byte).unwrap();
            headers.push(byte[0]);
        }
        let headers = String::from_utf8(headers).unwrap();
        let length = headers
            .lines()
            .find_map(|line| {
                line.to_ascii_lowercase()
                    .strip_prefix("content-length:")
                    .map(|value| value.trim().parse::<usize>().unwrap())
            })
            .unwrap();
        let mut body = vec![0; length];
        socket.read_exact(&mut body).unwrap();
        let value: Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(value["model"], "upstream-model");
        let error=json!({"error":{"type":"payload_too_large_error","code":"invalid_request_error","message":"Failed to buffer the request body: length limit exceeded (request_id: example-upstream-id)"}}).to_string();
        write!(socket,"HTTP/1.1 413 Payload Too Large\r\nContent-Type: application/json\r\nX-Request-Id: example-upstream-id\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",error.len(),error).unwrap();
    });
    let mut fixture = Fixture::new(&url, "deepseek", "responses");
    let (request, reply) = fixture.request("oversized-upstream");
    let failed = fixture.run(request, reply).unwrap_err();
    assert_eq!(failed.kind, Kind::RequestBodyTooLarge);
    assert!(failed.message.contains("413") && failed.message.contains("length limit exceeded"));
    assert_eq!(failed.details.as_ref().unwrap()["http_status"], 413);
    assert!(
        failed
            .details
            .as_ref()
            .unwrap()
            .get("max_request_bytes")
            .is_none()
    );
    server.join().unwrap();
}

#[test]
fn inference_tag_reaches_chunk_and_full_but_never_the_provider_body() {
    for tag in [None, Some(json!({"token":"compact-token","compact":{}}))] {
        let server = HttpServer::new(trace("responses"));
        let mut fixture = Fixture::new(&server.url, "deepseek", "responses");
        let (mut request, reply) = fixture.request("tagged-generation");
        request.tag = tag.clone();
        fixture.run(request, reply).unwrap();
        fixture.idle();
        let (_, _, body) = server
            .received
            .recv_timeout(Duration::from_secs(2))
            .unwrap();
        assert!(body.get("tag").is_none());
        let mut saw_chunk = false;
        let mut saw_full = false;
        while let Ok(frame) = fixture.frames.try_recv() {
            let client_core::ClientFrame::Text(text) = frame else {
                continue;
            };
            let frame: Value = serde_json::from_str(&text).unwrap();
            if !matches!(
                frame["type"].as_str(),
                Some("agent.message.chunk.sync" | "agent.message.full.sync")
            ) {
                continue;
            }
            assert_eq!(frame["generation"], "tagged-generation");
            assert!(frame.get("tag").is_some());
            assert_eq!(frame["tag"], json!(tag));
            saw_chunk |= frame["type"] == "agent.message.chunk.sync";
            saw_full |= frame["type"] == "agent.message.full.sync";
            if let Some(message) = frame.get("message") {
                if let Some(tag) = &tag {
                    assert_eq!(&message["tag"], tag);
                } else {
                    assert!(message.get("tag").is_none());
                }
            }
        }
        assert!(saw_chunk && saw_full);
    }
}

#[test]
fn openai_stream_failures_keep_error_fields_after_transport_redaction() {
    for event in [
        json!({"type":"error","code":"server_is_overloaded","message":"capacity exhausted Bearer private-test-key https://provider.invalid/debug"}),
        json!({"type":"error","error":{"code":"server_is_overloaded","message":"capacity exhausted Bearer private-test-key https://provider.invalid/debug","debug":"private-payload-not-for-history"}}),
        json!({"type":"response.failed","response":{"error":{"code":"server_is_overloaded","message":"capacity exhausted Bearer private-test-key https://provider.invalid/debug","debug":"private-payload-not-for-history"}}}),
    ] {
        let server = HttpServer::new(format!(
            "event: response.created\ndata: {{\"type\":\"response.created\"}}\n\nevent: {}\ndata: {event}\n\n",
            event["type"].as_str().unwrap()
        ));
        let mut fixture = Fixture::new(&server.url, "openai", "responses");
        let (request, reply) = fixture.request("provider-error");
        let failure = fixture.run(request, reply).unwrap_err();
        assert_eq!(failure.kind, Kind::ProviderError);
        assert!(failure.message.contains("server_is_overloaded"));
        assert!(failure.message.contains("capacity exhausted"));
        assert!(!failure.message.contains("private-test-key"));
        assert!(!failure.message.contains("provider.invalid"));
        assert!(!failure.message.contains("private-payload-not-for-history"));
        assert_eq!(
            failure.details,
            Some(json!({"provider_code":"server_is_overloaded","retryable":true}))
        );
        fixture.idle();
        while let Ok(client_core::ClientFrame::Text(text)) = fixture.frames.try_recv() {
            assert!(!text.contains("private-test-key"));
            assert!(!text.contains("provider.invalid"));
            let frame: Value = serde_json::from_str(&text).unwrap();
            assert_ne!(frame["type"], "agent.message.full.sync");
        }
    }
}

#[test]
fn message_extensions_and_session_state_do_not_leak_into_provider_http_without_an_adapter_rule() {
    for (provider, format) in [
        ("openai", "chat_completions"),
        ("openai", "responses"),
        ("anthropic", "messages"),
    ] {
        let server = HttpServer::new(trace(format));
        let mut fixture = Fixture::new(&server.url, provider, format);
        let instance = fixture
            .app
            .world()
            .get_component::<agent_core::Agent>(fixture.agent)
            .unwrap()
            .instance()
            .to_owned();
        let session_state = json!({"version":1,"source":{"provider":"different-provider","api":"responses","model":"different-model","scope":"0".repeat(64)},"value":"session-extension-private-marker"}).to_string();
        agent_core::WorldAgentExt::agent_set_session_extension(
            fixture.app.world_mut(),
            fixture.agent,
            &instance,
            Some(session_state.clone()),
        )
        .unwrap();
        let (mut request, reply) = fixture.request("extension-projection");
        let extension=json!({"type":"compact","opaque":"provider-private-extension-marker","nested":{"tag":"vendor-private"}}).as_object().unwrap().clone();
        request.messages = vec![
            InferenceMessage::System {
                content: "system".into(),
                extension: Some(extension.clone()),
            },
            InferenceMessage::User {
                content: "question".into(),
                images: vec![],
                extension: Some(extension.clone()),
            },
            InferenceMessage::Assistant {
                reasoning: None,
                content: Some("answer".into()),
                tool_calls: vec![],
                extension: Some(extension.clone()),
            },
            InferenceMessage::User {
                content: "continue".into(),
                images: vec![],
                extension: Some(extension.clone()),
            },
        ];
        let local = request.messages.clone();
        let result = fixture.run(request, reply).unwrap();
        assert_eq!(result.content.as_deref(), Some("ok"));
        let (_, _, body) = server
            .received
            .recv_timeout(Duration::from_secs(1))
            .unwrap();
        let encoded = body.to_string();
        assert!(!encoded.contains("provider-private-extension-marker"));
        assert!(!encoded.contains("vendor-private"));
        assert!(!encoded.contains("session_extension"));
        assert!(!encoded.contains("session-extension-private-marker"));
        assert_eq!(
            fixture
                .app
                .world()
                .get_component::<agent_core::Agent>(fixture.agent)
                .unwrap()
                .session_extension(),
            Some(session_state.as_str())
        );
        assert!(!encoded.contains("extension"));
        assert_eq!(
            local[0],
            InferenceMessage::System {
                content: "system".into(),
                extension: Some(extension)
            }
        );
    }
}

#[test]
fn responses_cache_affinity_is_agent_scoped_and_stable_across_request_metadata() {
    let server = HttpServer::new(trace("responses"));
    let mut first = Fixture::new(&server.url, "openai", "responses");
    let mut cache_key = None;
    for (index, turn) in [(0, Some("turn")), (1, None), (2, Some("another-turn"))] {
        use agent_core::WorldAgentExt;
        first
            .app
            .world_mut()
            .agent_set_turn(first.agent, turn.map(str::to_owned))
            .unwrap();
        if index == 1 {
            let instance = first
                .app
                .world()
                .get_component::<agent_core::Agent>(first.agent)
                .unwrap()
                .instance()
                .to_owned();
            let state = json!({"version":1,"source":{"provider":"different-provider","api":"responses","model":"different-model","scope":"0".repeat(64)},"value":"updated-private-state"}).to_string();
            first
                .app
                .world_mut()
                .agent_set_session_extension(first.agent, &instance, Some(state))
                .unwrap();
        }
        let (mut request, reply) = first.request(&format!("cache-attempt-{index}"));
        request.turn = turn.map(str::to_owned);
        request.tag =
            Some(json!({"token":format!("driver-token-{index}"),"retry":{"attempt":index}}));
        first.run(request, reply).unwrap();
        first.idle();
        let (_, headers, body) = server
            .received
            .recv_timeout(Duration::from_secs(1))
            .unwrap();
        let current = body["prompt_cache_key"]
            .as_str()
            .expect("stable cache routing key");
        assert_eq!(current.len(), 64);
        assert!(
            current
                .bytes()
                .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
        );
        assert_eq!(body["store"], false);
        let lower_headers = headers.to_ascii_lowercase();
        assert!(
            lower_headers
                .lines()
                .any(|line| line.trim() == format!("session_id: {current}"))
        );
        assert!(
            lower_headers
                .lines()
                .any(|line| line.trim() == format!("x-client-request-id: {current}"))
        );
        assert!(!body.to_string().contains("driver-token"));
        assert!(!headers.contains("driver-token"));
        if let Some(previous) = &cache_key {
            assert_eq!(current, previous);
        } else {
            cache_key = Some(current.to_owned());
        }
    }
    let mut second = Fixture::new(&server.url, "openai", "responses");
    let (request, reply) = second.request("another-agent");
    second.run(request, reply).unwrap();
    second.idle();
    let (_, _, body) = server
        .received
        .recv_timeout(Duration::from_secs(1))
        .unwrap();
    assert_ne!(body["prompt_cache_key"].as_str(), cache_key.as_deref());
}

#[test]
fn chat_vendor_reasoning_tool_deltas_and_cache_usage_roundtrip_with_exact_request_keys() {
    for (provider, reasoning_field, cache) in [
        (
            "deepseek",
            "reasoning_content",
            json!({"prompt_cache_hit_tokens":9}),
        ),
        (
            "openrouter",
            "reasoning",
            json!({"prompt_tokens_details":{"cached_tokens":9}}),
        ),
    ] {
        let mut delta = json!({"tool_calls":[{"index":0,"id":"native-call","function":{"name":"lookup","arguments":"{\"q\":"}}]});
        delta[reasoning_field] = json!("single thought");
        let mut usage = json!({"prompt_tokens":12,"completion_tokens":4});
        usage
            .as_object_mut()
            .unwrap()
            .extend(cache.as_object().unwrap().clone());
        let response_trace = format!(
            "data: {}\n\ndata: {}\n\ndata: {}\n\ndata: [DONE]\n\n",
            json!({"choices":[{"index":0,"delta":delta,"finish_reason":null}]}),
            json!({"choices":[{"index":0,"delta":{"content":"answer","tool_calls":[{"index":0,"function":{"arguments":"1}"}}]},"finish_reason":"tool_calls"}]}),
            json!({"choices":[],"usage":usage})
        );
        let server = HttpServer::new(response_trace);
        let mut fixture = Fixture::new(&server.url, provider, "chat_completions");
        let (request, reply) = fixture.request("native-chat");
        let response = fixture.run(request, reply).unwrap();
        fixture.idle();
        assert_eq!(response.reasoning.as_deref(), Some("single thought"));
        assert_eq!(response.content.as_deref(), Some("answer"));
        assert_eq!(response.tool_calls[0].id, "native-call");
        assert_eq!(response.tool_calls[0].arguments, json!({"q":1}));
        assert_eq!(response.usage.as_ref().unwrap().cache_hit_tokens, Some(9));
        assert_eq!(response.usage.as_ref().unwrap().input_tokens, 12);
        assert_eq!(response.stop_reason, InferenceStopReason::ToolCalls);
        let _ = server
            .received
            .recv_timeout(Duration::from_secs(1))
            .unwrap();
        let (mut request, reply) = fixture.request("native-chat-replay");
        request.messages.push(InferenceMessage::Assistant {
            reasoning: response.reasoning,
            content: response.content,
            tool_calls: response.tool_calls,
            extension: response.extension,
        });
        request.messages.push(InferenceMessage::Tool {
            call_id: "native-call".into(),
            content: "result".into(),
            images: vec![],
            failed: false,
            extension: None,
        });
        fixture.run(request, reply).unwrap();
        fixture.idle();
        let (_, _, body) = server
            .received
            .recv_timeout(Duration::from_secs(1))
            .unwrap();
        assert_eq!(body["messages"][1][reasoning_field], "single thought");
        let other_field = if reasoning_field == "reasoning" {
            "reasoning_content"
        } else {
            "reasoning"
        };
        assert!(body["messages"][1].get(other_field).is_none());
        assert_eq!(body["messages"][1]["tool_calls"][0]["id"], "native-call");
        assert_eq!(
            body["messages"][1]["tool_calls"][0]["function"]["arguments"],
            "{\"q\":1}"
        );
        assert_eq!(body["messages"][2]["tool_call_id"], "native-call");
        assert!(body.get("prompt_cache_key").is_none());
    }
}
