use std::sync::mpsc::sync_channel;
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread::{self, JoinHandle};

use sekaio_async_runtime_core::backend::{self, Submission, Task};
use tokio::sync::mpsc::{unbounded_channel, UnboundedReceiver, UnboundedSender};
use tokio::sync::oneshot;

use crate::{AsyncRuntimeError, AsyncRuntimeHandle, AsyncRuntimeSnapshot, AsyncRuntimeState};

#[cfg(feature = "inspector")]
use crate::inspector::{Tracked as Work, Tracker};
#[cfg(not(feature = "inspector"))]
type Work = Task;

#[derive(Clone, Copy, Debug, Default)]
pub struct AsyncRuntime;

impl AsyncRuntime {
    /// Start a dedicated executor. Keep the controller outside the resource store.
    pub fn start() -> Result<(AsyncRuntimeHandle, AsyncExecutorController), AsyncRuntimeError> {
        let (sender, receiver) = unbounded_channel();
        let (abort, interrupted) = oneshot::channel();
        let (startup, ready) = sync_channel(1);
        let shared = Arc::new(Shared {
            #[cfg(feature = "inspector")]
            tracker: Tracker::new(),
            admission: Mutex::new(Admission {
                sender: Some(sender),
                snapshot: AsyncRuntimeSnapshot {
                    state: AsyncRuntimeState::Running,
                    queued_tasks: 0,
                    active_tasks: 0,
                    submitted_tasks: 0,
                    completed_tasks: 0,
                    panicked_tasks: 0,
                },
            }),
        });
        let worker = shared.clone();
        let thread = thread::Builder::new()
            .name("sekaio-async-runtime".into())
            .spawn(move || run_executor(receiver, startup, interrupted, worker))
            .map_err(|source| AsyncRuntimeError::ExecutorThreadStartFailed { source })?;

        let error = match ready.recv() {
            Ok(Ok(())) => {
                return Ok((
                    backend::handle(shared.clone()),
                    AsyncExecutorController {
                        shared,
                        thread: Some(thread),
                        abort: Some(abort),
                    },
                ))
            }
            Ok(Err(source)) => AsyncRuntimeError::ExecutorRuntimeBuildFailed { source },
            Err(_) => AsyncRuntimeError::ExecutorDisconnected,
        };
        thread
            .join()
            .map_err(|_| AsyncRuntimeError::ExecutorPanicked)?;
        Err(error)
    }
}

struct Admission {
    // The only sender. Taking it closes admission even for outstanding handles.
    sender: Option<UnboundedSender<Work>>,
    snapshot: AsyncRuntimeSnapshot,
}

struct Shared {
    admission: Mutex<Admission>,
    #[cfg(feature = "inspector")]
    tracker: Tracker,
}

impl Shared {
    fn close(&self) {
        let snapshot = &mut self.lock().snapshot;
        snapshot.state = AsyncRuntimeState::Closed;
        snapshot.queued_tasks = 0;
        snapshot.active_tasks = 0;
    }

    fn lock(&self) -> MutexGuard<'_, Admission> {
        self.admission.lock().unwrap_or_else(|e| e.into_inner())
    }
}

impl Submission for Shared {
    fn submit(&self, task: Task) -> Result<(), AsyncRuntimeError> {
        self.submit_named("task", task)
    }

    #[cfg(feature = "inspector")]
    fn submit_tracked(
        &self,
        name: &'static str,
        task: Task,
        flow: Option<&backend::FlowSource>,
    ) -> Result<(), AsyncRuntimeError> {
        self.enqueue(name, task, flow)
    }

    #[cfg(feature = "inspector")]
    fn task_source(&self) -> Option<backend::TaskSource> {
        Some(self.tracker.source())
    }

    fn submit_named(&self, _name: &'static str, task: Task) -> Result<(), AsyncRuntimeError> {
        self.enqueue(
            _name,
            task,
            #[cfg(feature = "inspector")]
            None,
        )
    }

    fn snapshot(&self) -> AsyncRuntimeSnapshot {
        self.lock().snapshot
    }
}

