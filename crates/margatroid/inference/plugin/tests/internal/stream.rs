use super::*;
use crate::test_runtime::TestApp;

fn inference_app() -> TestApp {
    let mut update = sekaio::Schedule::new(sekaio_runtime_core::Update);
    update.add_system(crate::inference_system);
    TestApp::new(vec![update])
}

use lua_runtime_core::DriverLuaVm;
#[path = "tool_contract.rs"]
mod tool_contract;
use inference_core::{InferenceMessage, InferenceParameters};
use serde_json::Value;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::{oneshot, Notify};

fn detached_world_sender() -> std::sync::Weak<sekaio_runtime_core::RuntimeEventSender> {
    std::sync::Weak::new()
}

async fn http_server() -> (String, mpsc::Sender<String>, tokio::task::JoinHandle<()>) {
    let (url, sender, task, _) = http_server_with_request().await;
    (url, sender, task)
}

async fn http_server_with_request() -> (
    String,
    mpsc::Sender<String>,
    tokio::task::JoinHandle<()>,
    oneshot::Receiver<Value>,
) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let (sender, mut receiver) = mpsc::channel::<String>(8);
    let (captured, request_body) = oneshot::channel();
    let task = tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.unwrap();
        let mut request = Vec::new();
        let mut byte = [0];
        while !request.ends_with(b"\r\n\r\n") {
            if stream.read_exact(&mut byte).await.is_err() {
                return;
            }
            request.push(byte[0]);
        }
        let header = String::from_utf8_lossy(&request).to_ascii_lowercase();
        let length = header
            .lines()
            .find_map(|line| {
                line.strip_prefix("content-length:")
                    .and_then(|value| value.trim().parse::<usize>().ok())
            })
            .unwrap_or(0);
        let mut body = vec![0; length];
        if stream.read_exact(&mut body).await.is_err() {
            return;
        }
        let _ = captured.send(serde_json::from_slice(&body).unwrap());
        if stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n").await.is_err() { return; }
        while let Some(chunk) = receiver.recv().await {
            let frame = format!("{:x}\r\n{}\r\n", chunk.len(), chunk);
            if stream.write_all(frame.as_bytes()).await.is_err() {
                return;
            }
        }
        let _ = stream.write_all(b"0\r\n\r\n").await;
    });
    (url, sender, task, request_body)
}

fn chat(text: &str) -> String {
    format!(
        "data: {}\n\n",
        json!({"choices":[{"index":0,"delta":{"content":text},"finish_reason":null}]})
    )
}

fn route(url: String) -> ModelRoute {
    ModelRoute {
        model: "model".into(),
        provider: "openai".into(),
        api_type: "chat_completions".into(),
        base_url: url,
        api_key: "test".into(),
        provider_config: None,
        context_window_tokens: 1000,
        thinking: None,
        reasoning_effort: None,
    }
}

fn request() -> InferenceRequest {
    let mut world = World::new();
    InferenceRequest {
        id: "request".into(),
        agent: world.spawn(),
        turn: Some("turn".into()),
        tag: None,
        messages: vec![inference_core::InferenceMessage::User {
            content: "hello".into(),
            images: vec![],

            extension: None,
        }],
        config: InferenceParameters {
            model: "route".into(),
            temperature: None,
            max_output_tokens: Some(100),
            top_p: None,
            stop: vec![],
        },
        cancel: CancellationToken::new(),
        reply: Arc::new(Mutex::new(None)),
    }
}

fn delivery() -> StreamDelivery {
    StreamDelivery {
        diagnostic_storage: None,
        id: "request".into(),
        agent: "agent:test/agent:dev".into(),
        turn: Some("turn".into()),
        tag: None,
        clients: client_core::Clients::default(),
        source_alive: Arc::new(std::sync::atomic::AtomicBool::new(true)),
    }
}

