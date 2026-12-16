use crate::MclImportConfig;
use app_runtime_plugin::RuntimeEventSender;
use mcl_core::{MclCommand, MclOperation};
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::{Mutex, MutexGuard};
use tokio_util::sync::CancellationToken;

pub(crate) struct QueueUnlocked(pub core_plugin::Entity);
impl core_plugin::Event for QueueUnlocked {}

pub(crate) struct CommandContext {
    pub request: MclCommand,
    pub operation: MclOperation,
    pub cancel: CancellationToken,
    pub events: RuntimeEventSender,
    pub instance: Option<String>,
    pub turn: Option<String>,
    pub prompts: BTreeMap<String, PathBuf>,
    pub imports: MclImportConfig,
    pub storage: Option<storage_core::AgentStorage>,
    pub source_cancel: Option<CancellationToken>,
    pub completion: CommandCompletion,
}

pub(crate) fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

pub(crate) struct CommandCompletion {
    pub request: MclCommand,
    pub active: std::sync::Arc<Mutex<BTreeMap<String, mcl_core::MclReply>>>,
    pub locked: std::sync::Arc<std::sync::atomic::AtomicBool>,
    pub waiting: std::sync::Arc<std::sync::atomic::AtomicBool>,
    pub owns_lock: bool,
    pub drain: mcl_core::MclDrain,
    pub world: RuntimeEventSender,
    pub started: bool,
    pub settled: bool,
}
impl CommandCompletion {
    pub fn finish(&mut self, result: Result<mcl_core::MclValue, mcl_core::MclError>) {
        if self.settled {
            return;
        }
        self.settled = true;
        let cleanup = result
            .as_ref()
            .err()
            .filter(|e| {
                matches!(
                    e.kind,
                    mcl_core::MclErrorKind::CleanupFailed | mcl_core::MclErrorKind::CommitUnknown
                )
            })
            .cloned();
        let wake = {
            use std::sync::atomic::Ordering;
            let mut active = lock(&self.active);
            active.remove(&self.request.id);
            if self.owns_lock {
                self.locked.store(false, Ordering::Release);
                self.waiting.swap(false, Ordering::Relaxed)
            } else {
                false
            }
        };
        super::handler::respond(&self.request, result);
        self.drain.completed(cleanup);
        if wake {
            self.world.send_event(QueueUnlocked(self.request.target));
        }
    }
}
impl Drop for CommandCompletion {
    fn drop(&mut self) {
        if !self.settled {
            self.finish(Err(mcl_core::MclError::new(
                mcl_core::MclErrorKind::CleanupFailed,
                if self.started {
                    "MCL worker ended without confirmed completion"
                } else {
                    "MCL execution was not started by the async runtime"
                },
            )));
        }
    }
}
