//! Shared Lua host object. Domain integrations supply plain callback functions.
use mlua::{
    AnyUserData, Function, Lua, LuaSerdeExt, MultiValue, Table, UserData, UserDataFields,
    UserDataMethods,
};
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};
pub mod data;
pub mod diagnostic;
pub mod execution;
pub mod http;
pub mod message;
pub mod path;
pub mod process;
pub use diagnostic::{LuaFailureClass, LuaFailureDiagnostic};

pub const API_VERSION: i64 = 1;

/// Both entry points accept the same raw Lua fields. Do not coerce strings,
/// floats or the data null sentinel to integers (or to an absent version).
#[derive(Clone, Copy, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LuaConfiguration {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub api_version: Option<i64>,
    pub timeout_ms: u64,
}

pub fn parse_configuration(value: mlua::Value) -> Result<LuaConfiguration, &'static str> {
    use mlua::Value::{Integer, String, Table};
    let Table(table) = value else {
        return Err("configure must return a table");
    };
    let mut api_version = None;
    let mut timeout_ms = None;
    for pair in table.pairs::<mlua::Value, mlua::Value>() {
        let (key, value) = pair.map_err(|_| "invalid configure table")?;
        match key {
            String(key) if key.as_bytes() == b"api_version" => {
                let Integer(version) = value else {
                    return Err("configure api_version must be an integer");
                };
                api_version = Some(version);
            }
            String(key) if key.as_bytes() == b"timeout_ms" => {
                if let Integer(ms) = value {
                    timeout_ms = u64::try_from(ms).ok();
                }
            }
            _ => return Err("unknown tool configuration field"),
        }
    }
    Ok(LuaConfiguration {
        api_version,
        timeout_ms: timeout_ms.ok_or("configure timeout_ms must be a nonnegative integer")?,
    })
}

pub fn api_version_warning(version: Option<i64>) -> Option<String> {
    let reason = match version {
        Some(API_VERSION) => return None,
        Some(other) => format!("declared api_version = {other}"),
        None => "missing api_version".to_owned(),
    };
    Some(format!(
        "Lua configure(): {reason}; continuing with runtime Lua API version {API_VERSION}. Check compatibility and return api_version = {API_VERSION}."
    ))
}

/// The calling Lua future owns the timer. Dropping it cancels the wait.
pub fn install_sleep(lua: &Lua) -> mlua::Result<Function> {
    lua.create_async_function(|_, args: MultiValue| async move {
        let millis = match args.into_vec().as_slice() {
            [mlua::Value::Integer(ms)] if *ms >= 0 => *ms as u64,
            _ => return Err(invalid_args("time_sleep")),
        };
        let deadline = tokio::time::Instant::now()
            .checked_add(std::time::Duration::from_millis(millis))
            .ok_or_else(|| invalid_args("time_sleep"))?;
        tokio::time::sleep_until(deadline).await;
        Ok(())
    })
}

/// Run named operations concurrently, dropping the remaining futures after one completes.
pub fn install_wait_any(lua: &Lua) -> mlua::Result<Function> {
    lua.create_async_function(|_, operations: Table| async move {
        use futures_util::{StreamExt, stream::FuturesUnordered};
        let mut pending = FuturesUnordered::new();
        for pair in operations.pairs::<String, Function>() {
            let (name, function) = pair?;
            pending.push(async move {
                function
                    .call_async::<mlua::Value>(())
                    .await
                    .map(|value| (name, value))
            });
        }
        pending.next().await.ok_or_else(|| {
            mlua::Error::external(SharedHostError::new(
                SharedHostErrorKind::InvalidArguments,
                "wait_any requires an operation",
            ))
        })?
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HostKind {
    Driver,
    Tool,
}
impl HostKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Driver => "driver",
            Self::Tool => "tool",
        }
    }
}
#[derive(Clone, Debug)]
pub struct HostDefinition {
    pub kind: HostKind,
    pub context: Value,
}

