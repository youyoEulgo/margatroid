use std::sync::Arc;

use serde::{Deserialize, Deserializer, Serialize};
use serde_json::{Map, Value};

#[path = "../../inline_media.rs"]
pub mod media;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Media {
    pub media_type: String,
    pub data: String,
}

pub fn validate_media(data: &[Media]) -> Result<(), &'static str> {
    if data.len() > media::MAX_MEDIA_PER_MESSAGE {
        return Err("too many media attachments");
    }
    let mut total = 0;
    for part in data {
        total += media::validate_item(&part.media_type, &part.data)?;
        if total > media::MAX_MESSAGE_MEDIA_BYTES {
            return Err("message media exceed 20 MiB decoded");
        }
    }
    Ok(())
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ToolCall {
    pub id: String,
    pub tool_name: String,
    pub arguments: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TokenUsage {
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cache_hit_tokens: Option<u64>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum AgentMessage {
    System {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        created_at_ms: Option<u64>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "object"
        )]
        tag: Option<Map<String, Value>>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "object"
        )]
        extension: Option<Map<String, Value>>,
        content: String,
    },
    User {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        created_at_ms: Option<u64>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "object"
        )]
        tag: Option<Map<String, Value>>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "object"
        )]
        extension: Option<Map<String, Value>>,
        content: String,
        #[serde(default)]
        data: Vec<Media>,
    },
    Assistant {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        created_at_ms: Option<u64>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "object"
        )]
        tag: Option<Map<String, Value>>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "object"
        )]
        extension: Option<Map<String, Value>>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reasoning: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        content: Option<String>,
        #[serde(default)]
        tool_calls: Vec<ToolCall>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        usage: Option<TokenUsage>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "assistant_stop_reason"
        )]
        stop_reason: Option<String>,
    },
    ToolCall {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        created_at_ms: Option<u64>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "object"
        )]
        tag: Option<Map<String, Value>>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "object"
        )]
        extension: Option<Map<String, Value>>,
        tool_call_id: String,
        tool_name: String,
        content: String,
        #[serde(default)]
        data: Vec<Media>,
        failed: bool,
    },
}

fn object<'de, D: Deserializer<'de>>(d: D) -> Result<Option<Map<String, Value>>, D::Error> {
    Map::deserialize(d).map(Some)
}

fn assistant_stop_reason<'de, D: Deserializer<'de>>(d: D) -> Result<Option<String>, D::Error> {
    let reason = String::deserialize(d)?;
    match reason.as_str() {
        "completed" | "tool_calls" | "length" | "content_filter" => Ok(Some(reason)),
        _ => Err(serde::de::Error::custom("invalid assistant stop reason")),
    }
}

/// The resolver is supplied by the host. No database or routing handle is serialized.
pub trait PageSource<T>: std::any::Any + Send + Sync {
    fn load(&self, indices: &[usize]) -> Result<Vec<T>, String>;
}

#[derive(Clone)]
pub enum Entry<T> {
    Inline(T),
    Stored(Arc<dyn PageSource<T>>, usize),
}

impl<T: PartialEq> PartialEq for Entry<T> {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Inline(a), Self::Inline(b)) => a == b,
            (Self::Stored(a, i), Self::Stored(b, j)) => Arc::ptr_eq(a, b) && i == j,
            _ => false,
        }
    }
}
impl<T: std::fmt::Debug> std::fmt::Debug for Entry<T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Inline(v) => v.fmt(f),
            Self::Stored(_, i) => f.debug_tuple("Stored").field(i).finish(),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
enum Repr<T> {
    Values(Arc<[T]>),
    Pointers(Arc<[Entry<T>]>),
}

#[derive(Clone, Debug, PartialEq)]
pub struct MessageSequence<T = Arc<AgentMessage>>(Repr<T>);

impl<T: Serialize> Serialize for MessageSequence<T> {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match &self.0 {
            Repr::Values(values) => values.serialize(serializer),
            Repr::Pointers(_) => Err(serde::ser::Error::custom(
                "materialize before serialization",
            )),
        }
    }
}
impl<'de, T: Deserialize<'de>> Deserialize<'de> for MessageSequence<T> {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        Vec::<T>::deserialize(d).map(|v| Self(Repr::Values(v.into())))
    }
}

impl AgentMessage {
    /// Move opaque fields rather than serializing each nested JSON value again.
    pub fn into_json(mut self) -> Result<Value, String> {
        let (tag, extension) = match &mut self {
            Self::System { tag, extension, .. }
            | Self::User { tag, extension, .. }
            | Self::Assistant { tag, extension, .. }
            | Self::ToolCall { tag, extension, .. } => (tag.take(), extension.take()),
        };
        let mut value = serde_json::to_value(self).map_err(|e| e.to_string())?;
        if let Some(tag) = tag {
            value["tag"] = Value::Object(tag);
        }
        if let Some(extension) = extension {
            value["extension"] = Value::Object(extension);
        }
        Ok(value)
    }
}

