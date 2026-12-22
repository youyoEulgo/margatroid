use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Clone, Debug)]
pub enum MclSource {
    Entity {
        entity: core_plugin::Entity,
        address: String,
        instance: Option<String>,
    },
    External {
        identity: String,
        cancel: tokio_util::sync::CancellationToken,
    },
}
impl MclSource {
    pub fn audit_identity(&self) -> &str {
        match self {
            Self::Entity { address, .. } => address,
            Self::External { identity, .. } => identity,
        }
    }
    pub fn instance(&self) -> Option<&str> {
        match self {
            Self::Entity { instance, .. } => instance.as_deref(),
            Self::External { .. } => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MclInstruction {
    pub text: String,
    pub arguments: Vec<Value>,
}
#[derive(Clone, Debug, PartialEq)]
pub enum MclOperation {
    Import {
        kind: ImportKind,
        locator: String,
        alias: String,
    },
    Create {
        name: String,
        fields: Vec<String>,
        temporary: bool,
    },
    Get(MessageExpression),
    Inject {
        source: MessageParameter,
        target: Selector,
    },
    Config(ConfigOperation),
    Effect {
        name: String,
        arguments: Vec<EffectParameter>,
    },
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ImportKind {
    Message,
    Tool,
    Sandbox,
}
#[derive(Clone, Debug, PartialEq)]
pub enum ConfigOperation {
    Get,
    Set { path: String, value: toml::Value },
    Delete { path: String },
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Selector {
    pub block: String,
    pub field: String,
    pub range: Selection,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Selection {
    All,
    Index(i64),
    Range(i64, i64),
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MessageExpression {
    pub sources: Vec<MessageSource>,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MessageSource {
    PromptAlias(String),
    Selector(Selector),
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MessageParameter {
    Expression(MessageExpression),
    Manual(usize),
    Empty,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EffectParameter {
    ToolCalls(MessageExpression),
    Expression(MessageExpression),
    Manual(usize),
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum MclValue {
    Unit,
    Turn(String),
    Array(MessageArray),
    Config(toml::Table),
    BlockSnapshots(Value),
    Inference {
        message: Value,
        stop_reason: String,
    },
    Import {
        kind: ImportKind,
        alias: String,
    },
    /// A recoverable MCL failure represented as an AgentMessage of type `error`.
    Error(Value),
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum MessageArray {
    Message(Vec<Value>),
}
