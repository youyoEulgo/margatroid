use super::*;
use std::sync::mpsc;
use std::time::{Duration, Instant};

const TIMEOUT: Duration = Duration::from_secs(3);

fn join(controller: &mut AsyncExecutorController) {
    let deadline = Instant::now() + TIMEOUT;
    while !controller.try_join().unwrap() {
        assert!(Instant::now() < deadline);
        std::thread::yield_now();
    }
    assert!(controller.try_join().unwrap());
}

#[test]
fn snapshot_tracks_queued_and_active_work_across_drain() {
    let (handle, mut controller) = AsyncRuntime::start().unwrap();
    let clone = handle.clone();
    let empty = AsyncRuntimeSnapshot {
        state: AsyncRuntimeState::Running,
        queued_tasks: 0,
        active_tasks: 0,
        submitted_tasks: 0,
        completed_tasks: 0,
        panicked_tasks: 0,
    };
    assert_eq!(handle.snapshot(), empty);
    let (started, ready) = mpsc::channel();
    let (release, wait) = mpsc::channel();
    handle
        .spawn(async move {
            started.send(()).unwrap();
            wait.recv_timeout(TIMEOUT).unwrap();
        })
        .unwrap();
    ready.recv_timeout(TIMEOUT).unwrap();
    clone.spawn_named("queued", async {}).unwrap();
    let busy = AsyncRuntimeSnapshot {
        queued_tasks: 1,
        active_tasks: 1,
        submitted_tasks: 2,
        ..empty
    };
    assert_eq!(controller.snapshot(), busy);
    controller.begin_drain();
    controller.begin_drain();
    assert!(!controller.try_join().unwrap());
    assert!(matches!(
        clone.spawn(async {}),
        Err(AsyncRuntimeError::NotAccepting)
    ));
    assert_eq!(
        handle.snapshot(),
        AsyncRuntimeSnapshot {
            state: AsyncRuntimeState::Draining,
            ..busy
        }
    );
    release.send(()).unwrap();
    join(&mut controller);
    assert_eq!(
        clone.snapshot(),
        AsyncRuntimeSnapshot {
            state: AsyncRuntimeState::Closed,
            submitted_tasks: 2,
            completed_tasks: 2,
            ..empty
        }
    );
    assert_eq!(controller.snapshot(), handle.snapshot());
}

#[test]
fn drain_allows_replies_and_reaps_panics() {
    let (handle, mut controller) = AsyncRuntime::start().unwrap();
    let (reply, value) = Reply::channel();
    handle
        .spawn(async move { assert_eq!(value.await.unwrap(), 42) })
        .unwrap();
    handle.spawn(async { panic!("task panic") }).unwrap();
    drop(handle);
    controller.begin_drain();
    assert!(!controller.try_join().unwrap());
    reply.clone().send(42).unwrap();
    assert_eq!(reply.send(43), Err(43));
    join(&mut controller);
    assert_eq!(controller.snapshot().panicked_tasks, 1);
    assert_eq!(controller.snapshot().completed_tasks, 1);
}

struct ObserveDrop(AsyncRuntimeHandle, mpsc::Sender<AsyncRuntimeState>);
impl Drop for ObserveDrop {
    fn drop(&mut self) {
        self.1.send(self.0.state()).unwrap();
    }
}

#[test]
fn rejected_and_cancelled_tasks_can_reenter_handle_on_drop() {
    let (handle, mut controller) = AsyncRuntime::start().unwrap();
    let (sent, received) = mpsc::channel();
    let pending = ObserveDrop(handle.clone(), sent.clone());
    let (started, ready) = mpsc::channel();
    handle
        .spawn(async move {
            started.send(()).unwrap();
            std::future::pending::<()>().await;
            drop(pending);
        })
        .unwrap();
    ready.recv_timeout(TIMEOUT).unwrap();
    controller.begin_drain();
    let rejected = ObserveDrop(handle.clone(), sent);
    assert!(matches!(
        handle.spawn(async move { drop(rejected) }),
        Err(AsyncRuntimeError::NotAccepting)
    ));
    assert_eq!(
        received.recv_timeout(TIMEOUT).unwrap(),
        AsyncRuntimeState::Draining
    );
    drop(controller);
    assert_eq!(received.try_recv().unwrap(), AsyncRuntimeState::Draining);
    assert_eq!(handle.state(), AsyncRuntimeState::Closed);
    assert_eq!(handle.snapshot().active_tasks, 0);
    assert_eq!(handle.snapshot().completed_tasks, 0);
}

