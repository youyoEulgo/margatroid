use serde_json::{Value, json};
use std::sync::{Arc, Barrier};
use std::time::Duration;
use tokio::sync::oneshot;
use tool_core::{
    TaskSource, ToolError, ToolErrorKind, ToolExecutionLimits, ToolTaskHandle, ToolTasks,
};

fn handle() -> (ToolTaskHandle, tool_core::ToolTaskInput) {
    with_limits(&ToolExecutionLimits::default())
}

fn with_limits(limits: &ToolExecutionLimits) -> (ToolTaskHandle, tool_core::ToolTaskInput) {
    let (reply, _) = oneshot::channel();
    ToolTaskHandle::new(
        limits,
        "call".into(),
        "tool".into(),
        reply,
        test_tasks().update_context(),
        Some("test-turn".into()),
        test_finish(),
    )
    .unwrap()
}

#[test]
fn cloned_collections_and_handles_share_outputs_and_cursor() {
    let tasks = test_tasks();
    let (task, _input) = handle_for(&tasks);
    tasks.register("task".into(), task.clone()).unwrap();
    let worker = tasks.clone();
    std::thread::spawn(move || {
        let task = worker.get("task").unwrap();
        task.write(json!({"step": 1})).unwrap();
        task.write(json!([2, true])).unwrap();
    })
    .join()
    .unwrap();
    let first = tasks.read("task").unwrap();
    assert_eq!(first.output, [json!({"step": 1}), json!([2, true])]);
    assert!(!first.replaced);
    assert!(first.error.is_none());
    assert!(task.read().unwrap().output.is_empty());
    task.write(json!("later")).unwrap();
    assert_eq!(tasks.read("task").unwrap().output, [json!("later")]);
}

#[test]
fn duplicate_ids_do_not_replace_existing_tasks_and_agents_are_isolated() {
    let tasks = test_tasks();
    let other_agent = test_tasks();
    let (first, _) = handle_for(&tasks);
    first.write(json!("original")).unwrap();
    tasks.register("same".into(), first.clone()).unwrap();
    let (second, _) = handle_for(&other_agent);
    assert_eq!(
        tasks
            .register("same".into(), second.clone())
            .unwrap_err()
            .kind,
        ToolErrorKind::DuplicateTask
    );
    other_agent.register("same".into(), second).unwrap();
    assert_eq!(tasks.read("same").unwrap().output, [json!("original")]);
    assert!(other_agent.read("same").unwrap().output.is_empty());
    assert_eq!(tasks.list().len(), 1);
    assert_eq!(
        tasks.read("missing").unwrap_err().kind,
        ToolErrorKind::TaskMissing
    );
    assert_eq!(
        tasks.cancel("missing").unwrap_err().kind,
        ToolErrorKind::TaskMissing
    );
    assert_eq!(
        tasks.send("missing", json!(null)).unwrap_err().kind,
        ToolErrorKind::TaskMissing
    );
    assert_eq!(
        tasks.register(" ".into(), first).unwrap_err().kind,
        ToolErrorKind::InvalidRequest
    );
}

#[test]
fn replacements_reset_cursor_and_replaced_flag_is_consumed_once() {
    let (task, _) = handle();
    task.write(json!(1)).unwrap();
    task.write(json!(2)).unwrap();
    assert_eq!(task.read().unwrap().output, [json!(1), json!(2)]);
    task.replace(json!({"screen": "one"})).unwrap();
    task.replace(json!({"screen": "two"})).unwrap();
    task.write(json!("tail")).unwrap();
    let read = task.read().unwrap();
    assert!(read.replaced);
    assert_eq!(read.output, [json!({"screen": "two"}), json!("tail")]);
    assert!(!task.read().unwrap().replaced);
    task.replace(json!("after-read")).unwrap();
    assert_eq!(task.read().unwrap().output, [json!("after-read")]);
}

#[test]
fn rolling_cache_evicts_old_entries_and_preserves_the_shared_cursor() {
    let limits = ToolExecutionLimits {
        cache_bytes: 8,
        ..Default::default()
    };
    let (task, _) = with_limits(&limits);
    let (other, _) = with_limits(&limits);
    other.write(json!("safe")).unwrap();
    task.write(json!(11)).unwrap();
    task.write(json!(22)).unwrap();
    assert_eq!(task.read().unwrap().output, [json!(11), json!(22)]);
    task.write(json!(3333)).unwrap();
    task.write(json!(4444)).unwrap();
    let read = task.read().unwrap();
    assert_eq!(read.output, [json!(3333), json!(4444)]);
    assert!(read.error.is_none());
    assert!(!read.replaced);
    assert!(task.read().unwrap().output.is_empty());
    task.write(json!(5555)).unwrap();
    assert_eq!(task.read().unwrap().output, [json!(5555)]);
    assert_eq!(other.read().unwrap().output, [json!("safe")]);
}

