//! Shared Lua host object. Domain integrations supply plain callback functions.
use mlua::{
    AnyUserData, Function, Lua, LuaSerdeExt, MultiValue, Table, UserData, UserDataFields,
    UserDataMethods,
};
use serde_json::Value;
use std::sync::{Arc, Mutex};
pub mod data;
pub mod diagnostic;
pub mod http;
pub mod process;
pub use diagnostic::{LuaFailureClass, LuaFailureDiagnostic};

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
    const ALL: [Self; 15] = [
        Self::Files,
        Self::Data,
        Self::Text,
        Self::Process,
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
fn namespace_methods() -> impl Iterator<Item = &'static Method> {
    NAMESPACE_METHODS.iter().chain(OPERATIONS)
}

/// Small host arguments only. A message, when required, travels separately as
/// bound userdata (in-process) or a session-local handle (runner).
#[derive(serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub enum HostOperation {
    Create(String),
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
        ("block_create", [Text(b)]) => Create(text(b)?),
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
    F: Fn(Lua, HostOperation, Option<AnyUserData>) -> Fut + Clone + Send + 'static,
    Fut: Future<Output = mlua::Result<Result<mlua::Value, Value>>> + Send + 'static,
{
    for &(_, _, key, _) in OPERATIONS {
        let call = call.clone();
        let callback = lua.create_async_function(move |lua, args| {
            let call = call.clone();
            async move {
                let result = match operation(&lua, key, args) {
                    Ok((op, msg)) => call(lua.clone(), op, msg).await,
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
            (Create(block), None) => Some($action::Create { block }),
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
        let callbacks = Arc::new(Mutex::new(None));
        let namespaces = NamespaceKind::ALL
            .into_iter()
            .map(|kind| {
                lua.create_userdata(HostNamespace {
                    kind,
                    callbacks: callbacks.clone(),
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
        *state = Some(frozen);
        Ok(())
    }
}
impl UserData for Margatroid {
    fn add_fields<F: UserDataFields<Self>>(fields: &mut F) {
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
        fields.add_field_method_get("null", |lua, host| {
            if host.kind != NamespaceKind::Data {
                return Err(invalid_context());
            }
            Ok(lua.null())
        });
    }
    fn add_methods<M: UserDataMethods<Self>>(methods: &mut M) {
        let mut registered = std::collections::BTreeSet::new();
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
