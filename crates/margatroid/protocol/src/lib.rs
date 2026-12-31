mod error;
pub mod types;
pub use error::{ProtocolError, ProtocolErrorDto};
pub use types::*;

use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde::Deserialize;
use serde_json::Value;

pub const MAX_ID_BYTES: usize = 512;

fn invalid(message: &str) -> ProtocolError {
    ProtocolError::new("InvalidRequest", message)
}

pub fn valid_request_id(id: &str) -> bool {
    !id.trim().is_empty() && id.len() <= MAX_ID_BYTES && !id.chars().any(char::is_control)
}

pub fn parse_client_message(text: &str) -> Result<ClientMessage, ProtocolError> {
    parse_routed_message(text).map(|(message, _)| message)
}

/// Return only the routing metadata needed for diagnostics, not the original body.
pub fn parse_routed_message(text: &str) -> Result<(ClientMessage, Value), ProtocolError> {
    let raw: Value = serde_json::from_str(text).map_err(|_| invalid("invalid protocol message"))?;
    if !raw.get("message").is_some_and(Value::is_object) {
        return Err(invalid("message must be an explicit object"));
    }
    let message = ClientMessage::deserialize(&raw)
        .map_err(|_| invalid("invalid protocol message shape or unknown field"))?;
    if !valid_request_id(message.id()) {
        return Err(invalid(
            "request id must be nonempty, contain no control characters and fit 512 bytes",
        ));
    }
    match &message {
        ClientMessage::ResourceReq { message, .. } => {
            if message
                .resource_type
                .as_deref()
                .is_some_and(|v| !resource_type(v))
            {
                return Err(invalid("invalid resource type"));
            }
            for part in [&message.scope, &message.name].into_iter().flatten() {
                validate_resource_part(part)?;
            }
        }
        ClientMessage::ConnectionRegister { message, .. } => {
            if message.client_type != "webui" {
                return Err(invalid("client_type must be webui"));
            }
            if message
                .name
                .as_deref()
                .is_some_and(|v| !logical_name(v, 512))
            {
                return Err(invalid("invalid client name"));
            }
        }
        ClientMessage::ModelConfigReq { .. }
        | ClientMessage::WorkspaceReq { .. }
        | ClientMessage::AgentReq { .. } => {}
        ClientMessage::WorkspaceCreate { message, .. } => {
            validate_address(&message.address, "workspace")?;
            if message.address == "/" || message.address[1..].contains('/') {
                return Err(invalid("Workspace must be a root child node"));
            }
            if !valid_request_id(&message.alias) {
                return Err(invalid("invalid Workspace alias"));
            }
            validate_absolute_path(&message.project_root)?;
        }
        ClientMessage::WorkspaceDelete { message, .. } => {
            validate_address(&message.address, "workspace")?
        }
        ClientMessage::WorkspaceRename { message, .. } => {
            validate_address(&message.address, "workspace")?;
            if !valid_request_id(&message.alias) {
                return Err(invalid("invalid Workspace alias"));
            }
        }
        ClientMessage::AgentRename { message, .. } => {
            validate_address(&message.workspace, "workspace")?;
            if !valid_request_id(&message.agent_id) {
                return Err(invalid("invalid Agent record id"));
            }
            if message
                .alias
                .as_deref()
                .is_some_and(|alias| !valid_request_id(alias))
            {
                return Err(invalid("invalid Agent alias"));
            }
        }
        ClientMessage::AgentStart { message, .. } => match message {
            AgentStartInputDto::Existing {
                workspace,
                node_name,
            } => {
                validate_address(workspace, "workspace")?;
                validate_node_name(node_name)?;
            }
            AgentStartInputDto::New {
                workspace,
                tool_path,
                arguments,
            } => {
                validate_address(workspace, "workspace")?;
                validate_absolute_path(tool_path)?;
                if !arguments.is_object() {
                    return Err(invalid("Driver arguments must be an object"));
                }
                if let Some(name) = arguments.get("node_name").filter(|v| !v.is_null()) {
                    validate_node_name(
                        name.as_str()
                            .ok_or_else(|| invalid("node_name must be a string or null"))?,
                    )?;
                }
                if let Some(alias) = arguments.get("alias").filter(|v| !v.is_null())
                    && !alias.as_str().is_some_and(valid_request_id)
                {
                    return Err(invalid("invalid Agent alias"));
                }
                validate_value(arguments, 0, &mut 0, false)?;
            }
        },
        ClientMessage::AgentStop { message, .. } => validate_target(&message.address)?,
        ClientMessage::AgentArchive { message, .. } => {
            validate_address(&message.workspace, "workspace")?;
            validate_node_name(&message.node_name)?;
        }
        ClientMessage::AgentDatabaseUpgrade { message, .. } => {
            validate_address(&message.workspace, "workspace")?;
            if !valid_request_id(&message.agent_id) {
                return Err(invalid("invalid Agent record id"));
            }
        }
        ClientMessage::AgentTurnStart { message, .. }
        | ClientMessage::AgentConfigGet { message, .. }
        | ClientMessage::AgentConfigRead { message, .. }
        | ClientMessage::AgentBlockSnapshots { message, .. }
        | ClientMessage::AgentTurnReq { message, .. }
        | ClientMessage::AgentTaskReq { message, .. }
        | ClientMessage::AgentUsageReq { message, .. }
        | ClientMessage::AgentUiReq { message, .. } => validate_target(&message.address)?,
        ClientMessage::AgentTurnFinish { message, .. }
        | ClientMessage::AgentTurnAbort { message, .. } => {
            validate_target(&message.address)?;
            if !valid_request_id(&message.turn) {
                return Err(invalid("invalid turn"));
            }
        }
        ClientMessage::AgentLogReq { message, .. } => {
            validate_target(&message.address)?;
            if message.before_sequence.is_some_and(|v| v > i64::MAX as u64)
                || message.after_sequence.is_some_and(|v| v > i64::MAX as u64)
                || message.limit == Some(0)
                || matches!((message.after_sequence,message.before_sequence),(Some(a),Some(b)) if a>=b)
            {
                return Err(invalid("invalid record range"));
            }
        }
        ClientMessage::ModelConfigUpdate { message, .. } => {
            if message.content.len() > 1024 * 1024 {
                return Err(invalid("model configuration exceeds budget"));
            }
        }
        ClientMessage::AgentEvaluate { message, .. } => {
            validate_target(&message.address)?;
            if message.expression.trim().is_empty()
                || message.expression.len() > 16 * 1024
                || message.expression.contains('\0')
            {
                return Err(invalid("invalid expression"));
            }
        }
        ClientMessage::AgentConfigSet { message, .. } => {
            validate_target(&message.address)?;
            validate_path(&message.path)?;
            validate_value(&message.value, 0, &mut 0, false)?;
        }
        ClientMessage::AgentConfigDelete { message, .. } => {
            validate_target(&message.address)?;
            validate_path(&message.path)?;
        }
        ClientMessage::AgentConfigUpdate { message, .. } => {
            validate_target(&message.address)?;
            if message.content.len() > 1024 * 1024 {
                return Err(invalid("agent configuration exceeds budget"));
            }
            if !valid_revision(&message.revision) {
                return Err(invalid("invalid agent configuration revision"));
            }
        }
        ClientMessage::AgentWrapperSet { message, .. } => {
            validate_target(&message.address)?;
            if message.alias.as_ref().is_some_and(|s| s.trim().is_empty()) {
                return Err(invalid("empty wrapper alias"));
            }
        }
        ClientMessage::AgentModelSet { message, .. } => {
            validate_target(&message.address)?;
            validate_value(&raw["message"]["parameters"], 0, &mut 0, false)?;
        }
        ClientMessage::AgentToolImport { message, .. } => {
            validate_target(&message.address)?;
            validate_identifier(&message.alias)?;
            let (scope, rest) = message
                .locator
                .strip_prefix("tool:")
                .and_then(|s| s.split_once('/'))
                .ok_or_else(|| invalid("invalid tool locator"))?;
            let (name, tag) = rest
                .split_once(':')
                .ok_or_else(|| invalid("invalid tool locator"))?;
            for part in [scope, name, tag] {
                validate_resource_part(part)?;
            }
        }
        ClientMessage::AgentBlockCreate { message, .. } => {
            validate_target(&message.address)?;
            validate_identifier(&message.block)?;
        }
        ClientMessage::AgentBlockRead { message, .. } => {
            validate_target(&message.address)?;
            validate_identifier(&message.block)?;
        }
        ClientMessage::AgentBlockSnapshot { message, .. } => validate_target(&message.address)?,
        ClientMessage::AgentBlockRestore { message, .. } => validate_target(&message.address)?,
        ClientMessage::AgentDriverSend { message, .. } => {
            validate_target(&message.address)?;
            validate_value(&message.value, 0, &mut 0, false)?;
        }
        ClientMessage::AgentBlockEdit { message, .. } => {
            validate_target(&message.address)?;
            validate_identifier(&message.block)?;
            if !valid_revision(&message.revision) || message.messages.len() > 1 {
                return Err(invalid("invalid block edit"));
            }
            validate_messages(&raw["message"]["messages"])?;
        }
        ClientMessage::AgentBlockSet { message, .. }
        | ClientMessage::AgentBlockAppend { message, .. } => {
            validate_target(&message.address)?;
            validate_identifier(&message.block)?;
            validate_messages(&raw["message"]["messages"])?;
        }
        ClientMessage::AgentMessageSend { message, .. } => {
            validate_target(&message.address)?;
            validate_messages(&raw["message"]["messages"])?;
            if message.messages.is_empty()
                || !message
                    .messages
                    .iter()
                    .all(|item| matches!(item, AgentMessageDto::User { .. }))
            {
                return Err(invalid("expected nonempty user messages"));
            }
        }
        ClientMessage::AgentToolCall { message, .. } => {
            validate_target(&message.address)?;
            if !matches!(
                message.messages.as_slice(),
                [AgentMessageDto::Assistant { .. }]
            ) {
                return Err(invalid("expected one assistant message"));
            }
            if message
                .turn
                .as_ref()
                .is_some_and(|turn| !valid_request_id(turn))
            {
                return Err(invalid("invalid turn"));
            }
            validate_messages(&raw["message"]["messages"])?;
        }
    }
    let routing = serde_json::json!({"id":message.id(),"type":raw["type"],"message":{"address":raw["message"]["address"].as_str()}});
    Ok((message, routing))
}

