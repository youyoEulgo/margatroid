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
    Mcl,
    Block,
    Config,
    Inference,
    Turn,
    Message,
    Agent,
}
impl NamespaceKind {
    const ALL: [Self; 16] = [
        Self::Files,
        Self::Data,
        Self::Text,
        Self::Process,
        Self::Time,
        Self::Http,
        Self::Tools,
        Self::Task,
        Self::Workspace,
        Self::Mcl,
        Self::Block,
        Self::Config,
        Self::Inference,
        Self::Turn,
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
            Self::Mcl => "mcl",
            Self::Block => "block",
            Self::Config => "config",
            Self::Inference => "inference",
            Self::Turn => "turn",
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
const OPERATIONS: &[Method] = &[
    (NamespaceKind::Block, "create", "block_create", true),
    (NamespaceKind::Block, "append", "block_append", true),
    (NamespaceKind::Block, "set", "block_set", true),
    (NamespaceKind::Block, "insert", "block_insert", true),
    (NamespaceKind::Block, "remove", "block_remove", true),
    (NamespaceKind::Block, "move", "block_move", true),
    (NamespaceKind::Block, "clear", "block_clear", true),
    (NamespaceKind::Block, "take", "block_take", true),
    (NamespaceKind::Block, "snapshot", "block_snapshot", true),
    (NamespaceKind::Block, "snapshots", "block_snapshots", true),
    (NamespaceKind::Block, "restore", "block_restore", true),
    (NamespaceKind::Config, "get", "config_get", true),
    (NamespaceKind::Config, "set", "config_set", true),
    (NamespaceKind::Config, "delete", "config_delete", true),
    (
        NamespaceKind::Inference,
        "set_model",
        "inference_set_model",
        true,
    ),
    (NamespaceKind::Tools, "import", "tools_import", true),
    (
        NamespaceKind::Tools,
        "import_wrapper",
        "tools_import_wrapper",
        true,
    ),
    (
        NamespaceKind::Tools,
        "set_wrapper",
        "tools_set_wrapper",
        true,
    ),
    (NamespaceKind::Turn, "start", "turn_start", true),
    (NamespaceKind::Turn, "finish", "turn_finish", true),
    (NamespaceKind::Agent, "ready", "agent_ready", true),
    (
        NamespaceKind::Agent,
        "set_driver_state",
        "agent_set_driver_state",
        true,
    ),
    (NamespaceKind::Agent, "notify", "agent_notify", true),
];
const NAMESPACE_METHODS: &[Method] = &[
    (
        NamespaceKind::Message,
        "expression",
        "mcl_expression",
        false,
    ),
    (NamespaceKind::Mcl, "expression", "mcl_expression", false),
    (NamespaceKind::Mcl, "effect", "mcl_effect", false),
    (
        NamespaceKind::Message,
        "from_table",
        "message_from_table",
        false,
    ),
    (NamespaceKind::Agent, "create", "agent_create", true),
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
    (NamespaceKind::Agent, "get_data", "agent_get_data", true),
    (NamespaceKind::Agent, "list_data", "agent_list_data", true),
    (NamespaceKind::Agent, "set_data", "agent_set_data", true),
    (
        NamespaceKind::Agent,
        "delete_data",
        "agent_delete_data",
        true,
    ),
    (NamespaceKind::Task, "wait_closed", "task_wait_closed", true),
];
fn namespace_methods() -> impl Iterator<Item = &'static Method> {
    NAMESPACE_METHODS
        .iter()
        .chain(PEER_METHODS)
        .chain(OPERATIONS)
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
    let (target, expected) = match target {
        V::String(id) if nonempty(&id.to_str()?) => (Value::String(id.to_str()?.to_string()), None),
        V::Table(_) => {
            let target = data::from_lua_object(lua, target.clone())?;
            let fields = target.as_object().unwrap();
            if !target["task_id"].as_str().is_some_and(nonempty)
                || fields.keys().any(|key| key != "agent" && key != "task_id")
                || fields
                    .get("agent")
                    .is_some_and(|v| !v.as_str().is_some_and(nonempty))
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
    let value = data::from_lua(lua, message.clone())?;
    Ok(json!({"target":target,"value":value,"with_source":with_source,"expected":expected}))
}

fn peer_arguments(lua: &Lua, method: &str, args: MultiValue) -> mlua::Result<Value> {
    use mlua::Value as V;
    let invalid = || invalid_args(method);
    let text = |s: &mlua::String| {
        let s = s.to_str()?.to_string();
        nonempty(&s).then_some(s).ok_or_else(invalid)
    };
    let option = |args: &[V], name: &str| -> mlua::Result<Option<String>> {
        if args.is_empty() {
            return Ok(None);
        }
        let [v @ V::Table(_)] = args else {
            return Err(invalid());
        };
        let options = data::from_lua_object(lua, v.clone())?;
        let fields = options.as_object().unwrap();
        if fields.keys().any(|key| key != name) {
            return Err(invalid());
        }
        fields
            .get(name)
            .map(|v| {
                v.as_str()
                    .filter(|s| nonempty(s))
                    .map(String::from)
                    .ok_or_else(invalid)
            })
            .transpose()
    };
    let set = |entries: Value, options: &[V]| {
        let visibility = option(options, "visibility")?.unwrap_or_else(|| "private".into());
        if !matches!(visibility.as_str(), "workspace" | "private") {
            return Err(invalid());
        }
        Ok(json!({"entries":entries,"visibility":visibility}))
    };
    match (method, args.into_vec().as_slice()) {
        ("agent_creator" | "agent_delete_data", [V::String(key)]) => Ok(Value::String(text(key)?)),
        ("task_wait_closed", [V::UserData(u)]) => Ok(json!(&*u.borrow::<Peer>()?)),
        ("agent_get_data", [V::String(key), options @ ..]) => {
            Ok(json!({"key":text(key)?,"agent":option(options,"agent")?}))
        }
        ("agent_list_data", options) => Ok(json!({"agent":option(options,"agent")?})),
        ("agent_set_data", [V::String(key), value, options @ ..]) => set(
            json!({(text(key)?):data::from_lua(lua,value.clone())?}),
            options,
        ),
        ("agent_set_data", [v @ V::Table(_), options @ ..]) => {
            let entries = data::from_lua_object(lua, v.clone())?;
            let fields = entries.as_object().unwrap();
            if fields.is_empty() || fields.keys().any(|key| !nonempty(key)) {
                return Err(invalid());
            }
            set(entries, options)
        }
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
                    let args = peer_arguments(&lua, method, args)?;
                    let mut reply = call(method, args).await?;
                    match method {
                        "agent_creator" => peer_value(&lua, reply),
                        "agent_get_data" if reply.as_object().is_some_and(|o| o.is_empty()) => {
                            Ok(mlua::Value::Nil)
                        }
                        "agent_get_data" if reply.get("value").is_some() => {
                            data::to_lua(&lua, reply["value"].take())
                        }
                        "agent_list_data"
                            if reply
                                .as_array()
                                .is_some_and(|keys| keys.iter().all(Value::is_string)) =>
                        {
                            data::to_lua(&lua, reply)
                        }
                        "agent_set_data" | "agent_delete_data" | "task_wait_closed"
                            if reply == true =>
                        {
                            Ok(mlua::Value::Boolean(true))
                        }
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
    SetModel(Value),
    ImportTool(String, String),
    ImportWrapper(String, String),
    SetWrapper(Option<String>),
    StartTurn,
    FinishTurn(String),
    Ready,
    SetDriverState(Option<Value>),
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
        ("inference_set_model", [v @ Table(_)]) => SetModel(data::from_lua_object(lua, v.clone())?),
        ("tools_import", [Text(a), Text(b)]) => ImportTool(text(a)?, text(b)?),
        ("tools_import_wrapper", [Text(a), Text(b)]) => ImportWrapper(text(a)?, text(b)?),
        ("tools_set_wrapper", [Text(a)]) => SetWrapper(Some(text(a)?)),
        ("tools_set_wrapper", [Nil]) => SetWrapper(None),
        ("turn_start", []) => StartTurn,
        ("turn_finish", [Text(t)]) => FinishTurn(text(t)?),
        ("agent_ready", []) => Ready,
        ("agent_set_driver_state", [Nil]) => SetDriverState(None),
        ("agent_set_driver_state", [v @ Table(_)]) => {
            SetDriverState(Some(data::from_lua(lua, v.clone())?))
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
    F: Fn(Lua, Option<String>, execution::Command) -> Fut + Clone + Send + 'static,
    Fut: Future<Output = mlua::Result<Result<mlua::Value, Value>>> + Send + 'static,
{
    let run = call.clone();
    callbacks.set(
        "execution_run",
        lua.create_async_function(move |lua, args: MultiValue| {
            let run = run.clone();
            async move {
                let (address, command) = execution::submission(args)?;
                match run(lua.clone(), Some(address), command).await? {
                    Ok(value) => Ok((value, mlua::Value::Nil)),
                    Err(error) => Ok((mlua::Value::Nil, data::to_lua(&lua, error)?)),
                }
            }
        })?,
    )?;
    for &(_, _, key, _) in OPERATIONS {
        let call = call.clone();
        let callback = lua.create_async_function(move |lua, args| {
            let call = call.clone();
            async move {
                let result = match operation(&lua, key, args) {
                    Ok((op, msg)) => {
                        call(lua.clone(), None, execution::Command::Single((op, msg))).await
                    }
                    Err(e) => Err(e),
                };
                let error = match result {
                    Ok(Ok(_)) if matches!(key, "agent_set_driver_state" | "agent_notify") => {
                        return Ok((mlua::Value::Boolean(true), mlua::Value::Nil));
                    }
                    Ok(Ok(value)) => return Ok((value, mlua::Value::Nil)),
                    Ok(Err(error)) => error,
                    Err(e) => message_failure(
                        "host",
                        None,
                        "InvalidArguments",
                        &e.to_string(),
                        false,
                        None,
                        None,
                    ),
                };
                Ok((mlua::Value::Nil, data::to_lua(&lua, error)?))
            }
        })?;
        callbacks.set(key, callback)?;
    }
    Ok(())
}

// Expand in each adapter: this crate has no dependency on the business types.
#[macro_export]
macro_rules! decode_host_action {
    ($op:expr,$message:expr,$action:ident) => {{
        use $crate::host::HostOperation::*;
        match ($op, $message) {
            (Create(blocks), None) => Some($action::Create { blocks }),
            (Set(block), Some(messages)) => Some($action::Set { block, messages }),
            (Append(block), Some(messages)) => Some($action::Append { block, messages }),
            (Insert(block, index), Some(messages)) => Some($action::Insert {
                block,
                index,
                messages,
            }),
            (Remove(block, start, end), None) => Some($action::Remove { block, start, end }),
            (Clear(block), None) => Some($action::Clear { block }),
            (Move(from, to), None) => Some($action::Move { from, to }),
            (Take(block), None) => Some($action::Take { block }),
            (Snapshot(name), None) => Some($action::Snapshot { name }),
            (Snapshots, None) => Some($action::Snapshots),
            (Restore(id), None) => Some($action::Restore { id }),
            (ConfigGet, None) => Some($action::ConfigGet),
            (ConfigSet(path, value), None) => Some($action::ConfigSet { path, value }),
            (ConfigDelete(path), None) => Some($action::ConfigDelete { path }),
            (SetModel(v), None) if v.is_object() => Some($action::SetModel(v)),
            (ImportTool(address, alias), None) => Some($action::ImportTool { address, alias }),
            (ImportWrapper(address, alias), None) => {
                Some($action::ImportWrapper { address, alias })
            }
            (SetWrapper(alias), None) => Some($action::SetWrapper(alias)),
            (StartTurn, None) => Some($action::StartTurn),
            (FinishTurn(turn), None) => Some($action::FinishTurn(turn)),
            (Ready, None) => Some($action::Ready),
            (SetDriverState(state), None)
                if state.as_ref().is_none_or(|v| v.is_object() || v.is_array()) =>
            {
                Some($action::SetDriverState(state))
            }
            (Notify(value), None) if value.is_object() => Some($action::Notify(value)),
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

// Keep the converted table in Lua's GC and memory budget, not in a Rust-side JSON cache.
struct TableOutcome {
    success: bool,
}

impl UserData for TableOutcome {
    fn add_methods<M: UserDataMethods<Self>>(m: &mut M) {
        m.add_function(
            "unwrap",
            |_, (object, values): (AnyUserData, MultiValue)| {
                let [] = args(values)?;
                let success = object.borrow::<Self>()?.success;
                let value = object.user_value::<mlua::Value>()?;
                Ok(if success {
                    (value, mlua::Value::Nil)
                } else {
                    (mlua::Value::Nil, value)
                })
            },
        );
    }
}

pub fn table_outcome(lua: &Lua, result: mlua::Result<Value>) -> mlua::Result<AnyUserData> {
    let result = result.and_then(|value| data::to_lua(lua, value));
    let object = lua.create_userdata(TableOutcome {
        success: result.is_ok(),
    })?;
    let value = match result {
        Ok(table) => table,
        Err(e) => data::to_lua(
            lua,
            message_failure(
                "to_table",
                None,
                "MaterializationFailed",
                &e.to_string(),
                false,
                None,
                None,
            ),
        )?,
    };
    object.set_user_value(value)?;
    Ok(object)
}

pub fn message_failure(
    stage: &str,
    step: Option<usize>,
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
    if let Some(step) = step {
        error["step"] = step.into();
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
        if let Some(run) = supplied.get::<Option<Function>>("execution_run")? {
            frozen.insert("execution_run".into(), run);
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