/// Each entry call gets fresh Lua values, distinct from the host metadata.
pub fn entry_arguments(
    lua: &Lua,
    argument: &Value,
    binding: Option<&Value>,
) -> mlua::Result<(mlua::Value, mlua::Value)> {
    let argument = data::to_lua(lua, argument.clone())?;
    let binding = match binding {
        Some(value) => data::to_lua(lua, value.clone())?,
        None => mlua::Value::Nil,
    };
    Ok((argument, binding))
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SharedHostErrorKind {
    InvalidArguments,
    InvalidRequest,
    InvalidExecutionContext,
    Unavailable,
    ExecutionFailed,
    RunnerStartFailed,
    CleanupFailed,
    Closed,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SharedHostError {
    pub kind: SharedHostErrorKind,
    pub description: String,
}
impl SharedHostError {
    pub fn new(kind: SharedHostErrorKind, description: impl Into<String>) -> Self {
        Self {
            kind,
            description: description.into(),
        }
    }
}
impl std::fmt::Display for SharedHostError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.description)
    }
}
impl std::error::Error for SharedHostError {}
type Callbacks = Arc<Mutex<Option<std::collections::BTreeMap<String, Function>>>>;
pub struct Margatroid {
    definition: HostDefinition,
    callbacks: Callbacks,
    namespaces: Vec<AnyUserData>,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum NamespaceKind {
    Files,
    Data,
    Text,
    Process,
    Time,
    Http,
    Tools,
    Task,
    Workspace,
    Message,
    Agent,
}
impl NamespaceKind {
    const ALL: [Self; 11] = [
        Self::Files,
        Self::Data,
        Self::Text,
        Self::Process,
        Self::Time,
        Self::Http,
        Self::Tools,
        Self::Task,
        Self::Workspace,
        Self::Message,
        Self::Agent,
    ];
    fn name(self) -> &'static str {
        match self {
            Self::Files => "files",
            Self::Data => "data",
            Self::Text => "text",
            Self::Process => "process",
            Self::Time => "time",
            Self::Http => "http",
            Self::Tools => "tools",
            Self::Task => "task",
            Self::Workspace => "workspace",
            Self::Message => "message",
            Self::Agent => "agent",
        }
    }
}
struct HostNamespace {
    kind: NamespaceKind,
    callbacks: Callbacks,
    task_self: Option<AnyUserData>,
}
const ROOT_METHODS: &[&str] = &["log", "wait_any", "wait"];
type Method = (NamespaceKind, &'static str, &'static str, bool);
const NAMESPACE_METHODS: &[Method] = &[
    (
        NamespaceKind::Message,
        "expression",
        "message_expression",
        false,
    ),
    (NamespaceKind::Agent, "stop", "agent_stop", true),
    (NamespaceKind::Agent, "info", "agent_info", true),
    (NamespaceKind::Agent, "data_dir", "agent_data_dir", true),
    (NamespaceKind::Workspace, "agents", "workspace_agents", true),
    (NamespaceKind::Files, "read", "files_read", true),
    (NamespaceKind::Files, "write", "files_write", true),
    (NamespaceKind::Files, "list", "files_list", true),
    (NamespaceKind::Files, "info", "files_info", true),
    (
        NamespaceKind::Files,
        "create_directory",
        "files_create_directory",
        true,
    ),
    (NamespaceKind::Files, "matches", "files_matches", false),
    (NamespaceKind::Data, "encode", "data_encode", false),
    (NamespaceKind::Data, "decode", "data_decode", false),
    (
        NamespaceKind::Data,
        "image_prepare",
        "data_image_prepare",
        true,
    ),
    (NamespaceKind::Text, "search", "text_search", false),
    (NamespaceKind::Process, "start", "process_start", true),
    (NamespaceKind::Time, "sleep", "time_sleep", true),
    (NamespaceKind::Http, "request", "http_request", true),
    (NamespaceKind::Tools, "register", "tools_register", true),
    (
        NamespaceKind::Task,
        "return_result",
        "task_return_result",
        true,
    ),
    (NamespaceKind::Task, "finish", "task_finish", true),
    (NamespaceKind::Task, "list", "task_list", true),
    (
        NamespaceKind::Task,
        "append_output",
        "task_append_output",
        true,
    ),
    (
        NamespaceKind::Task,
        "replace_output",
        "task_replace_output",
        true,
    ),
    (NamespaceKind::Task, "read_output", "task_read_output", true),
    (NamespaceKind::Task, "send", "task_send", true),
    (NamespaceKind::Task, "receive", "task_receive", true),
];
const PEER_METHODS: &[Method] = &[
    (NamespaceKind::Agent, "creator", "agent_creator", true),
    (NamespaceKind::Task, "wait_closed", "task_wait_closed", true),
];
fn namespace_methods() -> impl Iterator<Item = &'static Method> {
    NAMESPACE_METHODS.iter().chain(PEER_METHODS)
}