#[test]
fn unread_cache_entries_roll_out_and_oversized_structured_values_do_not_break_the_task() {
    let limits = ToolExecutionLimits {
        cache_bytes: 8,
        ..Default::default()
    };
    let (task, _) = with_limits(&limits);
    task.write(json!(1111)).unwrap();
    task.write(json!(2222)).unwrap();
    task.write(json!(3333)).unwrap();
    assert_eq!(task.read().unwrap().output, [json!(2222), json!(3333)]);
    task.write(json!({"larger": [1, 2, 3]})).unwrap();
    let read = task.read().unwrap();
    assert!(read.output.is_empty());
    assert!(read.error.is_none());
    task.write(json!(42)).unwrap();
    assert_eq!(task.read().unwrap().output, [json!(42)]);
}

#[test]
fn escaped_cache_text_fits_the_serialized_window_and_keeps_its_tail() {
    let limits = ToolExecutionLimits {
        cache_bytes: 16,
        ..Default::default()
    };
    let (task, _) = with_limits(&limits);
    let source = "old\n\u{0}\"\\你好\n界";
    task.write(json!(source)).unwrap();
    let read = task.read().unwrap();
    let text = read.output[0].as_str().unwrap();
    assert!(source.ends_with(text));
    assert!(text.ends_with('界'));
    assert!(serde_json::to_vec(&read.output[0]).unwrap().len() <= limits.cache_bytes);
    assert!(read.error.is_none());
}

#[test]
fn overlong_cache_text_retains_a_valid_utf8_tail_and_can_be_replaced() {
    let limits = ToolExecutionLimits {
        cache_bytes: 8,
        ..Default::default()
    };
    let (task, _) = with_limits(&limits);
    task.write(json!("discard你好世界")).unwrap();
    let read = task.read().unwrap();
    let text = read.output[0].as_str().unwrap();
    assert!("discard你好世界".ends_with(text));
    assert!(text.ends_with('界'));
    assert!(text.len() <= 8);
    assert!(read.error.is_none());
    task.replace(json!(null)).unwrap();
    task.write(json!(true)).unwrap();
    let read = task.read().unwrap();
    assert_eq!(read.output, [json!(null), json!(true)]);
    assert!(read.replaced);
}

#[test]
fn concurrent_reads_deliver_every_value_once_across_shared_cursor() {
    let tasks = test_tasks();
    let (task, _) = handle_for(&tasks);
    tasks.register("task".into(), task.clone()).unwrap();
    for number in 0..100 {
        task.write(json!(number)).unwrap();
    }
    let barrier = Arc::new(Barrier::new(8));
    let readers = (0..8)
        .map(|_| {
            let tasks = tasks.clone();
            let barrier = barrier.clone();
            std::thread::spawn(move || {
                barrier.wait();
                tasks.read("task").unwrap().output
            })
        })
        .collect::<Vec<_>>();
    let mut numbers = readers
        .into_iter()
        .flat_map(|reader| reader.join().unwrap())
        .map(|value| value.as_u64().unwrap())
        .collect::<Vec<_>>();
    numbers.sort_unstable();
    assert_eq!(numbers, (0..100).collect::<Vec<_>>());
}

#[tokio::test]
async fn input_queue_preserves_all_pending_values_and_reports_closed() {
    let (task, mut input) = handle();
    let values = (0..256)
        .map(|index| json!({"index": index, "text": "payload".repeat(32)}))
        .collect::<Vec<_>>();
    for value in &values {
        task.send(value.clone()).unwrap();
    }
    for value in values {
        assert_eq!(input.recv().await, Some(value));
    }
    drop(input);
    assert_eq!(
        task.send(json!(3)).unwrap_err().kind,
        ToolErrorKind::InputClosed
    );
}

#[tokio::test]
async fn input_batch_charges_each_unread_value_and_rejects_without_a_prefix() {
    let (task, mut input) = handle();
    task.send_batch(vec![]).unwrap();
    task.send_batch(vec![Value::Null; 1024]).unwrap();
    assert_eq!(
        task.send(json!(0)).unwrap_err().kind,
        ToolErrorKind::InputFull
    );
    assert_eq!(input.recv().await, Some(Value::Null));
    assert_eq!(
        task.send_batch(vec![json!(1), json!(2)]).unwrap_err().kind,
        ToolErrorKind::InputFull
    );
    task.send(json!(3)).unwrap();
    for _ in 1..1024 {
        assert_eq!(input.try_recv().unwrap(), Value::Null);
    }
    assert_eq!(input.recv().await, Some(json!(3)));
    drop(task);
    assert_eq!(input.recv().await, None);
}

