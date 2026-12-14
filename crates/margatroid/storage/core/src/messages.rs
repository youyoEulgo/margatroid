use super::*;
use rusqlite::Row;
use serde_json::{Map, Value};

pub(crate) const COLUMNS: &str = "sequence,role,content,data,tool_call,payload";

#[derive(Debug)]
pub(crate) struct MessageRow {
    pub sequence: Option<i64>,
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
    let sequence = match object.remove("sequence") {
        None | Some(Value::Null) => None,
        Some(v) => Some(
            v.as_u64()
                .filter(|v| *v > 0 && *v <= i64::MAX as u64)
                .ok_or_else(|| err(K::InvalidRecord, "invalid message history sequence"))?
                as i64,
        ),
    };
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
        "inject" => {
            let nested = object
                .remove("messages")
                .filter(Value::is_array)
                .ok_or_else(|| err(K::InvalidRecord, "inject messages must be an array"))?;
            for message in nested.as_array().unwrap() {
                if !matches!(
                    message.get("type").and_then(Value::as_str),
                    Some("system" | "user" | "assistant" | "tool_call")
                ) {
                    return Err(err(
                        K::InvalidRecord,
                        "inject accepts only system, user, assistant and tool_call messages",
                    ));
                }
                split(message)?;
            }
            Some(encode(&nested)?)
        }
        "tag" => {
            if !object.contains_key("tag")
                || object.keys().any(|key| key != "tag" && key != "extension")
            {
                return Err(err(
                    K::InvalidRecord,
                    "tag message requires only its tag object",
                ));
            }
            Some(String::new())
        }
        "error" => Some(
            object
                .remove("message")
                .and_then(|v| v.as_str().map(str::to_owned))
                .ok_or_else(|| err(K::InvalidRecord, "error message must be text"))?,
        ),
        _ => return Err(err(K::InvalidRecord, "unsupported message role")),
    };
    let data = take_json(&mut object, "data")?;
    let tool_call = take_json(&mut object, "tool_calls")?;
    Ok(MessageRow {
        sequence,
        role,
        content,
        data,
        tool_call,
        payload: encode(&Value::Object(object))?,
    })
}

pub(crate) fn from_row(row: &Row<'_>, offset: usize) -> rusqlite::Result<MessageRow> {
    Ok(MessageRow {
        sequence: row.get(offset)?,
        role: row.get(offset + 1)?,
        content: row.get(offset + 2)?,
        data: row.get(offset + 3)?,
        tool_call: row.get(offset + 4)?,
        payload: row.get(offset + 5)?,
    })
}
pub(crate) fn join(row: MessageRow, with_sequence: bool) -> Result<Value, StorageError> {
    let mut object: Map<String, Value> = serde_json::from_str(&row.payload).map_err(schema_err)?;
    let mut reserved = vec!["type", "sequence", "tool_calls", "data", "replay", "images"];
    match row.role.as_str() {
        "system" | "user" | "tool_call" => reserved.push("content"),
        "assistant" => reserved.extend(["content", "reasoning"]),
        "inject" => reserved.push("messages"),
        "tag" => (),
        "error" => reserved.push("message"),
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
        "inject" => {
            object.insert(
                "messages".into(),
                serde_json::from_str(&content).map_err(schema_err)?,
            );
        }
        "tag" => {
            if !content.is_empty() {
                return Err(schema_err("tag message content must be empty"));
            }
        }
        "error" => {
            object.insert("message".into(), Value::String(content));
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
    if with_sequence {
        if let Some(sequence) = row.sequence {
            object.insert("sequence".into(), Value::from(sequence));
        }
    }
    let value = Value::Object(object);
    split(&value).map_err(schema_err)?;
    Ok(value)
}

impl AgentTokenUsage {
    fn record_assistant(&mut self, sequence: u64, payload: &Value) {
        let Some(usage) = payload.get("usage").and_then(Value::as_object) else {
            return;
        };
        let tokens = |key: &str| usage.get(key).and_then(Value::as_u64);
        let input = tokens("input_tokens").unwrap_or_default();
        self.revision = sequence;
        self.inference_count += 1;
        self.input_tokens = self.input_tokens.saturating_add(input);
        self.output_tokens = self
            .output_tokens
            .saturating_add(tokens("output_tokens").unwrap_or_default());
        if let Some(hits) = tokens("cache_hit_tokens") {
            self.cache_hit_tokens = self.cache_hit_tokens.saturating_add(hits);
            self.cache_reported_input_tokens =
                self.cache_reported_input_tokens.saturating_add(input);
        }
    }
}

pub(crate) fn load_usage(db: &Connection) -> Result<AgentTokenUsage, StorageError> {
    let mut query = db
        .prepare(
            "SELECT sequence,payload FROM agent_messages WHERE role='assistant' ORDER BY sequence",
        )
        .map_err(read_err)?;
    let mut rows = query.query([]).map_err(read_err)?;
    let mut usage = AgentTokenUsage::default();
    while let Some(row) = rows.next().map_err(read_err)? {
        let payload: String = row.get(1).map_err(read_err)?;
        usage.record_assistant(
            row.get(0).map_err(read_err)?,
            &serde_json::from_str(&payload).map_err(schema_err)?,
        );
    }
    Ok(usage)
}

pub(crate) fn next_sequence(db: &Connection) -> Result<i64, StorageError> {
    let last:i64=db.query_row("SELECT max(sequence) FROM (SELECT coalesce(max(sequence),0) AS sequence FROM agent_messages UNION ALL SELECT coalesce(max(sequence),0) FROM mcl_records)",[],|r|r.get(0)).map_err(read_err)?;
    last.checked_add(1)
        .ok_or_else(|| err(K::InvalidRecord, "history sequence exhausted"))
}
pub(crate) fn append(
    db: &Connection,
    message: &Value,
    turn: Option<&str>,
    timestamp: i64,
    usage: &mut AgentTokenUsage,
) -> Result<Value, StorageError> {
    let mut row = split(message)?;
    let sequence = next_sequence(db)?;
    row.sequence = Some(sequence);
    db.execute("INSERT INTO agent_messages(sequence,turn,role,content,data,tool_call,payload,created_at_ms) VALUES(?1,?2,?3,?4,?5,?6,?7,?8)",params![row.sequence,turn,row.role,row.content,row.data,row.tool_call,row.payload,timestamp]).map_err(write_err)?;
    if row.role == "assistant" {
        usage.record_assistant(sequence as u64, message);
    }
    join(row, true)
}

pub fn append_message_history(
    storage: &AgentStorage,
    messages: &[Value],
    turn: Option<&str>,
) -> Result<Vec<Value>, StorageError> {
    let state = &storage.database.shared;
    let guard = state
        .connection
        .lock()
        .map_err(|_| err(K::Closed, "database lock poisoned"))?;
    let db = open_connection(state, &guard)?;
    let timestamp: i64 = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(write_err)?
        .as_millis()
        .try_into()
        .map_err(write_err)?;
    db.execute_batch("BEGIN IMMEDIATE").map_err(write_err)?;
    let mut usage = token_usage(storage);
    let result: Result<Vec<Value>, StorageError> = messages
        .iter()
        .map(|m| append(db, m, turn, timestamp, &mut usage))
        .collect();
    let result = result.and_then(|value| Ok((value, pages::record_watermarks(db)?)));
    let (value, committed) = finish_transaction(db, &state.retired, result)?;
    publish_usage(state, usage);
    publish_record_changes(state, committed);
    Ok(value)
}
