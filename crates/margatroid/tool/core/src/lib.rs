pub mod components;
mod error;
pub mod events;
pub mod types;

pub use components::ToolTasks;
pub use error::{ToolError, ToolErrorKind};
pub use events::{ToolExecuteReply, ToolExecuteRequest};
pub use types::{
    Media, TaskChildBinding, TaskChildClose, TaskChildCloseFuture, TaskFinish, TaskListEntry,
    TaskReadResult, TaskSource, ToolConfiguration, ToolExecuteResponse, ToolExecutionLimits,
    ToolTaskHandle, ToolTaskInput, ToolTaskSnapshot,
};

use serde_json::Value;
use std::io::{self, Write};

pub fn parse_tool_result(value: &Value) -> Result<ToolExecuteResponse, ToolError> {
    let mut response = ToolExecuteResponse {
        call_id: String::new(),
        alias: String::new(),
        content: String::new(),
        data: Vec::new(),
        failed: false,
    };
    if let Some(fields) = value.as_object() {
        if let (Some(ok), Some(content)) = (
            fields.get("ok").and_then(Value::as_bool),
            fields.get("content").and_then(Value::as_str),
        ) {
            response.content = content.to_owned();
            response.failed = !ok;
            // Accept older Lua tools, but never merge two competing result fields.
            let data = match (fields.get("data"), fields.get("images")) {
                (Some(_), Some(_)) => return Err(protocol_error("conflicting tool media fields")),
                (data, images) => data.or(images),
            };
            if let Some(data) = data {
                response.data = serde::Deserialize::deserialize(data)
                    .map_err(|_| protocol_error("invalid tool result media"))?;
                if !ok && !response.data.is_empty() {
                    return Err(protocol_error("failed tool result must not contain media"));
                }
                for item in &response.data {
                    margatroid_message::media::validate_item(&item.media_type, &item.data)
                        .map_err(protocol_error)?;
                }
            }
            return Ok(response);
        }
        if fields.contains_key("images") {
            return Err(protocol_error(
                "images require a valid tool result envelope",
            ));
        }
    }
    response.content = match value {
        Value::String(text) => text.clone(),
        _ => {
            serde_json::to_string(value).map_err(|_| protocol_error("cannot encode tool result"))?
        }
    };
    Ok(response)
}

fn protocol_error(message: &str) -> ToolError {
    ToolError::new(ToolErrorKind::RunnerProtocolFailed, message)
}

fn oversized() -> ToolError {
    ToolError::new(ToolErrorKind::OutputTooLarge, "tool data exceeds limit")
}

pub(crate) fn encoded_len(value: &impl serde::Serialize, limit: usize) -> Result<usize, ToolError> {
    let mut writer = BoundedCounter { bytes: 0, limit };
    serde_json::to_writer(&mut writer, value).map_err(|_| oversized())?;
    Ok(writer.bytes)
}

struct BoundedCounter {
    bytes: usize,
    limit: usize,
}

impl Write for BoundedCounter {
    fn write(&mut self, buffer: &[u8]) -> io::Result<usize> {
        self.bytes = self
            .bytes
            .checked_add(buffer.len())
            .filter(|&size| size <= self.limit)
            .ok_or_else(|| io::Error::other("tool data exceeds limit"))?;
        Ok(buffer.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

mod sync;
pub use sync::{
    AgentTaskSnapshot, TaskChangeObserver, TaskRetireObserver, TaskSnapshotSource,
    TaskUpdateContext,
};

mod lifetime;
pub use lifetime::{TaskBinding, TaskScope};

mod execution;
pub use execution::LuaExecutionTask;