#[test]
fn drain_completes_every_successful_concurrent_submission() {
    let (handle, mut controller) = AsyncRuntime::start().unwrap();
    let (started, ready) = mpsc::channel();
    let submitter = std::thread::spawn(move || {
        handle.spawn(async {}).unwrap();
        started.send(()).unwrap();
        let mut accepted = 1;
        for _ in 0..1000 {
            match handle.spawn(async {}) {
                Ok(()) => accepted += 1,
                Err(AsyncRuntimeError::NotAccepting) => break,
                Err(error) => panic!("unexpected submission error: {error}"),
            }
        }
        accepted
    });
    ready.recv_timeout(TIMEOUT).unwrap();
    controller.begin_drain();
    let accepted = submitter.join().unwrap();
    join(&mut controller);
    let snapshot = controller.snapshot();
    assert_eq!(snapshot.submitted_tasks, accepted);
    assert_eq!(snapshot.completed_tasks, accepted);
}

#[test]
fn controller_dropped_by_a_task_does_not_join_itself() {
    let (handle, controller) = AsyncRuntime::start().unwrap();
    handle.spawn(async move { drop(controller) }).unwrap();
    let deadline = Instant::now() + TIMEOUT;
    while handle.state() != AsyncRuntimeState::Closed {
        assert!(Instant::now() < deadline);
        std::thread::yield_now();
    }
    assert_eq!(handle.snapshot().panicked_tasks, 0);
}

#[cfg(feature = "inspector")]
mod inspector {
    use super::*;
    use sekaio_async_runtime_core::backend::{Resource, TaskState};

    #[test]
    fn flow_tracks_accepted_children_after_yield_and_rejects_after_drain() {
        let (handle, mut controller) = AsyncRuntime::start().unwrap();
        use sekaio_async_runtime_core::backend::FlowSource;
        let flow = FlowSource::default();
        let other = FlowSource::default();
        let mut nested = handle.clone();
        nested.__sekaio_attach_flow(&flow);
        let mut foreign = handle.clone();
        foreign.__sekaio_attach_flow(&other);
        let (sent, ready) = mpsc::channel();
        handle
            .spawn_named("parent", async move {
                tokio::task::yield_now().await;
                nested.spawn_named("child", async {}).unwrap();
                sent.send(()).unwrap();
            })
            .unwrap();
        ready.recv_timeout(TIMEOUT).unwrap();
        foreign.spawn_named("other", async {}).unwrap();
        assert_eq!(other.snapshot().edges[0].to, "other");
        controller.begin_drain();
        assert!(handle.spawn_named("rejected", async {}).is_err());
        join(&mut controller);
        let edges = flow.snapshot().edges;
        assert_eq!(edges.len(), 2);
        assert_eq!(
            (edges[0].from, edges[0].to, edges[0].task_id),
            ("External", "parent", Some(1))
        );
        assert_eq!(
            (
                edges[1].from_kind,
                edges[1].from,
                edges[1].relation,
                edges[1].to,
                edges[1].task_id
            ),
            ("AsyncTask", "parent", "spawns", "child", Some(2))
        );
        assert!(edges[0].last < edges[1].last);
    }