impl Shared {
    fn enqueue(
        &self,
        _name: &'static str,
        task: Task,
        #[cfg(feature = "inspector")] flow: Option<&backend::FlowSource>,
    ) -> Result<(), AsyncRuntimeError> {
        let mut gate = self.lock();
        let Some(sender) = &gate.sender else {
            drop(gate);
            return Err(AsyncRuntimeError::NotAccepting);
        };
        // Serialize enqueue and accounting with both drain and executor startup.
        #[cfg(feature = "inspector")]
        let result = self.tracker.send(sender, _name, task, flow);
        #[cfg(not(feature = "inspector"))]
        let result = sender.send(task);
        if result.is_ok() {
            gate.snapshot.queued_tasks += 1;
            gate.snapshot.submitted_tasks += 1;
        }
        drop(gate); // Dropping a rejected future can reenter the handle.
        result.map_err(|_| AsyncRuntimeError::ExecutorDisconnected)
    }
}

/// Sole owner of executor shutdown. Dropping it cancels outstanding work.
pub struct AsyncExecutorController {
    shared: Arc<Shared>,
    thread: Option<JoinHandle<()>>,
    abort: Option<oneshot::Sender<()>>,
}

impl AsyncExecutorController {
    pub fn snapshot(&self) -> AsyncRuntimeSnapshot {
        self.shared.snapshot()
    }

    pub fn state(&self) -> AsyncRuntimeState {
        self.snapshot().state
    }

    /// Stop accepting submissions and run all accepted tasks to completion.
    pub fn begin_drain(&mut self) {
        let mut gate = self.shared.lock();
        if let Some(sender) = gate.sender.take() {
            gate.snapshot.state = AsyncRuntimeState::Draining;
            drop(gate);
            drop(sender);
        }
    }

    /// Return false without waiting while tasks may still require a reply.
    pub fn try_join(&mut self) -> Result<bool, AsyncRuntimeError> {
        if self.thread.as_ref().is_some_and(|t| !t.is_finished()) {
            return Ok(false);
        }
        self.join()?;
        Ok(true)
    }

    fn join(&mut self) -> Result<(), AsyncRuntimeError> {
        let Some(thread) = self.thread.take() else {
            return Ok(());
        };
        self.begin_drain();
        // A submitted future can itself own the controller. Never join oneself.
        if thread.thread().id() == thread::current().id() {
            // The worker will publish Closed after processing the abort signal.
            return Ok(());
        }
        let result = thread
            .join()
            .map_err(|_| AsyncRuntimeError::ExecutorPanicked);
        self.shared.close();
        result
    }
}

impl Drop for AsyncExecutorController {
    fn drop(&mut self) {
        self.begin_drain();
        if let Some(abort) = self.abort.take() {
            let _ = abort.send(());
        }
        if self.join().is_err() {
            tracing::error!("async executor thread panicked during drop");
        }
    }
}

fn run_executor(
    mut task_receiver: UnboundedReceiver<Work>,
    startup_sender: std::sync::mpsc::SyncSender<Result<(), std::io::Error>>,
    mut interrupted: tokio::sync::oneshot::Receiver<()>,
    shared: Arc<Shared>,
) {
    let runtime = match tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    {
        Ok(runtime) => runtime,
        Err(error) => {
            let _ = startup_sender.send(Err(error));
            return;
        }
    };
    if startup_sender.send(Ok(())).is_err() {
        return;
    }
    runtime.block_on(async move {
        let mut tasks = tokio::task::JoinSet::new();
        let mut receiving = true;
        while receiving || !tasks.is_empty() {
            tokio::select! {
                _ = &mut interrupted => {
                    if !tasks.is_empty() || !task_receiver.is_empty() {
                        tracing::warn!(active=tasks.len(), queued=task_receiver.len(), "async executor dropped before graceful drain");
                    }
                    tasks.shutdown().await;
                    shared.close();
                    return;
                }
                task = task_receiver.recv(), if receiving => match task {
                    Some(task) => {
                        tasks.spawn(task);
                        let counts = &mut shared.lock().snapshot;
                        counts.queued_tasks -= 1;
                        counts.active_tasks += 1;
                    }
                    None => receiving = false,
                },
                completed = tasks.join_next(), if !tasks.is_empty() => {
                    if let Some(result) = completed {
                        {
                            let counts = &mut shared.lock().snapshot;
                            counts.active_tasks -= 1;
                            match &result {
                                Ok(()) => counts.completed_tasks += 1,
                                Err(error) if error.is_panic() => counts.panicked_tasks += 1,
                                Err(_) => {}
                            }
                        }
                        if let Err(error) = result {
                            tracing::error!(%error, "async task failed");
                        }
                    }
                }
            }
        }
        // The last task may have dropped the controller on this thread just
        // as the graceful drain finished, leaving nobody else to join it.
        if interrupted.try_recv().is_ok() {
            shared.close();
        }
    });
}
