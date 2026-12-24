use super::*;
use margatroid_message::AgentMessage;
use rusqlite::{
    types::{FromSql, FromSqlResult, ValueRef},
    Row,
};
use serde_json::{Map, Value};
use std::collections::BTreeMap;

#[derive(Debug)]
pub(crate) struct MessageRow<P = String> {
    pub role: String,
    pub created_at_ms: Option<u64>,
    pub content: Option<String>,
    pub data: Option<String>,
    pub tool_call: Option<String>,
    pub payload: P,
}

fn encode(value: &impl serde::Serialize) -> Result<String, StorageError> {
    serde_json::to_string(value).map_err(write_err)
}
fn take_json(object: &mut Map<String, Value>, key: &str) -> Result<Option<String>, StorageError> {
    object.remove(key).as_ref().map(encode).transpose()
}

fn valid_stop_reason(reason: &str) -> bool {
    matches!(
        reason,
        "completed" | "tool_calls" | "length" | "content_filter"
    )
}

fn validate(message: &Value) -> Result<(), StorageError> {
    let object = message
        .as_object()
        .ok_or_else(|| err(K::InvalidRecord, "message must be an object"))?;
    if object.contains_key("replay") || object.contains_key("images") {
        return Err(err(
            K::InvalidRecord,
            "message contains unsupported protocol fields",
        ));
    }
    if object.get("tag").is_some_and(|value| !value.is_object()) {
        return Err(err(K::InvalidRecord, "message tag must be an object"));
    }
    if object
        .get("extension")
        .is_some_and(|value| !value.is_object())
    {
        return Err(err(K::InvalidRecord, "message extension must be an object"));
    }
    if object.contains_key("sequence") {
        return Err(err(
            K::InvalidRecord,
            "page messages cannot have a sequence",
        ));
    }
    let role = object
        .get("type")
        .and_then(Value::as_str)
        .ok_or_else(|| err(K::InvalidRecord, "message type is required"))?;
    match role {
        "system" | "user" | "tool_call" => {
            if !object.get("content").is_some_and(Value::is_string) {
                return Err(err(K::InvalidRecord, "message content must be text"));
            }
        }
        "assistant" => {
            if object
                .get("stop_reason")
                .is_some_and(|reason| !reason.as_str().is_some_and(valid_stop_reason))
            {
                return Err(err(K::InvalidRecord, "invalid assistant stop reason"));
            }
            for key in ["reasoning", "content"] {
                if let Some(value) = object.get(key) {
                    if !value.is_null() && !value.is_string() {
                        return Err(err(
                            K::InvalidRecord,
                            "assistant text must be string or null",
                        ));
                    }
                }
            }
        }
        _ => return Err(err(K::InvalidRecord, "unsupported message role")),
    }
    Ok(())
}

// Internally tagged serde enums buffer their fields. Keep opaque maps out of
// that buffer without changing field presence, order or invalid field types.
fn take_map(value: &mut Value, key: &str) -> Option<Map<String, Value>> {
    value.get_mut(key)?.as_object_mut().map(std::mem::take)
}

pub(crate) fn decode(mut value: Value) -> serde_json::Result<AgentMessage> {
    let maps = (
        take_map(&mut value, "tag"),
        take_map(&mut value, "extension"),
    );
    let mut message = serde_json::from_value(value)?;
    match &mut message {
        AgentMessage::System { tag, extension, .. }
        | AgentMessage::User { tag, extension, .. }
        | AgentMessage::Assistant { tag, extension, .. }
        | AgentMessage::ToolCall { tag, extension, .. } => (*tag, *extension) = maps,
    }
    Ok(message)
}

pub(crate) fn split(mut message: Value) -> Result<MessageRow, StorageError> {
    use serde::Deserialize;
    let tag = take_map(&mut message, "tag");
    let extension = take_map(&mut message, "extension");
    AgentMessage::deserialize(&message)
        .map_err(|e| err(K::InvalidRecord, e))?
        .validate_for_page()
        .map_err(|e| err(K::InvalidRecord, e))?;
    if let Some(map) = tag {
        message["tag"] = Value::Object(map);
    }
    if let Some(map) = extension {
        message["extension"] = Value::Object(map);
    }
    validate(&message)?;
    let Value::Object(mut object) = message else {
        unreachable!()
    };
    let Some(Value::String(role)) = object.remove("type") else {
        unreachable!()
    };
    let content = if role == "assistant" {
        let mut text = Map::new();
        for key in ["reasoning", "content"] {
            if let Some(value) = object.remove(key) {
                text.insert(key.into(), value);
            }
        }
        Some(encode(&Value::Object(text))?)
    } else {
        let Some(Value::String(text)) = object.remove("content") else {
            unreachable!()
        };
        Some(text)
    };
    let data = take_json(&mut object, "data")?;
    let tool_call = take_json(&mut object, "tool_calls")?;
    object.remove("created_at_ms");
    Ok(MessageRow {
        created_at_ms: None,
        role,
        content,
        data,
        tool_call,
        payload: encode(&Value::Object(object))?,
    })
}