struct TaskSelf;
impl UserData for TaskSelf {}

#[derive(PartialEq, serde::Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
struct Peer {
    agent: String,
    task_id: String,
    execution_id: String,
}
impl UserData for Peer {
    fn add_fields<F: UserDataFields<Self>>(fields: &mut F) {
        fields.add_field_method_get("agent", |_, peer| Ok(peer.agent.clone()));
        fields.add_field_method_get("task_id", |_, peer| Ok(peer.task_id.clone()));
    }
    fn add_methods<M: UserDataMethods<Self>>(methods: &mut M) {
        methods.add_meta_method(mlua::MetaMethod::Eq, |_, peer, other: mlua::Value| {
            Ok(matches!(other, mlua::Value::UserData(ref u) if u.borrow::<Peer>().is_ok_and(|rhs| peer == &*rhs)))
        });
    }
}

fn invalid_args(method: &str) -> mlua::Error {
    mlua::Error::external(SharedHostError::new(
        SharedHostErrorKind::InvalidArguments,
        format!("invalid arguments for {method}"),
    ))
}
fn nonempty(text: &str) -> bool {
    !text.trim().is_empty()
}

/// Only host replies can mint a peer. Ordinary Lua tables are never peers.
pub fn peer_value(lua: &Lua, value: Value) -> mlua::Result<mlua::Value> {
    if value.is_null() {
        return Ok(mlua::Value::Nil);
    }
    if !value.is_object() {
        return Err(mlua::Error::runtime("expected peer object"));
    }
    let peer: Peer = serde_json::from_value(value).map_err(mlua::Error::external)?;
    if !nonempty(&peer.agent) || !nonempty(&peer.task_id) || !nonempty(&peer.execution_id) {
        return Err(mlua::Error::runtime("invalid peer identity"));
    }
    Ok(mlua::Value::UserData(lua.create_userdata(peer)?))
}

pub fn task_list_arguments(values: MultiValue) -> mlua::Result<Value> {
    let [mlua::Value::String(address)] = args(values)? else {
        return Err(invalid_args("task_list"));
    };
    let address = address.to_str()?;
    if !nonempty(&address) {
        return Err(invalid_args("task_list"));
    }
    Ok(Value::String(address.to_string()))
}

fn task_target(lua: &Lua, target: &mlua::Value) -> mlua::Result<(Value, Option<String>)> {
    use mlua::Value as V;
    let invalid = || invalid_args("task target");
    let (target, expected) = match target {
        V::Table(_) => {
            let target = data::from_lua_object(lua, target.clone())?;
            let fields = target.as_object().unwrap();
            if !target["task_id"].as_str().is_some_and(nonempty)
                || fields.keys().any(|key| key != "agent" && key != "task_id")
                || !target["agent"].as_str().is_some_and(nonempty)
            {
                return Err(invalid());
            }
            (target, None)
        }
        V::UserData(u) => {
            let peer = u.borrow::<Peer>()?;
            (
                json!({"agent":peer.agent,"task_id":peer.task_id}),
                Some(peer.execution_id.clone()),
            )
        }
        _ => return Err(invalid()),
    };
    Ok((target, expected))
}

pub fn task_target_arguments(
    lua: &Lua,
    values: MultiValue,
    (agent, task_id, execution): (&str, &str, Option<&str>),
) -> mlua::Result<Value> {
    let [target] = args(values)?;
    if matches!(&target, mlua::Value::UserData(u) if u.is::<TaskSelf>()) {
        return Ok(json!({"target":{"agent":agent,"task_id":task_id},"expected":execution}));
    }
    let (target, expected) = task_target(lua, &target)?;
    Ok(json!({"target":target,"expected":expected}))
}

/// Encode the source opt-in and the target execution pin outside the message.
pub fn send_arguments(lua: &Lua, args: MultiValue) -> mlua::Result<Value> {
    use mlua::Value as V;
    let invalid = || invalid_args("task_send");
    let args = args.into_vec();
    let [target, message, source] = args.as_slice() else {
        return Err(invalid());
    };
    let with_source = match source {
        V::Nil => false,
        V::UserData(u) if u.is::<TaskSelf>() => true,
        _ => return Err(invalid()),
    };
    let (target, expected) = task_target(lua, target)?;
    let value = data::from_lua(lua, message.clone())?;
    Ok(json!({"target":target,"value":value,"with_source":with_source,"expected":expected}))
}

