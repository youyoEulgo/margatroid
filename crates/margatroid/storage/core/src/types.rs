use rusqlite::Connection;
use serde::{Deserialize, Serialize};
use std::sync::{atomic::AtomicBool, Arc, Mutex};

#[derive(Clone)]
pub struct StorageDatabase {
    pub(crate) shared: Arc<DatabaseState>,
}
pub(crate) struct DatabaseState {
    pub(crate) connection: Mutex<Option<Connection>>,
    pub(crate) retired: AtomicBool,
    pub(crate) closing: AtomicBool,
    pub(crate) record_changes: tokio::sync::watch::Sender<RecordWatermarks>,
    pub(crate) usage: tokio::sync::watch::Sender<AgentTokenUsage>,
    pub(crate) block_root: std::path::PathBuf,
    pub(crate) temporary:
        Mutex<std::collections::BTreeMap<(String, String), crate::blocks::MemoryBlock>>,
}

/// Cumulative usage from committed assistant history, independent of Block contents.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub struct AgentTokenUsage {
    /// Last assistant history sequence with usage, or zero.
    pub revision: u64,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cache_hit_tokens: u64,
    /// Inputs for which cache hits were reported, including explicit zero hits.
    pub cache_reported_input_tokens: u64,
    pub inference_count: u64,
}

/// Persistent Agent cache identity and opaque serialized provider session envelope.
/// Only the inference plugin interprets the extension; the Agent owns current state.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentSessionState {
    pub identity: String,
    pub extension: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AgentLogLevel {
    Debug,
    Info,
    Warn,
    Error,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AgentLogSource {
    Driver,
    Tool,
    Host,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AgentLogRecord {
    pub created_at_ms: Option<u64>,
    pub level: AgentLogLevel,
    pub source: AgentLogSource,
    pub stage: String,
    pub message: String,
    pub details_json: Option<serde_json::Value>,
    pub context_json: Option<serde_json::Value>,
    pub origin: Option<String>,
    pub raw_error: Option<String>,
    pub traceback: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct StoredAgentLog {
    pub sequence: u64,
    pub record: AgentLogRecord,
}

#[derive(Clone, Debug, PartialEq)]
pub enum StorageOperation {
    CreateBlock {
        name: String,
        instance: Option<String>,
    },
    ReadMessages {
        selectors: Vec<MessageSelector>,
    },
    ReadMessageSources {
        sources: Vec<MessageSource>,
    },
    ReplaceMessages {
        sources: Vec<MessageSource>,
        target: MessageSelector,
    },
    ReadConfig,
    ReadConfigText,
    UpdateConfig {
        content: String,
        revision: String,
    },
    SetConfig {
        path: String,
        value: toml::Value,
    },
    DeleteConfig {
        path: String,
    },
    AppendHistory {
        records: Vec<HistoryRecord>,
    },
    ReadHistory,
    ReadHistoryEntries,
    ReadAgentMessages,
    ReadMclRecords,
    DropTemporaryBlocks {
        instance: String,
    },
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MessageSelector {
    pub block: String,
    pub instance: Option<String>,
    pub selection: MessageSelection,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MessageSelection {
    All,
    Index(i64),
    Range(i64, i64),
}
#[derive(Clone, Debug, PartialEq)]
pub enum MessageSource {
    Stored(MessageSelector),
    Literal(Vec<serde_json::Value>),
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct HistoryRecord {
    pub source: Option<String>,
    pub turn: Option<String>,
    pub kind: String,
    pub content: String,
    pub payload: serde_json::Value,
    pub created_at_ms: Option<u64>,
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct StoredHistoryRecord {
    pub sequence: u64,
    pub record: HistoryRecord,
}
#[derive(Clone, Debug, PartialEq)]
pub enum StorageValue {
    Unit,
    Messages(Vec<serde_json::Value>),
    Config(toml::Table),
    ConfigText { content: String, revision: String },
    History(Vec<HistoryRecord>),
    HistoryEntries(Vec<StoredHistoryRecord>),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RecordRange {
    pub before_sequence: Option<u64>,
    pub after_sequence: Option<u64>,
    pub limit: usize,
}

#[derive(Clone, Debug, PartialEq)]
pub struct RecordPage<T> {
    pub records: Vec<T>,
    pub next_before_sequence: Option<u64>,
    pub next_after_sequence: Option<u64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RecordWatermarks {
    pub message: u64,
    pub mcl: u64,
    pub agent_log: u64,
}

pub type RecordChanges = tokio::sync::watch::Receiver<RecordWatermarks>;