    #[test]
    fn task_lifecycle_and_names() {
        let (handle, mut controller) = AsyncRuntime::start().unwrap();
        let source = handle.__sekaio_tasks().unwrap();
        let (started, ready) = mpsc::channel();
        let (release, wait) = mpsc::channel();
        let (reply, value) = Reply::<()>::channel();
        handle
            .spawn_named("fetch", async move {
                started.send(()).unwrap();
                wait.recv_timeout(TIMEOUT).unwrap();
                value.await.unwrap();
            })
            .unwrap();
        ready.recv_timeout(TIMEOUT).unwrap();
        handle.spawn(async { panic!("expected panic") }).unwrap();
        let busy = source();
        assert_eq!((busy.active, busy.queued), (1, 1));
        let first = busy.tasks.iter().find(|t| t.name == "fetch").unwrap();
        assert_eq!((first.state, first.polls), (TaskState::Polling, 1));
        let second = busy
            .tasks
            .iter()
            .find(|t| t.state == TaskState::Queued)
            .unwrap();
        assert!(second.name.ends_with("inspector::task_lifecycle_and_names"));
        assert_ne!(first.id, second.id);
        assert_eq!(second.polls, 0);
        release.send(()).unwrap();
        let deadline = Instant::now() + TIMEOUT;
        while !source()
            .tasks
            .iter()
            .any(|t| t.id == first.id && t.state == TaskState::Waiting)
        {
            assert!(Instant::now() < deadline);
            std::thread::yield_now();
        }
        reply.send(()).unwrap();
        controller.begin_drain();
        join(&mut controller);
        drop(handle);
        drop(controller);
        let end = source();
        assert_eq!((end.submitted, end.completed, end.panicked), (2, 1, 1));
        assert_eq!((end.active, end.queued, end.cancelled), (0, 0, 0));
        let done = end.tasks.iter().find(|t| t.id == first.id).unwrap();
        assert_eq!(done.state, TaskState::Completed);
        assert!(done.polls >= 2);
        assert_eq!(done.started_ns, first.started_ns);
        assert!(done.busy_ns >= first.busy_ns && done.busy_ns <= done.elapsed_ns);
        assert!(done.started_ns + done.elapsed_ns <= end.now_ns);
        assert!(end
            .tasks
            .iter()
            .any(|t| t.id == second.id && t.state == TaskState::Panicked));
        assert_eq!(source().tasks, end.tasks);
    }

    #[test]
    fn eviction_preserves_totals_and_cancelled_tasks_release_captures() {
        let (handle, mut controller) = AsyncRuntime::start().unwrap();
        let source = handle.__sekaio_tasks().unwrap();
        let capture = std::sync::Arc::new(());
        let weak = std::sync::Arc::downgrade(&capture);
        const LABEL: &str = concat!(
            "abcdefghijklmnopqrstuvwxyzabcdefghijklmnopqrstuvwxyzabcdefghijklmnopqrstuvwxyz",
            "abcdefghijklmnopqrstuvwxyzabcdefghijklmnopqrstuvwxyzabcdefghijklmnopqrstuvwxyz"
        );
        for _ in 0..400 {
            let held = capture.clone();
            handle
                .spawn_named(LABEL, async move {
                    std::future::pending::<()>().await;
                    drop(held);
                })
                .unwrap();
        }
        drop(capture);
        controller.begin_drain();
        assert!(handle.spawn_named("rejected", async {}).is_err());
        let live = source();
        assert_eq!(live.active + live.queued, 400);
        assert!(live.tasks.len() <= 256 && !live.tasks.is_empty());
        assert!(live.tasks.iter().all(|t| t.name.chars().count() == 120));
        drop(controller);
        assert!(weak.upgrade().is_none());
        let end = source();
        assert_eq!((end.submitted, end.cancelled), (400, 400));
        assert_eq!((end.active, end.queued), (0, 0));
        assert!(end.tasks.len() <= 256 && !end.tasks.is_empty());
        assert!(end.tasks.iter().all(|t| t.state == TaskState::Cancelled));
    }
}
