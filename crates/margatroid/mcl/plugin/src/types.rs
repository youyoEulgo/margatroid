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

pub(crate) struct PendingCommand {
    pub request: MclCommand,
    pub operation: Result<MclOperation, mcl_core::MclError>,
    pub permit: agent_core::OperationPermit,
}
#[derive(Default)]
pub(crate) struct PendingCommands(pub std::collections::VecDeque<PendingCommand>);
impl core_plugin::Component for PendingCommands {}

pub(crate) struct CommandCompletion {
    pub request: MclCommand,
    pub permit: Option<agent_core::OperationPermit>,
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
        super::handler::respond(&self.request, result);
        self.permit.take().unwrap().finish(cleanup.map(|error| {
            agent_core::AgentError::new(
                agent_core::AgentErrorKind::CleanupFailed,
                error.to_string(),
            )
        }));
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
