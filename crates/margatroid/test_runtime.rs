//! Manually ticked app with an independent executor for plugin tests.
#![allow(dead_code)] // Each test crate includes only the helpers it needs.

use std::ops::{Deref, DerefMut};
use std::sync::{mpsc, Arc, Mutex};
use std::thread::{self, JoinHandle};

use sekaio::{App, Schedule, World};
use sekaio_async_runtime_core::{
    backend::{self, Submission, Task},
    AsyncRuntimeError, AsyncRuntimeSnapshot, AsyncRuntimeState,
};
use sekaio_runtime_core::RuntimeHandle;
use tokio::sync::{mpsc::unbounded_channel, mpsc::UnboundedSender, oneshot};
use tokio::task::JoinSet;

struct Gate {
    sender: Option<UnboundedSender<Task>>,
    snapshot: AsyncRuntimeSnapshot,
}

struct Executor(Mutex<Gate>);

impl Submission for Executor {
    fn submit(&self, task: Task) -> Result<(), AsyncRuntimeError> {
        let mut gate = self.0.lock().unwrap();
        let sender = gate
            .sender
            .as_ref()
            .ok_or(AsyncRuntimeError::NotAccepting)?;
        let result = sender.send(task);
        if result.is_ok() {
            gate.snapshot.submitted_tasks += 1;
            gate.snapshot.queued_tasks += 1;
        }
        drop(gate); // A rejected future's destructor may use the handle.
        result.map_err(|_| AsyncRuntimeError::ExecutorDisconnected)
    }

    fn snapshot(&self) -> AsyncRuntimeSnapshot {
        self.0.lock().unwrap().snapshot
    }
}

pub struct TestApp {
    app: App,
    _wake: mpsc::Receiver<()>,
    executor: Arc<Executor>,
    _cancel: oneshot::Sender<()>, // Dropping the sender interrupts the worker.
    worker: Option<JoinHandle<()>>,
}

impl TestApp {
    pub fn new(schedules: Vec<Schedule>) -> Self {
        let (wake, receiver) = mpsc::sync_channel(1);
        let (sender, mut queue) = unbounded_channel();
        let (cancel, mut cancelled) = oneshot::channel();
        let executor = Arc::new(Executor(Mutex::new(Gate {
            sender: Some(sender),
            snapshot: AsyncRuntimeSnapshot {
                state: AsyncRuntimeState::Running,
                queued_tasks: 0,
                active_tasks: 0,
                submitted_tasks: 0,
                completed_tasks: 0,
                panicked_tasks: 0,
            },
        })));
        let mut world = World::new();
        world.insert_resource(RuntimeHandle::new(wake));
        world.insert_resource(backend::handle(executor.clone()));
        let app = App::from_parts(world, schedules);

        let shared = executor.clone();
        let worker = thread::spawn(move || {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap();
            runtime.block_on(async {
                let mut tasks = JoinSet::new();
                let mut receiving = true;
                while receiving || !tasks.is_empty() {
                    tokio::select! {
                        _ = &mut cancelled => break,
                        task = queue.recv(), if receiving => {
                            let Some(task) = task else {
                                receiving = false;
                                continue;
                            };
                            tasks.spawn(task);
                            let s = &mut shared.0.lock().unwrap().snapshot;
                            s.queued_tasks -= 1;
                            s.active_tasks += 1;
                        }
                        Some(result) = tasks.join_next() => {
                            let s = &mut shared.0.lock().unwrap().snapshot;
                            s.active_tasks -= 1;
                            if result.is_ok() {
                                s.completed_tasks += 1;
                            } else {
                                s.panicked_tasks += 1;
                            }
                        }
                    }
                }
            });
            let s = &mut shared.0.lock().unwrap().snapshot;
            s.state = AsyncRuntimeState::Closed;
            s.queued_tasks = 0;
            s.active_tasks = 0;
        });
        Self {
            app,
            _wake: receiver,
            executor,
            _cancel: cancel,
            worker: Some(worker),
        }
    }

    pub fn begin_drain(&self) {
        let mut gate = self.executor.0.lock().unwrap();
        if gate.sender.take().is_some() {
            gate.snapshot.state = AsyncRuntimeState::Draining;
        }
    }

    pub fn try_join(&mut self) -> Result<bool, AsyncRuntimeError> {
        if self.worker.as_ref().is_some_and(|w| !w.is_finished()) {
            return Ok(false);
        }
        if let Some(worker) = self.worker.take() {
            worker
                .join()
                .map_err(|_| AsyncRuntimeError::ExecutorPanicked)?;
        }
        Ok(true)
    }
}

impl Drop for TestApp {
    fn drop(&mut self) {
        self.begin_drain();
    }
}

impl Deref for TestApp {
    type Target = App;
    fn deref(&self) -> &App {
        &self.app
    }
}

impl DerefMut for TestApp {
    fn deref_mut(&mut self) -> &mut App {
        &mut self.app
    }
}