fn peer_arguments(method: &str, args: MultiValue) -> mlua::Result<Value> {
    use mlua::Value as V;
    let invalid = || invalid_args(method);
    let text = |s: &mlua::String| {
        let s = s.to_str()?.to_string();
        nonempty(&s).then_some(s).ok_or_else(invalid)
    };
    match (method, args.into_vec().as_slice()) {
        ("agent_creator", [V::String(key)]) => Ok(Value::String(text(key)?)),
        ("task_wait_closed", [V::UserData(u)]) => Ok(json!(&*u.borrow::<Peer>()?)),
        _ => Err(invalid()),
    }
}

pub fn install_peer_operations<F, Fut>(lua: &Lua, callbacks: &Table, call: F) -> mlua::Result<()>
where
    F: Fn(&'static str, Value) -> Fut + Send + Sync + Clone + 'static,
    Fut: std::future::Future<Output = mlua::Result<Value>> + Send + 'static,
{
    for &(_, _, method, _) in PEER_METHODS {
        let call = call.clone();
        callbacks.set(
            method,
            lua.create_async_function(move |lua, args: MultiValue| {
                let call = call.clone();
                async move {
                    let args = peer_arguments(method, args)?;
                    let reply = call(method, args).await?;
                    match method {
                        "agent_creator" => peer_value(&lua, reply),
                        "task_wait_closed" if reply == true => Ok(mlua::Value::Boolean(true)),
                        _ => Err(mlua::Error::runtime(format!("invalid reply for {method}"))),
                    }
                }
            })?,
        )?;
    }
    Ok(())
}

/// Small host arguments only. A message, when required, travels separately as
/// bound userdata (in-process) or a session-local handle (runner).
#[derive(Clone, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub enum HostOperation {
    Create(Vec<String>),
    Set(String),
    Append(String),
    Insert(String, i64),
    Remove(String, i64, i64),
    Clear(String),
    Move(String, String),
    Take(String),
    Snapshot(Option<String>),
    Snapshots,
    Restore(u64),
    ConfigGet,
    ConfigSet(String, Value),
    ConfigDelete(String),
    ConfigReset(String),
    SetModel(Value),
    ImportTool(String, String),
    ImportWrapper(String, String),
    SetWrapper(Option<String>),
    StartTurn,
    FinishTurn(String),
    Ready,
    SetSyncPayload(Option<Value>),
    Notify(Value),
}

