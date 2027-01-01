use crate::types::{Reply, StorageContext};
use sekaio_async_runtime_core::AsyncRuntimeHandle;
use sekaio::World;
use std::{
    panic::{catch_unwind, AssertUnwindSafe},
    sync::{mpsc, Arc, Mutex},
};
use storage_core::{
    execute_storage, AgentStorage, StorageError, StorageErrorKind as K, StorageRequest,
    StorageValue,
};

fn deliver(reply: &Reply, result: Result<StorageValue, StorageError>) {
    if let Some(sender) = reply.lock().unwrap_or_else(|e| e.into_inner()).take() {
        let _ = sender.send(result);
    }
}
pub(crate) fn handle_storage_request(world: &mut World, request: StorageRequest) {
    let Some(sender) = request
        .reply
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .take()
    else {
        return;
    };
    let reply = Arc::new(Mutex::new(Some(sender)));
    let Some(storage) = world.get_component::<AgentStorage>(request.owner).cloned() else {
        deliver(
            &reply,
            Err(StorageError::new(
                K::OwnerMissing,
                "storage owner is missing",
            )),
        );
        return;
    };
    if request.cancel.is_cancelled() {
        deliver(
            &reply,
            Err(StorageError::new(
                K::Cancelled,
                "request cancelled before worker submission",
            )),
        );
        return;
    }
    // Keep the guard alive until spawn returns so rejection wins over cancellation.
    let pending = Arc::new(crate::types::PendingReply {
        reply: reply.clone(),
        active: true.into(),
    });
    let context = StorageContext {
        storage,
        operation: request.operation,
        cancel: request.cancel,
        reply: reply.clone(),
        pending: pending.clone(),
    };
    let submitted = catch_unwind(AssertUnwindSafe(|| {
        let runtime = world.get_resource::<AsyncRuntimeHandle>()?;
        runtime
            .spawn_named("Storage request", async move {
                let reply = context.reply.clone();
                if let Err(error) = tokio::spawn(storage_task(context)).await {
                    deliver(&reply, Err(StorageError::new(K::WorkerFailed, error)));
                }
            })
            .ok()
    }));
    if !matches!(submitted, Ok(Some(()))) {
        deliver(
            &reply,
            Err(StorageError::new(
                K::WorkerFailed,
                "storage task submission failed",
            )),
        );
    }
}
struct WorkerGuard {
    completion: mpsc::Receiver<Result<StorageValue, StorageError>>,
    reply: Reply,
    active: bool,
    worker: Option<tokio::task::JoinHandle<()>>,
}
struct ThreadWake(std::thread::Thread);
impl std::task::Wake for ThreadWake {
    fn wake(self: Arc<Self>) {
        self.0.unpark();
    }
    fn wake_by_ref(self: &Arc<Self>) {
        self.0.unpark();
    }
}
impl Drop for WorkerGuard {
    fn drop(&mut self) {
        if self.active {
            if let Some(worker) = self.worker.as_mut() {
                let waker = std::task::Waker::from(Arc::new(ThreadWake(std::thread::current())));
                let mut context = std::task::Context::from_waker(&waker);
                while std::future::Future::poll(std::pin::Pin::new(&mut *worker), &mut context)
                    .is_pending()
                {
                    std::thread::park();
                }
            }
            let result = self.completion.recv().unwrap_or_else(|_| {
                Err(StorageError::new(
                    K::CommitUnknown,
                    "storage worker exited without a result",
                ))
            });
            deliver(&self.reply, result);
        }
    }
}
async fn storage_task(context: StorageContext) {
    let StorageContext {
        storage,
        operation,
        cancel,
        reply,
        pending,
    } = context;
    let (sender, receiver) = mpsc::sync_channel(1);
    let mut guard = WorkerGuard {
        completion: receiver,
        reply,
        active: true,
        worker: None,
    };
    pending
        .active
        .store(false, std::sync::atomic::Ordering::Relaxed);
    guard.worker = Some(tokio::task::spawn_blocking(move || {
        let result = catch_unwind(AssertUnwindSafe(|| {
            if cancel.is_cancelled() {
                Err(StorageError::new(
                    K::Cancelled,
                    "request cancelled before execution",
                ))
            } else {
                execute_storage(&storage, operation)
            }
        }))
        .unwrap_or_else(|_| {
            Err(StorageError::new(
                K::CommitUnknown,
                "storage worker panicked; commit fact is unknown",
            ))
        });
        let _ = sender.send(result);
    }));
    let joined = guard.worker.as_mut().unwrap().await;
    let result = guard.completion.recv().unwrap_or_else(|_| {
        Err(StorageError::new(
            K::CommitUnknown,
            "storage worker exited without a result",
        ))
    });
    guard.active = false;
    let result = joined
        .map_err(|error| StorageError::new(K::CommitUnknown, error))
        .and(result);
    deliver(&guard.reply, result);
}