#[test]
fn racing_one_receive_with_batch_admission_never_commits_a_prefix() {
    for _ in 0..32 {
        let (task, mut input) = handle();
        task.send_batch(vec![Value::Null; 1023]).unwrap();
        let ready = Arc::new(Barrier::new(2));
        let start = ready.clone();
        let sender = std::thread::spawn(move || {
            start.wait();
            task.send_batch(vec![json!(1), json!(2)])
        });
        ready.wait();
        assert_eq!(input.try_recv().unwrap(), Value::Null);
        let result = sender.join().unwrap();
        for _ in 1..1023 {
            assert_eq!(input.try_recv().unwrap(), Value::Null);
        }
        match result {
            Ok(()) => {
                assert_eq!(input.try_recv().unwrap(), json!(1));
                assert_eq!(input.try_recv().unwrap(), json!(2));
            }
            Err(error) => assert_eq!(error.kind, ToolErrorKind::InputFull),
        }
        assert_eq!(
            input.try_recv(),
            Err(tokio::sync::mpsc::error::TryRecvError::Disconnected)
        );
    }
}

fn source() -> TaskSource {
    TaskSource {
        agent: "发送者\n".into(),
        task_id: "same".into(),
        execution_id: "instance:1".into(),
    }
}

#[tokio::test]
async fn mixed_input_preserves_source_order_and_value_only_reads() {
    let (task, mut input) = handle();
    let sender = source();
    assert_eq!(
        serde_json::from_value::<TaskSource>(json!(sender)).unwrap(),
        sender
    );
    task.send_batch(vec![json!(1), json!(2)]).unwrap();
    task.send_from(json!(3), sender.clone()).unwrap();
    task.send(json!(4)).unwrap();
    task.send_from(json!(5), sender.clone()).unwrap();
    task.send_from(json!(6), sender.clone()).unwrap();
    drop(task);
    assert_eq!(input.try_recv().unwrap(), json!(1));
    assert_eq!(input.recv_from().await, Some((json!(2), None)));
    assert_eq!(input.recv_from().await, Some((json!(3), Some(sender))));
    assert_eq!(input.recv_from().await, Some((json!(4), None)));
    assert_eq!(input.recv().await, Some(json!(5)));
    assert_eq!(input.try_recv().unwrap(), json!(6));
    assert_eq!(input.recv_from().await, None);
}

#[tokio::test]
async fn source_json_counts_against_the_same_reusable_byte_limit() {
    let (task, mut input) = handle();
    let cost = serde_json::to_vec(&source()).unwrap().len() + 1;
    task.send_from(json!(0), source()).unwrap();
    let len = 64 * 1024 * 1024 - cost - 2;
    task.send(Value::String("a".repeat(len))).unwrap();
    assert_eq!(
        task.send(json!(0)).unwrap_err().kind,
        ToolErrorKind::InputFull
    );
    assert_eq!(input.recv_from().await, Some((json!(0), Some(source()))));
    task.send(json!(1)).unwrap();
    assert_eq!(
        task.send_from(json!(2), source()).unwrap_err().kind,
        ToolErrorKind::InputFull
    );
    assert_eq!(input.try_recv().unwrap().as_str().unwrap().len(), len);
    assert_eq!(input.recv_from().await, Some((json!(1), None)));
    assert!(input.try_recv().is_err());
}

