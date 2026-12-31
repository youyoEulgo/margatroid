use sekaio_async_runtime::AsyncRuntime;
use sekaio_core::{App, Event};
use sekaio_runtime::{Runtime, WorldEventExt};

struct Progress(u32);
impl Event for Progress {}

struct OperationFinished(Result<u32, String>);
impl Event for OperationFinished {}

#[test]
fn owned_future_sends_result_and_progress_as_events() {
    let mut app = App::new();
    Runtime::default().install(&mut app);
    AsyncRuntime::install(&mut app);

    let events = app.world().event_sender();
    app.world()
        .get_resource::<sekaio_async_runtime::AsyncRuntimeHandle>()
        .unwrap()
        .spawn(async move {
            events.send_event(Progress(50));
            events.send_event(OperationFinished(Ok(100)));
        })
        .unwrap();

    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
    let mut progress_seen = false;
    let mut result_seen = false;
    loop {
        app.tick();
        if let Some(progress) = app.world().event_reader::<Progress>().into_iter().next() {
            assert_eq!(progress.0, 50);
            progress_seen = true;
        }
        if let Some(result) = app
            .world()
            .event_reader::<OperationFinished>()
            .into_iter()
            .next()
        {
            assert_eq!(result.0.as_ref().unwrap(), &100);
            result_seen = true;
        }
        if progress_seen && result_seen {
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "result events timed out"
        );
        std::thread::yield_now();
    }
}

#[test]
fn task_context_is_captured_by_the_caller() {
    let mut app = App::new();
    Runtime::default().install(&mut app);
    AsyncRuntime::install(&mut app);
    let events = app.world().event_sender();
    let value = 21;
    app.world()
        .get_resource::<sekaio_async_runtime::AsyncRuntimeHandle>()
        .unwrap()
        .spawn(async move {
            events.send_event(OperationFinished(Ok(value * 2)));
        })
        .unwrap();

    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
    loop {
        app.tick();
        if let Some(result) = app
            .world()
            .event_reader::<OperationFinished>()
            .into_iter()
            .next()
        {
            assert_eq!(result.0.as_ref().unwrap(), &42);
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "result event timed out"
        );
        std::thread::yield_now();
    }
}

#[test]
fn executor_runs_without_a_main_loop_or_event_runtime() {
    let mut app = App::new();
    AsyncRuntime::install(&mut app);
    let (sender, receiver) = std::sync::mpsc::sync_channel(1);
    app.world()
        .get_resource::<sekaio_async_runtime::AsyncRuntimeHandle>()
        .unwrap()
        .spawn(async move {
            sender.send(42).unwrap();
        })
        .unwrap();
    assert_eq!(
        receiver
            .recv_timeout(std::time::Duration::from_secs(2))
            .unwrap(),
        42
    );
}

#[test]
#[should_panic(expected = "AsyncRuntime is already installed")]
fn executor_rejects_duplicate_installation() {
    let mut app = App::new();
    AsyncRuntime::install(&mut app);
    AsyncRuntime::install(&mut app);
}

#[test]
fn neither_runtime_can_be_installed_after_startup() {
    use std::panic::{catch_unwind, AssertUnwindSafe};
    let mut app = App::new();
    app.tick();
    assert!(catch_unwind(AssertUnwindSafe(|| Runtime::default().install(&mut app))).is_err());
    assert!(catch_unwind(AssertUnwindSafe(|| AsyncRuntime::install(&mut app))).is_err());
    assert!(!app.contains_schedule(sekaio_runtime::Update));
    assert!(!app
        .world()
        .contains_resource::<sekaio_runtime::RuntimeHandle>());
    assert!(!app
        .world()
        .contains_resource::<sekaio_async_runtime::AsyncRuntimeHandle>());
}
