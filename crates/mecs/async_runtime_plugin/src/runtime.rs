use std::sync::mpsc::sync_channel;
use std::thread;

use tokio::sync::mpsc::{unbounded_channel, UnboundedReceiver};

use crate::resource::{AsyncRuntimeHandle, ErasedExecutionTask};
use crate::AsyncRuntimeError;

pub(crate) fn start_executor() -> AsyncRuntimeHandle {
    let (task_sender, task_receiver) = unbounded_channel();
    let (abort, interrupted) = tokio::sync::oneshot::channel();
    let (startup_sender, startup_receiver) = sync_channel(1);
    let thread = thread::Builder::new()
        .name("mecs-async-runtime".into())
        .spawn(move || run_executor(task_receiver, startup_sender, interrupted))
        .unwrap_or_else(|source| AsyncRuntimeError::ExecutorThreadStartFailed { source }.panic());

    match startup_receiver
        .recv()
        .expect("async executor startup confirmation channel disconnected")
    {
        Ok(()) => AsyncRuntimeHandle::new(task_sender, thread, abort),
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
                    Some(task) => { tasks.spawn(task); }
                    None => receiving = false,
                },
                completed = tasks.join_next(), if !tasks.is_empty() => {
                    if let Some(Err(error)) = completed {
                        tracing::error!(%error, "async task failed");
                    }
                }
            }
        }
    });
}