fn operation(
    lua: &Lua,
    key: &str,
    args: MultiValue,
) -> mlua::Result<(HostOperation, Option<AnyUserData>)> {
    use HostOperation::*;
    use mlua::Value::{Integer, Nil, String as Text, Table, UserData};
    let invalid = || mlua::Error::runtime(format!("invalid arguments for {key}"));
    let text = |s: &mlua::String| s.to_str().map(|s| s.to_string());
    let mut message = None;
    let op = match (key, args.into_vec().as_slice()) {
        ("block_create", [Text(b)]) => Create(vec![text(b)?]),
        ("block_create", [Table(names)]) => {
            // Do not coerce numbers, ignore named keys, or stop at the first hole.
            let len = names.raw_len();
            let mut count = 0;
            for pair in names.clone().pairs::<mlua::Value, mlua::Value>() {
                let (Integer(i), Text(_)) = pair? else {
                    return Err(invalid());
                };
                if i < 1 || i as u64 > len as u64 {
                    return Err(invalid());
                }
                count += 1;
            }
            if count != len {
                return Err(invalid());
            }
            let blocks = (1..=len)
                .map(|i| text(&names.raw_get(i)?))
                .collect::<mlua::Result<_>>()?;
            Create(blocks)
        }
        ("block_set" | "block_append", [Text(b), UserData(m)]) => {
            message = Some(m.clone());
            if key == "block_set" {
                Set(text(b)?)
            } else {
                Append(text(b)?)
            }
        }
        ("block_insert", [Text(b), Integer(i), UserData(m)]) => {
            message = Some(m.clone());
            Insert(text(b)?, *i)
        }
        ("block_remove", [Text(b), Integer(a), Integer(z)]) => Remove(text(b)?, *a, *z),
        ("block_clear", [Text(b)]) => Clear(text(b)?),
        ("block_move", [Text(a), Text(b)]) => Move(text(a)?, text(b)?),
        ("block_take", [Text(b)]) => Take(text(b)?),
        ("block_snapshot", [] | [Nil]) => Snapshot(None),
        ("block_snapshot", [Text(name)]) => Snapshot(Some(text(name)?)),
        ("block_snapshots", []) => Snapshots,
        ("block_restore", [Integer(id)]) => Restore((*id).try_into().map_err(|_| invalid())?),
        ("config_get", []) => ConfigGet,
        ("config_set", [Text(p), v]) => ConfigSet(text(p)?, data::from_lua(lua, v.clone())?),
        ("config_delete", [Text(p)]) => ConfigDelete(text(p)?),
        ("config_reset", [Text(p)]) => ConfigReset(text(p)?),
        ("inference_set_model", [v @ Table(_)]) => SetModel(data::from_lua_object(lua, v.clone())?),
        ("tools_import", [Text(a), Text(b)]) => ImportTool(text(a)?, text(b)?),
        ("tools_import_wrapper", [Text(a), Text(b)]) => ImportWrapper(text(a)?, text(b)?),
        ("tools_set_wrapper", [Text(a)]) => SetWrapper(Some(text(a)?)),
        ("tools_set_wrapper", [Nil]) => SetWrapper(None),
        ("turn_start", []) => StartTurn,
        ("turn_finish", [Text(t)]) => FinishTurn(text(t)?),
        ("agent_ready", []) => Ready,
        ("agent_set_sync_payload", [Nil]) => SetSyncPayload(None),
        ("agent_set_sync_payload", [v @ Table(_)]) => {
            SetSyncPayload(Some(data::from_lua(lua, v.clone())?))
        }
        ("agent_notify", [v @ Table(_)]) => Notify(data::from_lua_object(lua, v.clone())?),
        _ => return Err(invalid()),
    };
    Ok((op, message))
}

pub fn host_value(lua: &Lua, value: Value) -> mlua::Result<mlua::Value> {
    if value.is_null() {
        Ok(mlua::Value::Boolean(true))
    } else {
        data::to_lua(lua, value)
    }
}

pub fn install_operations<F, Fut>(lua: &Lua, callbacks: &Table, call: F) -> mlua::Result<()>
where
    F: Fn(Lua, String, execution::Command) -> Fut + Clone + Send + 'static,
    Fut: Future<Output = mlua::Result<Result<mlua::Value, Value>>> + Send + 'static,
{
    callbacks.set(
        "execution_run",
        lua.create_async_function(move |lua, args: MultiValue| {
            let run = call.clone();
            async move {
                let (address, command) = execution::submission(args)?;
                match run(lua.clone(), address, command).await? {
                    Ok(value) => Ok((value, mlua::Value::Nil)),
                    Err(error) => Ok((mlua::Value::Nil, data::to_lua(&lua, error)?)),
                }
            }
        })?,
    )?;
    Ok(())
}

// Expand in each adapter: this crate has no dependency on the business types.
#[macro_export]
macro_rules! decode_host_action {
    ($op:expr,$action:ident) => {{
        use $crate::host::HostOperation::*;
        match $op {
            Take(block) => Some($action::Take { block }),
            Snapshot(name) => Some($action::Snapshot { name }),
            Snapshots => Some($action::Snapshots),
            Restore(id) => Some($action::Restore { id }),
            ConfigGet => Some($action::ConfigGet),
            ConfigSet(path, value) => Some($action::ConfigSet { path, value }),
            ConfigDelete(path) => Some($action::ConfigDelete { path }),
            ConfigReset(path) => Some($action::ConfigReset { path }),
            SetModel(v) if v.is_object() => Some($action::SetModel(v)),
            ImportTool(address, alias) => Some($action::ImportTool { address, alias }),
            ImportWrapper(address, alias) => Some($action::ImportWrapper { address, alias }),
            SetWrapper(alias) => Some($action::SetWrapper(alias)),
            StartTurn => Some($action::StartTurn),
            FinishTurn(turn) => Some($action::FinishTurn(turn)),
            Ready => Some($action::Ready),
            SetSyncPayload(payload)
                if payload.as_ref().is_none_or(|v| v.is_object() || v.is_array()) =>
            {
                Some($action::SetSyncPayload(payload))
            }
            Notify(value) if value.is_object() => Some($action::Notify(value)),
            _ => None,
        }
    }};
}