impl MessageSequence {
    pub fn export_json(&self) -> Result<Value, String> {
        self.try_map_loaded(
            |row| Arc::unwrap_or_clone(row).into_json(),
            std::convert::identity,
        )
        .map(Value::Array)
    }
    /// Check all batches, including those after the first hit, to preserve load
    /// failures and the cumulative size budget.
    pub fn try_any(&self, predicate: fn(&AgentMessage) -> bool) -> Result<bool, String> {
        let mut matched = false;
        self.try_map_loaded(
            |item| {
                matched |= predicate(&item);
                Ok(())
            },
            std::convert::identity,
        )?;
        Ok(matched)
    }

    pub fn new(items: Vec<AgentMessage>) -> Self {
        Self(Repr::Values(items.into_iter().map(Arc::new).collect()))
    }

    pub fn has_tool_calls(&self) -> bool {
        self.items().iter().any(|item| item.has_tool_calls())
    }
    pub fn has_reasoning(&self) -> bool {
        self.items().iter().any(|item| item.has_reasoning())
    }
    pub fn has_data(&self) -> bool {
        self.items().iter().any(|item| item.has_data())
    }
}
impl AgentMessage {
    pub fn created_at_ms(&self) -> Option<u64> {
        match self {
            Self::System { created_at_ms, .. }
            | Self::User { created_at_ms, .. }
            | Self::Assistant { created_at_ms, .. }
            | Self::ToolCall { created_at_ms, .. } => *created_at_ms,
        }
    }

    /// Page admission is stricter than decoding transient model or tool inputs.
    pub fn validate_for_page(&self) -> Result<(), &'static str> {
        match self {
            Self::Assistant {
                content,
                tool_calls,
                stop_reason,
                ..
            } => {
                if tool_calls.is_empty() && content.as_deref().is_none_or(|s| s.trim().is_empty()) {
                    return Err("assistant page requires content or tool calls");
                }
                match stop_reason.as_deref() {
                    Some("tool_calls") if tool_calls.is_empty() => {
                        return Err("tool_calls stop reason requires calls")
                    }
                    None | Some("completed" | "tool_calls" | "length" | "content_filter") => (),
                    _ => return Err("invalid assistant stop reason"),
                }
                if tool_calls.len() > 256 {
                    return Err("too many assistant tool calls");
                }
                let mut ids = std::collections::BTreeSet::new();
                for call in tool_calls {
                    if call.id.trim().is_empty()
                        || call.id.len() > 256
                        || call.tool_name.trim().is_empty()
                        || call.tool_name.len() > 64
                        || !ids.insert(&call.id)
                    {
                        return Err("invalid tool call id or name, or duplicate id");
                    }
                    if !serde_json::from_str::<Value>(&call.arguments).is_ok_and(|v| v.is_object())
                    {
                        return Err("tool call arguments must encode a JSON object");
                    }
                }
            }
            Self::ToolCall {
                tool_call_id,
                tool_name,
                ..
            } if tool_call_id.trim().is_empty() || tool_name.trim().is_empty() => {
                return Err("tool result requires call id and tool name");
            }
            _ => (),
        }
        Ok(())
    }

    pub fn has_tool_calls(&self) -> bool {
        matches!(self,Self::Assistant{tool_calls,..} if !tool_calls.is_empty())
    }
    pub fn has_reasoning(&self) -> bool {
        matches!(self,Self::Assistant{reasoning:Some(text),..} if !text.is_empty())
    }
    pub fn has_data(&self) -> bool {
        matches!(self,Self::User{data,..}|Self::ToolCall{data,..} if !data.is_empty())
    }
}

