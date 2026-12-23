use super::*;
use rusqlite::Row;
use serde_json::{Map, Value};

#[derive(Debug)]
pub(crate) struct MessageRow {
    pub role: String,
    pub content: Option<String>,
    pub data: Option<String>,
    pub tool_call: Option<String>,
    pub payload: String,
}

fn encode(value: &Value) -> Result<String, StorageError> {
    serde_json::to_string(value).map_err(write_err)
}
fn take_json(object: &mut Map<String, Value>, key: &str) -> Result<Option<String>, StorageError> {
    object.remove(key).as_ref().map(encode).transpose()
}

pub(crate) fn split(message: &Value) -> Result<MessageRow, StorageError> {
    let mut object = message
        .as_object()
        .cloned()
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
        .remove("type")
        .and_then(|v| v.as_str().map(str::to_owned))
        .ok_or_else(|| err(K::InvalidRecord, "message type is required"))?;
    let content = match role.as_str() {
        "system" | "user" | "tool_call" => Some(
            object
                .remove("content")
                .and_then(|v| v.as_str().map(str::to_owned))
                .ok_or_else(|| err(K::InvalidRecord, "message content must be text"))?,
        ),
        "assistant" => {
            if object.get("stop_reason").is_some_and(|reason| {
                !matches!(
                    reason.as_str(),
                    Some("completed" | "tool_calls" | "length" | "content_filter")
                )
            }) {
                return Err(err(K::InvalidRecord, "invalid assistant stop reason"));
            }
            let mut text = Map::new();
            for key in ["reasoning", "content"] {
                if let Some(value) = object.remove(key) {
                    if !value.is_null() && !value.is_string() {
                        return Err(err(
                            K::InvalidRecord,
                            "assistant text must be string or null",
                        ));
                    }
                    text.insert(key.into(), value);
                }
            }
            Some(encode(&Value::Object(text))?)
        }
        _ => return Err(err(K::InvalidRecord, "unsupported message role")),
    };
    let data = take_json(&mut object, "data")?;
    let tool_call = take_json(&mut object, "tool_calls")?;
    Ok(MessageRow {
        role,
        content,
        data,
        tool_call,
        payload: encode(&Value::Object(object))?,
    })
}

pub(crate) fn from_row(row: &Row<'_>) -> rusqlite::Result<MessageRow> {
    Ok(MessageRow {
        role: row.get(0)?,
        content: row.get(1)?,
        data: row.get(2)?,
        tool_call: row.get(3)?,
        payload: row.get(4)?,
    })
}
pub(crate) fn join(row: MessageRow) -> Result<Value, StorageError> {
    let mut object: Map<String, Value> = serde_json::from_str(&row.payload).map_err(schema_err)?;
    let mut reserved = vec!["type", "sequence", "tool_calls", "data", "replay", "images"];
    match row.role.as_str() {
        "system" | "user" | "tool_call" => reserved.push("content"),
        "assistant" => reserved.extend(["content", "reasoning"]),
        _ => return Err(schema_err("invalid message role")),
    }
    if reserved.iter().any(|k| object.contains_key(*k)) {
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
    object.insert("type".into(), Value::String(row.role));
    let value = Value::Object(object);
    split(&value).map_err(schema_err)?;
    Ok(value)
}