#[tokio::test]
async fn real_http_backlog_is_discarded_without_entering_a_frozen_gate() {
    let (url, sender, server) = http_server().await;
    let input = DomainRequest {
        session_identity: "stable-test-session".into(),
        messages: request().messages,
        tools: vec![],
        config: request().config,

        session_extension: None,
    };
    let outbound = build_request(input, &route(url)).unwrap();
    let cancel = CancellationToken::new();
    let (fragments, receiver) = mpsc::channel(2);
    let probe = fragments.clone();
    let worker = tokio::spawn(read_provider(
        reqwest::Client::new(),
        outbound,
        cancel.clone(),
        fragments,
    ));
    sender
        .send((0..64).map(|_| chat("not-accepted")).collect())
        .await
        .unwrap();
    tokio::time::timeout(Duration::from_secs(2), async {
        while probe.capacity() != 0 {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    let gate = Arc::new(Mutex::new(StreamGate::default()));
    gate.lock().unwrap().close();
    cancel.cancel();
    drop(probe);
    assert_eq!(
        receive_stream(gate.clone(), cancel, &mut delivery(), receiver)
            .await
            .unwrap_err()
            .kind,
        Kind::Cancelled
    );
    let _ = worker.await.unwrap();
    assert!(gate.lock().unwrap().accumulator.content.is_empty());
    assert_eq!(gate.lock().unwrap().sequence, 0);
    drop(sender);
    server.await.unwrap();
}

#[tokio::test]
async fn handle_cancel_preserves_shared_source_terminal_full_and_waits_for_real_worker_join() {
    let (url, sender, server) = http_server().await;
    let mut request = request();
    request.tag = Some(json!({"token":"cancel-token","compact":{}}));
    let cancel = request.cancel.clone();
    let gate = Arc::new(Mutex::new(StreamGate::default()));
    let (reply, mut received) = oneshot::channel();
    let entered = Arc::new(Notify::new());
    let release = Arc::new(Notify::new());
    let (mut delivery, mut frames) = captured_delivery();
    delivery.turn = Some("turn".into());
    delivery.tag = request.tag.clone();
    let source_alive = delivery.source_alive.clone();
    let context = InferenceContext {
        request,
        reply: Some(reply),
        http_request: Some(outbound_to(url)),
        model_config: None,
        tools: vec![],
        deadline: tokio::time::Instant::now() + Duration::from_secs(180),
        client: reqwest::Client::new(),
        gate: gate.clone(),
        delivery,
        cleanup_gate: Some((entered.clone(), release.clone())),

        session_extension: None,
        session_identity: "stable-test-session".into(),
        session_source: Some(SessionSource::from_route(&route(
            "http://example.invalid/v1".into(),
        ))),
        agent_instance: String::new(),
        world: detached_world_sender(),
    };
    let task = tokio::spawn(supervise_inference(context));
    let frozen = gate.clone();
    let handle = InferenceHandle {
        request_id: "request".into(),
        turn: Some("turn".into()),
        cancel,
        stop_stream: Arc::new(move || frozen.lock().unwrap().close()),
        task: Arc::new(inference_core::InferenceTaskState::default()),
        source_alive: source_alive.clone(),
    };
    handle.attach_task(task).unwrap();
    sender.send(chat("accepted")).await.unwrap();
    tokio::time::timeout(Duration::from_secs(2), async {
        while gate.lock().unwrap().accumulator.content != "accepted" {
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
    })
    .await
    .unwrap();
    handle.cancel();
    assert!(
        source_alive.load(std::sync::atomic::Ordering::Acquire),
        "ordinary cancellation must retain terminal delivery"
    );
    assert!(gate.lock().unwrap().closed);
    tokio::time::timeout(Duration::from_secs(2), entered.notified())
        .await
        .unwrap();
    assert!(matches!(
        received.try_recv(),
        Err(oneshot::error::TryRecvError::Empty)
    ));
    let _ = sender.send(chat("must-not-appear")).await;
    assert_eq!(gate.lock().unwrap().accumulator.content, "accepted");
    release.notify_one();
    tokio::time::timeout(Duration::from_secs(2), handle.wait_finished())
        .await
        .unwrap()
        .unwrap();
    let response = received.await.unwrap().unwrap();
    assert_eq!(response.stop_reason, InferenceStopReason::Completed);
    assert_eq!(response.content.as_deref(), Some("accepted"));
    assert!(response.tool_calls.is_empty());

    assert_eq!(response.usage, None);
    let mut sent = Vec::new();
    while let Ok(frame) = frames.try_recv() {
        sent.push(frame_json(frame));
    }
    assert_eq!(sent.len(), 2);
    assert!(sent
        .iter()
        .all(|frame| frame["tag"] == json!({"token":"cancel-token","compact":{}})));
    assert_eq!(sent[0]["type"], "agent.message.chunk.sync");
    assert_eq!(sent[0]["content"], "accepted");
    assert_eq!(sent[0]["reasoning"], "");
    assert_eq!(sent[1]["type"], "agent.message.full.sync");
    assert_eq!(sent[1]["message"]["content"], "accepted");
    assert_eq!(sent[1]["message"]["stop_reason"], "completed");
    assert!(sent[1].get("history_sequence").is_none());
    assert!(sent[1]["message"].get("sequence").is_none());
    assert!(sent[1].get("error").is_none());
    assert!(!sent
        .iter()
        .any(|v| v.to_string().contains("must-not-appear")));
    drop(sender);
    server.await.unwrap();
}

#[tokio::test]
async fn provider_error_replies_before_stalled_cleanup_and_retains_active_handle() {
    let (url, sender, server) = http_server().await;
    let input = request();
    let cancel = input.cancel.clone();
    let gate = Arc::new(Mutex::new(StreamGate::default()));
    let frozen = gate.clone();
    let (reply, received) = oneshot::channel();
    let entered = Arc::new(Notify::new());
    let release = Arc::new(Notify::new());
    let (delivery, mut frames) = captured_delivery();
    let task = tokio::spawn(supervise_inference(InferenceContext {
        request: input,
        reply: Some(reply),
        http_request: Some(outbound_to(url)),
        model_config: None,
        tools: vec![],
        deadline: tokio::time::Instant::now() + Duration::from_secs(180),
        client: reqwest::Client::new(),
        gate: gate.clone(),
        delivery,
        cleanup_gate: Some((entered.clone(), release.clone())),

        session_extension: None,
        session_identity: "stable-test-session".into(),
        session_source: Some(SessionSource::from_route(&route(
            "http://example.invalid/v1".into(),
        ))),
        agent_instance: String::new(),
        world: detached_world_sender(),
    }));
    let handle = InferenceHandle {
        request_id: "request".into(),
        turn: Some("turn".into()),
        cancel,
        stop_stream: Arc::new(move || frozen.lock().unwrap().close()),
        task: Arc::new(inference_core::InferenceTaskState::default()),
        source_alive: Arc::new(std::sync::atomic::AtomicBool::new(true)),
    };
    handle.attach_task(task).unwrap();
    sender.send(chat("partial")).await.unwrap();
    let chunk = tokio::time::timeout(Duration::from_secs(1), frames.recv())
        .await
        .unwrap()
        .unwrap();
    let chunk = frame_json(chunk);
    assert_eq!(chunk["type"], "agent.message.chunk.sync");
    assert_eq!(chunk["content"], "partial");
    sender.send("data: invalid-json\n\n".into()).await.unwrap();
    tokio::time::timeout(Duration::from_secs(1), entered.notified())
        .await
        .unwrap();
    let failed = tokio::time::timeout(Duration::from_secs(1), received)
        .await
        .unwrap()
        .unwrap()
        .unwrap_err();
    assert_eq!(failed.kind, Kind::ResponseInvalid);
    assert!(frames.try_recv().is_err());
    assert!(
        tokio::time::timeout(Duration::from_secs(4), frames.recv())
            .await
            .is_err(),
        "failed generation must not emit a terminal frame during cleanup"
    );
    assert!(gate.lock().unwrap().closed);
    assert!(
        !handle.is_finished(),
        "reply must retain actual cleanup supervision"
    );
    let mut world = World::new();
    let entity = world.spawn();
    world.insert_component(
        entity,
        agent_core::Agent::new(entity, entity, "driver-task".into(), std::env::temp_dir()),
    );
    use agent_core::WorldAgentExt;
    world.agent_ready(entity).unwrap();
    world.agent_set_turn(entity, Some("turn".into())).unwrap();
    world.insert_component(
        entity,
        ActiveInference {
            current: Some(handle),
        },
    );
    let mut next = request();
    next.agent = entity;
    let (reply, rejected) = oneshot::channel();
    next.reply = Arc::new(Mutex::new(Some(reply)));
    handle_inference(&mut world, next);
    assert_eq!(
        rejected.await.unwrap().unwrap_err().kind,
        Kind::InferenceBusy
    );
    let handle = world
        .get_component_mut::<ActiveInference>(entity)
        .unwrap()
        .current
        .take()
        .unwrap();
    assert!(!handle.is_finished());
    release.notify_one();
    tokio::time::timeout(Duration::from_secs(1), handle.wait_finished())
        .await
        .unwrap()
        .unwrap();
    assert!(frames.try_recv().is_err());
    drop(sender);
    server.await.unwrap();
}

#[tokio::test]
async fn cancellation_cleanup_budget_replies_error_and_keeps_real_join_active() {
    let (url, sender, server) = http_server().await;
    let input = request();
    let cancel = input.cancel.clone();
    let gate = Arc::new(Mutex::new(StreamGate::default()));
    let frozen = gate.clone();
    let (reply, received) = oneshot::channel();
    let entered = Arc::new(Notify::new());
    let release = Arc::new(Notify::new());
    let task = tokio::spawn(supervise_inference(InferenceContext {
        request: input,
        reply: Some(reply),
        http_request: Some(outbound_to(url)),
        model_config: None,
        tools: vec![],
        deadline: tokio::time::Instant::now() + Duration::from_secs(180),
        client: reqwest::Client::new(),
        gate: gate.clone(),
        delivery: delivery(),
        cleanup_gate: Some((entered.clone(), release.clone())),

        session_extension: None,
        session_identity: "stable-test-session".into(),
        session_source: Some(SessionSource::from_route(&route(
            "http://example.invalid/v1".into(),
        ))),
        agent_instance: String::new(),
        world: detached_world_sender(),
    }));
    let handle = InferenceHandle {
        request_id: "request".into(),
        turn: Some("turn".into()),
        cancel,
        stop_stream: Arc::new(move || frozen.lock().unwrap().close()),
        task: Arc::new(inference_core::InferenceTaskState::default()),
        source_alive: Arc::new(std::sync::atomic::AtomicBool::new(true)),
    };
    handle.attach_task(task).unwrap();
    sender.send(chat("accepted")).await.unwrap();
    tokio::time::timeout(Duration::from_secs(1), async {
        while gate.lock().unwrap().accumulator.content != "accepted" {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    handle.cancel();
    tokio::time::timeout(Duration::from_secs(1), entered.notified())
        .await
        .unwrap();
    let failed = tokio::time::timeout(Duration::from_secs(4), received)
        .await
        .unwrap()
        .unwrap()
        .unwrap_err();
    assert_eq!(failed.kind, Kind::CleanupFailed);
    assert!(
        !handle.is_finished(),
        "cleanup timeout must not pretend the worker joined"
    );
    assert!(gate.lock().unwrap().closed);
    release.notify_one();
    tokio::time::timeout(Duration::from_secs(1), handle.wait_finished())
        .await
        .unwrap()
        .unwrap();
    drop(sender);
    server.await.unwrap();
}

#[tokio::test]
async fn real_cleanup_wakes_matching_driver_only_after_supervisor_finishes() {
    use agent_core::AgentWakeSlot;

    let mut app = inference_app();
    let agent = app.world_mut().spawn();
    let component =
        agent_core::Agent::new(agent, agent, "driver-task".into(), std::env::temp_dir());
    let instance = component.instance().to_owned();
    let wake = component.wake_slot();
    app.world_mut().insert_component(agent, component);
    let cleanup = InferenceCleanupFinished {
        agent,
        request_id: "request".into(),
        source: Arc::new(std::sync::atomic::AtomicBool::new(true)),
        instance: instance.clone(),
    };
    let (url, sender, server) = http_server().await;
    let mut input = request();
    input.agent = agent;
    let cancel = input.cancel.clone();
    let (reply, received) = oneshot::channel();
    let entered = Arc::new(Notify::new());
    let release = Arc::new(Notify::new());
    let task = tokio::spawn(supervise_inference(InferenceContext {
        request: input,
        reply: Some(reply),
        http_request: Some(outbound_to(url)),
        model_config: None,
        tools: vec![],
        deadline: tokio::time::Instant::now() + Duration::from_secs(180),
        client: reqwest::Client::new(),
        gate: Arc::new(Mutex::new(StreamGate::default())),
        delivery: delivery(),
        cleanup_gate: Some((entered.clone(), release.clone())),

        session_extension: None,
        session_identity: "stable-test-session".into(),
        session_source: Some(SessionSource::from_route(&route(
            "http://example.invalid/v1".into(),
        ))),
        agent_instance: String::new(),
        world: detached_world_sender(),
    }));
    app.world_mut().insert_component(
        agent,
        ActiveInference {
            current: Some(attach_handle(
                InferenceHandle {
                    request_id: "request".into(),
                    turn: Some("turn".into()),
                    cancel,
                    stop_stream: Arc::new(|| {}),
                    task: Arc::new(inference_core::InferenceTaskState::default()),
                    source_alive: cleanup.source.clone(),
                },
                task,
            )),
        },
    );
    let current = app.world().get_component::<ActiveInference>(agent).unwrap();
    let notified = tokio::spawn(notify_cleanup(
        current.current.clone().unwrap(),
        app.world().event_sender(),
        cleanup.clone(),
    ));
    sender.send("data: invalid-json\n\n".into()).await.unwrap();
    tokio::time::timeout(Duration::from_secs(1), entered.notified())
        .await
        .unwrap();
    assert_eq!(
        tokio::time::timeout(Duration::from_secs(1), received)
            .await
            .unwrap()
            .unwrap()
            .unwrap_err()
            .kind,
        Kind::ResponseInvalid
    );
    assert_eq!(app.world().event_snapshot().pending_event_count, 0);
    let mut waiting = Box::pin(AgentWakeSlot::wait(wake.clone()));
    assert!(waiting.as_mut().now_or_never().is_none());

    // The actual supervisor must not emit its completion event while cleanup
    // remains blocked, even though the inference error has already replied.
    app.tick();
    assert!(waiting.as_mut().now_or_never().is_none());
    assert!(!app
        .world()
        .get_component::<ActiveInference>(agent)
        .unwrap()
        .current
        .as_ref()
        .unwrap()
        .is_finished());
    release.notify_one();
    tokio::time::timeout(Duration::from_secs(1), async {
        while !app
            .world()
            .get_component::<ActiveInference>(agent)
            .unwrap()
            .current
            .as_ref()
            .unwrap()
            .is_finished()
        {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    notified.await.unwrap();
    app.tick();
    tokio::time::timeout(Duration::from_secs(1), &mut waiting)
        .await
        .unwrap()
        .unwrap();
    assert!(
        app.world()
            .get_component::<ActiveInference>(agent)
            .unwrap()
            .current
            .is_some(),
        "wake must retain the handle for finish_turn"
    );

    // Stale request and VM notifications must not wake the current Driver.
    app.tick();
    let mut stale_request = cleanup.clone();
    stale_request.request_id = "old-request".into();
    let mut stale_instance = cleanup.clone();
    stale_instance.source = Arc::new(std::sync::atomic::AtomicBool::new(false));
    app.world().send_event(stale_request);
    app.world().send_event(stale_instance);
    app.tick();
    let mut next_wait = Box::pin(AgentWakeSlot::wait(wake));
    assert!(next_wait.as_mut().now_or_never().is_none());
    app.world().send_event(cleanup);
    app.tick();
    tokio::time::timeout(Duration::from_secs(1), &mut next_wait)
        .await
        .unwrap()
        .unwrap();
    drop(sender);
    server.await.unwrap();
}

#[tokio::test]
async fn cleanup_waits_async_for_actual_handle_without_self_rescheduling_events() {
    use agent_core::AgentWakeSlot;

    let mut app = inference_app();
    let http = HttpRuntime::new(app.world());
    app.world_mut().insert_resource(http);
    let agent = app.world_mut().spawn();
    let component =
        agent_core::Agent::new(agent, agent, "driver-task".into(), std::env::temp_dir());
    let instance = component.instance().to_owned();
    let wake = component.wake_slot();
    app.world_mut().insert_component(agent, component);
    let (release, joined) = oneshot::channel();
    let task = tokio::spawn(async move {
        let _ = joined.await;
    });
    app.world_mut().insert_component(
        agent,
        ActiveInference {
            current: Some(attach_handle(
                InferenceHandle {
                    request_id: "request".into(),
                    turn: Some("turn".into()),
                    cancel: CancellationToken::new(),
                    stop_stream: Arc::new(|| {}),
                    task: Arc::new(inference_core::InferenceTaskState::default()),
                    source_alive: Arc::new(std::sync::atomic::AtomicBool::new(true)),
                },
                task,
            )),
        },
    );
    let cleanup = InferenceCleanupFinished {
        agent,
        request_id: "request".into(),
        source: app
            .world()
            .get_component::<ActiveInference>(agent)
            .unwrap()
            .current
            .as_ref()
            .unwrap()
            .source_lease(),
        instance: instance.clone(),
    };
    let current = app.world().get_component::<ActiveInference>(agent).unwrap();
    app.world()
        .get_resource::<AsyncRuntimeHandle>()
        .unwrap()
        .spawn(notify_cleanup(
            current.current.clone().unwrap(),
            app.world().event_sender(),
            cleanup,
        ))
        .unwrap();
    app.begin_drain();
    let mut waiting = Box::pin(AgentWakeSlot::wait(wake));
    assert!(waiting.as_mut().now_or_never().is_none());
    app.tick();
    assert!(waiting.as_mut().now_or_never().is_none());
    // While the worker is blocked, cleanup must wait asynchronously rather than
    // creating another cleanup event on each update.
    for _ in 0..3 {
        tokio::task::yield_now().await;
        app.tick();
        assert!(waiting.as_mut().now_or_never().is_none());
        assert_eq!(app.world().event_snapshot().pending_event_count, 0);
    }
    release.send(()).unwrap();
    tokio::time::timeout(Duration::from_secs(1), async {
        while !app
            .world()
            .get_component::<ActiveInference>(agent)
            .unwrap()
            .current
            .as_ref()
            .unwrap()
            .is_finished()
        {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    // Actual join and enqueueing the completion event are separate steps.
    tokio::time::timeout(Duration::from_secs(1), async {
        loop {
            app.tick();
            if let Some(result) = waiting.as_mut().now_or_never() {
                result.unwrap();
                break;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    app.tick();
    assert_eq!(app.world().event_snapshot().pending_event_count, 0);
}

#[test]
fn chat_requires_finish_reason_and_done_and_rejects_data_after_terminal() {
    let terminal = format!(
        "data: {}\n\ndata: [DONE]\n\n",
        json!({"choices":[{"delta":{},"finish_reason":"stop"}]})
    );
    for trace in [chat("text"), format!("{}data: [DONE]\n\n", chat("text"))] {
        let mut decoder = FormatDecoder::new(ApiFormat::ChatCompletions);
        let result = decoder
            .push(trace.as_bytes())
            .and_then(|_| decoder.finish());
        assert_eq!(result.err().unwrap().kind, Kind::ResponseIncomplete);
    }
    let mut decoder = FormatDecoder::new(ApiFormat::ChatCompletions);
    decoder
        .push(format!("{}{}", chat("text"), terminal).as_bytes())
        .unwrap();
    assert_eq!(
        decoder.push(chat("late").as_bytes()).err().unwrap().kind,
        Kind::ResponseInvalid
    );
}

#[test]
fn responses_completion_cannot_replace_the_streamed_text() {
    let events = [
        json!({"type":"response.created"}),
        json!({"type":"response.output_item.added","output_index":0,"item":{"type":"message","content":[]}}),
        json!({"type":"response.output_text.delta","output_index":0,"delta":"accepted"}),
        json!({"type":"response.output_item.done","output_index":0,"item":{"type":"message","content":[{"type":"output_text","text":"different"}]}}),
    ];
    let mut decoder = FormatDecoder::new(ApiFormat::Responses);
    for event in &events[..3] {
        decoder
            .push(format!("data: {event}\n\n").as_bytes())
            .unwrap();
    }
    assert_eq!(
        decoder
            .push(format!("data: {}\n\n", events[3]).as_bytes())
            .err()
            .unwrap()
            .kind,
        Kind::ResponseInvalid
    );
}

fn decode_events(format: ApiFormat, events: &[Value]) -> Result<InferenceResponse, InferenceError> {
    let trace = events
        .iter()
        .map(|event| {
            format!(
                "event: {}\ndata: {event}\n\n",
                event["type"].as_str().unwrap()
            )
        })
        .collect::<String>();
    let mut decoder = FormatDecoder::new(format);
    let mut accumulator = ResponseAccumulator::default();
    for byte in trace.as_bytes() {
        for fragment in decoder.push(&[*byte])? {
            accumulator.accept(fragment)?;
        }
    }
    for fragment in decoder.finish()? {
        accumulator.accept(fragment)?;
    }
    accumulator.response()
}

fn native_input(
    messages: Vec<inference_core::InferenceMessage>,
    selected: &ModelRoute,
) -> DomainRequest {
    let mut config = request().config;
    config.model = selected.model.clone();
    DomainRequest {
        session_identity: "stable-test-session".into(),
        messages,
        tools: vec![],
        config,
        session_extension: None,
    }
}

fn decode_native(selected: &ModelRoute, events: &[Value]) -> InferenceResponse {
    let mut decoder = build_request(native_input(request().messages, selected), selected)
        .unwrap()
        .decoder;
    let mut accumulator = ResponseAccumulator::default();
    let trace = events
        .iter()
        .map(|event| {
            format!(
                "event: {}\ndata: {event}\n\n",
                event["type"].as_str().unwrap()
            )
        })
        .collect::<String>();
    for byte in trace.bytes() {
        for fragment in decoder.push(&[byte]).unwrap() {
            accumulator.accept(fragment).unwrap();
        }
    }
    for fragment in decoder.finish().unwrap() {
        accumulator.accept(fragment).unwrap();
    }
    accumulator.response().unwrap()
}

fn native_assistant(response: InferenceResponse) -> inference_core::InferenceMessage {
    inference_core::InferenceMessage::Assistant {
        reasoning: response.reasoning,
        content: response.content,
        tool_calls: response.tool_calls,
        extension: response.extension,
    }
}

fn native_tool_result() -> InferenceMessage {
    InferenceMessage::Tool {
        call_id: "call-id".into(),
        content: "tool result".into(),
        images: vec![],
        failed: false,
        extension: None,
    }
}

fn decode_native_chat(
    selected: &ModelRoute,
    deltas: &[Value],
) -> Result<InferenceResponse, InferenceError> {
    let mut decoder = build_request(native_input(request().messages, selected), selected)?.decoder;
    let mut trace = deltas
        .iter()
        .map(|delta| {
            format!(
                "data: {}\n\n",
                json!({"choices":[{"index":0,"delta":delta,"finish_reason":null}]})
            )
        })
        .collect::<String>();
    trace.push_str(&format!(
        "data: {}\n\ndata: [DONE]\n\n",
        json!({"choices":[{"index":0,"delta":{},"finish_reason":"tool_calls"}]})
    ));
    let mut accumulator = ResponseAccumulator::default();
    for byte in trace.bytes() {
        for fragment in decoder.push(&[byte])? {
            accumulator.accept(fragment)?;
        }
    }
    for fragment in decoder.finish()? {
        accumulator.accept(fragment)?;
    }
    accumulator.response()
}

#[test]
fn native_chat_details_and_opaque_sse_preserve_exact_payload_without_duplicate_reasoning() {
    let mut selected = route("http://example.invalid/v1".into());
    selected.provider = "openrouter".into();
    let deltas = vec![
        json!({"reasoning":"visible-thoughtvisible-summary","reasoning_opaque":"opaque-copilot","reasoning_details":[
            {"type":"reasoning.text","id":"text-id","index":0,"format":"vendor-v1","text":"visible-thought"},
            {"type":"reasoning.text","index":0,"signature":"signed-detail"},
            {"type":"reasoning.summary","id":"summary-id","index":1,"summary":"visible-summary"},
            {"type":"reasoning.encrypted","id":"cipher-id","index":2,"data":"encrypted-detail"}
        ]}),
        json!({"content":"answer","tool_calls":[{"index":0,"id":"call-id","function":{"name":"lookup","arguments":"{\"q\":"}}]}),
        json!({"tool_calls":[{"index":0,"function":{"arguments":"1}"}}]}),
    ];
    let response = decode_native_chat(&selected, &deltas).unwrap();
    assert_eq!(
        response.reasoning.as_deref(),
        Some("visible-thoughtvisible-summary")
    );
    let extension = serde_json::to_string(&response.extension).unwrap();
    assert!(!extension.contains("visible-thought"));
    assert!(!extension.contains("visible-summary"));
    assert!(extension.contains("encrypted-detail"));
    let messages = vec![
        request().messages.remove(0),
        native_assistant(response),
        native_tool_result(),
    ];
    let body: Value = serde_json::from_slice(
        &build_request(native_input(messages.clone(), &selected), &selected)
            .unwrap()
            .body,
    )
    .unwrap();
    let assistant = &body["messages"][1];
    assert_eq!(
        assistant["reasoning_details"],
        json!([
            {"type":"reasoning.text","id":"text-id","index":0,"format":"vendor-v1","text":"visible-thought","signature":"signed-detail"},
            {"type":"reasoning.summary","id":"summary-id","index":1,"summary":"visible-summary"},
            {"type":"reasoning.encrypted","id":"cipher-id","index":2,"data":"encrypted-detail"}
        ])
    );
    assert_eq!(assistant["reasoning_opaque"], "opaque-copilot");
    assert_eq!(assistant["reasoning"], "visible-thoughtvisible-summary");
    assert!(assistant.get("reasoning_content").is_none());
    assert_eq!(assistant["tool_calls"][0]["id"], "call-id");
    assert_eq!(body["messages"][2]["tool_call_id"], "call-id");
    for mutation in [
        "prefix",
        "content",
        "reasoning",
        "tool",
        "provider",
        "model",
        "key",
        "url",
    ] {
        let mut changed = messages.clone();
        let mut target = selected.clone();
        match mutation {
            "prefix" => {
                if let InferenceMessage::User { content, .. } = &mut changed[0] {
                    *content = "changed context".into();
                }
            }
            "content" => {
                if let InferenceMessage::Assistant { content, .. } = &mut changed[1] {
                    *content = Some("edited answer".into());
                }
            }
            "reasoning" => {
                if let InferenceMessage::Assistant { reasoning, .. } = &mut changed[1] {
                    *reasoning = Some("edited thought".into());
                }
            }
            "tool" => {
                if let InferenceMessage::Assistant { tool_calls, .. } = &mut changed[1] {
                    tool_calls[0].arguments = json!({"q":2});
                }
            }
            "provider" => target.provider = "deepseek".into(),
            "model" => target.model = "another-model".into(),
            "key" => target.api_key = "another-account".into(),
            "url" => target.base_url = "http://another.invalid/v1".into(),
            _ => unreachable!(),
        }
        let body: Value = serde_json::from_slice(
            &build_request(native_input(changed, &target), &target)
                .unwrap()
                .body,
        )
        .unwrap();
        let assistant = &body["messages"][1];
        assert!(
            assistant.get("reasoning_details").is_none(),
            "{mutation}: {body}"
        );
        assert!(
            assistant.get("reasoning_opaque").is_none(),
            "{mutation}: {body}"
        );
        assert_eq!(assistant["tool_calls"][0]["id"], "call-id");
        assert_eq!(body["messages"][2]["tool_call_id"], "call-id");
        assert_eq!(
            assistant["content"],
            if mutation == "content" {
                "edited answer"
            } else {
                "answer"
            }
        );
    }
    let error = decode_native_chat(
        &selected,
        &[json!({"reasoning_details":[{"type":"reasoning.unknown","data":"unsupported"}]})],
    )
    .unwrap_err();
    assert_eq!(error.kind, Kind::ResponseIncomplete);
}

#[test]
fn native_chat_reasoning_details_deduplicate_before_after_and_with_plain_deltas() {
    let mut selected = route("http://example.invalid/v1".into());
    selected.provider = "openrouter".into();
    let raw = json!({"reasoning":"unique-reasoning"});
    let detail = json!({"reasoning_details":[{"type":"reasoning.text","text":"unique-reasoning","signature":"opaque-signature"}]});
    for mut deltas in [
        vec![raw.clone(), detail.clone()],
        vec![detail.clone(), raw.clone()],
        vec![
            json!({"reasoning":"unique-reasoning","reasoning_details":[{"type":"reasoning.text","text":"unique-reasoning","signature":"opaque-signature"}]}),
        ],
        vec![detail],
    ] {
        deltas.push(json!({"content":"answer","tool_calls":[{"index":0,"id":"call-id","function":{"name":"lookup","arguments":"{}"}}]}));
        let response = decode_native_chat(&selected, &deltas).unwrap();
        assert_eq!(response.reasoning.as_deref(), Some("unique-reasoning"));
        let extension = serde_json::to_string(&response.extension).unwrap();
        assert!(!extension.contains("unique-reasoning"));
        assert!(!extension.contains("_text"));
        let messages = vec![
            request().messages.remove(0),
            native_assistant(response),
            native_tool_result(),
        ];
        let body: Value = serde_json::from_slice(
            &build_request(native_input(messages, &selected), &selected)
                .unwrap()
                .body,
        )
        .unwrap();
        assert_eq!(
            body["messages"][1]["reasoning_details"],
            json!([{"type":"reasoning.text","text":"unique-reasoning","signature":"opaque-signature"}])
        );
    }
    for malformed in [
        json!({"reasoning":17}),
        json!({"reasoning_content":17}),
        json!({"reasoning_opaque":{}}),
        json!({"reasoning_details":{}}),
        json!({"reasoning_details":[{"type":"reasoning.text","text":17}]}),
        json!({"reasoning_details":[{"type":"reasoning.text","text":"t","signature":17}]}),
        json!({"reasoning_details":[{"type":"reasoning.summary"}]}),
        json!({"reasoning_details":[{"type":"reasoning.encrypted","data":17}]}),
        json!({"reasoning_details":[{"type":"reasoning.text","text":"t","index":-1}]}),
    ] {
        assert_eq!(
            decode_native_chat(&selected, std::slice::from_ref(&malformed))
                .unwrap_err()
                .kind,
            Kind::ResponseInvalid,
            "{malformed}"
        );
    }
}

#[test]
fn native_responses_multipart_summary_reasoning_text_and_refusal_keep_separate_layouts() {
    let mut selected = route("http://example.invalid/v1".into());
    selected.api_type = "responses".into();
    let reason = json!({"type":"reasoning","id":"reason-parts","encrypted_content":"opaque-parts","summary":[{"type":"summary_text","text":"summary-a"},{"type":"summary_text","text":"summary-b"}],"content":[{"type":"reasoning_text","text":"reasoning-c"}]});
    let message = json!({"type":"message","id":"message-parts","phase":"final_answer","role":"assistant","status":"completed","content":[{"type":"output_text","text":"answer-a","annotations":[]},{"type":"refusal","refusal":"refusal-b"},{"type":"output_text","text":"answer-c","annotations":[]}]});
    let events = vec![
        json!({"type":"response.created"}),
        json!({"type":"response.output_item.added","output_index":0,"item":{"type":"reasoning","id":"reason-parts","summary":[]}}),
        json!({"type":"response.reasoning_summary_text.delta","output_index":0,"summary_index":0,"delta":"summary-a"}),
        json!({"type":"response.reasoning_summary_text.delta","output_index":0,"summary_index":1,"delta":"summary-b"}),
        json!({"type":"response.reasoning_text.delta","output_index":0,"content_index":0,"delta":"reasoning-c"}),
        json!({"type":"response.output_item.done","output_index":0,"item":reason}),
        json!({"type":"response.output_item.added","output_index":1,"item":{"type":"message","id":"message-parts","content":[]}}),
        json!({"type":"response.output_text.delta","output_index":1,"content_index":0,"delta":"answer-a"}),
        json!({"type":"response.refusal.delta","output_index":1,"content_index":1,"delta":"refusal-b"}),
        json!({"type":"response.output_text.delta","output_index":1,"content_index":2,"delta":"answer-c"}),
        json!({"type":"response.output_item.done","output_index":1,"item":message}),
        json!({"type":"response.completed","response":{"status":"completed"}}),
    ];
    let response = decode_native(&selected, &events);
    assert_eq!(
        response.reasoning.as_deref(),
        Some("summary-asummary-breasoning-c")
    );
    assert_eq!(
        response.content.as_deref(),
        Some("answer-arefusal-banswer-c")
    );
    let messages = vec![request().messages.remove(0), native_assistant(response)];
    let body: Value = serde_json::from_slice(
        &build_request(native_input(messages, &selected), &selected)
            .unwrap()
            .body,
    )
    .unwrap();
    assert_eq!(body["input"][1], reason);
    assert_eq!(body["input"][2], message);
    for (field, malformed) in [
        ("id", json!(17)),
        ("phase", json!(17)),
        ("status", json!(false)),
        ("encrypted_content", json!({})),
    ] {
        let mut item = json!({"type":"reasoning","id":"reason-parts","summary":[]});
        item[field] = malformed;
        let trace = [
            json!({"type":"response.created"}),
            json!({"type":"response.output_item.added","output_index":0,"item":item}),
        ];
        let decoder = build_request(native_input(request().messages, &selected), &selected)
            .unwrap()
            .decoder;
        assert_eq!(
            decode_provider_events(decoder, &trace).unwrap_err().kind,
            Kind::ResponseInvalid,
            "{field}"
        );
    }
}

#[test]
fn native_responses_sse_roundtrip_preserves_item_order_ids_phase_and_tool_association() {
    let mut selected = route("http://example.invalid/v1".into());
    selected.api_type = "responses".into();
    let events = vec![
        json!({"type":"response.created"}),
        json!({"type":"response.output_item.added","output_index":0,"item":{"type":"message","id":"prefix-id","phase":"commentary","content":[]}}),
        json!({"type":"response.output_text.delta","output_index":0,"delta":"前缀"}),
        json!({"type":"response.output_item.done","output_index":0,"item":{"type":"message","id":"prefix-id","content":[{"type":"output_text","text":"前缀"}]}}),
        json!({"type":"response.output_item.added","output_index":1,"item":{"type":"reasoning","id":"reason-id","summary":[],"encrypted_content":"opaque-cipher"}}),
        json!({"type":"response.reasoning_summary_text.delta","output_index":1,"delta":"唯一思考"}),
        json!({"type":"response.output_item.done","output_index":1,"item":{"type":"reasoning","id":"reason-id","summary":[{"type":"summary_text","text":"唯一思考"}]}}),
        json!({"type":"response.output_item.added","output_index":2,"item":{"type":"function_call","id":"function-id","call_id":"call-id","name":"lookup","arguments":""}}),
        json!({"type":"response.function_call_arguments.delta","output_index":2,"delta":"{\"q\":1}"}),
        json!({"type":"response.output_item.done","output_index":2,"item":{"type":"function_call","id":"function-id","call_id":"call-id","name":"lookup","arguments":"{\"q\":1}"}}),
        json!({"type":"response.output_item.added","output_index":3,"item":{"type":"message","id":"answer-id","phase":"final_answer","content":[]}}),
        json!({"type":"response.output_text.delta","output_index":3,"delta":"答案"}),
        json!({"type":"response.output_item.done","output_index":3,"item":{"type":"message","id":"answer-id","content":[{"type":"output_text","text":"答案"}]}}),
        json!({"type":"response.completed","response":{"status":"completed"}}),
    ];
    let response = decode_native(&selected, &events);
    assert_eq!(response.content.as_deref(), Some("前缀答案"));
    assert_eq!(response.reasoning.as_deref(), Some("唯一思考"));
    let opaque = serde_json::to_string(&response.extension).unwrap();
    assert!(opaque.contains("opaque-cipher"));
    assert!(!opaque.contains("唯一思考"));
    assert!(!opaque.contains("前缀"));
    let assistant = native_assistant(response);
    let messages = vec![
        request().messages.remove(0),
        assistant.clone(),
        native_tool_result(),
    ];
    let encoded = build_request(native_input(messages.clone(), &selected), &selected).unwrap();
    let body: Value = serde_json::from_slice(&encoded.body).unwrap();
    assert_eq!(
        &body["input"].as_array().unwrap()[1..5],
        &[
            json!({"type":"message","id":"prefix-id","phase":"commentary","role":"assistant","status":"completed","content":[{"type":"output_text","text":"前缀","annotations":[]}]}),
            json!({"type":"reasoning","id":"reason-id","encrypted_content":"opaque-cipher","summary":[{"type":"summary_text","text":"唯一思考"}]}),
            json!({"type":"function_call","id":"function-id","call_id":"call-id","name":"lookup","arguments":"{\"q\":1}"}),
            json!({"type":"message","id":"answer-id","phase":"final_answer","role":"assistant","status":"completed","content":[{"type":"output_text","text":"答案","annotations":[]}]}),
        ]
    );
    for mutation in [
        "prefix",
        "content",
        "reasoning",
        "arguments",
        "model",
        "key",
        "url",
        "provider",
    ] {
        let mut target = selected.clone();
        let mut changed = messages.clone();
        if mutation == "prefix" {
            if let InferenceMessage::User { content, .. } = &mut changed[0] {
                *content = "changed context".into();
            }
        }
        if let inference_core::InferenceMessage::Assistant {
            content,
            reasoning,
            tool_calls,
            ..
        } = &mut changed[1]
        {
            match mutation {
                "content" => *content = Some("edited answer".into()),
                "reasoning" => *reasoning = Some("edited thought".into()),
                "arguments" => tool_calls[0].arguments = json!({"q":2}),
                "model" => target.model = "other-model".into(),
                "key" => target.api_key = "other-key".into(),
                "url" => target.base_url = "http://another.invalid/v1".into(),
                "provider" => target.provider = "deepseek".into(),
                "prefix" => (),
                _ => unreachable!(),
            }
        }
        let body: Value = serde_json::from_slice(
            &build_request(native_input(changed, &target), &target)
                .unwrap()
                .body,
        )
        .unwrap();
        assert!(
            !body.to_string().contains("opaque-cipher"),
            "{mutation}: {body}"
        );
        assert!(body.to_string().contains("call-id"), "{mutation}: {body}");
        assert!(body.to_string().contains(if mutation == "content" {
            "edited answer"
        } else {
            "前缀答案"
        }));
    }
}

#[test]
fn native_messages_sse_roundtrip_preserves_signed_redacted_text_tool_order_and_rejects_unsigned_thinking(
) {
    let mut selected = route("http://example.invalid/v1".into());
    selected.provider = "anthropic".into();
    selected.api_type = "messages".into();
    let events = vec![
        json!({"type":"message_start","message":{"role":"assistant","content":[],"usage":{"input_tokens":2,"output_tokens":0}}}),
        json!({"type":"content_block_start","index":0,"content_block":{"type":"text","text":"visible-prefix"}}),
        json!({"type":"content_block_stop","index":0}),
        json!({"type":"content_block_start","index":1,"content_block":{"type":"thinking","thinking":"独份思考"}}),
        json!({"type":"content_block_delta","index":1,"delta":{"type":"signature_delta","signature":"signed-"}}),
        json!({"type":"content_block_delta","index":1,"delta":{"type":"signature_delta","signature":"opaque"}}),
        json!({"type":"content_block_stop","index":1}),
        json!({"type":"content_block_start","index":2,"content_block":{"type":"redacted_thinking","data":"redacted-opaque"}}),
        json!({"type":"content_block_stop","index":2}),
        json!({"type":"content_block_start","index":3,"content_block":{"type":"tool_use","id":"call-id","name":"lookup","input":{}}}),
        json!({"type":"content_block_delta","index":3,"delta":{"type":"input_json_delta","partial_json":"{\"q\":1}"}}),
        json!({"type":"content_block_stop","index":3}),
        json!({"type":"content_block_start","index":4,"content_block":{"type":"text","text":"suffix"}}),
        json!({"type":"content_block_stop","index":4}),
        json!({"type":"message_delta","delta":{"stop_reason":"tool_use"},"usage":{"output_tokens":4}}),
        json!({"type":"message_stop"}),
    ];
    let response = decode_native(&selected, &events);
    assert_eq!(response.reasoning.as_deref(), Some("独份思考"));
    assert_eq!(response.content.as_deref(), Some("visible-prefixsuffix"));
    let opaque = serde_json::to_string(&response.extension).unwrap();
    assert!(!opaque.contains("独份思考"));
    assert!(!opaque.contains("visible-prefix"));
    let assistant = native_assistant(response);
    let messages = vec![
        request().messages.remove(0),
        assistant,
        native_tool_result(),
    ];
    let body: Value = serde_json::from_slice(
        &build_request(native_input(messages.clone(), &selected), &selected)
            .unwrap()
            .body,
    )
    .unwrap();
    let blocks = body["messages"][1]["content"].as_array().unwrap().clone();
    assert_eq!(
        body["messages"][2]["content"][0]["cache_control"],
        json!({"type":"ephemeral"})
    );
    assert_eq!(
        blocks,
        vec![
            json!({"type":"text","text":"visible-prefix"}),
            json!({"type":"thinking","thinking":"独份思考","signature":"signed-opaque"}),
            json!({"type":"redacted_thinking","data":"redacted-opaque"}),
            json!({"type":"tool_use","id":"call-id","name":"lookup","input":{"q":1}}),
            json!({"type":"text","text":"suffix"}),
        ]
    );
    for mutation in ["prefix", "content", "key", "model", "url"] {
        let mut target = selected.clone();
        let mut changed = messages.clone();
        match mutation {
            "prefix" => {
                if let InferenceMessage::User { content, .. } = &mut changed[0] {
                    *content = "changed context".into();
                }
            }
            "content" => {
                if let inference_core::InferenceMessage::Assistant { content, .. } = &mut changed[1]
                {
                    *content = Some("edited".into());
                }
            }
            "key" => target.api_key = "other-account".into(),
            "model" => target.model = "other-model".into(),
            "url" => target.base_url = "http://another.invalid/v1".into(),
            _ => unreachable!(),
        }
        let body: Value = serde_json::from_slice(
            &build_request(native_input(changed, &target), &target)
                .unwrap()
                .body,
        )
        .unwrap();
        assert!(!body.to_string().contains("signed-opaque"));
        assert!(!body.to_string().contains("redacted-opaque"));
        assert!(!body.to_string().contains("独份思考"));
        assert!(body.to_string().contains("call-id"));
    }
    let unsigned = events
        .into_iter()
        .filter(|event| event["delta"]["type"] != "signature_delta")
        .collect::<Vec<_>>();
    let unsigned = native_assistant(decode_native(&selected, &unsigned));
    let error = build_request(
        native_input(
            vec![request().messages.remove(0), unsigned, native_tool_result()],
            &selected,
        ),
        &selected,
    )
    .err()
    .unwrap();
    assert_eq!(error.kind, Kind::InvalidParameters);
    assert!(error.message.contains("signature"));
    let reasoning_only = InferenceMessage::Assistant {
        reasoning: Some("must not become text".into()),
        content: None,
        tool_calls: vec![],
        extension: None,
    };
    let error = build_request(
        native_input(
            vec![request().messages.remove(0), reasoning_only],
            &selected,
        ),
        &selected,
    )
    .err()
    .unwrap();
    assert_eq!(error.kind, Kind::InvalidParameters);
    assert!(error.message.contains("signature"));
}

#[test]
fn messages_reasoning_survives_bytes_without_persisting_signatures() {
    let events = vec![
        json!({"type":"message_start","message":{"role":"assistant","content":[],"usage":{"input_tokens":2,"output_tokens":0,"cache_read_input_tokens":3}}}),
        json!({"type":"content_block_start","index":0,"content_block":{"type":"thinking","thinking":""}}),
        json!({"type":"content_block_delta","index":0,"delta":{"type":"thinking_delta","thinking":"思考"}}),
        json!({"type":"content_block_delta","index":0,"delta":{"type":"signature_delta","signature":"signed"}}),
        json!({"type":"content_block_stop","index":0}),
        json!({"type":"content_block_start","index":1,"content_block":{"type":"text","text":"answer"}}),
        json!({"type":"content_block_stop","index":1}),
        json!({"type":"message_delta","delta":{"stop_reason":"end_turn"},"usage":{"output_tokens":4}}),
        json!({"type":"message_stop"}),
    ];
    let result = decode_events(ApiFormat::Messages, &events).unwrap();
    assert_eq!(result.reasoning.as_deref(), Some("思考"));
    let internal = serde_json::to_value(&result).unwrap();
    assert!(internal.get("replay").is_none());
    assert!(!internal.to_string().contains("signed"));
    assert_eq!(result.usage.as_ref().unwrap().input_tokens, 5);
    let mut input = DomainRequest {
        session_identity: "stable-test-session".into(),
        messages: request().messages,
        tools: vec![],
        config: request().config,

        session_extension: None,
    };
    input
        .messages
        .push(inference_core::InferenceMessage::Assistant {
            reasoning: result.reasoning,
            content: result.content,
            tool_calls: result.tool_calls,

            extension: None,
        });
    let mut selected = route("http://example.invalid/v1".into());
    selected.provider = "anthropic".into();
    selected.api_type = "messages".into();
    let encoded = build_request(input.clone(), &selected).unwrap();
    let body: Value = serde_json::from_slice(&encoded.body).unwrap();
    assert_eq!(body["messages"][1]["content"][0]["type"], "text");
    assert_eq!(body["messages"][1]["content"][0]["text"], "answer");
    assert!(!body.to_string().contains("signed"));
    selected.provider = "openai".into();
    selected.api_type = "responses".into();
    let converted = build_request(input, &selected).unwrap();
    let converted: Value = serde_json::from_slice(&converted.body).unwrap();
    assert!(converted.to_string().contains("answer"));
    assert!(!converted.to_string().contains("signed"));
    let mut unsigned = events;
    unsigned.remove(3);
    assert_eq!(
        decode_events(ApiFormat::Messages, &unsigned)
            .unwrap()
            .reasoning
            .as_deref(),
        Some("思考")
    );
}

#[test]
fn responses_reasoning_is_generic_and_encrypted_items_do_not_escape_adapter() {
    let events = vec![
        json!({"type":"response.created"}),
        json!({"type":"response.output_item.added","output_index":0,"item":{"type":"reasoning","id":"reason","summary":[],"encrypted_content":"encrypted"}}),
        json!({"type":"response.reasoning_summary_text.delta","output_index":0,"delta":"thought"}),
        json!({"type":"response.output_item.done","output_index":0,"item":{"type":"reasoning","id":"reason","summary":[{"type":"summary_text","text":"thought"}]}}),
        json!({"type":"response.output_item.added","output_index":1,"item":{"type":"message","content":[]}}),
        json!({"type":"response.output_text.delta","output_index":1,"delta":"answer"}),
        json!({"type":"response.output_item.done","output_index":1,"item":{"type":"message","content":[{"type":"output_text","text":"answer"}]}}),
        json!({"type":"response.completed","response":{"status":"completed"}}),
    ];
    let result = decode_events(ApiFormat::Responses, &events).unwrap();
    assert_eq!(result.reasoning.as_deref(), Some("thought"));
    let internal = serde_json::to_value(&result).unwrap();
    assert!(internal.get("replay").is_none());
    assert!(!internal.to_string().contains("encrypted"));
    let mut input = DomainRequest {
        session_identity: "stable-test-session".into(),
        messages: request().messages,
        tools: vec![],
        config: request().config,

        session_extension: None,
    };
    input
        .messages
        .push(inference_core::InferenceMessage::Assistant {
            reasoning: result.reasoning,
            content: result.content,
            tool_calls: result.tool_calls,

            extension: None,
        });
    let mut selected = route("http://example.invalid/v1".into());
    selected.api_type = "responses".into();
    let body: Value =
        serde_json::from_slice(&build_request(input, &selected).unwrap().body).unwrap();
    assert_eq!(body["input"][0]["role"], "user");
    assert_eq!(body["input"][1]["content"][0]["text"], "answer");
    assert!(!body.to_string().contains("\"encrypted_content\":"));
    assert_eq!(body["store"], false);
    assert!(body.get("previous_response_id").is_none());
}

#[test]
fn chat_tool_call_deltas_preserve_unknown_names_with_complete_arguments() {
    let trace = [
        json!({"choices":[{"delta":{"tool_calls":[{"index":0,"id":"call","function":{"name":"unknown_tool","arguments":"{\"x\":"}}]},"finish_reason":null}]}),
        json!({"choices":[{"delta":{"tool_calls":[{"index":0,"function":{"arguments":"1}"}}]},"finish_reason":"tool_calls"}]}),
    ];
    let mut decoder = FormatDecoder::new(ApiFormat::ChatCompletions);
    let mut accumulator = ResponseAccumulator::default();
    for event in trace {
        for fragment in decoder
            .push(format!("data: {event}\n\n").as_bytes())
            .unwrap()
        {
            accumulator.accept(fragment).unwrap();
        }
    }
    for fragment in decoder.push(b"data: [DONE]\n\n").unwrap() {
        accumulator.accept(fragment).unwrap();
    }
    decoder.finish().unwrap();
    let result = accumulator.response().unwrap();
    assert_eq!(result.tool_calls[0].name, "unknown_tool");
    assert_eq!(result.tool_calls[0].arguments, json!({"x":1}));
    assert_eq!(result.stop_reason, InferenceStopReason::ToolCalls);
}

#[test]
fn complete_chat_tool_streams_still_reject_malformed_call_structure() {
    for (calls, expected) in [
        (
            json!([{"index":0,"id":"call","function":{"name":"","arguments":"{}"}}]),
            "tool call has empty name",
        ),
        (
            json!([{"index":0,"id":"same","function":{"name":"unknown","arguments":"{}"}}, {"index":1,"id":"same","function":{"name":"other_unknown","arguments":"{}"}}]),
            "duplicate tool call id=\"same\"",
        ),
        (
            json!([{"index":0,"id":"call","function":{"name":"unknown","arguments":"[]"}}]),
            "tool call arguments must be an object",
        ),
        (
            json!([{"index":0,"id":"call","function":{"name":"unknown","arguments":"{\"x\":"}}]),
            "incomplete tool arguments",
        ),
    ] {
        let trace = format!(
            "data: {}\n\ndata: [DONE]\n\n",
            json!({"choices":[{"index":0,"delta":{"tool_calls":calls},"finish_reason":"tool_calls"}]})
        );
        let mut decoder = FormatDecoder::new(ApiFormat::ChatCompletions);
        let mut accumulator = ResponseAccumulator::default();
        for fragment in decoder
            .push(trace.as_bytes())
            .unwrap()
            .into_iter()
            .chain(decoder.finish().unwrap())
        {
            accumulator.accept(fragment).unwrap();
        }
        let error = accumulator.response().unwrap_err();
        assert_eq!(error.kind, Kind::ResponseIncomplete);
        assert_eq!(error.message, expected);
    }
}

#[test]
fn format_terminals_and_event_buffers_have_strict_bounds() {
    let events = [
        json!({"type":"message_start","message":{"role":"assistant","content":[],"usage":{"input_tokens":1,"output_tokens":0}}}),
        json!({"type":"content_block_start","index":0,"content_block":{"type":"text","text":"open"}}),
        json!({"type":"message_stop"}),
    ];
    assert_eq!(
        decode_events(ApiFormat::Messages, &events)
            .unwrap_err()
            .kind,
        Kind::ResponseIncomplete
    );
    let mut decoder = FormatDecoder::new(ApiFormat::Messages);
    let oversized = vec![b'x'; MAX_MESSAGE_BYTES + 1];
    assert_eq!(
        decoder.push(&oversized).err().unwrap().kind,
        Kind::ResponseTooLarge
    );
}

#[test]
fn chat_accepts_usage_with_repeated_empty_finished_choice_but_rejects_late_content() {
    let first = format!(
        "{}data: {}\n\n",
        chat("accepted"),
        json!({"choices":[{"index":0,"delta":{},"finish_reason":"stop"}]})
    );
    let usage = json!({"choices":[{"index":0,"delta":{"content":"","role":"assistant"},"finish_reason":"stop"}],"usage":{"prompt_tokens":7,"completion_tokens":3,"total_tokens":10}});
    let mut decoder = FormatDecoder::new(ApiFormat::ChatCompletions);
    let mut fragments = decoder.push(first.as_bytes()).unwrap();
    fragments.extend(
        decoder
            .push(format!("data: {usage}\n\ndata: [DONE]\n\n").as_bytes())
            .unwrap(),
    );
    fragments.extend(decoder.finish().unwrap());
    assert!(fragments.iter().any(|fragment| matches!(fragment, ProviderFragment::Usage(value) if value.input_tokens == 7 && value.output_tokens == 3)));
    assert_eq!(
        fragments
            .iter()
            .filter(|fragment| matches!(fragment, ProviderFragment::Content(_)))
            .count(),
        1
    );
    for choice in [
        json!({"index":0,"delta":{"content":"late"},"finish_reason":"stop"}),
        json!({"index":0,"delta":{},"finish_reason":"length"}),
        json!({"index":0,"delta":{"tool_calls":[{"index":0}]},"finish_reason":"stop"}),
    ] {
        let mut decoder = FormatDecoder::new(ApiFormat::ChatCompletions);
        decoder.push(first.as_bytes()).unwrap();
        assert_eq!(
            decoder
                .push(format!("data: {}\n\n", json!({"choices":[choice]})).as_bytes())
                .err()
                .unwrap()
                .kind,
            Kind::ResponseInvalid
        );
    }
}

#[tokio::test]
async fn gateway_that_accepts_but_sends_nothing_returns_timeout_and_releases_worker() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let (release, wait) = oneshot::channel::<()>();
    let server = tokio::spawn(async move {
        let (mut socket, _) = listener.accept().await.unwrap();
        let mut request = vec![0; 8192];
        let _ = socket.read(&mut request).await;
        let _ = wait.await;
    });
    let client = reqwest::Client::new();
    let outbound = build_request(
        DomainRequest {
            session_identity: "stable-test-session".into(),
            messages: request().messages,
            tools: vec![],
            config: request().config,

            session_extension: None,
        },
        &route(url),
    )
    .unwrap();
    let (sender, _receiver) = mpsc::channel(2);
    let failed = tokio::time::timeout(
        Duration::from_secs(1),
        read_provider_with_timeouts(
            client,
            outbound,
            CancellationToken::new(),
            sender,
            (Duration::from_millis(40), Duration::from_millis(40)),
        ),
    )
    .await
    .unwrap()
    .err()
    .unwrap();
    assert_eq!(failed.kind, Kind::Timeout);
    let _ = release.send(());
    server.await.unwrap();
}

#[tokio::test]
async fn stalled_provider_body_is_a_timeout_instead_of_an_endless_receive() {
    let (url, chunks, server) = http_server().await;
    let client = reqwest::Client::new();
    let outbound = build_request(
        DomainRequest {
            session_identity: "stable-test-session".into(),
            messages: request().messages,
            tools: vec![],
            config: request().config,

            session_extension: None,
        },
        &route(url),
    )
    .unwrap();
    let (sender, _receiver) = mpsc::channel(2);
    let failed = tokio::time::timeout(
        Duration::from_secs(1),
        read_provider_with_timeouts(
            client,
            outbound,
            CancellationToken::new(),
            sender,
            (Duration::from_millis(40), Duration::from_millis(40)),
        ),
    )
    .await
    .unwrap()
    .err()
    .unwrap();
    assert_eq!(failed.kind, Kind::Timeout);
    drop(chunks);
    server.await.unwrap();
}

#[tokio::test]
async fn response_header_deadline_is_independent_of_stream_idle_deadline() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let server = tokio::spawn(async move {
        let (mut socket, _) = listener.accept().await.unwrap();
        let mut header = Vec::new();
        let mut byte = [0];
        while !header.ends_with(b"\r\n\r\n") {
            socket.read_exact(&mut byte).await.unwrap();
            header.push(byte[0]);
        }
        let header = String::from_utf8(header).unwrap().to_ascii_lowercase();
        let length = header
            .lines()
            .find_map(|line| {
                line.strip_prefix("content-length:")
                    .map(|v| v.trim().parse::<usize>().unwrap())
            })
            .unwrap();
        socket.read_exact(&mut vec![0; length]).await.unwrap();
        tokio::time::sleep(Duration::from_millis(100)).await;
        let body = format!(
            "{}data: {}\n\ndata: [DONE]\n\n",
            chat("delayed"),
            json!({"choices":[{"index":0,"delta":{},"finish_reason":"stop"}]})
        );
        socket.write_all(format!("HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",body.len(),body).as_bytes()).await.unwrap();
    });
    let outbound = build_request(
        DomainRequest {
            session_identity: "stable-test-session".into(),
            messages: request().messages,
            tools: vec![],
            config: request().config,

            session_extension: None,
        },
        &route(url),
    )
    .unwrap();
    let (sender, mut receiver) = mpsc::channel(8);
    read_provider_with_timeouts(
        reqwest::Client::new(),
        outbound,
        CancellationToken::new(),
        sender,
        (Duration::from_secs(1), Duration::from_millis(40)),
    )
    .await
    .unwrap();
    let mut fragments = vec![];
    while let Some(fragment) = receiver.recv().await {
        fragments.push(fragment);
    }
    assert!(fragments
        .iter()
        .any(|f| matches!(f,ProviderFragment::Content(text) if text=="delayed")));
    assert!(fragments
        .iter()
        .any(|f| matches!(f, ProviderFragment::Finished(_))));
    server.await.unwrap();
}

fn status_error(body: &[u8], headers: &[(&str, &str)]) -> InferenceError {
    let mut response_headers = reqwest::header::HeaderMap::new();
    for (name, value) in headers {
        response_headers.insert(
            reqwest::header::HeaderName::from_bytes(name.as_bytes()).unwrap(),
            value.parse().unwrap(),
        );
    }
    format_provider_status_error(
        reqwest::StatusCode::SERVICE_UNAVAILABLE,
        &response_headers,
        body,
        None,
        &[],
    )
}

#[test]
fn status_error_json_allowlists_fields_even_when_message_contains_request_id() {
    let failed = status_error(br#"{"error":{"type":"service_unavailable_error","code":"overloaded","request_id":"nested-id","message":"Service is too busy (request_id: embedded-id)","api_key":"unknown-secret","url":"https://private.invalid"},"request_id":"root-id","unknown":"ignored"}"#, &[("x-request-id", "header-id")]);
    assert_eq!(failed.kind, Kind::ResponseStatus);
    assert_eq!(
        failed.message,
        "HTTP 503 Service Unavailable; type=service_unavailable_error; code=overloaded; request_id=nested-id; message=Service is too busy (request_id: embedded-id)"
    );
}

#[test]
fn status_error_captured_yakumo_503_preserves_busy_detail_and_embedded_request_id() {
    let captured = br#"{"error":{"message":"Service is too busy. We advise users to temporarily switch to alternative LLM API service providers. (request_id: 57b431fb-e5fd-43b9-94ce-785f607bcfd7)","type":"service_unavailable_error","param":null,"code":"service_unavailable_error"}}"#;
    let failed = status_error(captured, &[]);
    assert_eq!(
        failed.message,
        "HTTP 503 Service Unavailable; type=service_unavailable_error; code=service_unavailable_error; request_id=57b431fb-e5fd-43b9-94ce-785f607bcfd7; message=Service is too busy. We advise users to temporarily switch to alternative LLM API service providers. (request_id: 57b431fb-e5fd-43b9-94ce-785f607bcfd7)"
    );
    println!("{}", failed);
}

#[test]
fn status_error_supports_string_anthropic_and_request_id_fallbacks() {
    assert_eq!(
        status_error(br#"{"error":"busy","request_id":"root-id"}"#, &[]).message,
        "HTTP 503 Service Unavailable; request_id=root-id; message=busy"
    );
    assert_eq!(
        status_error(
            br#"{"type":"error","error":{"type":"overloaded_error","message":"Overloaded"}}"#,
            &[("x-request-id", "anthropic-id")]
        )
        .message,
        "HTTP 503 Service Unavailable; type=overloaded_error; request_id=anthropic-id; message=Overloaded"
    );
    assert!(status_error(b"", &[("request-id", "fallback-id")])
        .message
        .contains("request_id=fallback-id"));
    assert!(status_error(
        br#"{"error":{"message":"busy"}}"#,
        &[("x-request-id", "preferred"), ("request-id", "other")]
    )
    .message
    .contains("request_id=preferred"));
}

#[test]
fn status_error_redacts_actual_credentials_before_truncating_fields() {
    let mut headers = reqwest::header::HeaderMap::new();
    headers.insert(
        "authorization",
        "Bearer actual-private-bearer".parse().unwrap(),
    );
    headers.insert("x-api-key", "actual-private-api-key".parse().unwrap());
    let secrets = provider_error_secrets(&headers);
    let body = json!({"error":{"type":"actual-private-api-key","code":"Bearer actual-private-bearer","request_id":"id-actual-private-bearer","message":"Echo actual-private-api-key and actual-private-bearer and Bearer actual-private-bearer https://user:password@host.invalid/key?api_key=other-secret","unknown":"unknown-secret"}});
    let failed = format_provider_status_error(
        reqwest::StatusCode::SERVICE_UNAVAILABLE,
        &headers,
        body.to_string().as_bytes(),
        None,
        &secrets,
    );
    for forbidden in [
        "actual-private",
        "user:password",
        "host.invalid",
        "other-secret",
        "unknown-secret",
    ] {
        assert!(!failed.message.contains(forbidden), "{}", failed.message);
    }
    assert!(failed.message.contains("[REDACTED]"));
    assert!(failed.message.contains("[URL REDACTED]"));
    let boundary = format!("{}actual-private-api-key", "界".repeat(500));
    assert!(!safe_error_field(&boundary, &secrets, 510).contains("actual-private"));
}

#[test]
fn status_error_bounds_unicode_and_handles_empty_malformed_html_and_plain_text() {
    for body in [b"".as_slice(), b"{broken json", b"[]"] {
        let failed = status_error(body, &[]);
        assert!(failed.message.starts_with("HTTP 503 Service Unavailable;"));
        assert!(!failed.message.contains("broken json"));
    }
    assert_eq!(
        status_error(
            b"<html>private diagnostic</html>",
            &[("content-type", "text/html; charset=utf-8")]
        )
        .message,
        "HTTP 503 Service Unavailable; message=non-JSON error response; content_type=text/html"
    );
    assert_eq!(
        status_error(b"  busy\n retry later  ", &[("content-type", "text/plain")]).message,
        "HTTP 503 Service Unavailable; message=busy retry later"
    );
    let body = json!({"error":{"type":"t".repeat(300),"code":"c".repeat(300),"message":"界".repeat(10000)},"request_id":"important-id"}).to_string();
    let failed = status_error(body.as_bytes(), &[]);
    assert!(failed.message.len() <= MAX_STATUS_ERROR_BYTES);
    assert!(failed.message.contains("request_id=important-id"));
    assert!(failed.message.contains("message=界"));
}

async fn error_http_server(
    response: String,
) -> (String, oneshot::Sender<()>, tokio::task::JoinHandle<()>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let (release, wait) = oneshot::channel();
    let task = tokio::spawn(async move {
        let (mut socket, _) = listener.accept().await.unwrap();
        let mut header = Vec::new();
        let mut byte = [0];
        while !header.ends_with(b"\r\n\r\n") {
            socket.read_exact(&mut byte).await.unwrap();
            header.push(byte[0]);
        }
        let length = String::from_utf8_lossy(&header)
            .lines()
            .find_map(|line| {
                line.to_ascii_lowercase()
                    .strip_prefix("content-length:")?
                    .trim()
                    .parse::<usize>()
                    .ok()
            })
            .unwrap_or(0);
        socket.read_exact(&mut vec![0; length]).await.unwrap();
        let _ = socket.write_all(response.as_bytes()).await;
        let _ = wait.await;
    });
    (url, release, task)
}

fn outbound_to(url: String) -> ProviderHttpRequest {
    build_request(
        DomainRequest {
            session_identity: "stable-test-session".into(),
            messages: request().messages,
            tools: vec![],
            config: request().config,

            session_extension: None,
        },
        &route(url),
    )
    .unwrap()
}

#[tokio::test]
async fn status_error_real_json_redacts_the_actual_outbound_key() {
    let body = r#"{"error":{"type":"service_unavailable_error","code":"busy","message":"Service is too busy; echoed test"}}"#;
    let (url, release, server) = error_http_server(format!("HTTP/1.1 503 Service Unavailable\r\nContent-Length: {}\r\nX-Request-Id: real-header-id\r\n\r\n{body}", body.len())).await;
    let (sender, _receiver) = mpsc::channel(2);
    let failed = read_provider_with_timeouts(
        reqwest::Client::new(),
        outbound_to(url),
        CancellationToken::new(),
        sender,
        (Duration::from_secs(1), Duration::from_secs(1)),
    )
    .await
    .unwrap_err();
    assert_eq!(
        failed.message,
        "HTTP 503 Service Unavailable; type=service_unavailable_error; code=busy; request_id=real-header-id; message=Service is too busy; echoed [REDACTED]"
    );
    let _ = release.send(());
    server.await.unwrap();
}

#[tokio::test]
async fn status_error_oversize_prefix_stops_without_waiting_for_stream_end() {
    let prefix = "x".repeat(MAX_ERROR_BODY_BYTES);
    let (url, release, server) = error_http_server(format!("HTTP/1.1 503 Service Unavailable\r\nContent-Length: {}\r\nContent-Type: text/plain\r\n\r\n{prefix}", MAX_ERROR_BODY_BYTES * 2)).await;
    let (sender, _receiver) = mpsc::channel(2);
    let failed = tokio::time::timeout(
        Duration::from_secs(1),
        read_provider_with_timeouts(
            reqwest::Client::new(),
            outbound_to(url),
            CancellationToken::new(),
            sender,
            (Duration::from_secs(1), Duration::from_secs(10)),
        ),
    )
    .await
    .unwrap()
    .unwrap_err();
    assert_eq!(failed.kind, Kind::ResponseStatus);
    assert!(failed.message.starts_with("HTTP 503 Service Unavailable"));
    assert!(failed.message.ends_with("error body truncated"));
    assert!(failed.message.len() <= MAX_STATUS_ERROR_BYTES);
    let _ = release.send(());
    server.await.unwrap();
}

#[tokio::test]
async fn status_error_body_timeout_and_disconnect_preserve_http_status() {
    for disconnect in [false, true] {
        let (url, release, server) = error_http_server(
            "HTTP/1.1 503 Service Unavailable\r\nContent-Length: 100\r\n\r\npartial".into(),
        )
        .await;
        let mut release = Some(release);
        if disconnect {
            let _ = release.take().unwrap().send(());
        }
        let (sender, _receiver) = mpsc::channel(2);
        let failed = read_provider_with_timeouts(
            reqwest::Client::new(),
            outbound_to(url),
            CancellationToken::new(),
            sender,
            (Duration::from_secs(1), Duration::from_millis(40)),
        )
        .await
        .unwrap_err();
        assert_eq!(failed.kind, Kind::ResponseStatus);
        assert!(failed.message.starts_with("HTTP 503 Service Unavailable"));
        assert!(failed.message.ends_with(if disconnect {
            "error body disconnected"
        } else {
            "error body read timed out"
        }));
        if let Some(release) = release {
            let _ = release.send(());
        }
        server.await.unwrap();
    }
}

#[tokio::test]
async fn status_error_trickling_body_does_not_reset_read_deadline() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let server = tokio::spawn(async move {
        let (mut socket, _) = listener.accept().await.unwrap();
        let mut header = Vec::new();
        let mut byte = [0];
        while !header.ends_with(b"\r\n\r\n") {
            socket.read_exact(&mut byte).await.unwrap();
            header.push(byte[0]);
        }
        socket
            .write_all(b"HTTP/1.1 503 Service Unavailable\r\nContent-Length: 1000\r\n\r\n")
            .await
            .unwrap();
        for _ in 0..100 {
            if socket.write_all(b"x").await.is_err() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    });
    let response = reqwest::Client::new().get(url).send().await.unwrap();
    let failed = tokio::time::timeout(
        Duration::from_millis(300),
        read_provider_status_error(
            response,
            &CancellationToken::new(),
            Duration::from_millis(60),
            &[],
        ),
    )
    .await
    .unwrap();
    assert_eq!(failed.kind, Kind::ResponseStatus);
    assert!(failed.message.ends_with("error body read timed out"));
    server.await.unwrap();
}

#[tokio::test]
async fn status_error_body_cancellation_remains_immediate() {
    let (url, release, server) = error_http_server(
        "HTTP/1.1 503 Service Unavailable\r\nContent-Length: 100\r\n\r\npartial".into(),
    )
    .await;
    let response = reqwest::Client::new().get(url).send().await.unwrap();
    let cancel = CancellationToken::new();
    let worker_cancel = cancel.clone();
    let worker = tokio::spawn(async move {
        read_provider_status_error(response, &worker_cancel, Duration::from_secs(60), &[]).await
    });
    tokio::task::yield_now().await;
    cancel.cancel();
    assert_eq!(
        tokio::time::timeout(Duration::from_secs(1), worker)
            .await
            .unwrap()
            .unwrap()
            .kind,
        Kind::Cancelled
    );
    let _ = release.send(());
    server.await.unwrap();
}

fn attach_handle(handle: InferenceHandle, task: tokio::task::JoinHandle<()>) -> InferenceHandle {
    handle.attach_task(task).unwrap();
    handle
}

fn pending_handle() -> InferenceHandle {
    InferenceHandle {
        request_id: "request".into(),
        turn: Some("turn".into()),
        cancel: CancellationToken::new(),
        stop_stream: Arc::new(|| {}),
        task: Arc::new(inference_core::InferenceTaskState::default()),
        source_alive: Arc::new(std::sync::atomic::AtomicBool::new(true)),
    }
}

#[tokio::test]
async fn shared_handle_waiters_cover_pending_launch_and_real_join() {
    let handle = pending_handle();
    let clone = handle.clone();
    let first = handle.wait_finished();
    let second = clone.wait_finished();
    tokio::pin!(first, second);
    assert!(!handle.is_finished());
    assert!(first.as_mut().now_or_never().is_none());
    assert!(second.as_mut().now_or_never().is_none());
    let (release, blocked) = oneshot::channel();
    handle
        .attach_task(tokio::spawn(async move {
            blocked.await.unwrap();
        }))
        .unwrap();
    assert!(!clone.is_finished());
    // Both futures observed the launch transition before the actual join.
    assert!(first.as_mut().now_or_never().is_none());
    assert!(second.as_mut().now_or_never().is_none());
    release.send(()).unwrap();
    tokio::time::timeout(Duration::from_secs(1), async {
        let (first, second) = tokio::join!(first, second);
        first.unwrap();
        second.unwrap();
    })
    .await
    .unwrap();
    assert!(handle.is_finished());
    assert!(clone.is_finished());
    handle.wait_finished().await.unwrap();
}

fn launch_guard(
    handle: &InferenceHandle,
    request: InferenceRequest,
    reply: oneshot::Sender<Result<InferenceResponse>>,
) -> InferenceLaunchGuard {
    InferenceLaunchGuard {
        handle: handle.clone(),
        slot: Arc::new(Mutex::new(Some(InferenceContext {
            request,
            reply: Some(reply),
            http_request: Some(outbound_to("http://127.0.0.1:1".into())),
            model_config: None,
            tools: vec![],
            deadline: tokio::time::Instant::now() + Duration::from_secs(180),
            client: reqwest::Client::new(),
            gate: Arc::new(Mutex::new(StreamGate::default())),
            delivery: delivery(),
            cleanup_gate: None,
            session_extension: None,
            session_identity: "stable-test-session".into(),
            session_source: Some(SessionSource::from_route(&route(
                "http://example.invalid/v1".into(),
            ))),
            agent_instance: String::new(),
            world: detached_world_sender(),
        }))),
        armed: true,
    }
}

#[test]
fn launch_panic_completes_reply_and_handle_without_world_update() {
    let handle = pending_handle();
    let (reply, mut received) = oneshot::channel();
    // Poll outside Tokio so spawning the supervisor panics.
    launch_inference(launch_guard(&handle, request(), reply))
        .now_or_never()
        .unwrap();
    let failure = received.try_recv().unwrap().unwrap_err();
    assert_eq!(failure.kind, Kind::TaskPanicked);
    assert_eq!(failure.message, "inference launch panicked");
    assert_eq!(
        handle
            .wait_finished()
            .now_or_never()
            .unwrap()
            .unwrap_err()
            .message,
        failure.message
    );
}

#[tokio::test]
async fn failed_handoff_replies_directly_and_preserves_existing_join() {
    let handle = pending_handle();
    let (release, blocked) = oneshot::channel();
    handle
        .attach_task(tokio::spawn(async move { blocked.await.unwrap() }))
        .unwrap();
    let (reply, mut received) = oneshot::channel();
    launch_inference(launch_guard(&handle, request(), reply)).await;
    let failure = received.try_recv().unwrap().unwrap_err();
    assert_eq!(failure.kind, Kind::TaskPanicked);
    assert_eq!(
        failure.message,
        "inference task already attached or launch failed"
    );
    assert!(handle.wait_finished().now_or_never().is_none());
    release.send(()).unwrap();
    handle.wait_finished().await.unwrap();
}

#[tokio::test]
async fn launch_guard_preserves_original_reply_and_finishes_pending_handle() {
    let handle = pending_handle();
    let (reply, received) = oneshot::channel();
    let guard = launch_guard(&handle, request(), reply);
    assert!(!handle.is_finished());
    drop(guard);
    assert_eq!(
        received.await.unwrap().unwrap_err().kind,
        Kind::TaskPanicked
    );
    assert!(handle.is_finished());
    assert_eq!(
        handle.wait_finished().await.unwrap_err().kind,
        Kind::TaskPanicked
    );
}

#[tokio::test]
async fn ordinary_launch_hands_supervisor_to_registered_shared_handle() {
    let handle = pending_handle();
    let (reply, received) = oneshot::channel();
    let input = request();
    input.cancel.cancel();
    launch_inference(launch_guard(&handle, input, reply)).await;
    handle.wait_finished().await.unwrap();
    let result = received.await.unwrap().unwrap();
    assert_eq!(result.stop_reason, InferenceStopReason::Completed);
    assert_eq!(result.content, None);
    assert_eq!(result.reasoning, None);
    assert!(result.tool_calls.is_empty());

    assert_eq!(result.usage, None);
    assert!(handle.is_finished());
}

#[tokio::test]
async fn dropping_unpolled_launch_releases_context_and_original_reply() {
    let handle = pending_handle();
    let (reply, received) = oneshot::channel();
    let launch = launch_guard(&handle, request(), reply);
    let context = Arc::downgrade(&launch.slot);
    let pending = launch_inference(launch);
    assert!(!handle.is_finished());
    drop(pending);
    assert!(context.upgrade().is_none());
    assert_eq!(
        received.await.unwrap().unwrap_err().kind,
        Kind::TaskPanicked
    );
    assert_eq!(
        handle.wait_finished().await.unwrap_err().kind,
        Kind::TaskPanicked
    );
}

#[tokio::test]
async fn dropping_last_polled_waiter_does_not_strand_another_shared_waiter() {
    use std::future::Future;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::task::{Context, Poll, Wake, Waker};
    struct CountWake(AtomicUsize);
    impl Wake for CountWake {
        fn wake(self: Arc<Self>) {
            self.wake_by_ref();
        }
        fn wake_by_ref(self: &Arc<Self>) {
            self.0.fetch_add(1, Ordering::SeqCst);
        }
    }
    let handle = pending_handle();
    let clone = handle.clone();
    let (release, blocked) = oneshot::channel();
    handle
        .attach_task(tokio::spawn(async move {
            blocked.await.unwrap();
        }))
        .unwrap();
    let first_wakes = Arc::new(CountWake(AtomicUsize::new(0)));
    let second_wakes = Arc::new(CountWake(AtomicUsize::new(0)));
    let first_waker = Waker::from(first_wakes.clone());
    let second_waker = Waker::from(second_wakes);
    let mut first = Box::pin(handle.wait_finished());
    let mut second = Box::pin(clone.wait_finished());
    assert!(matches!(
        first.as_mut().poll(&mut Context::from_waker(&first_waker)),
        Poll::Pending
    ));
    assert!(matches!(
        second
            .as_mut()
            .poll(&mut Context::from_waker(&second_waker)),
        Poll::Pending
    ));
    drop(second);
    release.send(()).unwrap();
    tokio::time::timeout(Duration::from_secs(1), async {
        while !handle.is_finished() {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    assert!(
        first_wakes.0.load(Ordering::SeqCst) > 0,
        "supervisor completion must wake the surviving waiter"
    );
    first.await.unwrap();
}

fn captured_delivery() -> (StreamDelivery, client_core::ClientReceiver) {
    let (sender, receiver) = client_core::ClientSender::channel(16);
    let delivery = delivery();
    let id = client_core::ConnectionId::new(1);
    delivery.clients.adopt(id, sender).unwrap();
    delivery
        .clients
        .commit_registration(
            id,
            Arc::new(client_core::ClientIdentity {
                connection_id: id,
                client_type: "webui".into(),
                name: "capture".into(),
            }),
        )
        .unwrap();
    (delivery, receiver)
}

fn frame_json(frame: ClientFrame) -> Value {
    let ClientFrame::Text(text) = frame else {
        panic!("expected text frame")
    };
    serde_json::from_str(&text).unwrap()
}

#[tokio::test]
async fn chunk_frames_share_one_generation_sequence_and_use_new_identity_fields() {
    let (mut delivery, mut frames) = captured_delivery();
    let (sender, receiver) = mpsc::channel(4);
    sender
        .send(ProviderFragment::Reasoning("thought".into()))
        .await
        .unwrap();
    sender
        .send(ProviderFragment::Content("answer".into()))
        .await
        .unwrap();
    sender
        .send(ProviderFragment::Finished(InferenceStopReason::Completed))
        .await
        .unwrap();
    drop(sender);
    let gate = Arc::new(Mutex::new(StreamGate::default()));
    receive_stream(
        gate.clone(),
        CancellationToken::new(),
        &mut delivery,
        receiver,
    )
    .await
    .unwrap();
    for (sequence, content, reasoning) in [(1, "", "thought"), (2, "answer", "thought")] {
        let frame = frame_json(frames.recv().await.unwrap());
        assert_eq!(
            frame,
            json!({"type":"agent.message.chunk.sync","address":"agent:test/agent:dev","turn":"turn","tag":null,"generation":"request","sequence":sequence,"content":content,"reasoning":reasoning})
        );
    }
    assert!(frames.try_recv().is_err());
    assert_eq!(gate.lock().unwrap().sequence, 2);
}

#[tokio::test]
async fn full_success_contains_complete_internal_assistant_without_persisted_sequence() {
    let (mut delivery, mut frames) = captured_delivery();
    let response = InferenceResponse {
        reasoning: Some("thought".into()),
        content: Some("answer".into()),
        tool_calls: vec![inference_core::InferenceToolCall {
            id: "call".into(),
            name: "read_file".into(),
            arguments: json!({"path":"a"}),
        }],
        usage: Some(inference_core::InferenceUsage {
            input_tokens: 7,
            output_tokens: 3,
            cache_hit_tokens: Some(2),
        }),
        stop_reason: InferenceStopReason::ToolCalls,

        extension: None,
        session_extension: None,
    };
    push_full(&mut delivery, &response);
    let full = frame_json(frames.recv().await.unwrap());
    assert_eq!(full["type"], "agent.message.full.sync");
    assert_eq!(full["address"], "agent:test/agent:dev");
    assert!(full.get("instance").is_none());
    assert_eq!(full["turn"], "turn");
    assert_eq!(full["generation"], "request");
    assert!(full.get("history_sequence").is_none());
    assert!(full.get("error").is_none());
    assert_eq!(
        full["message"],
        json!({"type":"assistant","request_id":"request","reasoning":"thought","content":"answer","tool_calls":[{"id":"call","tool_name":"read_file","arguments":"{\"path\":\"a\"}"}],"usage":{"input_tokens":7,"output_tokens":3,"cache_hit_tokens":2},"stop_reason":"tool_calls"})
    );
    for old in ["id", "agent", "agent_instance"] {
        assert!(full.get(old).is_none());
    }
    for absent in ["sequence", "replay", "data"] {
        assert!(full["message"].get(absent).is_none());
    }
    push_full(&mut delivery, &InferenceResponse::empty_completed());
    let empty = frame_json(frames.recv().await.unwrap());
    assert_eq!(
        empty["message"],
        json!({"type":"assistant","request_id":"request","tool_calls":[],"stop_reason":"completed"})
    );
}

#[tokio::test]
async fn cumulative_chunks_preserve_both_texts_across_interleaved_and_empty_fragments() {
    let (mut delivery, mut frames) = captured_delivery();
    let (sender, receiver) = mpsc::channel(12);
    for fragment in [
        ProviderFragment::Content("你".into()),
        ProviderFragment::Reasoning("想".into()),
        ProviderFragment::Content("".into()),
        ProviderFragment::Content("好".into()),
        ProviderFragment::Reasoning("好了".into()),
        ProviderFragment::Finished(InferenceStopReason::Completed),
    ] {
        sender.send(fragment).await.unwrap();
    }
    drop(sender);
    let gate = Arc::new(Mutex::new(StreamGate::default()));
    receive_stream(
        gate.clone(),
        CancellationToken::new(),
        &mut delivery,
        receiver,
    )
    .await
    .unwrap();
    for (index, (content, reasoning)) in
        [("你", ""), ("你", "想"), ("你好", "想"), ("你好", "想好了")]
            .into_iter()
            .enumerate()
    {
        let frame = frame_json(frames.recv().await.unwrap());
        assert_eq!(frame["sequence"], index + 1);
        assert_eq!(frame["content"], content);
        assert_eq!(frame["reasoning"], reasoning);
        assert!(frame.get("delta").is_none());
    }
    assert!(frames.try_recv().is_err());
    let gate = gate.lock().unwrap();
    assert_eq!(gate.sequence, 4);
    assert_eq!(gate.accumulator.content, "你好");
    assert_eq!(gate.accumulator.reasoning, "想好了");
}

#[test]
fn cumulative_frames_larger_than_32_mib_preserve_connection_and_terminal_delivery() {
    let (mut delivery, mut frames) = captured_delivery();
    let content = "\n".repeat(16 * 1024 * 1024 + 1);
    let mut gate = StreamGate::default();
    gate.accumulator
        .accept(ProviderFragment::Content(content.clone()))
        .unwrap();
    push_stream(
        &mut delivery,
        StreamTextSnapshot {
            sequence: 1,
            content: gate.accumulator.content.clone(),
            reasoning: String::new(),
        },
    );
    let ClientFrame::Text(encoded) = frames.try_recv().unwrap() else {
        panic!("expected a text chunk");
    };
    assert!(encoded.len() > 32 * 1024 * 1024);
    let chunk: Value = serde_json::from_str(&encoded).unwrap();
    assert_eq!(chunk["type"], "agent.message.chunk.sync");
    assert_eq!(chunk["generation"], delivery.id);
    assert_eq!(chunk["sequence"], 1);
    assert_eq!(chunk["content"], content);
    assert_eq!(chunk["reasoning"], "");
    drop(chunk);
    drop(encoded);
    assert_eq!(
        delivery
            .clients
            .select(&[client_core::ClientSelector::Type("webui".into())])
            .len(),
        1,
        "a large cumulative chunk must not cancel the connection"
    );
    gate.accumulator
        .accept(ProviderFragment::Finished(InferenceStopReason::Completed))
        .unwrap();
    let accepted = std::mem::take(&mut gate.accumulator);
    let buffer = accepted.content.as_ptr();
    let response = accepted.response().unwrap();
    assert_eq!(response.content.as_ref().unwrap().as_ptr(), buffer);
    push_full(&mut delivery, &response);
    let full = frame_json(frames.try_recv().unwrap());
    assert_eq!(full["type"], "agent.message.full.sync");
    assert_eq!(full["generation"], delivery.id);
    assert_eq!(full["message"]["content"], content);
    assert!(gate.accumulator.content.is_empty());
    assert_eq!(
        delivery
            .clients
            .select(&[client_core::ClientSelector::Type("webui".into())])
            .len(),
        1,
        "the terminal frame must preserve the same live connection"
    );
}

#[test]
fn retiring_a_source_discards_queued_terminal_frames_without_cancelling_other_execution() {
    let (mut delivery, mut frames) = captured_delivery();
    let mut handle = pending_handle();
    handle.source_alive = delivery.source_alive.clone();
    push_full(&mut delivery, &InferenceResponse::empty_completed());
    handle.retire_source();
    assert!(!delivery
        .source_alive
        .load(std::sync::atomic::Ordering::Acquire));
    assert!(!handle.cancel.is_cancelled());
    assert!(
        frames.try_recv().is_err(),
        "retired instance cannot deliver a queued full"
    );
}

#[test]
fn empty_model_routes_support_an_unconfigured_application() {
    let routes = parse_model_routes("models = []\n").unwrap();
    assert!(routes.entries().is_empty());
    assert!(routes.get("default").is_none());
    assert!(parse_model_routes("").is_err());
    assert!(parse_model_routes("models = [{}]\n").is_err());
}

#[test]
fn upstream_request_body_limit_has_machine_readable_error_details() {
    let base = "[[models]]\nid='route'\nmodel='model'\nprovider='openai'\napi_type='responses'\nbase_url='https://example.com/v1'\napi_key='key'\n";
    assert!(parse_model_routes(base).is_ok());
    assert!(parse_model_routes(&format!("{base}max_request_bytes=50331648\n")).is_err());
    let mut headers = reqwest::header::HeaderMap::new();
    headers.insert("x-request-id", "header-id".parse().unwrap());
    let failure = format_provider_status_error(reqwest::StatusCode::PAYLOAD_TOO_LARGE, &headers,
        br#"{"error":{"message":"Failed to buffer the request body: length limit exceeded","type":"payload_too_large_error","code":"invalid_request_error","request_id":"upstream-id"}}"#,
        None, &[]);
    assert_eq!(failure.kind, Kind::RequestBodyTooLarge);
    assert_eq!(
        failure.details,
        Some(
            json!({"http_status":413,"request_id":"upstream-id","provider_type":"payload_too_large_error","provider_code":"invalid_request_error"})
        )
    );
    assert!(failure.message.contains("length limit exceeded"));
}

#[test]
fn upstream_body_limit_classification_never_guesses_from_generic_failure() {
    for (status, body, expected) in [
        (413, "", Kind::RequestBodyTooLarge),
        (
            400,
            r#"{"error":{"code":"request_body_too_large","message":"too large"}}"#,
            Kind::RequestBodyTooLarge,
        ),
        (
            400,
            r#"{"error":{"type":"payload_too_large_error","message":"too large"}}"#,
            Kind::RequestBodyTooLarge,
        ),
        (
            400,
            r#"{"error":{"code":"invalid_request_error","message":"length limit exceeded"}}"#,
            Kind::ResponseStatus,
        ),
        (
            400,
            r#"{"error":{"code":"context_length_exceeded","message":"maximum context length"}}"#,
            Kind::ResponseStatus,
        ),
        (550, "", Kind::ResponseStatus),
        (502, "", Kind::ResponseStatus),
    ] {
        let failure = format_provider_status_error(
            reqwest::StatusCode::from_u16(status).unwrap(),
            &Default::default(),
            body.as_bytes(),
            None,
            &[],
        );
        assert_eq!(failure.kind, expected, "status={status}");
        assert_eq!(failure.details.as_ref().unwrap()["http_status"], status);
    }
}

#[test]
fn execution_tag_validation_accepts_only_objects() {
    assert!(validate_execution_tag(None).is_ok());
    for tag in [
        json!({}),
        json!({"token":"x","retry":{"attempt":1,"total":5},"custom":[null,true,1]}),
    ] {
        assert!(validate_execution_tag(Some(&tag)).is_ok());
    }
    for tag in [
        json!(null),
        json!("compact"),
        json!([]),
        json!(1),
        json!(true),
    ] {
        assert_eq!(
            validate_execution_tag(Some(&tag)).unwrap_err().kind,
            Kind::InvalidParameters
        );
    }
}

#[tokio::test]
async fn execution_tags_are_message_metadata_and_never_enter_provider_http() {
    for tag in [
        None,
        Some(json!({})),
        Some(
            json!({"token":"private-correlation-token","retry":{"attempt":2,"total":5},"custom":[1,null]}),
        ),
    ] {
        let (url, sender, server, captured) = http_server_with_request().await;
        let mut request = request();
        request.tag = tag.clone();
        let domain = prepare_domain(
            &mut request,
            &route(url.clone()),
            vec![],
            "stable-test-session".into(),
            None,
        )
        .unwrap();
        assert!(request.messages.is_empty());
        let outbound = build_request(domain, &route(url)).unwrap();
        let (fragments, receiver) = mpsc::channel(8);
        let worker = tokio::spawn(read_provider(
            reqwest::Client::new(),
            outbound,
            CancellationToken::new(),
            fragments,
        ));
        sender.send(format!("{}data: {{\"choices\":[{{\"index\":0,\"delta\":{{}},\"finish_reason\":\"stop\"}}]}}\n\ndata: [DONE]\n\n",chat("answer"))).await.unwrap();
        drop(sender);
        let body = captured.await.unwrap();
        assert!(body.get("tag").is_none());
        assert!(!body.to_string().contains("private-correlation-token"));
        let (mut delivery, mut frames) = captured_delivery();
        delivery.tag = request.tag.clone();
        request.tag = Some(json!({"token":"changed-after-delivery"}));
        let gate = Arc::new(Mutex::new(StreamGate::default()));
        receive_stream(
            gate.clone(),
            CancellationToken::new(),
            &mut delivery,
            receiver,
        )
        .await
        .unwrap();
        worker.await.unwrap().unwrap();
        server.await.unwrap();
        let result = std::mem::take(&mut gate.lock().unwrap().accumulator)
            .response()
            .unwrap();
        push_full(&mut delivery, &result);
        let chunk = frame_json(frames.recv().await.unwrap());
        let full = frame_json(frames.recv().await.unwrap());
        for frame in [&chunk, &full] {
            assert!(frame.get("tag").is_some());
            assert_eq!(frame["tag"], json!(tag));
            assert_eq!(frame["generation"], delivery.id);
        }
        assert_eq!(full["message"].get("tag"), tag.as_ref());
    }
}

#[test]
fn inference_domain_accepts_only_conversation_message_types() {
    for kind in ["compact", "inject", "tag", "error"] {
        assert!(serde_json::from_value::<inference_core::InferenceMessage>(
            json!({"type":kind,"content":"value","messages":[],"tag":{}})
        )
        .is_err());
    }
}

fn responses_provider_decoder(provider: &str) -> ProviderDecoder {
    let mut selected = route("http://example.invalid/v1".into());
    selected.provider = provider.into();
    selected.api_type = "responses".into();
    build_request(
        DomainRequest {
            session_identity: "stable-test-session".into(),
            messages: request().messages,
            tools: vec![],
            config: request().config,

            session_extension: None,
        },
        &selected,
    )
    .unwrap()
    .decoder
}

fn decode_provider_events(
    decoder: ProviderDecoder,
    events: &[Value],
) -> Result<InferenceResponse, InferenceError> {
    decode_provider_events_with_diagnostics(decoder, events).0
}

fn decode_provider_events_with_diagnostics(
    mut decoder: ProviderDecoder,
    events: &[Value],
) -> (Result<InferenceResponse, InferenceError>, Vec<String>) {
    let diagnostics = decoder.diagnostics();
    let result = (|| {
        let trace = events
            .iter()
            .map(|event| {
                format!(
                    "event: {}\ndata: {event}\n\n",
                    event["type"].as_str().unwrap()
                )
            })
            .collect::<String>();
        let mut accumulator = ResponseAccumulator::default();
        for byte in trace.as_bytes() {
            for fragment in decoder.push(&[*byte])? {
                accumulator.accept(fragment)?;
            }
        }
        for fragment in decoder.finish()? {
            accumulator.accept(fragment)?;
        }
        accumulator.response()
    })();
    let messages = diagnostics.lock().unwrap().drain(true);
    (result, messages)
}

#[test]
fn responses_queued_preserves_stream_content_usage_and_terminal_checks() {
    let queued =
        json!({"type":"response.queued","response":{"id":"response-test","status":"queued"}});
    let events = [
        json!({"type":"response.created","response":{"id":"response-test"}}),
        queued.clone(),
        queued.clone(),
        json!({"type":"response.in_progress"}),
        json!({"type":"response.output_item.added","output_index":0,"item":{"type":"message","content":[]}}),
        json!({"type":"response.output_text.delta","output_index":0,"delta":"你好"}),
        json!({"type":"response.output_item.done","output_index":0,"item":{"type":"message","content":[{"type":"output_text","text":"你好"}]}}),
        json!({"type":"response.completed","response":{"status":"completed","usage":{"input_tokens":4,"output_tokens":2}}}),
    ];
    let result = decode_events(ApiFormat::Responses, &events).unwrap();
    assert_eq!(result.content.as_deref(), Some("你好"));
    assert_eq!(result.stop_reason, InferenceStopReason::Completed);
    assert_eq!(result.usage.as_ref().unwrap().output_tokens, 2);
    for provider in ["openai", "deepseek", "openrouter"] {
        let result = decode_provider_events(responses_provider_decoder(provider), &events).unwrap();
        assert_eq!(result.content.as_deref(), Some("你好"));
        assert_eq!(result.stop_reason, InferenceStopReason::Completed);
        assert_eq!(result.usage.unwrap().output_tokens, 2);
        assert_eq!(
            decode_provider_events(responses_provider_decoder(provider), &events[..2])
                .unwrap_err()
                .kind,
            Kind::ResponseIncomplete
        );
        assert_eq!(
            decode_provider_events(responses_provider_decoder(provider), &[queued.clone()])
                .unwrap_err()
                .kind,
            Kind::ResponseIncomplete
        );
        let mut after_terminal = events.to_vec();
        after_terminal.push(queued.clone());
        assert_eq!(
            decode_provider_events(responses_provider_decoder(provider), &after_terminal)
                .unwrap_err()
                .kind,
            Kind::ResponseInvalid
        );
    }
}

#[test]
fn responses_metadata_is_consumed_without_changing_content_or_terminal() {
    let metadata = json!({"type":"response.metadata","response_id":"response-test","sequence_number":4,"metadata":{"openai_chatgpt_moderation_metadata":{"private_marker":"adapter-only-metadata"}}});
    let events = vec![
        json!({"type":"response.created","response":{"id":"response-test"}}),
        metadata.clone(),
        json!({"type":"response.output_item.added","output_index":0,"item":{"type":"message","content":[]}}),
        json!({"type":"response.content_part.added","output_index":0,"content_index":0,"part":{"type":"output_text","text":""}}),
        json!({"type":"response.output_text.delta","output_index":0,"delta":"你"}),
        metadata.clone(),
        json!({"type":"response.output_text.delta","output_index":0,"delta":"好"}),
        json!({"type":"response.output_text.done","output_index":0,"text":"你好"}),
        json!({"type":"response.content_part.done","output_index":0,"content_index":0,"part":{"type":"output_text","text":"你好"}}),
        json!({"type":"response.output_item.done","output_index":0,"item":{"type":"message","content":[{"type":"output_text","text":"你好"}]}}),
        json!({"type":"response.completed","response":{"status":"completed","usage":{"input_tokens":4,"output_tokens":2}}}),
    ];
    let result = decode_provider_events(responses_provider_decoder("openai"), &events).unwrap();
    assert_eq!(result.content.as_deref(), Some("你好"));
    assert_eq!(result.stop_reason, InferenceStopReason::Completed);
    assert_eq!(result.usage.unwrap().output_tokens, 2);
    assert_eq!(
        decode_provider_events(
            responses_provider_decoder("openai"),
            &events[..events.len() - 1]
        )
        .unwrap_err()
        .kind,
        Kind::ResponseIncomplete
    );
    let mut after_terminal = events.clone();
    after_terminal.push(metadata.clone());
    assert_eq!(
        decode_provider_events(responses_provider_decoder("openai"), &after_terminal)
            .unwrap_err()
            .kind,
        Kind::ResponseInvalid
    );
    assert_eq!(
        decode_provider_events(responses_provider_decoder("openai"), &[metadata])
            .unwrap_err()
            .kind,
        Kind::ResponseInvalid
    );
    let encoded = serde_json::to_string(
        &decode_provider_events(responses_provider_decoder("openai"), &events).unwrap(),
    )
    .unwrap();
    assert!(!encoded.contains("adapter-only-metadata"));
    assert!(!encoded.contains("moderation_metadata"));
}

#[test]
fn responses_metadata_requires_an_object_and_response_identifier() {
    for event in [
        json!({"type":"response.metadata","response_id":"response-test","metadata":null}),
        json!({"type":"response.metadata","response_id":"response-test","metadata":[]}),
        json!({"type":"response.metadata","response_id":"","metadata":{}}),
        json!({"type":"response.metadata","metadata":{}}),
    ] {
        let events = [json!({"type":"response.created"}), event];
        assert_eq!(
            decode_provider_events(responses_provider_decoder("openai"), &events)
                .unwrap_err()
                .kind,
            Kind::ResponseInvalid
        );
    }
}

#[test]
fn responses_metadata_is_isolated_to_openai_responses() {
    let events = [
        json!({"type":"response.created"}),
        json!({"type":"response.metadata","response_id":"response-test","metadata":{}}),
        json!({"type":"response.output_item.added","output_index":0,"item":{"type":"message","content":[]}}),
        json!({"type":"response.output_text.delta","output_index":0,"delta":"ok"}),
        json!({"type":"response.output_item.done","output_index":0,"item":{"type":"message","content":[{"type":"output_text","text":"ok"}]}}),
        json!({"type":"response.completed","response":{"status":"completed"}}),
    ];
    assert_eq!(
        decode_events(ApiFormat::Responses, &events)
            .unwrap()
            .content
            .as_deref(),
        Some("ok")
    );
    for provider in ["deepseek", "openai"] {
        let (result, diagnostics) =
            decode_provider_events_with_diagnostics(responses_provider_decoder(provider), &events);
        assert_eq!(result.unwrap().stop_reason, InferenceStopReason::Completed);
        assert_eq!(diagnostics.is_empty(), provider == "openai");
        if provider == "deepseek" {
            assert!(diagnostics[0].contains("response.metadata"));
        }
    }

    let mut decoder = responses_provider_decoder("openai");
    decoder
        .push(b"event: response.created\ndata: {\"type\":\"response.created\"}\n\n")
        .unwrap();
    let mismatched = format!("event: response.output_text.delta\ndata: {}\n\n", events[1]);
    assert_eq!(
        decoder.push(mismatched.as_bytes()).err().unwrap().kind,
        Kind::ResponseInvalid
    );
}

#[test]
fn unknown_responses_events_are_reported_without_payloads_or_unsafe_names() {
    for name in [
        "response.future_event".to_owned(),
        "https://user:private@host/event?api_key=secret".to_owned(),
        "response.".to_owned() + &"x".repeat(1000),
    ] {
        let events = [
            json!({"type":"response.created"}),
            json!({"type":name,"private":"not-for-diagnostics"}),
        ];
        let (result, reports) =
            decode_provider_events_with_diagnostics(responses_provider_decoder("openai"), &events);
        assert_eq!(result.unwrap_err().kind, Kind::ResponseIncomplete);
        assert_eq!(reports.len(), 1);
        assert!(reports[0].contains(if name == "response.future_event" {
            "response.future_event"
        } else {
            "<invalid event name>"
        }));
        assert!(!reports[0].contains("api_key"));
        assert!(!reports[0].contains("not-for-diagnostics"));
        assert!(reports[0].len() < 2048);
    }
}

#[test]
fn unknown_responses_reports_keep_context_even_when_a_later_event_fails() {
    let events = [
        json!({"type":"response.created"}),
        json!({"type":"response.output_item.added","output_index":0,"item":{"type":"message","content":[]}}),
        json!({"type":"response.content_part.added","output_index":0}),
        json!({"type":"response.output_text.delta","output_index":0,"delta":"private-body"}),
        json!({"type":"response.output_text.done","output_index":0}),
        json!({"type":"response.content_part.done","output_index":0}),
        json!({"type":"response.output_item.done","output_index":0,"item":{"type":"message","content":[{"type":"output_text","text":"private-body"}]}}),
        json!({"type":"response.metadata","response_id":"private-response","metadata":{"secret":"private-metadata"}}),
        json!({"type":"response.audio.done","sequence_number":10,"output_index":0,"item_id":"private-item","audio":null,"delta":"private-audio","private-key":"private-value"}),
    ];
    let (result, reports) =
        decode_provider_events_with_diagnostics(responses_provider_decoder("openai"), &events);
    assert_eq!(result.unwrap_err().kind, Kind::ResponseIncomplete);
    let report = &reports[0];
    assert!(report.contains("event=response.audio.done;"));
    assert!(report.contains("recent=[response.output_item.added,response.content_part.added,response.output_text.delta,response.output_text.done,response.content_part.done,response.output_item.done,response.metadata,response.audio.done]"));
    assert!(report.contains("output_items(message=1,reasoning=0,function_call=0,open=0)"));
    assert!(report.contains("sequence_number=number"));
    assert!(report.contains("item_id=string(bytes=12)"));
    assert!(report.contains("audio=null"));
    assert!(!report.contains("private-"));
    assert!(report.len() < 2048);
    let mut failing = events.to_vec();
    failing.push(json!({"type":"response.output_text.delta","output_index":255,"delta":"invalid"}));
    let mut decoder = responses_provider_decoder("openai");
    let diagnostics = decoder.diagnostics();
    let trace = failing
        .iter()
        .map(|event| format!("data: {event}\n\n"))
        .collect::<String>();
    assert_eq!(
        decoder.push(trace.as_bytes()).err().unwrap().kind,
        Kind::ResponseInvalid
    );
    assert_eq!(diagnostics.lock().unwrap().drain(true), reports);
}

#[test]
fn repeated_responses_notifications_do_not_evict_useful_report_context() {
    let mut events = vec![json!({"type":"response.created"})];
    events.extend((0..100).map(|_| json!({"type":"response.queued"})));
    events.push(json!({"type":"response.audio.done"}));
    let (result, reports) =
        decode_provider_events_with_diagnostics(responses_provider_decoder("openai"), &events);
    assert_eq!(result.unwrap_err().kind, Kind::ResponseIncomplete);
    assert!(reports[0].contains("recent=[response.created,response.queued,response.audio.done]"));
}

fn compatible_responses_trace() -> Vec<Value> {
    vec![
        json!({"type":"response.created"}),
        json!({"type":"response.output_item.added","output_index":0,"item":{"type":"message","content":[]}}),
        json!({"type":"response.output_text.delta","output_index":0,"delta":"OK"}),
        json!({"type":"response.output_item.done","output_index":0,"item":{"type":"message","content":[{"type":"output_text","text":"OK"}]}}),
        json!({"type":"response.completed","response":{"status":"completed","usage":{"input_tokens":4,"output_tokens":2}}}),
    ]
}

fn created(id: &str, status: &str) -> Value {
    json!({"type":"response.created","sequence_number":0,"response":{"id":id,"status":status,"output":[]}})
}

#[test]
fn responses_replay_and_queued_handoff_keep_one_real_output() {
    let first = created("resp_queue", "queued");
    let next = created("resp_real", "in_progress");
    let mut trace = compatible_responses_trace();
    trace.splice(
        0..1,
        [
            first.clone(),
            first,
            json!({"type":"response.queued","response":{"id":"resp_queue","status":"queued"}}),
            json!({"type":"response.audio.delta","sequence_number":2,"delta":"private-audio"}),
            next,
        ],
    );
    trace.last_mut().unwrap()["response"]["id"] = json!("resp_real");
    for provider in ["openai", "deepseek", "openrouter"] {
        let (result, reports) =
            decode_provider_events_with_diagnostics(responses_provider_decoder(provider), &trace);
        let response = result.unwrap();
        assert_eq!(response.content.as_deref(), Some("OK"));
        assert_eq!(response.usage.unwrap().output_tokens, 2);
        let reports = reports.join("\n");
        for field in [
            "action=ignore_replay",
            "action=queued_handoff",
            "id=resp_queue,status=queued,sequence_number=0",
            "id=resp_real,status=in_progress",
            "elapsed_ms=",
            "recent=[response.created,response.queued,response.audio.delta,response.created]",
            "output_items=0",
        ] {
            assert!(reports.contains(field), "{reports}");
        }
        assert!(!reports.contains("private-audio"));
    }
    assert_eq!(
        decode_events(ApiFormat::Responses, &trace[..5])
            .unwrap_err()
            .kind,
        Kind::ResponseIncomplete
    );
    trace.last_mut().unwrap()["response"]["id"] = json!("resp_queue");
    assert_eq!(
        decode_events(ApiFormat::Responses, &trace)
            .unwrap_err()
            .kind,
        Kind::ResponseInvalid
    );
}

#[test]
fn responses_duplicate_rejects_ambiguous_or_bound_streams() {
    let first = created("resp_queue", "queued");
    let queued = json!({"type":"response.queued"});
    let next = created("resp_real", "in_progress");
    let missing = json!({"type":"response.created"});
    let mut changed = first.clone();
    changed["response"]["model"] = json!("private-model");
    let mut nonempty = first.clone();
    nonempty["response"]["output"] = json!([{"type":"message"}]);
    for trace in [
        vec![missing.clone(), missing],
        vec![first.clone(), changed],
        vec![first.clone(), next.clone()],
        vec![nonempty, queued.clone(), next.clone()],
        vec![
            first.clone(),
            queued.clone(),
            created("resp_queue", "in_progress"),
        ],
        vec![first.clone(), queued.clone(), next.clone(), next.clone()],
        vec![
            first.clone(),
            queued.clone(),
            json!({"type":"response.audio.delta","output_index":0,"delta":"private-audio"}),
            next.clone(),
        ],
        vec![
            first.clone(),
            json!({"type":"response.metadata","response_id":"resp_queue","metadata":{}}),
            queued.clone(),
            next.clone(),
        ],
        vec![
            first.clone(),
            json!({"type":"response.in_progress"}),
            queued.clone(),
            next,
        ],
    ] {
        let (result, reports) =
            decode_provider_events_with_diagnostics(responses_provider_decoder("openai"), &trace);
        assert_eq!(result.unwrap_err().kind, Kind::ResponseInvalid);
        assert!(reports.last().unwrap().contains("action=reject"));
        assert!(!reports.join(" ").contains("private-"));
    }
}

#[test]
fn responses_replay_never_resets_started_items() {
    let first = created("resp_real", "in_progress");
    for (item, delta, field) in [
        (json!({"type":"message"}), None, "text=false"),
        (
            json!({"type":"message"}),
            Some("response.output_text.delta"),
            "text=true",
        ),
        (
            json!({"type":"reasoning","id":"rs_1"}),
            Some("response.reasoning_text.delta"),
            "reasoning=true",
        ),
        (
            json!({"type":"function_call","call_id":"call_1","name":"test","arguments":""}),
            None,
            "function_call=true",
        ),
    ] {
        let mut trace = vec![
            first.clone(),
            json!({"type":"response.output_item.added","output_index":0,"item":item}),
        ];
        if let Some(kind) = delta {
            trace.push(json!({"type":kind,"output_index":0,"delta":"private-text"}));
        }
        trace.push(first.clone());
        let (result, reports) =
            decode_provider_events_with_diagnostics(responses_provider_decoder("openai"), &trace);
        assert_eq!(result.unwrap_err().kind, Kind::ResponseInvalid);
        let report = reports.last().unwrap();
        assert!(
            report.contains("action=reject")
                && report.contains("output_items=1")
                && report.contains(field)
        );
        assert!(!report.contains("private-text"));
    }
}

#[test]
fn unknown_responses_events_continue_supported_content_without_becoming_terminal() {
    for provider in ["openai", "deepseek", "openrouter"] {
        let mut events = compatible_responses_trace();
        events.insert(0, json!({"type":"response.future_before_start"}));
        events.insert(
            3,
            json!({"type":"response.audio.delta","delta":"private-audio"}),
        );
        events.insert(4, json!({"type":"response.audio.done"}));
        events.push(json!({"type":"response.future_after_terminal"}));
        let (result, reports) =
            decode_provider_events_with_diagnostics(responses_provider_decoder(provider), &events);
        let response = result.unwrap();
        assert_eq!(response.content.as_deref(), Some("OK"));
        assert_eq!(response.stop_reason, InferenceStopReason::Completed);
        assert_eq!(response.usage.as_ref().unwrap().output_tokens, 2);
        assert_eq!(reports.len(), 4);
        assert!(reports
            .iter()
            .any(|message| message.contains("response.audio.delta")));
        assert!(!serde_json::to_string(&response)
            .unwrap()
            .contains("private-audio"));
        assert!(!reports.join(" ").contains("private-audio"));
        let (result, reports) = decode_provider_events_with_diagnostics(
            responses_provider_decoder(provider),
            &events[..5],
        );
        assert_eq!(result.unwrap_err().kind, Kind::ResponseIncomplete);
        assert!(!reports.is_empty());
    }
}

#[test]
fn unsupported_responses_items_and_parts_are_reported_beside_supported_text() {
    let mut events = compatible_responses_trace();
    events.insert(2, json!({"type":"response.output_item.added","output_index":1,"item":{"type":"future_media","status":"future","data":"private-media"}}));
    events.insert(3, json!({"type":"response.content_part.added","output_index":0,"content_index":1,"part":{"type":"output_audio","data":"private-audio"}}));
    events[5]["item"]["content"]
        .as_array_mut()
        .unwrap()
        .push(json!({"type":"output_audio","data":"private-audio"}));
    events.last_mut().unwrap()["response"]["output"] = json!([{ "type":"message","content":[{"type":"output_text","text":"OK"},{"type":"output_audio","data":"private-audio"}]},{"type":"future_media","status":"future","content":["private-media"]}]);
    let (result, reports) =
        decode_provider_events_with_diagnostics(responses_provider_decoder("openai"), &events);
    let response = result.unwrap();
    assert_eq!(response.content.as_deref(), Some("OK"));
    assert!(reports
        .iter()
        .any(|message| message.contains("future_media")));
    assert!(reports
        .iter()
        .any(|message| message.contains("output_audio")));
    let encoded = serde_json::to_string(&response).unwrap();
    assert!(!encoded.contains("private-"));
    assert!(!encoded.contains("future_media"));
    assert!(!encoded.contains("output_audio"));
    assert!(!reports.join(" ").contains("private-"));
}

#[test]
fn unfamiliar_native_metadata_is_reported_and_excluded_from_captured_items() {
    let mut events = compatible_responses_trace();
    events[1]["item"]["phase"] = json!("future_phase");
    events[1]["item"]["status"] = json!("future_status");
    events[3]["item"]["phase"] = json!("future_phase");
    events[3]["item"]["status"] = json!("future_status");
    let (result, reports) =
        decode_provider_events_with_diagnostics(responses_provider_decoder("openai"), &events);
    let response = result.unwrap();
    assert_eq!(response.content.as_deref(), Some("OK"));
    assert!(reports
        .iter()
        .any(|message| message.contains("phase=unknown string")));
    assert!(reports
        .iter()
        .any(|message| message.contains("status=unknown string")));
    let encoded = serde_json::to_string(&response).unwrap();
    assert!(!encoded.contains("future_phase"));
    assert!(!encoded.contains("future_status"));
    assert!(!reports.join(" ").contains("future_phase"));
    assert!(!reports.join(" ").contains("future_status"));
}

#[test]
fn messages_unknown_events_blocks_and_deltas_are_reported_without_losing_text() {
    let mut selected = route("http://example.invalid/v1".into());
    selected.provider = "anthropic".into();
    selected.api_type = "messages".into();
    let decoder = build_request(
        DomainRequest {
            session_identity: "diagnostic-session".into(),
            messages: request().messages,
            tools: vec![],
            config: request().config,
            session_extension: None,
        },
        &selected,
    )
    .unwrap()
    .decoder;
    let events = [
        json!({"type":"future_event","data":"private-payload"}),
        json!({"type":"message_start","message":{"role":"assistant","content":[],"usage":{"input_tokens":4,"output_tokens":0}}}),
        json!({"type":"content_block_start","index":0,"content_block":{"type":"future_media","data":"private-media"}}),
        json!({"type":"content_block_delta","index":0,"delta":{"type":"future_delta","data":"private-media"}}),
        json!({"type":"content_block_start","index":1,"content_block":{"type":"text","text":""}}),
        json!({"type":"content_block_delta","index":1,"delta":{"type":"future_delta","data":"private-media"}}),
        json!({"type":"content_block_delta","index":1,"delta":{"type":"text_delta","text":"OK"}}),
        json!({"type":"content_block_stop","index":1}),
        json!({"type":"message_delta","delta":{"stop_reason":"end_turn"},"usage":{"output_tokens":2}}),
        json!({"type":"message_stop"}),
    ];
    let (result, reports) = decode_provider_events_with_diagnostics(decoder, &events);
    let response = result.unwrap();
    assert_eq!(response.content.as_deref(), Some("OK"));
    assert!(reports
        .iter()
        .any(|message| message.contains("future_event")));
    assert!(reports
        .iter()
        .any(|message| message.contains("future_media")));
    assert!(reports
        .iter()
        .any(|message| message.contains("future_delta")));
    assert!(!reports.join(" ").contains("private-"));
    let encoded = serde_json::to_string(&response).unwrap();
    assert!(!encoded.contains("future_media"));
    assert!(!encoded.contains("private-"));
}

#[test]
fn messages_unknown_deltas_still_require_an_existing_open_block() {
    for closed in [false, true] {
        let mut selected = route("http://example.invalid/v1".into());
        selected.provider = "anthropic".into();
        selected.api_type = "messages".into();
        let decoder = build_request(
            DomainRequest {
                session_identity: "diagnostic-session".into(),
                messages: request().messages,
                tools: vec![],
                config: request().config,
                session_extension: None,
            },
            &selected,
        )
        .unwrap()
        .decoder;
        let mut events = vec![
            json!({"type":"message_start","message":{"role":"assistant","content":[],"usage":{"input_tokens":4,"output_tokens":0}}}),
        ];
        if closed {
            events.push(json!({"type":"content_block_start","index":0,"content_block":{"type":"text","text":"OK"}}));
            events.push(json!({"type":"content_block_stop","index":0}));
        }
        events
            .push(json!({"type":"content_block_delta","index":0,"delta":{"type":"future_delta"}}));
        assert_eq!(
            decode_provider_events(decoder, &events).unwrap_err().kind,
            Kind::ResponseInvalid
        );
    }
}

#[tokio::test]
async fn failed_final_diagnostic_write_remains_visible_beside_missing_terminal() {
    let directory = tempfile::tempdir().unwrap();
    let storage = storage_core::open_storage(
        &directory.path().join("state.sqlite"),
        &directory.path().join("setting.toml"),
        "",
    )
    .unwrap();
    storage_core::close_storage(&storage).unwrap();
    let (url, sender, server) = http_server().await;
    let mut selected = route(url);
    selected.api_type = "responses".into();
    let outbound = build_request(
        DomainRequest {
            session_identity: "diagnostic-session".into(),
            messages: request().messages,
            tools: vec![],
            config: request().config,
            session_extension: None,
        },
        &selected,
    )
    .unwrap();
    let (fragments, _receiver) = mpsc::channel(FRAGMENT_CAPACITY);
    sender
        .send(
            "data: {\"type\":\"response.created\"}\n\ndata: {\"type\":\"response.audio.done\"}"
                .into(),
        )
        .await
        .unwrap();
    drop(sender);
    let failure = read_provider_with_diagnostics(
        reqwest::Client::new(),
        outbound,
        CancellationToken::new(),
        fragments,
        (Duration::from_secs(2), Duration::from_secs(2)),
        ProviderDiagnosticSink {
            storage: Some(storage),
            context: json!({"request_id":"test-request"}),
        },
    )
    .await
    .unwrap_err();
    server.await.unwrap();
    assert_eq!(failure.kind, Kind::CleanupFailed);
    assert!(failure.message.contains("reports could not be persisted"));
    assert!(failure
        .message
        .contains("original inference failure: ResponseIncomplete"));
}

#[test]
fn provider_reports_coalesce_repetition_and_bound_distinct_behavior_count() {
    let mut events = compatible_responses_trace();
    for index in 0..40 {
        for _ in 0..3 {
            events.insert(1, json!({"type":format!("response.future_{index}")}));
        }
    }
    let (result, reports) =
        decode_provider_events_with_diagnostics(responses_provider_decoder("openai"), &events);
    assert_eq!(result.unwrap().content.as_deref(), Some("OK"));
    assert_eq!(reports.len(), 33);
    assert!(reports
        .last()
        .unwrap()
        .contains("88 additional unknown behaviors coalesced"));
}

#[tokio::test]
async fn real_http_unknown_behavior_uses_bound_agent_logs_and_existing_commit_probe() {
    let directory = tempfile::tempdir().unwrap();
    let storage = storage_core::open_storage(
        &directory.path().join("state.sqlite"),
        &directory.path().join("setting.toml"),
        "",
    )
    .unwrap();
    let changes = storage_core::subscribe_record_changes(&storage);
    let (url, sender, server) = http_server().await;
    let mut selected = route(url);
    selected.api_type = "responses".into();
    selected.api_key = "diagnostic-secret-token".into();
    let outbound = build_request(
        DomainRequest {
            session_identity: "diagnostic-session".into(),
            messages: request().messages,
            tools: vec![],
            config: request().config,
            session_extension: None,
        },
        &selected,
    )
    .unwrap();
    let (fragments, mut receiver) = mpsc::channel(FRAGMENT_CAPACITY);
    let mut events = compatible_responses_trace();
    events.insert(
        2,
        json!({"type":"response.diagnostic-secret-token","delta":"private-payload"}),
    );
    let mut trace = events
        .iter()
        .map(|event| format!("data: {event}\n\n"))
        .collect::<String>();
    // A trailing event without a newline is decoded during finish, after the
    // decoder is consumed; its diagnostic still belongs to this request.
    trace.push_str("data: {\"type\":\"response.audio.done\"}");
    sender.send(trace).await.unwrap();
    drop(sender);
    read_provider_with_diagnostics(
        reqwest::Client::new(),
        outbound,
        CancellationToken::new(),
        fragments,
        (Duration::from_secs(2), Duration::from_secs(2)),
        ProviderDiagnosticSink {
            storage: Some(storage.clone()),
            context: json!({"agent":"test-agent","request_id":"test-request","turn":"test-turn"}),
        },
    )
    .await
    .unwrap();
    server.await.unwrap();
    let mut accumulator = ResponseAccumulator::default();
    while let Some(fragment) = receiver.recv().await {
        accumulator.accept(fragment).unwrap();
    }
    assert_eq!(
        accumulator.response().unwrap().content.as_deref(),
        Some("OK")
    );
    let logs = storage_core::read_agent_logs(&storage, None, 100).unwrap();
    assert_eq!(logs.len(), 2);
    assert!(changes.has_changed().unwrap());
    assert_eq!(logs[0].record.level, storage_core::AgentLogLevel::Warn);
    assert_eq!(logs[0].record.source, storage_core::AgentLogSource::Host);
    assert_eq!(logs[0].record.stage, "inference.decode");
    assert_eq!(
        logs[0].record.context_json.as_ref().unwrap()["request_id"],
        "test-request"
    );
    let encoded = serde_json::to_string(&logs).unwrap();
    assert!(!encoded.contains("diagnostic-secret-token"));
    assert!(!encoded.contains("private-payload"));
    assert!(encoded.contains("[REDACTED]"));
    assert!(encoded.contains("response.audio.done"));
}

#[test]
fn openai_stream_failure_retry_advice_survives_redaction() {
    for (event, expected) in [
        (
            json!({"type":"response.failed","response":{"error":{"code":"upstream_error","message":"E5 response stream ended before a complete response"}}}),
            true,
        ),
        (
            json!({"type":"error","error":{"code":"stream_read_error","type":"upstream_error"}}),
            true,
        ),
        (
            json!({"type":"error","error":{"type":"server_error"}}),
            true,
        ),
        (
            json!({"type":"error","error":{"code":"insufficient_balance_error","type":"upstream_error"}}),
            false,
        ),
        (
            json!({"type":"error","code":"unknown","retryable":true}),
            false,
        ),
    ] {
        let failure =
            decode_provider_events(responses_provider_decoder("openai"), &[event]).unwrap_err();
        let safe = safe_stream_error(failure, &[]);
        assert_eq!(safe.kind, Kind::ProviderError);
        assert_eq!(safe.details.unwrap()["retryable"], expected);
    }
}

#[test]
fn openai_failed_events_extract_only_error_code_and_message() {
    for event in [
        json!({"type":"error","code":"server_is_overloaded","message":"capacity exhausted","debug":"not-for-domain"}),
        json!({"type":"error","error":{"code":"slow_down","message":"retry later","debug":"not-for-domain"}}),
        json!({"type":"response.failed","response":{"error":{"code":"server_is_overloaded","message":"capacity exhausted","debug":"not-for-domain"}}}),
    ] {
        let events = [json!({"type":"response.created"}), event];
        let failure =
            decode_provider_events(responses_provider_decoder("openai"), &events).unwrap_err();
        assert_eq!(failure.kind, Kind::ProviderError);
        assert!(
            failure.message.contains("server_is_overloaded")
                || failure.message.contains("slow_down")
        );
        assert!(!failure.message.contains("not-for-domain"));
        assert!(failure.details.as_ref().unwrap()["provider_code"].is_string());
        assert_eq!(
            failure.details.as_ref().unwrap().as_object().unwrap().len(),
            2
        );
        let generic = decode_events(ApiFormat::Responses, &events).unwrap_err();
        assert_eq!(generic.message, "provider reported stream failure");
        let deepseek =
            decode_provider_events(responses_provider_decoder("deepseek"), &events).unwrap_err();
        assert_eq!(deepseek.message, "provider reported stream failure");
    }
}

#[test]
fn stream_errors_redact_credentials_before_applying_message_budget() {
    let key = "private-key-crossing-message-budget";
    let mut headers = reqwest::header::HeaderMap::new();
    headers.insert(
        "authorization",
        reqwest::header::HeaderValue::from_str(&format!("Bearer {key}")).unwrap(),
    );
    let secrets = provider_error_secrets(&headers);
    let failure = InferenceError::new(
        Kind::ResponseInvalid,
        format!(
            "{}{} https://provider.invalid/secret",
            "x".repeat(MAX_STATUS_ERROR_BYTES - 8),
            key
        ),
    );
    let failure = safe_stream_error(failure, &secrets);
    assert!(failure.message.chars().count() <= MAX_STATUS_ERROR_BYTES);
    assert!(!failure.message.contains("private-"));
    assert!(!failure.message.contains("provider.invalid"));
}

#[test]
fn stream_errors_redact_each_provider_credential_and_preserve_safe_machine_fields() {
    for (header, value, secret) in [
        ("api-key", "azure-private-fixture-key", "azure-private-fixture-key"),
        ("x-goog-api-key", "google-private-fixture-key", "google-private-fixture-key"),
        ("x-amz-security-token", "aws-private-fixture-session", "aws-private-fixture-session"),
        (
            "authorization",
            "AWS4-HMAC-SHA256 Credential=AKIDFIXTUREONLY/20261208/us-east-1/bedrock/aws4_request, SignedHeaders=host;x-amz-date, Signature=fixture-signature",
            "AKIDFIXTUREONLY",
        ),
    ] {
        let mut headers = reqwest::header::HeaderMap::new();
        headers.insert(
            reqwest::header::HeaderName::from_bytes(header.as_bytes()).unwrap(),
            reqwest::header::HeaderValue::from_str(value).unwrap(),
        );
        let secrets = provider_error_secrets(&headers);
        let mut failure = InferenceError::new(
            Kind::ResponseInvalid,
            format!("provider reported stream failure: busy; credential {secret}"),
        );
        failure.details = Some(json!({
            "provider_code":"server_is_overloaded",
            "provider_type":"server_error",
            "request_id":format!("request-{secret}"),
        }));
        let safe = safe_stream_error(failure, &secrets);
        assert_eq!(safe.kind, Kind::ResponseInvalid);
        assert_eq!(safe.message, "provider reported stream failure: busy; credential [REDACTED]");
        assert_eq!(safe.details, Some(json!({
            "provider_code":"server_is_overloaded",
            "provider_type":"server_error",
            "request_id":"request-[REDACTED]",
        })));
        let serialized = serde_json::to_string(&safe).unwrap();
        assert!(!serialized.contains(secret), "{header}");
        assert!(!serialized.contains(value), "{header}");
    }
}

#[test]
fn every_http_failure_exposes_safe_status_and_machine_fields() {
    for status in [400, 401, 402, 403, 408, 425, 429, 500, 501, 502, 503, 504] {
        let retryable = matches!(status, 408 | 425 | 429 | 500 | 502 | 503 | 504);
        let body=br#"{"error":{"code":"machine_code","type":"machine_type","request_id":"request-correlation","message":"busy","unknown":"private-payload"}}"#;
        let failure = format_provider_status_error(
            reqwest::StatusCode::from_u16(status).unwrap(),
            &Default::default(),
            body,
            None,
            &[],
        );
        assert_eq!(failure.kind, Kind::ResponseStatus);
        assert_eq!(
            failure.details,
            Some(
                json!({"http_status":status,"retryable":retryable,"provider_code":"machine_code","provider_type":"machine_type","request_id":"request-correlation"})
            )
        );
        assert!(!serde_json::to_string(&failure)
            .unwrap()
            .contains("private-payload"));
    }
    let failure = format_provider_status_error(
        reqwest::StatusCode::TOO_MANY_REQUESTS,
        &Default::default(),
        b"",
        None,
        &[],
    );
    assert_eq!(
        failure.details,
        Some(json!({"http_status":429,"retryable":true}))
    );
}

#[test]
fn stream_machine_details_are_vendor_bound_and_sanitized_at_http_boundary() {
    let event = json!({"type":"response.failed","request_id":"outer-id","response":{"error":{"code":"server_is_overloaded","type":"server_error","message":"capacity exhausted","debug":"private-payload"}}});
    let events = [json!({"type":"response.created"}), event];
    let failure =
        decode_provider_events(responses_provider_decoder("openai"), &events).unwrap_err();
    assert_eq!(
        failure.details,
        Some(
            json!({"provider_code":"server_is_overloaded","provider_type":"server_error","request_id":"outer-id","retryable":true})
        )
    );
    assert!(
        decode_provider_events(responses_provider_decoder("deepseek"), &events)
            .unwrap_err()
            .details
            .is_none()
    );
    let missing = [
        json!({"type":"response.created"}),
        json!({"type":"error","message":"failed"}),
    ];
    assert_eq!(
        decode_provider_events(responses_provider_decoder("openai"), &missing)
            .unwrap_err()
            .details,
        Some(json!({"retryable":false}))
    );

    let secret = "actual-private-credential";
    let mut failure = InferenceError::new(Kind::ResponseInvalid, "safe message");
    failure.details = Some(
        json!({"provider_code":format!("{}{}", "x".repeat(45),secret),"provider_type":format!("Bearer {secret}"),"request_id":"https://user:password@private.invalid/key","unknown":secret,"message":secret}),
    );
    let failure = safe_stream_error(failure, &[secret.into(), format!("Bearer {secret}")]);
    let details = failure.details.unwrap();
    assert_eq!(details.as_object().unwrap().len(), 3);
    assert!(details["provider_code"].as_str().unwrap().chars().count() <= 48);
    assert_eq!(details["request_id"], "[URL REDACTED]");
    let encoded = details.to_string();
    assert!(!encoded.contains("actual-private"));
    assert!(!encoded.contains("private.invalid"));
    assert!(!encoded.contains("unknown"));
    assert!(!encoded.contains("message"));
}

#[test]
fn unsupported_terminal_reasons_fail_in_each_stream_decoder() {
    let traces = [
        (
            ApiFormat::ChatCompletions,
            format!(
                "data: {}\n\ndata: [DONE]\n\n",
                json!({"choices":[{"index":0,"delta":{"content":"answer"},"finish_reason":"retry"}]})
            ),
        ),
        (
            ApiFormat::Messages,
            format!(
                "data: {}\n\ndata: {}\n\n",
                json!({"type":"message_start","message":{"role":"assistant","content":[],"usage":{"input_tokens":1,"output_tokens":0}}}),
                json!({"type":"message_delta","delta":{"stop_reason":"compact"},"usage":{"output_tokens":0}})
            ),
        ),
        (
            ApiFormat::Responses,
            format!(
                "data: {}\n\ndata: {}\n\n",
                json!({"type":"response.created"}),
                json!({"type":"response.incomplete","response":{"status":"incomplete","incomplete_details":{"reason":"custom-finish"}}})
            ),
        ),
    ];
    for (format, trace) in traces {
        let failure = FormatDecoder::new(format)
            .push(trace.as_bytes())
            .err()
            .unwrap();
        assert_eq!(failure.kind, Kind::ResponseInvalid);
        assert!(failure.message.contains("stop reason"));
    }
}

#[test]
fn response_extensions_survive_accumulation_and_full_message_without_session_leak() {
    let extension = json!({"format":"opaque-vendor", "items":[{"signature":"opaque"}]})
        .as_object()
        .unwrap()
        .clone();
    let mut accumulator = ResponseAccumulator::default();
    accumulator
        .accept(ProviderFragment::Content("answer".into()))
        .unwrap();
    accumulator
        .accept(ProviderFragment::Extension(extension.clone()))
        .unwrap();
    accumulator
        .accept(ProviderFragment::SessionExtension(
            "private-session-state".into(),
        ))
        .unwrap();
    accumulator
        .accept(ProviderFragment::Finished(InferenceStopReason::Completed))
        .unwrap();
    let response = accumulator.response().unwrap();
    assert_eq!(response.extension, Some(extension.clone()));
    assert_eq!(
        response.session_extension.as_deref(),
        Some("private-session-state")
    );
    let (mut delivery, mut frames) = captured_delivery();
    push_full(&mut delivery, &response);
    let full = frame_json(frames.try_recv().unwrap());
    assert_eq!(full["message"]["extension"], Value::Object(extension));
    assert!(!full.to_string().contains("private-session-state"));
    assert!(full["message"].get("session_extension").is_none());
    let frozen = StreamGate {
        accumulator: ResponseAccumulator {
            extension: response.extension,
            session_extension: response.session_extension,
            ..Default::default()
        },
        ..Default::default()
    };
    let response = frozen_response(&Arc::new(Mutex::new(frozen)));
    assert!(response.extension.is_none());
    assert!(response.session_extension.is_none());
}

#[tokio::test]
async fn session_extension_commits_only_to_the_current_live_agent_request() {
    for rejected in [
        "accepted",
        "cancelled",
        "retired",
        "replaced-instance",
        "replaced-request",
        "closing",
    ] {
        let mut app = inference_app();
        let entity = app.world_mut().spawn();
        let component = Agent::new(entity, entity, "task".into(), std::env::temp_dir());
        let instance = component.instance().to_owned();
        let session_identity = component.session_identity().to_owned();
        app.world_mut().insert_component(entity, component);
        let mut request = request();
        request.agent = entity;
        let source = Arc::new(std::sync::atomic::AtomicBool::new(true));
        let task = tokio::spawn(async {
            std::future::pending::<()>().await;
        });
        let abort = task.abort_handle();
        let handle = attach_handle(
            InferenceHandle {
                request_id: request.id.clone(),
                turn: None,
                cancel: request.cancel.clone(),
                stop_stream: Arc::new(|| {}),
                task: Arc::new(inference_core::InferenceTaskState::default()),
                source_alive: source.clone(),
            },
            task,
        );
        app.world_mut().insert_component(
            entity,
            ActiveInference {
                current: Some(handle.clone()),
            },
        );
        let world_access = Arc::new(app.world().event_sender());
        let context = InferenceContext {
            request: request.clone(),
            reply: None,
            http_request: None,
            model_config: None,
            tools: vec![],
            session_extension: None,
            session_identity: session_identity.clone(),
            session_source: Some(SessionSource::from_route(&route(
                "http://example.invalid/v1".into(),
            ))),
            agent_instance: instance.clone(),
            world: Arc::downgrade(&world_access),
            deadline: tokio::time::Instant::now() + Duration::from_secs(5),
            client: reqwest::Client::new(),
            gate: Arc::new(Mutex::new(StreamGate::default())),
            delivery: StreamDelivery {
                source_alive: source.clone(),
                ..delivery()
            },
            cleanup_gate: None,
        };
        match rejected {
            "cancelled" => request.cancel.cancel(),
            "retired" => source.store(false, std::sync::atomic::Ordering::Release),
            "replaced-instance" => {
                app.world_mut().insert_component(
                    entity,
                    Agent::new(entity, entity, "replacement".into(), std::env::temp_dir()),
                );
            }
            "replaced-request" => {
                app.world_mut()
                    .get_component_mut::<ActiveInference>(entity)
                    .unwrap()
                    .current
                    .as_mut()
                    .unwrap()
                    .request_id = "replacement".into()
            }
            "closing" => {
                app.world_mut().agent_begin_close(entity).unwrap();
            }
            _ => (),
        }
        let mut committed = Box::pin(commit_session_extension(&context, "next-session".into()));
        let result = tokio::time::timeout(Duration::from_secs(2), async {
            loop {
                if let Some(value) = committed.as_mut().now_or_never() {
                    break value;
                }
                app.tick();
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        if rejected == "accepted" {
            result.unwrap();
            let component = app.world().get_component::<Agent>(entity).unwrap();
            let stored = component.session_extension().unwrap();
            assert_ne!(stored, "next-session");
            assert_eq!(
                context
                    .session_source
                    .as_ref()
                    .unwrap()
                    .unwrap(Some(stored))
                    .unwrap(),
                Some("next-session".into())
            );
            assert_eq!(component.session_identity(), context.session_identity);
        } else {
            assert_eq!(result.unwrap_err().kind, Kind::Cancelled);
            assert_eq!(
                app.world()
                    .get_component::<Agent>(entity)
                    .unwrap()
                    .session_extension(),
                None
            );
        }
        handle.cancel();
        abort.abort();
        handle.wait_finished().await.unwrap_err();
    }
}

#[test]
fn opaque_response_extensions_share_the_existing_byte_budget() {
    for fragment in [
        ProviderFragment::Extension(json!({"opaque":"payload"}).as_object().unwrap().clone()),
        ProviderFragment::SessionExtension("session-state".into()),
    ] {
        let mut accumulator = ResponseAccumulator {
            bytes: MAX_RESPONSE_BYTES - 1,
            ..Default::default()
        };
        assert_eq!(
            accumulator.accept(fragment).unwrap_err().kind,
            Kind::ResponseTooLarge
        );
        assert!(accumulator.extension.is_none());
        assert!(accumulator.session_extension.is_none());
    }
}

fn replay_input(response: InferenceResponse) -> DomainRequest {
    DomainRequest {
        session_identity: "stable-test-session".into(),
        messages: vec![
            InferenceMessage::User {
                content: "hello".into(),
                images: vec![],
                extension: None,
            },
            InferenceMessage::Assistant {
                reasoning: response.reasoning,
                content: response.content,
                tool_calls: response.tool_calls,
                extension: response.extension,
            },
            InferenceMessage::User {
                content: "continue".into(),
                images: vec![],
                extension: None,
            },
        ],
        tools: vec![],
        config: InferenceParameters {
            model: "model".into(),
            ..request().config
        },
        session_extension: None,
    }
}

fn native_decoder(selected: &ModelRoute) -> ProviderDecoder {
    build_request(
        DomainRequest {
            session_identity: "stable-test-session".into(),
            messages: request().messages,
            tools: vec![],
            config: InferenceParameters {
                model: selected.model.clone(),
                ..request().config
            },
            session_extension: None,
        },
        selected,
    )
    .unwrap()
    .decoder
}

#[test]
fn responses_native_reasoning_and_item_identity_replay_only_for_matching_source_and_semantics() {
    let mut selected = route("http://example.invalid/v1".into());
    selected.api_type = "responses".into();
    let events = [
        json!({"type":"response.created","response":{"id":"resp-native"}}),
        json!({"type":"response.output_item.added","output_index":0,"item":{"type":"reasoning","id":"rs-native","summary":[]}}),
        json!({"type":"response.reasoning_summary_text.delta","output_index":0,"delta":"visible thought"}),
        json!({"type":"response.output_item.done","output_index":0,"item":{"type":"reasoning","id":"rs-native","summary":[{"type":"summary_text","text":"visible thought"}],"encrypted_content":"opaque-encrypted-parity"}}),
        json!({"type":"response.output_item.added","output_index":1,"item":{"type":"message","id":"msg-native","role":"assistant","content":[]}}),
        json!({"type":"response.output_text.delta","output_index":1,"delta":"visible answer"}),
        json!({"type":"response.output_item.done","output_index":1,"item":{"type":"message","id":"msg-native","role":"assistant","status":"completed","phase":"final_answer","content":[{"type":"output_text","text":"visible answer","annotations":[]}]}}),
        json!({"type":"response.completed","response":{"status":"completed","usage":{"input_tokens":128,"output_tokens":16,"input_tokens_details":{"cached_tokens":96}}}}),
    ];
    let response = decode_provider_events(native_decoder(&selected), &events).unwrap();
    assert_eq!(response.reasoning.as_deref(), Some("visible thought"));
    assert_eq!(response.content.as_deref(), Some("visible answer"));
    assert_eq!(response.usage.as_ref().unwrap().cache_hit_tokens, Some(96));
    let extension =
        serde_json::to_string(response.extension.as_ref().expect("native reply extension"))
            .unwrap();
    assert!(extension.contains("opaque-encrypted-parity"));
    assert!(!extension.contains("visible thought"));
    assert!(!extension.contains("visible answer"));
    let input = replay_input(response);
    let original = input.clone();
    let body: Value =
        serde_json::from_slice(&build_request(input.clone(), &selected).unwrap().body).unwrap();
    assert_eq!(body["input"][1]["type"], "reasoning");
    assert_eq!(body["input"][1]["id"], "rs-native");
    assert_eq!(
        body["input"][1]["encrypted_content"],
        "opaque-encrypted-parity"
    );
    assert_eq!(body["input"][2]["id"], "msg-native");
    assert_eq!(body["input"][2]["phase"], "final_answer");
    assert_eq!(body["input"][2]["content"][0]["text"], "visible answer");
    assert_eq!(input, original);
    for changed in [
        "model",
        "endpoint",
        "credential",
        "api",
        "provider",
        "content",
        "reasoning",
    ] {
        let mut target = selected.clone();
        let mut edited = input.clone();
        match changed {
            "model" => edited.config.model = "different-model".into(),
            "endpoint" => target.base_url = "http://different.invalid/v1".into(),
            "credential" => target.api_key = "different-secret".into(),
            "api" => target.api_type = "chat_completions".into(),
            "provider" => target.provider = "deepseek".into(),
            "content" => {
                if let InferenceMessage::Assistant { content, .. } = &mut edited.messages[1] {
                    *content = Some("edited answer".into());
                }
            }
            "reasoning" => {
                if let InferenceMessage::Assistant { reasoning, .. } = &mut edited.messages[1] {
                    *reasoning = Some("edited thought".into());
                }
            }
            _ => unreachable!(),
        }
        let encoded = build_request(edited, &target).unwrap();
        let body: Value = serde_json::from_slice(&encoded.body).unwrap();
        assert!(
            !body.to_string().contains("opaque-encrypted-parity"),
            "{changed}: {body}"
        );
        assert!(
            body.to_string().contains(if changed == "content" {
                "edited answer"
            } else {
                "visible answer"
            }),
            "{changed}: {body}"
        );
    }
}

#[test]
fn anthropic_thinking_signature_and_redacted_blocks_replay_only_in_the_original_scope() {
    let mut selected = route("http://example.invalid/v1".into());
    selected.provider = "anthropic".into();
    selected.api_type = "messages".into();
    let events = [
        json!({"type":"message_start","message":{"role":"assistant","content":[],"usage":{"input_tokens":4,"output_tokens":0,"cache_read_input_tokens":8}}}),
        json!({"type":"content_block_start","index":0,"content_block":{"type":"thinking","thinking":"","signature":""}}),
        json!({"type":"content_block_delta","index":0,"delta":{"type":"thinking_delta","thinking":"visible thought"}}),
        json!({"type":"content_block_delta","index":0,"delta":{"type":"signature_delta","signature":"opaque-signature-parity"}}),
        json!({"type":"content_block_stop","index":0}),
        json!({"type":"content_block_start","index":1,"content_block":{"type":"redacted_thinking","data":"opaque-redacted-parity"}}),
        json!({"type":"content_block_stop","index":1}),
        json!({"type":"content_block_start","index":2,"content_block":{"type":"text","text":""}}),
        json!({"type":"content_block_delta","index":2,"delta":{"type":"text_delta","text":"visible answer"}}),
        json!({"type":"content_block_stop","index":2}),
        json!({"type":"message_delta","delta":{"stop_reason":"end_turn"},"usage":{"output_tokens":3}}),
        json!({"type":"message_stop"}),
    ];
    let response = decode_provider_events(native_decoder(&selected), &events).unwrap();
    assert_eq!(response.reasoning.as_deref(), Some("visible thought"));
    assert_eq!(response.content.as_deref(), Some("visible answer"));
    assert_eq!(response.usage.as_ref().unwrap().cache_hit_tokens, Some(8));
    let extension = serde_json::to_string(response.extension.as_ref().unwrap()).unwrap();
    assert!(extension.contains("opaque-signature-parity"));
    assert!(extension.contains("opaque-redacted-parity"));
    assert!(!extension.contains("visible thought"));
    assert!(!extension.contains("visible answer"));
    let input = replay_input(response);
    let body: Value =
        serde_json::from_slice(&build_request(input.clone(), &selected).unwrap().body).unwrap();
    let parts = body["messages"][1]["content"].as_array().unwrap();
    assert_eq!(
        parts[0],
        json!({"type":"thinking","thinking":"visible thought","signature":"opaque-signature-parity"})
    );
    assert_eq!(
        parts[1],
        json!({"type":"redacted_thinking","data":"opaque-redacted-parity"})
    );
    assert_eq!(parts[2]["type"], "text");
    assert_eq!(parts[2]["text"], "visible answer");
    selected.api_key = "other-account".into();
    let encoded = build_request(input, &selected).unwrap();
    let body: Value = serde_json::from_slice(&encoded.body).unwrap();
    assert!(!body.to_string().contains("opaque-signature-parity"));
    assert!(!body.to_string().contains("opaque-redacted-parity"));
    assert!(body.to_string().contains("visible answer"));
}

#[test]
fn session_state_is_bound_to_route_and_validated_without_disclosing_credentials() {
    let mut selected = route("https://private-endpoint.invalid/v1".into());
    selected.api_key = "private-auth-token".into();
    selected.provider_config = Some(json!({"secret":"private-provider-secret"}));
    let source = SessionSource::from_route(&selected);
    let stored = source.wrap("opaque-vendor-state".into());
    for private in [
        "private-endpoint",
        "private-auth-token",
        "private-provider-secret",
    ] {
        assert!(!stored.contains(private));
    }
    assert_eq!(
        source.unwrap(Some(&stored)).unwrap(),
        Some("opaque-vendor-state".into())
    );
    assert_eq!(
        source.unwrap(Some(&source.wrap(String::new()))).unwrap(),
        Some(String::new())
    );
    assert_eq!(source.unwrap(None).unwrap(), None);
    // Reconstructing the source after restart accepts the same persisted value.
    assert_eq!(
        SessionSource::from_route(&selected)
            .unwrap(Some(&stored))
            .unwrap(),
        Some("opaque-vendor-state".into())
    );
    for field in [
        "provider", "api", "model", "endpoint", "auth", "config", "thinking", "effort",
    ] {
        let mut changed = selected.clone();
        match field {
            "provider" => changed.provider = "anthropic".into(),
            "api" => changed.api_type = "responses".into(),
            "model" => changed.model = "another-model".into(),
            "endpoint" => changed.base_url.push_str("/another"),
            "auth" => changed.api_key.push_str("-changed"),
            "config" => changed.provider_config = Some(json!({"secret":"different"})),
            "thinking" => changed.thinking = Some("enabled".into()),
            "effort" => changed.reasoning_effort = Some("high".into()),
            _ => unreachable!(),
        }
        assert_eq!(
            SessionSource::from_route(&changed)
                .unwrap(Some(&stored))
                .unwrap(),
            None,
            "{field}"
        );
    }
    for malformed in ["", "old-instance-seed", "{}", "null", "{\"version\":1}"] {
        let failure = source.unwrap(Some(malformed)).unwrap_err();
        assert_eq!(failure.kind, Kind::InvalidRequest);
        assert!(failure
            .message
            .contains("malformed stored inference session envelope"));
    }
    let mut unknown: serde_json::Value = serde_json::from_str(&stored).unwrap();
    unknown["version"] = json!(2);
    assert!(source.unwrap(Some(&unknown.to_string())).is_err());
    unknown["version"] = json!(1);
    unknown["extra"] = json!(true);
    assert!(source.unwrap(Some(&unknown.to_string())).is_err());
}

#[test]
fn stable_cache_identity_survives_state_updates_and_route_mismatch_without_wire_leaks() {
    for (provider, api) in [
        ("openai", "chat_completions"),
        ("openai", "responses"),
        ("openrouter", "responses"),
        ("openrouter", "messages"),
        ("anthropic", "messages"),
    ] {
        let mut selected = route("https://example.invalid/v1".into());
        selected.provider = provider.into();
        selected.api_type = api.into();
        let source = SessionSource::from_route(&selected);
        let input = DomainRequest {
            session_identity: "private-stable-identity".into(),
            messages: request().messages,
            tools: vec![],
            config: request().config,
            session_extension: None,
        };
        let expected = build_request(input.clone(), &selected).unwrap();
        if provider != "anthropic" {
            let mut different_identity = input.clone();
            different_identity.session_identity = "different-stable-identity".into();
            let different = build_request(different_identity, &selected).unwrap();
            assert!(different.body != expected.body || different.headers != expected.headers);
        }
        if provider == "openai" {
            let body: serde_json::Value = serde_json::from_slice(&expected.body).unwrap();
            assert_eq!(
                body["prompt_cache_key"],
                text_hash("private-stable-identity")
            );
        }
        let mut other = selected.clone();
        other.api_key = "another-source".into();
        for stored in [
            source.wrap("private-state-one".into()),
            source.wrap("private-state-two".into()),
            SessionSource::from_route(&other).wrap("private-mismatched-state".into()),
        ] {
            let mut updated = input.clone();
            updated.session_extension = Some(stored.clone());
            let actual = build_request(updated, &selected).unwrap();
            assert_eq!(actual.body, expected.body, "{provider}/{api}");
            assert_eq!(actual.headers, expected.headers, "{provider}/{api}");
            let body = String::from_utf8(actual.body).unwrap();
            let headers = format!("{:?}", actual.headers);
            for private in [
                "private-stable-identity",
                "private-state-one",
                "private-state-two",
                "private-mismatched-state",
                &stored,
            ] {
                assert!(!body.contains(private));
                assert!(!headers.contains(private));
            }
        }
        let mut malformed = input;
        malformed.session_extension = Some("private-malformed-state".into());
        let failure = build_request(malformed, &selected).err().unwrap();
        assert_eq!(failure.kind, Kind::InvalidRequest);
        assert!(!failure.message.contains("private-malformed-state"));
    }
}

#[test]
fn retained_cancel_callback_does_not_pin_the_stream_buffer() {
    let gate = Arc::new(Mutex::new(StreamGate::default()));
    let weak = Arc::downgrade(&gate);
    let stop = stream_stopper(&gate);
    stop();
    assert!(gate.lock().unwrap().closed);
    drop(gate);
    assert!(weak.upgrade().is_none());
    stop();
}