#[test]
fn input_bytes_use_encoded_json_and_are_reusable() {
    let (task, mut input) = handle();
    // String quotes cost two bytes; leave four for an escaped newline.
    let len = 64 * 1024 * 1024 - 6;
    task.send(Value::String("a".repeat(len))).unwrap();
    assert_eq!(
        task.send_batch(vec![json!(1), json!("\n")])
            .unwrap_err()
            .kind,
        ToolErrorKind::InputFull
    );
    task.send(json!("\n")).unwrap();
    assert_eq!(
        task.send(json!(0)).unwrap_err().kind,
        ToolErrorKind::InputFull
    );
    assert_eq!(input.try_recv().unwrap().as_str().unwrap().len(), len);
    task.send(Value::Null).unwrap();
    assert_eq!(input.try_recv().unwrap(), json!("\n"));
    assert_eq!(input.try_recv().unwrap(), Value::Null);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn concurrent_input_batches_stay_contiguous_while_draining() {
    let (task, mut input) = handle();
    let mut senders = Vec::new();
    for id in 0..16 {
        let task = task.clone();
        senders.push(tokio::spawn(async move {
            task.send_batch((0..64).map(|n| json!([id, n])).collect())
                .unwrap();
        }));
    }
    drop(task);
    let mut ids = Vec::new();
    while let Some(first) = input.recv().await {
        let id = first[0].as_u64().unwrap();
        ids.push(id);
        assert_eq!(first[1], 0);
        for n in 1..64 {
            assert_eq!(input.recv().await, Some(json!([id, n])));
        }
    }
    for sender in senders {
        sender.await.unwrap();
    }
    ids.sort_unstable();
    assert_eq!(ids, (0..16).collect::<Vec<_>>());
}

fn response() -> tool_core::ToolExecuteResponse {
    tool_core::ToolExecuteResponse {
        call_id: "wrong-call".into(),
        alias: "wrong-alias".into(),
        content: "normal".into(),
        images: vec![],
        failed: false,
    }
}

#[tokio::test]
async fn return_delivers_original_association_and_keeps_background_task_alive() {
    let tasks = test_tasks();
    let (reply, result) = oneshot::channel();
    let (task, mut input) = ToolTaskHandle::new(
        &ToolExecutionLimits::default(),
        "original-call".into(),
        "original-alias".into(),
        reply,
        tasks.update_context(),
        Some("test-turn".into()),
        test_finish(),
    )
    .unwrap();
    tasks.register("task".into(), task.clone()).unwrap();
    task.return_result(Ok(response())).unwrap();
    let returned = result.await.unwrap().unwrap();
    assert_eq!(returned.call_id, "original-call");
    assert_eq!(returned.alias, "original-alias");
    assert_eq!(
        task.return_result(Ok(response())).unwrap_err().kind,
        ToolErrorKind::AlreadyReturned
    );
    assert_eq!(tasks.abort_unreturned("test-turn"), 0);
    assert!(!task.cancel_token().is_cancelled());
    task.write(json!("background")).unwrap();
    tasks.send("task", json!("input")).unwrap();
    assert_eq!(input.recv().await, Some(json!("input")));
    assert_eq!(tasks.read("task").unwrap().output, [json!("background")]);
    assert_eq!(tasks.list().len(), 1);
}

#[test]
fn abort_and_return_race_delivers_exactly_one_reply_and_cancels_only_abort_winner() {
    for _ in 0..128 {
        let tasks = test_tasks();
        let (reply, mut result) = oneshot::channel();
        let (task, _input) = ToolTaskHandle::new(
            &ToolExecutionLimits::default(),
            "call".into(),
            "alias".into(),
            reply,
            tasks.update_context(),
            Some("test-turn".into()),
            test_finish(),
        )
        .unwrap();
        tasks.register("task".into(), task.clone()).unwrap();
        let gate = Arc::new(Barrier::new(2));
        let worker = task.clone();
        let worker_gate = gate.clone();
        let normal = std::thread::spawn(move || {
            worker_gate.wait();
            worker.return_result(Ok(response()))
        });
        gate.wait();
        let aborted = tasks.abort_unreturned("test-turn");
        let normal = normal.join().unwrap();
        let delivered = result.try_recv().unwrap().unwrap();
        assert_eq!(delivered.call_id, "call");
        assert_eq!(delivered.alias, "alias");
        assert!(task.has_returned());
        assert_eq!(tasks.abort_unreturned("test-turn"), 0);
        if aborted == 1 {
            assert_eq!(normal.unwrap_err().kind, ToolErrorKind::AlreadyReturned);
            assert_eq!(delivered.content, "Tool call aborted.");
            assert!(delivered.failed);
            assert!(task.cancel_token().is_cancelled());
        } else {
            normal.unwrap();
            assert_eq!(delivered.content, "normal");
            assert!(!delivered.failed);
            assert!(!task.cancel_token().is_cancelled());
        }
    }
}

#[tokio::test]
async fn abort_is_immediate_and_does_not_touch_returned_tasks() {
    let tasks = test_tasks();
    let (pending_reply, pending_result) = oneshot::channel();
    let (pending, _) = ToolTaskHandle::new(
        &ToolExecutionLimits::default(),
        "pending-call".into(),
        "pending-tool".into(),
        pending_reply,
        tasks.update_context(),
        Some("test-turn".into()),
        test_finish(),
    )
    .unwrap();
    tasks.register("pending".into(), pending.clone()).unwrap();
    let (returned, mut input) = handle_for(&tasks);
    tasks.register("returned".into(), returned.clone()).unwrap();
    returned.return_result(Ok(response())).unwrap();
    returned.write(json!("retained")).unwrap();
    assert_eq!(tasks.abort_unreturned("test-turn"), 1);
    let result = pending_result.await.unwrap().unwrap();
    assert_eq!(
        (result.call_id.as_str(), result.alias.as_str()),
        ("pending-call", "pending-tool")
    );
    assert!(result.failed);
    assert!(pending.cancel_token().is_cancelled());
    assert!(!pending.is_cleanup_complete());
    assert!(!returned.cancel_token().is_cancelled());
    assert_eq!(tasks.read("returned").unwrap().output, [json!("retained")]);
    tasks.send("returned", json!(5)).unwrap();
    assert_eq!(input.recv().await, Some(json!(5)));
    assert_eq!(tasks.list().len(), 2);
}

fn assert_pending(future: std::pin::Pin<&mut impl Future>) {
    let mut cx = std::task::Context::from_waker(std::task::Waker::noop());
    assert!(future.poll(&mut cx).is_pending());
}

#[tokio::test]
async fn wait_closed_ignores_return_and_unrelated_changes_but_observes_scope_and_token() {
    for cancel in [false, true] {
        let (task, _input) = handle();
        let closed = task.wait_closed();
        tokio::pin!(closed);
        assert_pending(closed.as_mut());
        task.return_result(Ok(response())).unwrap();
        task.configure_lifetime(0).unwrap();
        assert_pending(closed.as_mut());
        assert!(!task.cancel_token().is_cancelled());
        if cancel {
            task.cancel_token().cancel();
        } else {
            task.registration_scope().close();
        }
        tokio::time::timeout(Duration::from_secs(1), async {
            closed.await;
            task.wait_closed().await;
        })
        .await
        .unwrap();
        assert!(!task.is_cleanup_complete());
    }
}

#[tokio::test]
async fn closed_waiters_share_late_supervisor_exit_without_reply_or_cleanup() {
    let (task, _input) = handle();
    let mut first = Box::pin(task.wait_closed());
    assert_pending(first.as_mut());
    let (release, start) = oneshot::channel();
    task.attach_task(tokio::spawn(async move { start.await.unwrap() }))
        .unwrap();
    let observer = task.clone();
    let others = tokio::spawn(async move {
        tokio::join!(observer.wait_closed(), observer.wait_closed());
    });
    tokio::task::yield_now().await;
    assert!(!others.is_finished());
    // A dormant observer and a dropped one must not steal the join wakeup.
    assert_pending(first.as_mut());
    assert_pending(Box::pin(task.wait_closed()).as_mut());
    release.send(()).unwrap();
    tokio::time::timeout(Duration::from_secs(1), async {
        others.await.unwrap();
        first.await;
        task.wait_execution_ended().await.unwrap();
    })
    .await
    .unwrap();
    assert!(!task.has_returned());
    assert!(!task.cancel_token().is_cancelled());
}

#[tokio::test]
async fn observing_closure_does_not_consume_supervisor_failure() {
    let (task, _input) = handle();
    task.attach_task(tokio::spawn(async { panic!("supervisor failed") }))
        .unwrap();
    tokio::time::timeout(Duration::from_secs(1), task.wait_closed())
        .await
        .unwrap();
    assert_eq!(
        task.wait_execution_ended().await.unwrap_err().kind,
        ToolErrorKind::TaskPanicked
    );
}

#[tokio::test]
async fn finish_waits_for_real_cleanup_then_removes_task_and_cache_for_all_waiters() {
    let tasks = test_tasks();
    let (task, _input) = handle_for(&tasks);
    tasks.register("task".into(), task.clone()).unwrap();
    let (cancel_seen, cancelled) = oneshot::channel();
    let (release, cleanup) = oneshot::channel();
    let supervisor = task.clone();
    let collection = tasks.clone();
    task.attach_task(tokio::spawn(async move {
        supervisor.cancel_token().cancelled().await;
        cancel_seen.send(()).unwrap();
        cleanup.await.unwrap();
        supervisor.write(json!("final output")).unwrap();
        collection.complete_cleanup("task", &supervisor, None);
    }))
    .unwrap();
    let first_task = task.clone();
    let first = tokio::spawn(async move { first_task.finish().await });
    let second_task = task.clone();
    let second = tokio::spawn(async move { second_task.finish().await });
    cancelled.await.unwrap();
    assert!(!task.is_cleanup_complete());
    assert_eq!(tasks.list().len(), 1);
    assert!(!first.is_finished());
    assert!(!second.is_finished());
    release.send(()).unwrap();
    tokio::time::timeout(Duration::from_secs(1), async {
        first.await.unwrap().unwrap();
        second.await.unwrap().unwrap();
    })
    .await
    .unwrap();
    assert!(tasks.list().is_empty());
    assert_eq!(
        tasks.read("task").unwrap_err().kind,
        ToolErrorKind::TaskMissing
    );
    assert_eq!(
        tasks.send("task", json!(1)).unwrap_err().kind,
        ToolErrorKind::TaskMissing
    );
    assert_eq!(
        tasks.finish("task").await.unwrap_err().kind,
        ToolErrorKind::TaskMissing
    );
    assert_eq!(task.read().unwrap_err().kind, ToolErrorKind::TaskMissing);
    assert_eq!(
        task.write(json!(1)).unwrap_err().kind,
        ToolErrorKind::TaskMissing
    );
    assert_eq!(
        task.replace(json!(1)).unwrap_err().kind,
        ToolErrorKind::TaskMissing
    );
    assert_eq!(
        task.send(json!(1)).unwrap_err().kind,
        ToolErrorKind::TaskMissing
    );
    task.finish().await.unwrap();
}

#[tokio::test]
async fn aborting_finish_waiter_retains_supervision_until_cleanup() {
    let tasks = test_tasks();
    let (task, _) = handle_for(&tasks);
    tasks.register("task".into(), task.clone()).unwrap();
    let (cancel_seen, cancelled) = oneshot::channel();
    let (release, cleanup) = oneshot::channel();
    let supervisor = task.clone();
    let collection = tasks.clone();
    task.attach_task(tokio::spawn(async move {
        supervisor.cancel_token().cancelled().await;
        cancel_seen.send(()).unwrap();
        cleanup.await.unwrap();
        collection.complete_cleanup("task", &supervisor, None);
    }))
    .unwrap();
    let waiter_task = task.clone();
    let waiter = tokio::spawn(async move { waiter_task.finish().await });
    cancelled.await.unwrap();
    waiter.abort();
    assert!(waiter.await.unwrap_err().is_cancelled());
    assert!(!task.is_cleanup_complete());
    assert_eq!(tasks.list().len(), 1);
    release.send(()).unwrap();
    tokio::time::timeout(Duration::from_secs(1), task.finish())
        .await
        .unwrap()
        .unwrap();
    assert!(tasks.list().is_empty());
}

#[tokio::test]
async fn finish_before_attachment_does_not_lose_notifications() {
    let tasks = test_tasks();
    let (task, _) = handle_for(&tasks);
    tasks.register("task".into(), task.clone()).unwrap();
    let waiter_task = task.clone();
    let waiter = tokio::spawn(async move { waiter_task.finish().await });
    task.cancel_token().cancelled().await;
    let supervisor = task.clone();
    task.attach_task(tokio::spawn(async move {
        tasks.complete_cleanup("task", &supervisor, None);
    }))
    .unwrap();
    tokio::time::timeout(Duration::from_secs(1), waiter)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
}

#[tokio::test]
async fn cleanup_failure_preserves_entry_cache_and_management_until_recovery() {
    let tasks = test_tasks();
    let (task, _) = handle_for(&tasks);
    tasks.register("task".into(), task.clone()).unwrap();
    task.write(json!("retained")).unwrap();
    let error = ToolError::new(ToolErrorKind::CleanupFailed, "child remains alive");
    task.set_error(error.clone());
    assert_eq!(tasks.finish("task").await.unwrap_err(), error);
    assert!(!task.is_cleanup_complete());
    assert_eq!(tasks.list().len(), 1);
    let read = tasks.read("task").unwrap();
    assert_eq!(read.output, [json!("retained")]);
    assert_eq!(read.error, Some(error));
    tasks.complete_cleanup("task", &task, None);
    task.finish().await.unwrap();
    assert!(tasks.list().is_empty());
}

#[tokio::test]
async fn panicked_or_unconfirmed_supervisors_report_error_without_cleanup_completion() {
    let (panicked, _) = handle();
    panicked
        .attach_task(tokio::spawn(async {
            panic!("test supervisor panic");
        }))
        .unwrap();
    assert_eq!(
        panicked.finish().await.unwrap_err().kind,
        ToolErrorKind::TaskPanicked
    );
    assert!(!panicked.is_cleanup_complete());
    let (unconfirmed, _) = handle();
    unconfirmed.attach_task(tokio::spawn(async {})).unwrap();
    assert_eq!(
        unconfirmed.finish().await.unwrap_err().kind,
        ToolErrorKind::CleanupFailed
    );
    assert!(!unconfirmed.is_cleanup_complete());
}

#[tokio::test]
async fn supervisor_cannot_join_itself() {
    let (task, _) = handle();
    let supervisor = task.clone();
    let (start, started) = oneshot::channel();
    let (reply, result) = oneshot::channel();
    task.attach_task(tokio::spawn(async move {
        started.await.unwrap();
        reply.send(supervisor.finish().await).unwrap();
    }))
    .unwrap();
    start.send(()).unwrap();
    assert_eq!(
        tokio::time::timeout(Duration::from_secs(1), result)
            .await
            .unwrap()
            .unwrap()
            .unwrap_err()
            .kind,
        ToolErrorKind::InvalidRequest
    );
}

#[test]
fn late_supervisor_cleanup_cannot_remove_replacement_with_same_id() {
    let tasks = test_tasks();
    let (old, _) = handle_for(&tasks);
    tasks.register("task".into(), old.clone()).unwrap();
    assert!(tasks.complete_cleanup("task", &old, None));
    let (replacement, _) = handle_for(&tasks);
    replacement.write(json!("replacement")).unwrap();
    tasks.register("task".into(), replacement.clone()).unwrap();
    assert!(!tasks.complete_cleanup("task", &old, None));
    assert_eq!(tasks.list().len(), 1);
    assert!(!replacement.is_cleanup_complete());
    assert_eq!(tasks.read("task").unwrap().output, [json!("replacement")]);
}

#[test]
fn reads_join_unread_text_without_changing_structured_output_or_cursor() {
    let (task, _) = handle();
    for value in [
        json!("你好"),
        json!("\n"),
        json!("world"),
        json!({"exit_code":0}),
        json!("after"),
        json!(" status"),
        json!([1, 2]),
    ] {
        task.write(value).unwrap();
    }
    assert_eq!(
        task.read().unwrap().output,
        [
            json!("你好\nworld"),
            json!({"exit_code":0}),
            json!("after status"),
            json!([1, 2])
        ]
    );
    assert!(task.read().unwrap().output.is_empty());
    task.write(json!("new")).unwrap();
    task.write(json!(" output")).unwrap();
    assert_eq!(task.read().unwrap().output, [json!("new output")]);
}

#[test]
fn snapshots_preserve_script_cursor_replaced_and_skip_cleanup() {
    let tasks = test_tasks();
    let (task, _input) = handle_for(&tasks);
    tasks.register("z".into(), task.clone()).unwrap();
    task.write(json!("first")).unwrap();
    task.read().unwrap();
    task.write(json!({"later":true})).unwrap();
    let snap = tasks.snapshot();
    assert_eq!(snap[0].task_id, "z");
    assert_eq!(snap[0].call_id, "call");
    assert_eq!(snap[0].alias, "tool");
    assert!(!snap[0].returned);
    assert_eq!(snap[0].output, vec![json!("first"), json!({"later":true})]);
    assert_eq!(task.read().unwrap().output, vec![json!({"later":true})]);
    task.replace(json!("replacement")).unwrap();
    assert_eq!(
        task.snapshot("z").unwrap().output,
        vec![json!("replacement")]
    );
    assert!(task.read().unwrap().replaced);
    task.set_error(ToolError::new(ToolErrorKind::ExecutionFailed, "failure"));
    assert!(tasks.snapshot()[0].error.is_some());
    tasks.complete_cleanup("z", &task, None);
    assert!(tasks.snapshot().is_empty());
    assert!(task.snapshot("z").is_none());
}

fn test_tasks() -> tool_core::ToolTasks {
    tool_core::ToolTasks::new()
}
fn test_finish() -> tool_core::TaskFinish {
    std::sync::Arc::new(|handle| Box::pin(async move { handle.wait_finished().await }))
}

fn handle_for(tasks: &ToolTasks) -> (ToolTaskHandle, tool_core::ToolTaskInput) {
    let (reply, _) = oneshot::channel();
    ToolTaskHandle::new(
        &ToolExecutionLimits::default(),
        "call".into(),
        "tool".into(),
        reply,
        tasks.update_context(),
        Some("test-turn".into()),
        test_finish(),
    )
    .unwrap()
}

#[tokio::test]
async fn turn_abort_preserves_free_calls_and_other_turns() {
    let tasks = test_tasks();
    let mut pending = Vec::new();
    for (id, turn) in [
        ("bound", Some("one".to_owned())),
        ("other", Some("two".to_owned())),
        ("free", None),
    ] {
        let (tx, rx) = oneshot::channel();
        let (handle, _) = ToolTaskHandle::new(
            &ToolExecutionLimits::default(),
            id.into(),
            "echo".into(),
            tx,
            tasks.update_context(),
            turn,
            test_finish(),
        )
        .unwrap();
        tasks.register(id.into(), handle.clone()).unwrap();
        pending.push((id, handle, rx));
    }
    assert_eq!(tasks.abort_unreturned("one"), 1);
    let (_, bound, result) = pending.remove(0);
    assert!(result.await.unwrap().unwrap().failed);
    assert!(bound.cancel_token().is_cancelled());
    for (_, handle, mut result) in pending {
        assert!(!handle.cancel_token().is_cancelled());
        assert!(!handle.has_returned());
        assert!(result.try_recv().is_err());
        handle.return_result(Ok(response())).unwrap();
        assert!(!result.await.unwrap().unwrap().failed);
    }
}

#[test]
fn returned_task_listing_is_metadata_only_ordered_and_does_not_consume_unread_state() {
    let tasks = test_tasks();
    let (first, _) = handle_for(&tasks);
    let (second, _) = handle_for(&tasks);
    tasks.register("z".into(), first.clone()).unwrap();
    tasks.register("a".into(), second.clone()).unwrap();
    assert!(tasks.list_returned().is_empty());
    first
        .return_result(Ok(tool_core::ToolExecuteResponse::aborted(
            "call".into(),
            "tool".into(),
        )))
        .unwrap();
    second
        .return_result(Ok(tool_core::ToolExecuteResponse::aborted(
            "call".into(),
            "tool".into(),
        )))
        .unwrap();
    first.write(json!("x".repeat(1024 * 1024))).unwrap();
    second.set_error(ToolError::new(
        ToolErrorKind::ExecutionFailed,
        "safe failure",
    ));
    let listed = tasks.list_returned();
    assert_eq!(
        listed
            .iter()
            .map(|row| row.task_id.as_str())
            .collect::<Vec<_>>(),
        vec!["a", "z"]
    );
    assert!(!listed[0].has_unread_output);
    assert!(listed[0].error.is_some());
    assert!(listed[1].has_unread_output);
    assert_eq!(listed[1].tool_name, "tool");
    assert!(serde_json::to_string(&listed).unwrap().len() < 1024);
    assert_eq!(
        first.read().unwrap().output[0].as_str().unwrap().len(),
        1024 * 1024
    );
    assert!(!first.list_entry("z").unwrap().has_unread_output);
    first.replace(json!("replacement")).unwrap();
    assert!(tasks.list_returned()[1].has_unread_output);
    assert!(tasks.list_returned()[1].has_unread_output);
    let read = first.read().unwrap();
    assert!(read.replaced);
    assert_eq!(read.output, vec![json!("replacement")]);
    tasks.complete_cleanup("z", &first, None);
    assert!(first.list_entry("z").is_none());
    assert_eq!(tasks.list_returned().len(), 1);
    assert!(
        serde_json::to_value(&tasks.list_returned()[0])
            .unwrap()
            .get("output")
            .is_none()
    );
}

#[test]
fn replaced_empty_cache_is_unread_until_explicit_read() {
    let tasks = test_tasks();
    let (tx, _) = oneshot::channel();
    let (handle, _) = ToolTaskHandle::new(
        &ToolExecutionLimits {
            cache_bytes: 1,
            ..Default::default()
        },
        "call".into(),
        "tool".into(),
        tx,
        tasks.update_context(),
        None,
        test_finish(),
    )
    .unwrap();
    tasks
        .register("empty-replacement".into(), handle.clone())
        .unwrap();
    handle
        .return_result(Ok(tool_core::ToolExecuteResponse::aborted(
            "call".into(),
            "tool".into(),
        )))
        .unwrap();
    handle.replace(json!({"too_large":"cannot fit"})).unwrap();
    assert!(
        handle
            .snapshot("empty-replacement")
            .unwrap()
            .output
            .is_empty()
    );
    assert!(tasks.list_returned()[0].has_unread_output);
    assert!(tasks.list_returned()[0].has_unread_output);
    let output = handle.read().unwrap();
    assert!(output.replaced && output.output.is_empty());
    assert!(!tasks.list_returned()[0].has_unread_output);
}