#[macro_export]
macro_rules! message_property {
    ($msg:expr,$method:expr,$ty:ident) => {{
        let (kind, content, tag) = match $msg {
            $ty::System { content, tag, .. } => ("system", Some(content), tag),
            $ty::User { content, tag, .. } => ("user", Some(content), tag),
            $ty::Assistant { content, tag, .. } => ("assistant", content.as_ref(), tag),
            $ty::ToolCall { content, tag, .. } => ("tool_call", Some(content), tag),
        };
        match $method {
            "kind" => serde_json::json!(kind),
            "content" => serde_json::json!(content),
            "tag" => serde_json::json!(tag),
            _ => unreachable!(),
        }
    }};
}

pub fn message_failure(
    stage: &str,
    kind: &str,
    message: &str,
    retryable: bool,
    details: Option<Value>,
    request_id: Option<String>,
) -> Value {
    let mut error = serde_json::json!({
        "stage": stage, "kind": kind, "message": message, "retryable": retryable,
    });
    if let Some(id) = request_id {
        error["request_id"] = id.into();
    }
    if let Some(details) = details {
        error["details"] = details;
    }
    error
}

pub fn args<const N: usize>(values: MultiValue) -> mlua::Result<[mlua::Value; N]> {
    values
        .into_vec()
        .try_into()
        .map_err(|_| mlua::Error::runtime(format!("expected {N} arguments")))
}

pub fn integer(value: mlua::Value) -> mlua::Result<i64> {
    match value {
        mlua::Value::Integer(n) => Ok(n),
        _ => Err(mlua::Error::runtime("expected integer index")),
    }
}

pub fn bounds(values: MultiValue) -> mlua::Result<(Option<i64>, Option<i64>)> {
    let [a, b] = args(values)?;
    let bound = |v| match v {
        mlua::Value::Nil => Ok(None),
        _ => integer(v).map(Some),
    };
    Ok((bound(a)?, bound(b)?))
}

fn unavailable(message: &str) -> mlua::Error {
    mlua::Error::external(SharedHostError::new(
        SharedHostErrorKind::Unavailable,
        message,
    ))
}
fn invalid_context() -> mlua::Error {
    mlua::Error::external(SharedHostError::new(
        SharedHostErrorKind::InvalidExecutionContext,
        "method unavailable in this execution context",
    ))
}
fn callback(callbacks: &Callbacks, name: &str) -> mlua::Result<Function> {
    let state = callbacks.lock().unwrap_or_else(|e| e.into_inner());
    let table = state
        .as_ref()
        .ok_or_else(|| unavailable("margatroid methods unavailable during configure"))?;
    table
        .get(name)
        .cloned()
        .ok_or_else(|| unavailable(&format!("margatroid callback {name} unavailable")))
}

