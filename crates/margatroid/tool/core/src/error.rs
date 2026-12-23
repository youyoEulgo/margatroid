use serde::{Deserialize, Serialize};
use std::fmt;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ToolErrorKind {
    InvalidRequest,
    AgentMissing,
    TaskMissing,
    DuplicateTask,
    AliasMissing,
    InvalidArguments,
    InvalidDefinition,
    ReadFailed,
    Closed,
    SubmitFailed,
    SandboxUnavailable,
    RunnerStartFailed,
    RunnerProtocolFailed,
    ExecutionFailed,
    OutputTooLarge,
    Timeout,
    Cancelled,
    TaskPanicked,
    CleanupFailed,
    AlreadyReturned,
    MissingReturn,
    InputClosed,
    InputFull,
    LogFailed,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToolError {
    pub kind: ToolErrorKind,
    pub message: String,
    // Set only by task-control target lookup/operation. The worker round trip
    // must preserve this distinction; an unclassified TaskMissing fails closed.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    target_missing: bool,
}

impl ToolError {
    pub fn at_task_target(mut self) -> Self {
        self.target_missing = self.kind == ToolErrorKind::TaskMissing;
        self
    }

    pub fn is_missing_target(&self) -> bool {
        self.kind == ToolErrorKind::TaskMissing && self.target_missing
    }

    pub(crate) fn for_snapshot(mut self) -> Self {
        self.target_missing = false;
        self
    }

    pub fn new(kind: ToolErrorKind, message: impl Into<String>) -> Self {
        Self {
            kind,
            target_missing: false,
            message: message.into().chars().take(512).collect(),
        }
    }
}

impl fmt::Display for ToolError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{:?}: {}", self.kind, self.message)
    }
}

impl std::error::Error for ToolError {}
