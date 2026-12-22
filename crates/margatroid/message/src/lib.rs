use std::sync::Arc;

use serde::{Deserialize, Deserializer, Serialize};
use serde_json::{Map, Value};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Media {
    pub media_type: String,
    pub data: String,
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
        sequence: Option<u64>,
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
        sequence: Option<u64>,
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
        sequence: Option<u64>,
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
        sequence: Option<u64>,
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

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Message(Arc<[Arc<AgentMessage>]>);

impl Message {
    pub fn new(items: Vec<AgentMessage>) -> Self {
        Self(items.into_iter().map(Arc::new).collect())
    }

    pub fn len(&self) -> usize {
        self.0.len()
    }

    pub fn empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn items(&self) -> &[Arc<AgentMessage>] {
        &self.0
    }

    pub fn concat(&self, other: &Self) -> Self {
        Self(self.0.iter().chain(other.0.iter()).cloned().collect())
    }

    fn offset(&self, i: i64) -> i128 {
        if i < 0 {
            self.len() as i128 + i128::from(i)
        } else {
            i128::from(i)
        }
    }

    pub fn index(&self, i: i64) -> Option<Self> {
        let item = self.0.get(usize::try_from(self.offset(i)).ok()?)?;
        Some(Self(Arc::from([Arc::clone(item)])))
    }

    pub fn slice(&self, start: Option<i64>, end: Option<i64>) -> Self {
        let bound = |i| self.offset(i).clamp(0, self.len() as i128) as usize;
        let start = start.map_or(0, bound);
        let end = end.map_or(self.len(), bound);
        Self(Arc::from(&self.0[start..end.max(start)]))
    }

    pub fn has_tool_calls(&self) -> bool {
        self.0.iter().any(|item| {
            matches!(item.as_ref(), AgentMessage::Assistant { tool_calls, .. } if !tool_calls.is_empty())
        })
    }

    pub fn has_reasoning(&self) -> bool {
        self.0.iter().any(|item| {
            matches!(item.as_ref(), AgentMessage::Assistant { reasoning: Some(text), .. } if !text.is_empty())
        })
    }

    pub fn has_data(&self) -> bool {
        self.0.iter().any(|item| {
            matches!(item.as_ref(), AgentMessage::User { data, .. } | AgentMessage::ToolCall { data, .. } if !data.is_empty())
        })
    }
}
