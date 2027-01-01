use crate::{ToolError, ToolExecuteResponse};
use sekaio::{Entity, Event};
use serde_json::Value;
use std::sync::{Arc, Mutex};
use tokio::sync::oneshot;

pub type ToolExecuteReply =
    Arc<Mutex<Option<oneshot::Sender<Result<ToolExecuteResponse, ToolError>>>>>;

/// Requests a tool call by registered alias or file path and supplies a reply channel.
#[derive(Clone, Debug, Event)]
pub enum ToolExecuteRequest {
    Registered {
        id: String,
        agent: Entity,
        turn: Option<String>,
        alias: String,
        call_id: String,
        arguments: Value,
        reply: ToolExecuteReply,
    },
    Path {
        initiator: Entity,
        path: std::path::PathBuf,
        arguments: Value,
        reply: ToolExecuteReply,
    },
}
