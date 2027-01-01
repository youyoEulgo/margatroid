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
    clone.spawn(async {}).unwrap();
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