/// Build one atomic response from bounded batches, never exposing a partial frame.
#[derive(Default)]
pub struct MessageResultEncoder(Vec<u8>);
impl MessageResultEncoder {
    pub fn push(&mut self, row: Value) -> Result<(), ProtocolError> {
        let single = Value::Array(vec![row]);
        if !valid_message_result(&single)? {
            return Err(invalid("invalid operation result"));
        }
        if self.0.is_empty() {
            self.0.extend_from_slice(br#"{"data":["#);
        } else {
            self.0.push(b',');
        }
        serde_json::to_writer(&mut self.0, &single[0]).map_err(|_| invalid("invalid message"))
    }
    pub fn finish(
        mut self,
        kind: AgentOperationResultKind,
        id: &str,
    ) -> Result<String, ProtocolError> {
        if !matches!(
            kind,
            AgentOperationResultKind::Evaluate | AgentOperationResultKind::ToolCall
        ) || !valid_request_id(id)
        {
            return Err(invalid("invalid message result route"));
        }
        if self.0.is_empty() {
            self.0.extend_from_slice(br#"{"data":["#);
        }
        self.0.extend_from_slice(br#"],"id":"#);
        serde_json::to_writer(&mut self.0, id).map_err(|_| invalid("invalid response id"))?;
        self.0.extend_from_slice(br#","success":true,"type":"#);
        serde_json::to_writer(&mut self.0, &kind).map_err(|_| invalid("invalid result kind"))?;
        self.0.push(b'}');
        String::from_utf8(self.0).map_err(|_| invalid("invalid message encoding"))
    }
}

pub fn encode_server_message(message: &ServerMessage) -> Result<String, ProtocolError> {
    let failed = || ProtocolError::new("EncodeFailed", "response cannot be serialized");
    if let ServerMessage::AgentUiRes {
        address,
        ui: Some(ui),
        ..
    }
    | ServerMessage::AgentUiSync {
        address,
        ui: Some(ui),
        ..
    } = message
    {
        // A closing quote after a large base64 write can otherwise double the
        // output allocation. This hint is not a wire limit or validation step.
        let envelope = 256 + address.len() + message.id().map_or(0, str::len);
        let capacity = ui.files.iter().fold(envelope, |size, file| {
            size + 48 + file.path.len() + file.media_type.len() + file.data.len()
        });
        let mut bytes = Vec::with_capacity(capacity);
        serde_json::to_writer(&mut bytes, message).map_err(|_| failed())?;
        return String::from_utf8(bytes).map_err(|_| failed());
    }
    serde_json::to_string(message).map_err(|_| failed())
}

fn resource_type(value: &str) -> bool {
    matches!(value, "driver" | "tool" | "message" | "wrapper")
}
fn validate_resource_part(value: &str) -> Result<(), ProtocolError> {
    if value.is_empty()
        || matches!(value, "." | "..")
        || value
            .chars()
            .any(|c| c.is_control() || matches!(c, '/' | '\\' | ':'))
    {
        return Err(invalid("invalid resource path segment"));
    }
    Ok(())
}

fn validate_resource_path(value: &str) -> Result<(), ProtocolError> {
    validate_absolute_path(value)?;
    if std::path::Path::new(value).components().any(|v| {
        matches!(
            v,
            std::path::Component::ParentDir | std::path::Component::CurDir
        )
    }) {
        return Err(invalid("resource path contains traversal"));
    }
    Ok(())
}

fn logical_name(value: &str, maximum: usize) -> bool {
    !value.trim().is_empty()
        && value.len() <= maximum
        && !matches!(value, "." | "..")
        && !value
            .chars()
            .any(|character| character.is_control() || matches!(character, '/' | '\\' | ':'))
}

fn validate_path(path: &str) -> Result<(), ProtocolError> {
    if path.trim().is_empty() || path.len() > 4096 || path.chars().any(char::is_control) {
        Err(invalid("invalid filesystem path"))
    } else {
        Ok(())
    }
}

fn valid_revision(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

fn validate_target(address: &str) -> Result<(), ProtocolError> {
    validate_address(address, "agent")
}

fn validate_address(value: &str, _expected: &str) -> Result<(), ProtocolError> {
    if value.len() > 4096
        || !value.starts_with('/')
        || value.contains(['\\', ':'])
        || value.chars().any(char::is_control)
        || (value != "/"
            && value[1..]
                .split('/')
                .any(|part| part.is_empty() || matches!(part, "." | "..")))
    {
        return Err(invalid("invalid absolute node path"));
    }
    Ok(())
}

fn validate_node_name(value: &str) -> Result<(), ProtocolError> {
    if !logical_name(value, 512) || value.starts_with("~temporary-") {
        return Err(invalid("invalid ordinary Agent node name"));
    }
    Ok(())
}

fn validate_absolute_path(value: &str) -> Result<(), ProtocolError> {
    validate_path(value)?;
    if !std::path::Path::new(value).is_absolute() {
        return Err(invalid("filesystem path must be absolute"));
    }
    Ok(())
}

fn validate_identifier(name: &str) -> Result<(), ProtocolError> {
    let mut bytes = name.bytes();
    if !bytes
        .next()
        .is_some_and(|b| b.is_ascii_alphabetic() || b == b'_')
        || !bytes.all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
    {
        return Err(invalid("invalid identifier"));
    }
    Ok(())
}

fn standard_messages(value: &Value) -> bool {
    value.as_array().is_some_and(|items| {
        items.iter().all(|item| {
            matches!(
                item["type"].as_str(),
                Some("system" | "user" | "assistant" | "tool_call")
            )
        })
    })
}

fn validate_messages(value: &Value) -> Result<(), ProtocolError> {
    if !standard_messages(value) {
        return Err(invalid("expected standard messages"));
    }
    validate_value(value, 0, &mut 0, true)
}

fn validate_value(
    value: &Value,
    depth: usize,
    nodes: &mut usize,
    inspect_images: bool,
) -> Result<(), ProtocolError> {
    *nodes += 1;
    if depth > 64 || *nodes > 100_000 {
        return Err(invalid("argument structure exceeds limits"));
    }
    match value {
        Value::Array(values) => {
            for value in values {
                validate_value(value, depth + 1, nodes, inspect_images)?;
            }
        }
        Value::Object(values) => {
            if inspect_images && values.get("type").and_then(Value::as_str) == Some("compact") {
                return Err(invalid("compact message type has been removed"));
            }
            if inspect_images
                && values
                    .get("type")
                    .and_then(Value::as_str)
                    .is_some_and(|t| matches!(t, "system" | "user" | "assistant" | "tool_call"))
            {
                validate_agent_message_metadata(value)?;
                if values.contains_key("sequence")
                    || values.contains_key("replay")
                    || values.contains_key("images")
                    || values.contains_key("api_format")
                {
                    return Err(invalid("removed message field"));
                }
            }
            if inspect_images && values.contains_key("media_type") && values.contains_key("data") {
                validate_image(value)?;
            }
            if inspect_images && let Some(Value::Array(images)) = values.get("data") {
                if images.len() > 8 {
                    return Err(invalid("message has too many images"));
                }
                let mut decoded_total = 0usize;
                for image in images {
                    validate_image(image)?;
                    let data = image["data"].as_str().unwrap();
                    let padding = data.bytes().rev().take_while(|byte| *byte == b'=').count();
                    decoded_total += data.len() / 4 * 3 - padding;
                }
                if decoded_total > 20 * 1024 * 1024 {
                    return Err(invalid("message images exceed total size limit"));
                }
            }
            for (key, value) in values {
                validate_value(
                    value,
                    depth + 1,
                    nodes,
                    inspect_images && key != "tag" && key != "extension",
                )?;
            }
        }
        _ => (),
    }
    Ok(())
}

fn validate_image(value: &Value) -> Result<(), ProtocolError> {
    let media = value
        .get("media_type")
        .and_then(Value::as_str)
        .ok_or_else(|| invalid("invalid image media type"))?;
    let data = value
        .get("data")
        .and_then(Value::as_str)
        .ok_or_else(|| invalid("invalid image data"))?;
    if data.is_empty() || data.len() > (5_usize * 1024 * 1024).div_ceil(3) * 4 {
        return Err(invalid("image exceeds size limit or is empty"));
    }
    let bytes = STANDARD
        .decode(data)
        .map_err(|_| invalid("image must use canonical standard base64"))?;
    let valid = match media {
        "image/png" => bytes.starts_with(b"\x89PNG\r\n\x1a\n"),
        "image/jpeg" => bytes.starts_with(b"\xff\xd8\xff"),
        "image/gif" => bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a"),
        "image/webp" => bytes.len() >= 12 && &bytes[..4] == b"RIFF" && &bytes[8..12] == b"WEBP",
        _ => false,
    };
    if !valid || bytes.len() > 5 * 1024 * 1024 {
        return Err(invalid("image signature or size is invalid"));
    }
    Ok(())
}

pub(crate) fn validate_server_value(value: &Value) -> Result<(), ProtocolError> {
    let kind = value
        .get("type")
        .and_then(Value::as_str)
        .ok_or_else(|| invalid("missing response type"))?;
    let sync = matches!(
        kind,
        "model.config.sync"
            | "workspace.sync"
            | "agent.sync"
            | "agent.ui.sync"
            | "agent.turn.sync"
            | "agent.task.sync"
            | "agent.usage.sync"
            | "agent.driver.notify"
            | "agent.block.sync"
            | "agent.log.sync"
            | "agent.message.chunk.sync"
            | "agent.message.full.sync"
    );
    let operation = AgentOperationResultKind::deserialize(&value["type"]).ok();
    let known = sync
        || operation.is_some()
        || matches!(
            kind,
            "model.config.res"
                | "model.config.update.result"
                | "connection.register.result"
                | "resource.res"
                | "workspace.res"
                | "agent.start.result"
                | "agent.stop.result"
                | "agent.archive.result"
                | "agent.database.upgrade.result"
                | "agent.rename.result"
                | "workspace.create.result"
                | "workspace.update.result"
                | "workspace.rename.result"
                | "workspace.delete.result"
                | "agent.res"
                | "agent.ui.res"
                | "agent.turn.res"
                | "agent.turn.abort.result"
                | "agent.task.res"
                | "agent.usage.res"
                | "agent.log.res"
        );
    if !known {
        return Err(invalid("unknown response type"));
    }
    if sync {
        if value.get("id").is_some() {
            return Err(invalid("sync cannot carry request id"));
        }
    } else {
        if !value
            .get("id")
            .and_then(Value::as_str)
            .is_some_and(valid_request_id)
        {
            return Err(invalid("invalid response id"));
        }
        let success = value
            .get("success")
            .and_then(Value::as_bool)
            .ok_or_else(|| invalid("response success must be boolean"))?;
        let error = value.get("error");
        if success && error.is_some() || !success && error.is_none_or(|v| !v.is_object()) {
            return Err(invalid("success and error are mutually exclusive"));
        }
        let payload = match kind {
            "connection.register.result" => Some("client"),
            "model.config.res" => Some("content"),
            "resource.res" => Some("resources"),
            "workspace.res" => Some("workspaces"),
            "agent.res" => Some("agents"),
            "agent.ui.res" => Some("ui"),
            "agent.turn.res" => Some("state"),
            "agent.task.res" => Some("tasks"),
            "agent.log.res" => Some("records"),
            _ => None,
        };
        if let Some(key) = payload
            && (success && (value.get(key).is_none() || key != "ui" && value[key].is_null())
                || !success && value.get(key).is_some())
        {
            return Err(invalid("response payload does not match success"));
        }
        if !success && value.get("data").is_some() {
            return Err(invalid("failed command cannot contain data"));
        }
        if kind == "agent.log.res" {
            for key in ["next_before_sequence", "next_after_sequence"] {
                if success {
                    let cursor = value
                        .get(key)
                        .ok_or_else(|| invalid("successful page requires both cursors"))?;
                    if !cursor.is_null()
                        && !cursor
                            .as_u64()
                            .is_some_and(|n| n > 0 && n <= i64::MAX as u64)
                    {
                        return Err(invalid("invalid page cursor"));
                    }
                } else if value.get(key).is_some() {
                    return Err(invalid("failed page cannot contain cursors"));
                }
            }
        }
    }
    if matches!(kind, "agent.usage.res" | "agent.usage.sync") {
        if sync || value["success"] == true {
            let revision = value["revision"]
                .as_u64()
                .filter(|n| *n <= i64::MAX as u64)
                .ok_or_else(|| invalid("invalid usage revision"))?;
            let usage = value["usage"]
                .as_object()
                .ok_or_else(|| invalid("missing agent usage"))?;
            if revision == 0 && usage.values().any(|count| count.as_u64() != Some(0)) {
                return Err(invalid("zero revision requires empty usage"));
            }
        } else if value.get("revision").is_some() || value.get("usage").is_some() {
            return Err(invalid(
                "failed usage response cannot contain revision or usage",
            ));
        }
    }
    if kind == "resource.res" && value["success"] == true {
        let records = value["resources"]
            .as_array()
            .ok_or_else(|| invalid("resources must be an array"))?;
        let mut previous: Option<(&str, &str, &str, &str)> = None;
        for row in records {
            require_fields(
                row,
                &[
                    "address",
                    "type",
                    "scope",
                    "name",
                    "tag",
                    "path",
                    "tool_path",
                ],
            )?;
            let text = |key: &str| {
                row[key]
                    .as_str()
                    .ok_or_else(|| invalid("resource field must be string"))
            };
            let kind = text("type")?;
            if !resource_type(kind) {
                return Err(invalid("invalid resource type"));
            }
            for key in ["scope", "name", "tag"] {
                validate_resource_part(text(key)?)?;
            }
            let expected = format!(
                "{}:{}/{}:{}",
                kind,
                text("scope")?,
                text("name")?,
                text("tag")?
            );
            if text("address")? != expected {
                return Err(invalid("resource address and fields differ"));
            }
            let key = (kind, text("scope")?, text("name")?, text("tag")?);
            if previous.is_some_and(|previous| previous >= key) {
                return Err(invalid(
                    "resource list must be uniquely sorted by type/scope/name/tag",
                ));
            }
            previous = Some(key);
            let path = text("path")?;
            validate_resource_path(path)?;
            match (kind, row["tool_path"].as_str(), row["tool_path"].is_null()) {
                ("tool", Some(tool), _) if tool == path => {}
                ("driver", Some(tool), _) => {
                    validate_resource_path(tool)?;
                }
                ("driver" | "message" | "wrapper", None, true) => {}
                _ => return Err(invalid("invalid resource tool_path")),
            }
        }
    }
    if kind == "agent.ui.sync" {
        require_fields(value, &["ui", "error"])?;
        if !value["error"].is_null() && !value["ui"].is_null() {
            return Err(invalid("failed UI sync must have null ui"));
        }
    }
    if let Some(error) = value.get("error").filter(|v| !v.is_null()) {
        let code = error
            .get("code")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| invalid("missing error code"))?;
        if code.chars().any(char::is_control)
            || error
                .get("message")
                .and_then(Value::as_str)
                .is_none_or(|s| s.len() > 512)
        {
            return Err(invalid("invalid response error"));
        }
    }
    if (kind == "agent.usage.res" || value.get("success") != Some(&Value::Bool(false)))
        && let Some(address) = value.get("address").and_then(Value::as_str)
    {
        validate_address(address, "agent")?;
    }
    for (key, expected) in [("workspaces", "workspace"), ("agents", "agent")] {
        if let Some(items) = value.get(key).and_then(Value::as_array) {
            for item in items {
                if expected == "workspace" {
                    require_fields(
                        item,
                        &["address", "alias", "project_root", "status", "agents"],
                    )?;
                    validate_address(
                        item["address"]
                            .as_str()
                            .ok_or_else(|| invalid("missing workspace address"))?,
                        "workspace",
                    )?;
                    if !item["alias"].as_str().is_some_and(valid_request_id) {
                        return Err(invalid("invalid Workspace alias"));
                    }
                    validate_absolute_path(
                        item["project_root"]
                            .as_str()
                            .ok_or_else(|| invalid("missing project_root"))?,
                    )?;
                    if !matches!(
                        item["status"].as_str(),
                        Some("running" | "deleting" | "error")
                    ) {
                        return Err(invalid("invalid workspace status"));
                    }
                    let records = item["agents"]
                        .as_array()
                        .ok_or_else(|| invalid("missing Agent registrations"))?;
                    let mut ids = std::collections::BTreeSet::new();
                    let mut names = std::collections::BTreeSet::new();
                    for record in records {
                        require_fields(
                            record,
                            &[
                                "id",
                                "parent_node",
                                "node_name",
                                "alias",
                                "category",
                                "tool_path",
                                "tool_arguments",
                                "previous_node_name",
                                "previous_alias",
                                "database",
                            ],
                        )?;
                        let id = record["id"]
                            .as_str()
                            .filter(|v| valid_request_id(v))
                            .ok_or_else(|| invalid("invalid registered Agent id"))?;
                        if !ids.insert(id) {
                            return Err(invalid("duplicate Agent registration id"));
                        }
                        validate_address(
                            record["parent_node"]
                                .as_str()
                                .ok_or_else(|| invalid("missing parent node"))?,
                            "agent",
                        )?;
                        validate_absolute_path(
                            record["tool_path"]
                                .as_str()
                                .ok_or_else(|| invalid("missing Driver path"))?,
                        )?;
                        if !record["tool_arguments"].is_object() {
                            return Err(invalid("Driver arguments must be an object"));
                        }
                        match record["category"].as_str() {
                            Some("normal") => {
                                let name = record["node_name"]
                                    .as_str()
                                    .ok_or_else(|| invalid("normal Agent requires node_name"))?;
                                validate_node_name(name)?;
                                if !names.insert(name) {
                                    return Err(invalid("duplicate Agent node name"));
                                }
                            }
                            Some("temporary" | "archived") if record["node_name"].is_null() => {}
                            _ => {
                                return Err(invalid(
                                    "invalid Agent registration category or node_name",
                                ));
                            }
                        }
                        for key in ["alias", "previous_alias"] {
                            if !record[key].is_null()
                                && !record[key].as_str().is_some_and(valid_request_id)
                            {
                                return Err(invalid("invalid registered Agent alias"));
                            }
                        }
                        if let Some(name) = record["previous_node_name"].as_str() {
                            validate_node_name(name)?;
                        }
                    }
                } else {
                    require_fields(
                        item,
                        &[
                            "creator",
                            "sync_payload",
                            "wrappers",
                            "wrapper",
                            "model",
                            "error",
                        ],
                    )?;
                    validate_target(
                        item["address"]
                            .as_str()
                            .ok_or_else(|| invalid("missing agent address"))?,
                    )?;
                    validate_address(
                        item["workspace"]
                            .as_str()
                            .ok_or_else(|| invalid("missing workspace address"))?,
                        "workspace",
                    )?;
                    if !matches!(
                        item["status"].as_str(),
                        Some("starting" | "running" | "closing")
                    ) {
                        return Err(invalid("invalid active agent status"));
                    }
                    let creator = item["creator"]
                        .as_object()
                        .ok_or_else(|| invalid("Agent creator must be an object"))?;
                    validate_address(
                        creator
                            .get("address")
                            .and_then(Value::as_str)
                            .ok_or_else(|| invalid("creator address missing"))?,
                        "agent",
                    )?;
                    if !creator
                        .get("task_id")
                        .and_then(Value::as_str)
                        .is_some_and(valid_request_id)
                    {
                        return Err(invalid("invalid creator task id"));
                    }
                    if let Some(model) = item.get("model").filter(|value| !value.is_null()) {
                        require_fields(model, &["thinking", "reasoning_effort"])?;
                    }
                    if let Some(tools) = item.get("tools").and_then(Value::as_array) {
                        for tool in tools {
                            require_fields(tool, &["owner_task_id", "binding"])?;
                            let script_path = tool["script_path"]
                                .as_str()
                                .ok_or_else(|| invalid("tool script path missing"))?;
                            validate_absolute_path(script_path)?;
                            if std::path::Path::new(script_path)
                                .components()
                                .any(|part| matches!(part, std::path::Component::ParentDir))
                            {
                                return Err(invalid(
                                    "tool script path must identify an absolute resource entry",
                                ));
                            }
                            if !tool["input_schema"].is_object() {
                                return Err(invalid("tool input_schema must be an object"));
                            }
                        }
                    }
                }
            }
        }
    }
    if kind == "connection.register.result" && value["success"] == true {
        let client = &value["client"];
        if !client["name"]
            .as_str()
            .is_some_and(|name| logical_name(name, 512))
        {
            return Err(invalid("missing or invalid client name"));
        }
        if client["client_type"] != "webui" {
            return Err(invalid("client_type must be webui"));
        }
    }
    if kind == "agent.turn.sync" {
        require_fields(value, &["turn"])?;
    }
    if kind == "agent.turn.res" && value["success"] == true {
        require_fields(&value["state"], &["turn"])?;
    }
    if matches!(kind, "agent.task.res" | "agent.task.sync")
        && let Some(tasks) = value.get("tasks").and_then(Value::as_array)
    {
        for task in tasks {
            require_fields(task, &["error"])?;
        }
    }
    if matches!(kind, "agent.message.chunk.sync" | "agent.message.full.sync") {
        require_fields(value, &["tag"])?;
        if !value["tag"].is_null() && !value["tag"].is_object() {
            return Err(invalid("invalid generation tag"));
        }
    }
    if kind == "agent.message.full.sync" {
        require_fields(value, &["turn", "generation"])?;
        let message = &value["message"];
        if !value["generation"].as_str().is_some_and(valid_request_id)
            || (!value["turn"].is_null() && !value["turn"].as_str().is_some_and(valid_request_id))
            || message["type"] != "assistant"
            || message["tag"] != value["tag"]
        {
            return Err(invalid("invalid generated assistant message"));
        }
    }
    if kind == "model.config.sync" {
        require_fields(value, &["content", "error"])?;
        if value["content"].is_string() && !value["error"].is_null() {
            return Err(invalid(
                "model configuration content and read error are mutually exclusive",
            ));
        }
    }
    if let Some(operation) = operation
        && value["success"] == true
    {
        validate_operation_data(operation, &value["data"])?;
    }
    if kind == "agent.message.chunk.sync" {
        if !value
            .get("generation")
            .and_then(Value::as_str)
            .is_some_and(valid_request_id)
            || value
                .get("turn")
                .is_none_or(|turn| !turn.is_null() && !turn.as_str().is_some_and(valid_request_id))
            || !value
                .get("sequence")
                .and_then(Value::as_u64)
                .is_some_and(|n| n > 0)
        {
            return Err(invalid("invalid generation chunk"));
        }
        let content = value
            .get("content")
            .and_then(Value::as_str)
            .ok_or_else(|| invalid("missing cumulative content"))?;
        let reasoning = value
            .get("reasoning")
            .and_then(Value::as_str)
            .ok_or_else(|| invalid("missing cumulative reasoning"))?;
        if content.is_empty() && reasoning.is_empty() {
            return Err(invalid("empty cumulative text snapshot"));
        }
    }
    if let Some(records) = value.get("records").and_then(Value::as_array) {
        let mut previous = 0;
        for record in records {
            let sequence = record
                .get("sequence")
                .and_then(Value::as_u64)
                .filter(|v| *v > previous && *v <= i64::MAX as u64)
                .ok_or_else(|| invalid("records must have ascending positive sequences"))?;
            previous = sequence;
            if matches!(kind, "agent.log.res" | "agent.log.sync") {
                require_fields(
                    record,
                    &[
                        "details_json",
                        "context_json",
                        "origin",
                        "raw_error",
                        "traceback",
                    ],
                )?;
                if !matches!(
                    record["level"].as_str(),
                    Some("debug" | "info" | "warn" | "error")
                ) || !matches!(record["source"].as_str(), Some("driver" | "tool" | "host"))
                {
                    return Err(invalid("invalid agent log source or level"));
                }
            }
        }
        if kind == "agent.log.sync" && records.is_empty() {
            return Err(invalid("record sync requires new entries"));
        }
    }
    // Log details and server results do not share the client argument budget.
    if kind != "agent.driver.notify" && !kind.starts_with("agent.log.") && operation.is_none() {
        validate_internal_message_fields(value)?;
    }
    Ok(())
}
fn validate_agent_message_metadata(value: &Value) -> Result<(), ProtocolError> {
    let fields = value
        .as_object()
        .ok_or_else(|| invalid("message must be an object"))?;
    if fields.get("tag").is_some_and(|tag| !tag.is_object()) {
        return Err(invalid("message tag must be an object"));
    }
    if fields
        .get("extension")
        .is_some_and(|extension| !extension.is_object())
    {
        return Err(invalid("message extension must be an object"));
    }
    if fields.get("type").and_then(Value::as_str) == Some("assistant")
        && fields.get("stop_reason").is_some_and(|reason| {
            !matches!(
                reason.as_str(),
                Some("completed" | "tool_calls" | "length" | "content_filter")
            )
        })
    {
        return Err(invalid("invalid assistant stop reason"));
    }
    Ok(())
}
fn validate_operation_data(
    operation: AgentOperationResultKind,
    data: &Value,
) -> Result<(), ProtocolError> {
    use AgentOperationResultKind::*;
    let valid = match operation {
        TurnStart => data.as_str().is_some_and(valid_request_id),
        Evaluate | ToolCall => valid_message_result(data)?,
        BlockRead => {
            data.as_object().is_some_and(|fields| fields.len() == 2)
                && data["revision"].as_str().is_some_and(valid_revision)
                && valid_message_result(&data["messages"])?
        }
        ConfigGet => data.is_object(),
        ConfigRead => {
            data.as_object().is_some_and(|fields| fields.len() == 2)
                && data["content"].is_string()
                && data["revision"].as_str().is_some_and(valid_revision)
        }
        BlockSnapshots => data["timeline"].is_object() && data["snapshots"].is_array(),
        _ => data == true,
    };
    if !valid {
        return Err(invalid("invalid operation result"));
    }
    Ok(())
}

fn valid_message_result(value: &Value) -> Result<bool, ProtocolError> {
    validate_internal_message_fields(value)?;
    if !standard_messages(value) {
        return Ok(false);
    }
    // Metadata objects were checked above. Keep their opaque subtrees out of
    // serde's internally tagged enum buffer, and discard each DTO immediately.
    // Free text has no value constraint: retain the key and exact JSON type.
    let empty_text = Value::String(String::new());
    Ok(value.as_array().unwrap().iter().all(|item| {
        let fields = item
            .as_object()
            .unwrap()
            .iter()
            .filter(|(key, _)| !matches!(key.as_str(), "tag" | "extension"))
            .map(|(key, field)| match key.as_str() {
                key @ ("content" | "reasoning") if field.is_string() => (key, &empty_text),
                key => (key, field),
            });
        AgentMessageDto::deserialize(
            serde::de::value::MapDeserializer::<_, serde_json::Error>::new(fields),
        )
        .is_ok()
    }))
}

fn validate_internal_message_fields(value: &Value) -> Result<(), ProtocolError> {
    match value {
        Value::Array(items) => {
            for item in items {
                validate_internal_message_fields(item)?;
            }
        }
        Value::Object(fields) => {
            if fields.get("type").and_then(Value::as_str) == Some("compact") {
                return Err(invalid("compact message type has been removed"));
            }
            if fields
                .get("type")
                .and_then(Value::as_str)
                .is_some_and(|t| matches!(t, "system" | "user" | "assistant" | "tool_call"))
            {
                validate_agent_message_metadata(value)?;
                if fields.contains_key("sequence")
                    || fields.contains_key("replay")
                    || fields.contains_key("api_format")
                    || fields.contains_key("images")
                {
                    return Err(invalid("removed internal message field"));
                }
            }
            for (key, item) in fields {
                if !matches!(
                    key.as_str(),
                    "sync_payload"
                        | "tool_arguments"
                        | "input_schema"
                        | "binding"
                        | "tag"
                        | "extension"
                ) {
                    validate_internal_message_fields(item)?;
                }
            }
        }
        _ => {}
    }
    Ok(())
}

fn require_fields(value: &Value, keys: &[&str]) -> Result<(), ProtocolError> {
    for key in keys {
        if value.get(*key).is_none() {
            return Err(invalid("required nullable field is missing"));
        }
    }
    Ok(())
}

fn valid_ui_base64(mut data: &[u8]) -> bool {
    // Only the last quantum may be padded. Keep STANDARD's canonical tail checks.
    let mut decoded = [0; 3072];
    while data.len() > 4096 {
        let (chunk, rest) = data.split_at(4096);
        if STANDARD.decode_slice(chunk, &mut decoded) != Ok(decoded.len()) {
            return false;
        }
        data = rest;
    }
    STANDARD.decode_slice(data, &mut decoded).is_ok()
}

pub fn validate_ui_bundle(bundle: &AgentUiBundleDto) -> Result<(), ProtocolError> {
    let Some(hash) = bundle.revision.strip_prefix("sha256:") else {
        return Err(invalid("invalid UI revision"));
    };
    if hash.len() != 64
        || !hash
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        return Err(invalid("invalid UI revision"));
    }
    if bundle.entry != "index.html" || !bundle.files.iter().any(|file| file.path == bundle.entry) {
        return Err(invalid("missing UI entry"));
    }
    let mut previous: Option<&str> = None;
    for file in &bundle.files {
        if file.path.starts_with('/')
            || file.path.contains('\\')
            || file.path.chars().any(char::is_control)
            || file
                .path
                .split('/')
                .any(|p| p.is_empty() || matches!(p, "." | ".."))
            || previous.is_some_and(|old| old >= file.path.as_str())
        {
            return Err(invalid("UI paths must be unique sorted relative paths"));
        }
        if file.media_type.trim().is_empty()
            || file.media_type.chars().any(char::is_control)
            || !valid_ui_base64(file.data.as_bytes())
        {
            return Err(invalid("invalid UI file encoding or media type"));
        }
        previous = Some(&file.path);
    }
    Ok(())
}