// Match the sorted key order of serde_json::Value, including nested structs,
// but serialize the opaque maps directly from the shared message.
pub(crate) fn split_typed(message: &AgentMessage) -> Result<MessageRow, StorageError> {
    #[derive(serde::Serialize)]
    #[serde(untagged)]
    enum Field<'a> {
        Object(&'a Map<String, Value>),
        Text(&'a str),
        Other(Value),
    }
    // Borrow large base64 strings and tool arguments while emitting the same
    // sorted field order as the generic JSON path.
    #[derive(serde::Serialize)]
    struct Media<'a> {
        data: &'a str,
        media_type: &'a str,
    }
    #[derive(serde::Serialize)]
    struct Call<'a> {
        arguments: &'a str,
        id: &'a str,
        tool_name: &'a str,
    }
    let media_json = |data: &[margatroid_message::Media]| {
        encode(
            &data
                .iter()
                .map(|m| Media {
                    data: &m.data,
                    media_type: &m.media_type,
                })
                .collect::<Vec<_>>(),
        )
    };
    let mut payload = BTreeMap::new();
    let mut data = None;
    let mut tool_call = None;
    let (role, tag, extension, content) = match message {
        AgentMessage::System {
            tag,
            extension,
            content,
            ..
        } => ("system", tag, extension, content.clone()),
        AgentMessage::User {
            tag,
            extension,
            content,
            data: media,
            ..
        } => {
            data = Some(media_json(media)?);
            ("user", tag, extension, content.clone())
        }
        AgentMessage::ToolCall {
            tag,
            extension,
            tool_call_id,
            tool_name,
            content,
            data: media,
            failed,
            ..
        } => {
            payload.insert("tool_call_id", Field::Text(tool_call_id));
            payload.insert("tool_name", Field::Text(tool_name));
            payload.insert("failed", Field::Other(Value::Bool(*failed)));
            data = Some(media_json(media)?);
            ("tool_call", tag, extension, content.clone())
        }
        AgentMessage::Assistant {
            tag,
            extension,
            request_id,
            reasoning,
            content,
            tool_calls,
            usage,
            stop_reason,
            ..
        } => {
            if let Some(reason) = stop_reason {
                payload.insert("stop_reason", Field::Text(reason));
            }
            if let Some(id) = request_id {
                payload.insert("request_id", Field::Text(id));
            }
            if let Some(usage) = usage {
                payload.insert(
                    "usage",
                    Field::Other(serde_json::to_value(usage).map_err(write_err)?),
                );
            }
            let mut text = BTreeMap::new();
            if let Some(value) = reasoning {
                text.insert("reasoning", value);
            }
            if let Some(value) = content {
                text.insert("content", value);
            }
            tool_call = Some(encode(
                &tool_calls
                    .iter()
                    .map(|c| Call {
                        arguments: &c.arguments,
                        id: &c.id,
                        tool_name: &c.tool_name,
                    })
                    .collect::<Vec<_>>(),
            )?);
            ("assistant", tag, extension, encode(&text)?)
        }
    };
    if let Some(map) = tag {
        payload.insert("tag", Field::Object(map));
    }
    if let Some(map) = extension {
        payload.insert("extension", Field::Object(map));
    }
    Ok(MessageRow {
        created_at_ms: None,
        role: role.into(),
        content: Some(content),
        data,
        tool_call,
        payload: encode(&payload)?,
    })
}

// Parse directly from SQLite's borrowed text. Keep JSON errors separate from
// column type/UTF-8 errors so join still reports SchemaMismatch.
pub(crate) struct Payload(serde_json::Result<Map<String, Value>>);

impl FromSql for Payload {
    fn column_result(value: ValueRef<'_>) -> FromSqlResult<Self> {
        Ok(Self(serde_json::from_str(value.as_str()?)))
    }
}

pub(crate) fn from_row(row: &Row<'_>) -> rusqlite::Result<MessageRow<Payload>> {
    Ok(MessageRow {
        created_at_ms: row.get(5)?,
        role: row.get(0)?,
        content: row.get(1)?,
        data: row.get(2)?,
        tool_call: row.get(3)?,
        payload: row.get(4)?,
    })
}
pub(crate) fn join(row: MessageRow<Payload>) -> Result<Value, StorageError> {
    let mut object = row.payload.0.map_err(schema_err)?;
    let reserved = [
        "type",
        "sequence",
        "created_at_ms",
        "tool_calls",
        "data",
        "replay",
        "images",
        "content",
    ];
    let assistant = match row.role.as_str() {
        "system" | "user" | "tool_call" => false,
        "assistant" => true,
        _ => return Err(schema_err("invalid message role")),
    };
    if reserved.iter().any(|k| object.contains_key(*k))
        || (assistant && object.contains_key("reasoning"))
    {
        return Err(schema_err("duplicate message payload fields"));
    }
    let content = row
        .content
        .ok_or_else(|| schema_err("missing message content"))?;
    match row.role.as_str() {
        "system" | "user" | "tool_call" => {
            object.insert("content".into(), Value::String(content));
        }
        "assistant" => {
            let text: Map<String, Value> = serde_json::from_str(&content).map_err(schema_err)?;
            if text.keys().any(|k| k != "reasoning" && k != "content") {
                return Err(schema_err("invalid assistant content"));
            }
            object.extend(text);
        }
        _ => return Err(schema_err("invalid message role")),
    }
    if let Some(data) = row.data {
        object.insert(
            "data".into(),
            serde_json::from_str(&data).map_err(schema_err)?,
        );
    }
    if let Some(calls) = row.tool_call {
        object.insert(
            "tool_calls".into(),
            serde_json::from_str(&calls).map_err(schema_err)?,
        );
    }
    if let Some(time) = row.created_at_ms {
        object.insert("created_at_ms".into(), time.into());
    }
    object.insert("type".into(), Value::String(row.role));
    let value = Value::Object(object);
    validate(&value).map_err(schema_err)?;
    Ok(value)
}