impl<T: Clone> MessageSequence<T> {
    pub fn from_items(items: Vec<T>) -> Self {
        Self(Repr::Values(items.into()))
    }
    pub fn deferred(source: Arc<dyn PageSource<T>>, len: usize) -> Self {
        if len == 0 {
            return Self::from_items(Vec::new());
        }
        Self(Repr::Pointers(
            (0..len).map(|i| Entry::Stored(source.clone(), i)).collect(),
        ))
    }
    pub fn len(&self) -> usize {
        match &self.0 {
            Repr::Values(v) => v.len(),
            Repr::Pointers(v) => v.len(),
        }
    }
    pub fn empty(&self) -> bool {
        self.len() == 0
    }
    pub fn is_materialized(&self) -> bool {
        matches!(self.0, Repr::Values(_))
    }
    /// Borrow the contents of a materialized sequence. Never performs implicit I/O.
    pub fn items(&self) -> &[T] {
        match &self.0 {
            Repr::Values(v) => v,
            Repr::Pointers(_) => panic!("materialize before accessing message bodies"),
        }
    }
    pub fn entries(&self) -> impl Iterator<Item = Entry<T>> + '_ {
        (0..self.len()).map(|i| match &self.0 {
            Repr::Values(v) => Entry::Inline(v[i].clone()),
            Repr::Pointers(v) => v[i].clone(),
        })
    }
    pub fn materialize(&self) -> Result<Self, String>
    where
        T: Serialize + 'static,
    {
        if let Repr::Values(items) = &self.0 {
            serde_json::to_writer(&mut Budget(64 * 1024 * 1024), items)
                .map_err(|e| e.to_string())?;
            return Ok(self.clone());
        }
        self.try_map_loaded(Ok, std::convert::identity)
            .map(Self::from_items)
    }

    /// Project bounded groups directly into the consumer's representation. Charge
    /// the original encoded size, before projection can shrink or discard fields.
    pub fn try_map_loaded<U, E>(
        &self,
        mut project: impl FnMut(T) -> Result<U, E>,
        load_error: impl Fn(String) -> E,
    ) -> Result<Vec<U>, E>
    where
        T: Serialize + 'static,
    {
        const BATCH: usize = 16;
        let mut budget = Budget(64 * 1024 * 1024);
        let mut values = Vec::with_capacity(self.len());
        let mut charge = |v: &[T], continued: bool| {
            // Adjacent batches from one source share the outer JSON array;
            // two adjacent brackets are replaced by one comma.
            if continued {
                budget.0 += 1;
            }
            serde_json::to_writer(&mut budget, v).map_err(|e| load_error(e.to_string()))
        };
        let Repr::Pointers(entries) = &self.0 else {
            charge(self.items(), false)?;
            return self.items().iter().cloned().map(project).collect();
        };
        let mut rest = entries.as_ref();
        while let Some(first) = rest.first() {
            match first {
                Entry::Inline(v) => {
                    charge(std::slice::from_ref(v), false)?;
                    values.push(project(v.clone())?);
                    rest = &rest[1..];
                }
                Entry::Stored(source, _) => {
                    let mut continued = false;
                    loop {
                        let indices: Vec<_> = rest
                            .iter()
                            .take(BATCH)
                            .map_while(|entry| match entry {
                                Entry::Stored(other, id) if Arc::ptr_eq(source, other) => Some(*id),
                                _ => None,
                            })
                            .collect();
                        if indices.is_empty() {
                            break;
                        }
                        let batch = source.load(&indices).map_err(&load_error)?;
                        if batch.len() != indices.len() {
                            return Err(load_error("page batch length mismatch".into()));
                        }
                        charge(&batch, continued)?;
                        for item in batch {
                            values.push(project(item)?);
                        }
                        rest = &rest[indices.len()..];
                        continued = true;
                    }
                }
            }
        }
        Ok(values)
    }
    /// Flatten a validated selection in one pass, preserving page identities.
    pub fn join(mut chunks: Vec<Self>) -> Self {
        if chunks.len() == 1 {
            return chunks.pop().unwrap();
        }
        if chunks.iter().all(Self::is_materialized) {
            return Self::from_items(
                chunks
                    .iter()
                    .flat_map(|seq| seq.items().iter().cloned())
                    .collect(),
            );
        }
        Self(Repr::Pointers(
            chunks.iter().flat_map(Self::entries).collect(),
        ))
    }
    pub fn concat(&self, other: &Self) -> Self {
        match (&self.0, &other.0) {
            (Repr::Values(a), Repr::Values(b)) => {
                Self(Repr::Values(a.iter().chain(b.iter()).cloned().collect()))
            }
            _ => Self(Repr::Pointers(
                self.entries().chain(other.entries()).collect(),
            )),
        }
    }

    fn offset(&self, i: i64) -> i128 {
        if i < 0 {
            self.len() as i128 + i128::from(i)
        } else {
            i128::from(i)
        }
    }

    pub fn index(&self, i: i64) -> Option<Self> {
        let index = usize::try_from(self.offset(i)).ok()?;
        (index < self.len()).then(|| self.subsequence(index, index + 1))
    }

    pub fn slice(&self, start: Option<i64>, end: Option<i64>) -> Self {
        let bound = |i| self.offset(i).clamp(0, self.len() as i128) as usize;
        let start = start.map_or(0, bound);
        let end = end.map_or(self.len(), bound);
        self.subsequence(start, end.max(start))
    }
    fn subsequence(&self, start: usize, end: usize) -> Self {
        match &self.0 {
            Repr::Values(v) => Self(Repr::Values(Arc::from(&v[start..end]))),
            Repr::Pointers(v) => Self(Repr::Pointers(Arc::from(&v[start..end]))),
        }
    }
}

struct Budget(usize);
impl std::io::Write for Budget {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0 = self
            .0
            .checked_sub(buf.len())
            .ok_or_else(|| std::io::Error::other("message materialization exceeds 64 MiB"))?;
        Ok(buf.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}
