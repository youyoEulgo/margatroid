use std::path::PathBuf;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ToolEntry {
    pub description: String,
    pub input_schema: serde_json::Value,
    pub script_path: PathBuf,
    pub owner_task_id: Option<String>,
    pub owner_agent: Option<String>,
    pub binding: Option<serde_json::Value>,
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TaskReference {
    pub agent: Option<String>,
    pub task_id: String,
}
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RegisterToolsRequest {
    pub agent: Option<String>,
    pub tools: Vec<InjectedToolDefinition>,
}
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InjectedToolDefinition {
    pub alias: String,
    pub description: Option<String>,
    pub description_path: Option<PathBuf>,
    pub input_schema: Option<serde_json::Value>,
    pub schema_path: Option<PathBuf>,
    pub script_path: PathBuf,
    pub lifetime: Option<TaskReference>,
    pub binding: Option<serde_json::Value>,
}
#[derive(Clone, Debug, PartialEq)]
pub struct ToolInput {
    pub description: String,
    pub input_schema: serde_json::Value,
    pub program: String,
    pub origin: PathBuf,
    pub description_path: PathBuf,
    pub schema_path: PathBuf,
    pub script_path: PathBuf,
}
