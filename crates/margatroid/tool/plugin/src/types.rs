use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::atomic::AtomicU64;
use std::sync::{Arc, Mutex};

use app_runtime_plugin::RuntimeEventSender;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::sync::{mpsc, oneshot};
use tokio_util::sync::CancellationToken;
use tool_core::{ToolConfiguration, ToolError, ToolExecutionLimits, ToolTaskHandle, ToolTasks};
use tool_resource_core::{RegisterToolsRequest, TaskReference, ToolEntry};

#[derive(Clone)]
pub(crate) struct ToolInvocation {
    pub id: String,
    pub agent: core_plugin::Entity,
    pub turn: Option<String>,
    pub alias: String,
    pub call_id: String,
    pub arguments: Value,
}

pub(crate) struct ToolExecutionContext {
    pub version_warning: Arc<std::sync::OnceLock<storage_core::AgentLogRecord>>,
    pub driver_bound: Arc<std::sync::atomic::AtomicBool>,
    pub request: ToolInvocation,
    pub storage: Option<storage_core::AgentStorage>,
    pub agent_name: String,
    pub agent_address: String,
    pub workspace: Value,
    pub diagnostic_received: bool,
    pub path_entry: bool,
    pub cleanup_proven: Arc<std::sync::atomic::AtomicBool>,
    pub trusted_path: Arc<Mutex<PathBuf>>,
    pub tool_entry: ToolEntry,
    pub world: std::sync::Weak<RuntimeEventSender>,
    pub wrapper_path: Option<PathBuf>,
    pub project_root: PathBuf,
    pub runner_path: PathBuf,
    pub limits: ToolExecutionLimits,
    pub configuration: Option<ToolConfiguration>,
    pub handle: ToolTaskHandle,
    pub tasks: ToolTasks,
    pub input: tool_core::ToolTaskInput,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct RunnerRequest {
    pub protocol_version: u32,
    pub program: String,
    pub arguments: Value,
    pub binding: Option<Value>,
    pub context: ToolContext,
    pub limits: ToolExecutionLimits,
}

impl RunnerRequest {
    pub(crate) const VERSION: u32 = 2;
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ToolContext {
    pub agent_name: String,
    pub agent_address: String,
    pub workspace: Value,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub owner_agent: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub turn: Option<String>,
    pub source_origin: String,
    pub task_id: String,
    pub call_id: String,
    pub alias: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub owner_task_id: Option<String>,
    pub resource_dir: PathBuf,
    pub project_root: PathBuf,
    pub temp_dir: PathBuf,
}

impl ToolContext {
    pub(crate) fn public_value(&self) -> Result<Value, serde_json::Error> {
        let mut value = serde_json::to_value(self)?;
        if let Some(context) = value.as_object_mut() {
            context.remove("source_origin");
            context.remove("temp_dir");
            context.remove("agent_name");
            if !self.agent_address.is_empty() {
                context.insert(
                    "task_address".into(),
                    Value::String(self.agent_address.clone()),
                );
            }
            if !self.agent_address.is_empty()
                && !self.workspace.is_null()
                && self.workspace.get("address").and_then(Value::as_str)
                    != Some(self.agent_address.as_str())
            {
                context.insert(
                    "agent_info".into(),
                    serde_json::json!({"name": self.agent_name,"address":self.agent_address}),
                );
            } else {
                context.remove("agent_address");
            }
            if self.project_root.as_os_str().is_empty() {
                context.remove("project_root");
            }
            if self.workspace.is_null() {
                context.remove("workspace");
            }
        }
        Ok(value)
    }
}

#[derive(Serialize, Deserialize)]
pub(crate) struct RunnerWire {
    pub protocol_version: u32,
    pub frame: RunnerFrame,
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub(crate) enum RunnerFrame {
    Log {
        request_id: String,
        record: storage_core::AgentLogRecord,
    },
    LuaDiagnostic {
        request_id: String,
        record: storage_core::AgentLogRecord,
    },
    Configured {
        configuration: lua_runtime_core::host::LuaConfiguration,
    },
    Return {
        request_id: String,
        value: Value,
    },
    Write {
        request_id: String,
        value: Value,
    },
    Replace {
        request_id: String,
        value: Value,
    },
    Read {
        request_id: String,
        target: TaskReference,
        expected: Option<String>,
    },
    Send {
        request_id: String,
        target: TaskReference,
        value: Value,
        with_source: bool,
        expected: Option<String>,
    },
    Finish {
        request_id: String,
        target: TaskReference,
        expected: Option<String>,
    },
    Inject {
        request_id: String,
        registration: RegisterToolsRequest,
    },
    Host {
        request_id: String,
        method: String,
        arguments: Value,
    },
    WorkspaceAgents {
        request_id: String,
    },
    InputConsumed,
    Done {
        result: Result<(), ToolError>,
    },
    Stopped {
        result: Result<(), ToolError>,
        cleanup_proven: bool,
    },
}

#[derive(Serialize, Deserialize)]
pub(crate) struct HostWire {
    pub protocol_version: u32,
    pub frame: HostFrame,
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub(crate) enum HostFrame {
    Configured,
    Input {
        value: Value,
        source: Option<tool_core::TaskSource>,
    },
    Response {
        request_id: String,
        result: Result<Value, ToolError>,
    },
}

pub(crate) type PendingResponse = oneshot::Sender<Result<Value, ToolError>>;

pub(crate) struct WorkerBridge {
    pub output: tokio::sync::Mutex<tokio::io::Stdout>,
    pub pending: Mutex<BTreeMap<String, PendingResponse>>,
    pub input: tokio::sync::Mutex<mpsc::Receiver<(Value, Option<tool_core::TaskSource>)>>,
    pub sequence: AtomicU64,
    pub finish: CancellationToken,
}

pub(crate) struct NoExternalSchema;

pub(crate) type SharedBridge = Arc<WorkerBridge>;