impl Margatroid {
    pub fn install(lua: &Lua, mut definition: HostDefinition) -> mlua::Result<AnyUserData> {
        let context = definition.context.as_object_mut().ok_or_else(|| {
            mlua::Error::external(SharedHostError::new(
                SharedHostErrorKind::InvalidArguments,
                "host context must be an object",
            ))
        })?;
        if ["argument", "arguments", "binding"]
            .iter()
            .any(|key| context.contains_key(*key))
        {
            return Err(mlua::Error::external(SharedHostError::new(
                SharedHostErrorKind::InvalidArguments,
                "entry arguments and registration binding are not host metadata",
            )));
        }
        context.insert("api_version".into(), API_VERSION.into());
        context.insert("kind".into(), definition.kind.as_str().into());
        context.insert(
            "platform".into(),
            json!({
                "os": std::env::consts::OS,
                "arch": std::env::consts::ARCH,
                "family": std::env::consts::FAMILY,
                "separator": std::path::MAIN_SEPARATOR_STR,
            }),
        );
        let callbacks = Arc::new(Mutex::new(None));
        let namespaces = NamespaceKind::ALL
            .into_iter()
            .map(|kind| {
                lua.create_userdata(HostNamespace {
                    kind,
                    callbacks: callbacks.clone(),
                    task_self: (kind == NamespaceKind::Task)
                        .then(|| lua.create_userdata(TaskSelf))
                        .transpose()?,
                })
            })
            .collect::<mlua::Result<Vec<_>>>()?;
        let object = lua.create_userdata(Self {
            definition,
            callbacks,
            namespaces,
        })?;
        lua.globals().set("margatroid", object.clone())?;
        Ok(object)
    }
    /// Freeze the callback selection at the configure/execute boundary.
    pub fn enable(object: &AnyUserData, supplied: Table) -> mlua::Result<()> {
        let host = object.borrow::<Self>()?;
        let mut state = host.callbacks.lock().unwrap_or_else(|e| e.into_inner());
        if state.is_some() {
            return Err(unavailable("margatroid methods already enabled"));
        }
        let mut frozen = std::collections::BTreeMap::new();
        for &key in ROOT_METHODS {
            if let Some(function) = supplied.get::<Option<Function>>(key)? {
                frozen.insert(key.to_owned(), function);
            }
        }
        for &(_, _, key, _) in namespace_methods() {
            if let Some(function) = supplied.get::<Option<Function>>(key)? {
                frozen.insert(key.to_owned(), function);
            }
        }
        for key in ["execution_run", "agent_create"] {
            if let Some(function) = supplied.get::<Option<Function>>(key)? {
                frozen.insert(key.into(), function);
            }
        }
        *state = Some(frozen);
        Ok(())
    }
}
impl UserData for Margatroid {
    fn add_fields<F: UserDataFields<Self>>(fields: &mut F) {
        fields.add_field_method_get("execution", |_, _| Ok(execution::Execution));
        fields.add_field_method_get("context", |lua, host| {
            data::to_lua(lua, host.definition.context.clone())
        });
        for (index, kind) in NamespaceKind::ALL.into_iter().enumerate() {
            fields.add_field_method_get(kind.name(), move |_, host| {
                Ok(host.namespaces[index].clone())
            });
        }
    }
    fn add_methods<M: UserDataMethods<Self>>(methods: &mut M) {
        methods.add_method("current_agent", |lua, this, values| {
            let [] = args(values)?;
            execution::Agent::current(lua, this)
        });
        methods.add_async_method("create_agent", |lua, this, args: MultiValue| async move {
            execution::Agent::create(lua, this.callbacks.clone(), args).await
        });
        for &name in ROOT_METHODS {
            methods.add_async_function(
                name,
                move |_, (object, args): (AnyUserData, MultiValue)| {
                    let function = object
                        .borrow::<Self>()
                        .and_then(|host| callback(&host.callbacks, name));
                    async move { function?.call_async::<MultiValue>(args).await }
                },
            );
        }
    }
}
impl UserData for HostNamespace {
    fn add_fields<F: UserDataFields<Self>>(fields: &mut F) {
        fields.add_field_method_get("self", |_, host| {
            host.task_self.clone().ok_or_else(invalid_context)
        });
        fields.add_field_method_get("null", |lua, host| {
            if host.kind != NamespaceKind::Data {
                return Err(invalid_context());
            }
            Ok(lua.null())
        });
    }
    fn add_methods<M: UserDataMethods<Self>>(methods: &mut M) {
        let mut registered = std::collections::BTreeSet::new();
        for name in ["user", "assistant", "system", "tool_call", "sequence"] {
            registered.insert(name);
            methods.add_method(name, move |lua, this, values| {
                if this.kind != NamespaceKind::Message {
                    return Err(invalid_context());
                }
                message::construct(lua, name, values)
            });
        }
        for &(_, name, _, asynchronous) in namespace_methods() {
            if !registered.insert(name) {
                continue;
            }
            if asynchronous {
                methods.add_async_function(
                    name,
                    move |_, (object, args): (AnyUserData, MultiValue)| {
                        let function = object.borrow::<Self>().and_then(|host| {
                            let key = namespace_methods()
                                .find_map(|(kind, candidate, key, _)| {
                                    (*kind == host.kind && *candidate == name).then_some(*key)
                                })
                                .ok_or_else(invalid_context)?;
                            callback(&host.callbacks, key)
                        });
                        async move { function?.call_async::<MultiValue>(args).await }
                    },
                );
            } else {
                methods.add_function(name, move |_, (object, args): (AnyUserData, MultiValue)| {
                    let host = object.borrow::<Self>()?;
                    let key = namespace_methods()
                        .find_map(|(kind, candidate, key, _)| {
                            (*kind == host.kind && *candidate == name).then_some(*key)
                        })
                        .ok_or_else(invalid_context)?;
                    callback(&host.callbacks, key)?.call::<MultiValue>(args)
                });
            }
        }
    }
}
