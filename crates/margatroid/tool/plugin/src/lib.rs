mod handler;
#[cfg(test)]
#[path = "../tests/internal/lifecycle.rs"]
mod lifecycle_tests;
mod services;
mod system;
mod types;

use std::path::PathBuf;
use std::sync::Arc;

use sekaio::Resource;
use sekaio_runtime_core::RuntimeEventSender;
use tool_core::{ToolExecutionLimits, ToolTasks};
pub type TaskObserverBinder = Arc<dyn Fn(sekaio::Entity, String, &ToolTasks) + Send + Sync>;

pub use handler::{host_requests, runner_main};
pub use services::{service_system, ExecutionBindings};
pub use system::tool_execute_system;

/// Configures the tool runner path, execution limits and optional task observer.
#[derive(Clone, Resource)]
pub struct ToolPlugin {
    pub(crate) runner_path: PathBuf,
    pub(crate) limits: ToolExecutionLimits,
    pub(crate) observe_tasks: Option<TaskObserverBinder>,
}

impl ToolPlugin {
    pub fn new() -> Self {
        let runner_path = std::env::current_exe()
            .ok()
            .and_then(|path| path.parent().map(|parent| parent.join("tool_runner")))
            .unwrap_or_else(|| PathBuf::from("tool_runner"));
        Self {
            observe_tasks: None,
            runner_path,
            limits: ToolExecutionLimits::default(),
        }
    }

    pub fn with_task_observer(mut self, observer: TaskObserverBinder) -> Self {
        self.observe_tasks = Some(observer);
        self
    }

    pub fn with_runner_path(mut self, runner_path: impl Into<PathBuf>) -> Self {
        self.runner_path = runner_path.into();
        self
    }

    pub fn with_limits(mut self, limits: ToolExecutionLimits) -> Self {
        limits.validate().expect("ToolPlugin limits invalid");
        self.limits = limits;
        self
    }
}

/// Owns the World event sender used by tool executions and Lua host services.
#[derive(Resource)]
pub struct ToolRuntime(Arc<RuntimeEventSender>);

impl ToolRuntime {
    pub fn new(sender: RuntimeEventSender) -> Self {
        Self(Arc::new(sender))
    }
}

impl Default for ToolPlugin {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
#[path = "../tests/support/lifecycle.rs"]
mod test_support;

#[cfg(test)]
extern crate self as tool_plugin;
#[cfg(test)]
#[path = "../../../test_runtime.rs"]
mod test_runtime;
#[cfg(test)]
#[path = "../tests/support/tool_app.rs"]
mod tool_app;
