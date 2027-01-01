use sekaio_async_runtime::{AsyncRuntime, AsyncRuntimeHandle, AsyncRuntimeState};
use sekaio_core::{App, Event, World};
use sekaio_runtime::*;

struct Progress(u32);
impl Event for Progress {}

struct OperationFinished(Result<u32, String>);
impl Event for OperationFinished {}

#[test]
fn owned_future_sends_result_and_progress_as_events() {
    let mut world = World::new();
    let _driver = Runtime::default().start(&mut world);
    let (executor, _controller) = AsyncRuntime::start().unwrap();
    world.insert_resource(executor);
    let mut app = App::from_parts(world, vec![]);

    let events = app.world().event_sender();
    app.world()
        .get_resource::<AsyncRuntimeHandle>()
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
    let mut world = World::new();
    let _driver = Runtime::default().start(&mut world);
    let (executor, _controller) = AsyncRuntime::start().unwrap();
    world.insert_resource(executor);
    let mut app = App::from_parts(world, vec![]);
    let events = app.world().event_sender();
    let value = 21;
    app.world()
        .get_resource::<AsyncRuntimeHandle>()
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
    let (executor, _controller) = AsyncRuntime::start().unwrap();
    let (sender, receiver) = std::sync::mpsc::sync_channel(1);
    executor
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
fn independent_executors_do_not_share_shutdown() {
    let (first, mut controller) = AsyncRuntime::start().unwrap();
    let (second, _other_controller) = AsyncRuntime::start().unwrap();
    controller.begin_drain();
    assert_ne!(first.state(), AsyncRuntimeState::Running);
    assert_eq!(second.state(), AsyncRuntimeState::Running);
    second.spawn(async {}).unwrap();
}

#[test]
#[should_panic(expected = "Runtime is already installed")]
fn world_rejects_a_second_frame_driver() {
    let mut world = World::new();
    let _first = Runtime::default().start(&mut world);
    let _second = Runtime::default().start(&mut world);
}

#[test]
fn starting_runtimes_does_not_supply_schedules_or_insert_an_executor() {
    let mut world = World::new();
    let _driver = Runtime::default().start(&mut world);
    let (executor, _controller) = AsyncRuntime::start().unwrap();
    let mut app = App::from_parts(world, vec![]);
    app.tick();
    assert!(!app.contains_schedule(Startup));
    assert!(!app.contains_schedule(PreUpdate));
    assert!(!app.contains_schedule(Update));
    assert!(!app.contains_schedule(PostUpdate));
    assert!(app.world().contains_resource::<RuntimeHandle>());
    assert!(!app.world().contains_resource::<AsyncRuntimeHandle>());
    app.world_mut().insert_resource(executor);
    assert_eq!(
        app.world()
            .get_resource::<AsyncRuntimeHandle>()
            .unwrap()
            .state(),
        AsyncRuntimeState::Running
    );
}
