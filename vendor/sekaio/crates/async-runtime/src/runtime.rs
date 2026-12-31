use std::sync::mpsc::sync_channel;
use std::sync::{Arc, Mutex};
use std::thread;

use tokio::sync::mpsc::{unbounded_channel, UnboundedReceiver};

use crate::resource::{AsyncRuntimeHandle, ErasedExecutionTask, TaskCounts};
use crate::AsyncRuntimeError;

pub(crate) fn start_executor() -> AsyncRuntimeHandle {
    let (task_sender, task_receiver) = unbounded_channel();
    let (abort, interrupted) = tokio::sync::oneshot::channel();
    let (startup_sender, startup_receiver) = sync_channel(1);
    let counts = Arc::new(Mutex::new(TaskCounts::default()));
    let worker_counts = counts.clone();
    let thread = thread::Builder::new()
        .name("sekaio-async-runtime".into())
        .spawn(move || run_executor(task_receiver, startup_sender, interrupted, worker_counts))
        .unwrap_or_else(|source| AsyncRuntimeError::ExecutorThreadStartFailed { source }.panic());

    match startup_receiver
        .recv()
        .expect("async executor startup confirmation channel disconnected")
    {
        Ok(()) => AsyncRuntimeHandle::new(task_sender, thread, abort, counts),
        Err(source) => {
            thread
                .join()
                .expect("async executor thread panicked during startup");
            AsyncRuntimeError::ExecutorRuntimeBuildFailed { source }.panic()
        }
    }
}

fn run_executor(
    mut task_receiver: UnboundedReceiver<ErasedExecutionTask>,
    startup_sender: std::sync::mpsc::SyncSender<Result<(), std::io::Error>>,
    mut interrupted: tokio::sync::oneshot::Receiver<()>,
    counts: Arc<Mutex<TaskCounts>>,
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
                    break;
                }
                task = task_receiver.recv(), if receiving => match task {
                    Some(task) => {
                        tasks.spawn(task);
                        let mut counts = counts.lock().unwrap_or_else(|e| e.into_inner());
                        counts.queued -= 1;
                        counts.active += 1;
                    }
                    None => receiving = false,
                },
                completed = tasks.join_next(), if !tasks.is_empty() => {
                    if let Some(result) = completed {
                        let mut counts = counts.lock().unwrap_or_else(|e| e.into_inner());
                        counts.active -= 1;
                        match &result {
                            Ok(()) => counts.completed += 1,
                            Err(error) if error.is_panic() => counts.panicked += 1,
                            Err(_) => {}
                        }
                        drop(counts);
                        if let Err(error) = result {
                            tracing::error!(%error, "async task failed");
                        }
                    }
                }
            }
        }
    });
}
