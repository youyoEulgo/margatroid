//! Private to one runner exchange. Neither task references nor routing identities are wire inputs.
use super::{error, host_request, Caller, HostRequest};
use crate::types::{HostFrame, RunnerFrame, SharedBridge, ToolExecutionContext};
use app_runtime_plugin::RuntimeEventSender;
use core_plugin::Entity;
use lua_runtime_core::host::{
    args, bounds, host_value, install_operations, integer, message_failure, HostOperation,
};
use margatroid_message::MessageSequence;
use mcl_core::{Expression, MessageAction, MessageFailure};
use mcl_core::{HostAction, HostOutput};
use mlua::{
    AnyUserData, Error, Lua, MetaMethod, Result as LuaResult, Table, UserData, UserDataMethods,
    Value as LuaValue,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex, OnceLock, Weak},
};
use tokio_util::sync::CancellationToken;
use tool_core::{ToolError, ToolErrorKind, ToolTaskHandle};

pub(super) const METHOD: &str = "message";
pub(super) const MAX_HANDLES: usize = 1024;
const MAX_ITEMS: usize = 65_536;
type Id = [u8; 16];
type Step = (String, Map<String, Value>);

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    release: Vec<Id>,
    op: Op,
}

#[derive(Serialize, Deserialize)]
enum Op {
    Invoke(String, Step, Input),
    Evaluate(String, Vec<Token>),
    Materialize(String, Vec<Window>),
    FromTable(Value),
    Host(HostOperation, Option<Id>, Option<String>),
    BlockTransaction(String, Vec<(HostOperation, Option<Input>)>),
}

#[derive(Serialize, Deserialize)]
struct Window {
    id: Id,
    start: usize,
    end: usize,
}

#[derive(Serialize, Deserialize)]
enum Input {
    Window(Vec<Window>),
    Messages(Id),
    Expression(Vec<Token>),
}

#[derive(Serialize, Deserialize)]
enum HostReply {
    Invocation(Id, Value),
    Reference(Id, usize, bool),
    Message(Id, usize),
    Value(Value),
    Failure(Value),
}

// Postfix composition keeps the wire flat. Parse leaves and enforce core complexity
// limits again on the host, without trusting worker-supplied AST metadata.
#[derive(Clone, Serialize, Deserialize)]
enum Token {
    Text(String),
    Add,
    Index(i64),
    Slice(Option<i64>, Option<i64>),
}

fn invalid(reason: impl ToString) -> ToolError {
    error(ToolErrorKind::ExecutionFailed, reason.to_string())
}

fn expression(tokens: Vec<Token>) -> Result<Expression, ToolError> {
    if tokens.len() > 1024 {
        return Err(invalid("expression too complex"));
    }
    let mut stack: Vec<Expression> = Vec::new();
    let missing = || invalid("invalid expression stack");
    for token in tokens {
        let value = match token {
            Token::Text(text) => Expression::parse(&text),
            Token::Add => {
                let rhs = stack.pop().ok_or_else(missing)?;
                stack.pop().ok_or_else(missing)?.concat(&rhs)
            }
            Token::Index(i) => stack.pop().ok_or_else(missing)?.index(i),
            Token::Slice(a, b) => stack.pop().ok_or_else(missing)?.slice(a, b),
        }
        .map_err(invalid)?;
        stack.push(value);
    }
    if stack.len() != 1 {
        return Err(missing());
    }
    stack.pop().ok_or_else(missing)
}

fn from_table(value: &Value) -> Result<MessageSequence, ToolError> {
    let rows = value
        .as_array()
        .ok_or_else(|| invalid("expected message array"))?;
    if rows.len() > MAX_ITEMS || rows.iter().any(|row| row.get("sequence").is_some()) {
        return Err(invalid("invalid message count or explicit sequence"));
    }
    MessageSequence::deserialize(value).map_err(invalid)
}

#[derive(Default)]
struct Handles {
    live: HashMap<Id, MessageSequence>,
    pending: HashMap<Id, usize>,
}

impl Handles {
    fn release(&mut self, ids: Vec<Id>) {
        for id in ids {
            self.live.remove(&id);
        }
    }
    fn get(&self, id: Id) -> Result<MessageSequence, ToolError> {
        self.live
            .get(&id)
            .cloned()
            .ok_or_else(|| invalid("unknown message handle"))
    }

    // Reserve before a destructive take. The
    // pending id is neither readable nor releasable by a concurrent request.
    fn allocate(&self, count: usize) -> Result<Id, ToolError> {
        if self.live.len() + self.pending.len() >= MAX_HANDLES
            || count > MAX_ITEMS
            || self.live.values().map(MessageSequence::len).sum::<usize>()
                + self.pending.values().sum::<usize>()
                + count
                > 16 * MAX_ITEMS
        {
            return Err(invalid("message handle budget exceeded"));
        }
        let mut id = [0; 16];
        getrandom::fill(&mut id).map_err(invalid)?;
        if self.live.contains_key(&id) || self.pending.contains_key(&id) {
            return Err(invalid("message handle collision"));
        }
        Ok(id)
    }

    fn insert(&mut self, msg: MessageSequence) -> Result<Id, ToolError> {
        let id = self.allocate(msg.len())?;
        self.live.insert(id, msg);
        Ok(id)
    }
}

pub(super) struct Session {
    target: OnceLock<(Entity, String)>,
    handles: Mutex<Handles>,
    world: Weak<RuntimeEventSender>,
    owner: Entity,
    task: String,
    handle: ToolTaskHandle,
    cancel: CancellationToken,
}

impl Session {
    pub(super) fn new(context: &ToolExecutionContext) -> Self {
        Self {
            target: OnceLock::new(),
            handles: Mutex::default(),
            world: context.world.clone(),
            owner: context.request.agent,
            task: context.request.id.clone(),
            handle: context.handle.clone(),
            cancel: context.handle.cancel_token().child_token(),
        }
    }

    pub(super) fn close(&self) {
        self.cancel.cancel();
    }

    pub(super) async fn respond(&self, request_id: String, arguments: Value) -> HostFrame {
        let result = match serde_json::from_value(arguments) {
            Ok(request) => self.dispatch(request).await,
            Err(_) => Err(invalid("invalid message request")),
        };
        HostFrame::Response { request_id, result }
    }

    async fn route(
        &self,
        expected: Option<String>,
    ) -> Result<crate::services::MessageRoute, MessageFailure> {
        let (gateway, source, target, session) = host_request(&self.world, |reply| {
            HostRequest::Message(
                Caller(self.owner, self.task.clone(), self.handle.clone()),
                expected,
                reply,
            )
        })
        .await
        .map_err(|e| MessageFailure::new("Unavailable", e.to_string()))?;
        let key = (target, session.clone());
        if self.target.get_or_init(|| key.clone()) != &key {
            return Err(MessageFailure::new(
                "Unavailable",
                "message target changed during execution",
            ));
        }
        Ok((gateway, source, target, session))
    }

    async fn host(
        &self,
        op: HostOperation,
        id: Option<Id>,
        expected: Option<String>,
    ) -> Result<HostReply, MessageFailure> {
        let message = id
            .map(|id| self.get(id))
            .transpose()
            .map_err(|e| MessageFailure::new("InvalidArguments", e.to_string()))?;
        let action = lua_runtime_core::decode_host_action!(op, message, HostAction)
            .ok_or_else(|| MessageFailure::new("InvalidArguments", "invalid host operation"))?;
        self.submit(action, expected).await
    }

    async fn submit(
        &self,
        action: HostAction,
        expected: Option<String>,
    ) -> Result<HostReply, MessageFailure> {
        let (gateway, source, target, _) = self.route(expected).await?;
        let count = match &action {
            HostAction::Invoke {
                step: mcl_core::EffectStep::Inference { .. },
                ..
            } => Some(1),
            HostAction::Invoke {
                step: mcl_core::EffectStep::ToolCall { .. },
                ..
            } => Some(256),
            HostAction::Take { .. } => Some(1),
            _ => None,
        };
        let unavailable = |e: ToolError| MessageFailure::new("Unavailable", e.to_string());
        let reserved = if let Some(n) = count {
            let mut handles = self.handles.lock().unwrap();
            let id = handles.allocate(n).map_err(unavailable)?;
            handles.pending.insert(id, n);
            Some((id, n))
        } else {
            None
        };
        let result = gateway
            .host(source, target, self.cancel.clone(), action)
            .await;
        let mut handles = self.handles.lock().unwrap();
        if let Some((id, _)) = reserved {
            handles.pending.remove(&id);
        }
        match result? {
            HostOutput::Message(msg) => {
                let len = msg.len();
                let id = match reserved {
                    Some((id, limit)) if msg.len() <= limit => {
                        handles.live.insert(id, msg);
                        id
                    }
                    _ => handles.insert(msg).map_err(unavailable)?,
                };
                Ok(HostReply::Message(id, len))
            }
            HostOutput::Value(value) => Ok(HostReply::Value(value)),
        }
    }

    fn get(&self, id: Id) -> Result<MessageSequence, ToolError> {
        self.handles.lock().unwrap().get(id)
    }

    fn select(&self, windows: Vec<Window>) -> Result<MessageSequence, ToolError> {
        if windows.len() > 256 {
            return Err(invalid("too many message windows"));
        }
        let mut remaining = MAX_ITEMS;
        let mut parts = Vec::with_capacity(windows.len());
        for window in windows {
            let msg = self.get(window.id)?;
            if window.start > window.end
                || window.end > msg.len()
                || window.end - window.start > remaining
            {
                return Err(invalid("invalid message window"));
            }
            remaining -= window.end - window.start;
            parts.push(msg.slice(Some(window.start as i64), Some(window.end as i64)));
        }
        Ok(MessageSequence::join(parts))
    }

    fn input(&self, input: Input) -> Result<mcl_core::MessageInput, ToolError> {
        use mcl_core::MessageInput;
        Ok(match input {
            Input::Expression(tokens) => MessageInput::Expression(expression(tokens)?),
            Input::Window(window) => MessageInput::Messages(self.select(window)?),
            Input::Messages(id) => MessageInput::Messages(self.get(id)?),
        })
    }

    async fn dispatch(&self, request: Request) -> Result<Value, ToolError> {
        if self.cancel.is_cancelled() {
            return Err(invalid("message session closed"));
        }
        {
            let mut handles = self.handles.lock().unwrap();
            handles.release(request.release);
            if handles.live.len() + handles.pending.len() >= MAX_HANDLES
                && !matches!(
                    request.op,
                    Op::Host(..) | Op::BlockTransaction(..) | Op::Materialize(..)
                )
            {
                return Err(invalid("message handle budget exceeded"));
            }
        }
        let msg = match request.op {
            Op::Invoke(expected, (name, options), input) => {
                let step = mcl_core::EffectStep::parse(&name, options).map_err(invalid)?;
                let action = HostAction::Invoke {
                    step,
                    input: self.input(input)?,
                };
                let reply = match self.submit(action, Some(expected)).await {
                    Ok(HostReply::Message(id, _)) => {
                        let msg = self.get(id)?;
                        match tokio::task::spawn_blocking(move || msg.export_json())
                            .await
                            .map_err(|e| e.to_string())
                            .and_then(|v| v)
                        {
                            Ok(value) => HostReply::Invocation(id, value),
                            Err(e) => {
                                self.handles.lock().unwrap().release(vec![id]);
                                HostReply::Failure(failure(
                                    &name,
                                    MessageFailure::new("CommitUnknown", e),
                                ))
                            }
                        }
                    }
                    Ok(_) => return Err(invalid("invalid invocation reply")),
                    Err(e) => HostReply::Failure(failure(&name, e)),
                };
                return serde_json::to_value(reply).map_err(invalid);
            }
            Op::Evaluate(expected, tokens) => {
                let expr = expression(tokens)?;
                let single = expr.is_single();
                let result = async {
                    let (gateway, source, target, _) = self.route(Some(expected)).await?;
                    gateway
                        .call(
                            source,
                            target,
                            self.cancel.clone(),
                            MessageAction::Evaluate(expr),
                        )
                        .await
                }
                .await;
                let reply = match result {
                    Ok(msg) => {
                        let len = msg.len();
                        HostReply::Reference(self.handles.lock().unwrap().insert(msg)?, len, single)
                    }
                    Err(e) => HostReply::Failure(failure("eval", e)),
                };
                return serde_json::to_value(reply).map_err(invalid);
            }
            Op::Materialize(expected, window) => {
                let reply = self
                    .submit(
                        HostAction::Materialize(self.select(window)?),
                        Some(expected),
                    )
                    .await
                    .unwrap_or_else(|e| HostReply::Failure(failure("materialize", e)));
                return serde_json::to_value(reply).map_err(invalid);
            }
            Op::BlockTransaction(expected, ops) => {
                use mcl_core::{BlockInput, BlockOperation};
                if !(1..=256).contains(&ops.len()) {
                    return Err(invalid("invalid transaction size"));
                }
                let mut statements = Vec::with_capacity(ops.len());
                let mut remaining = MAX_ITEMS;
                for (op, input) in ops {
                    let message = input.map(|v| self.input(v)).transpose()?;
                    if let Some(BlockInput::Messages(msg)) = &message {
                        remaining = remaining
                            .checked_sub(msg.len())
                            .ok_or_else(|| invalid("transaction input too large"))?;
                    }
                    statements.push(
                        lua_runtime_core::decode_block_operation!(op, message, BlockOperation)
                            .ok_or_else(|| invalid("invalid Block operation"))?,
                    );
                }
                let reply = self
                    .submit(HostAction::BlockTransaction(statements), Some(expected))
                    .await
                    .unwrap_or_else(|e| HostReply::Failure(failure("host", e)));
                return serde_json::to_value(reply).map_err(invalid);
            }
            Op::Host(op, id, expected) => {
                let reply = self
                    .host(op, id, expected)
                    .await
                    .unwrap_or_else(|e| HostReply::Failure(failure("host", e)));
                return serde_json::to_value(reply).map_err(invalid);
            }
            Op::FromTable(value) => from_table(&value)?,
        };
        Ok(json!(self.handles.lock().unwrap().insert(msg)?))
    }
}

fn failure(stage: &str, e: MessageFailure) -> Value {
    message_failure(
        stage,
        &e.kind,
        &e.message,
        e.retryable,
        e.details,
        e.request_id,
    )
}

struct Client {
    bridge: SharedBridge,
    lua: mlua::WeakLua,
    allocations: std::sync::atomic::AtomicUsize,
    released: Mutex<Vec<Id>>,
}

impl Client {
    async fn request(&self, op: Op) -> LuaResult<Value> {
        // Lua only accounts for the small userdata, not its host-side payload.
        if self
            .allocations
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed)
            % 256
            == 255
        {
            if let Some(lua) = self.lua.try_upgrade() {
                lua.gc_collect()?;
            }
        }
        let release = std::mem::take(&mut *self.released.lock().unwrap());
        let arguments = serde_json::to_value(Request { release, op }).map_err(Error::external)?;
        self.bridge
            .call(|request_id| RunnerFrame::Host {
                request_id,
                method: METHOD.into(),
                arguments,
            })
            .await
            .map_err(Error::external)
    }
}

// The namespace constructor is synchronous. Freeze and validate the table there;
// serialize the first upload across concurrent Lua consumers without blocking Tokio.
enum State {
    Local(Value),
    Handle(Id),
}
struct Lease {
    client: Arc<Client>,
    state: tokio::sync::Mutex<State>,
}
impl Drop for Lease {
    fn drop(&mut self) {
        if let State::Handle(id) = self.state.get_mut() {
            self.client.released.lock().unwrap().push(*id);
        }
    }
}

#[derive(Clone)]
struct Remote(Arc<Lease>);
impl Remote {
    fn new(client: Arc<Client>, state: State) -> Self {
        Self(Arc::new(Lease {
            client,
            state: state.into(),
        }))
    }
    async fn id(&self) -> LuaResult<Id> {
        let mut state = self.0.state.lock().await;
        match &*state {
            State::Handle(id) => Ok(*id),
            State::Local(value) => {
                let id = serde_json::from_value(
                    self.0.client.request(Op::FromTable(value.clone())).await?,
                )
                .map_err(Error::external)?;
                *state = State::Handle(id);
                Ok(id)
            }
        }
    }
}

#[derive(Clone)]
struct Expr(Arc<Client>, Expression, Vec<Token>);
impl UserData for Expr {
    fn add_methods<M: UserDataMethods<Self>>(m: &mut M) {
        m.add_meta_function(
            MetaMethod::Add,
            |_, (lhs, rhs): (AnyUserData, AnyUserData)| {
                let mut a = lhs.borrow::<Self>()?.clone();
                let b = rhs.borrow::<Self>()?;
                if !Arc::ptr_eq(&a.0, &b.0) {
                    return Err(Error::runtime("different expression targets"));
                }
                a.1 = a.1.concat(&b.1).map_err(Error::external)?;
                a.2.extend_from_slice(&b.2);
                a.2.push(Token::Add);
                Ok(a)
            },
        );
        m.add_meta_method(MetaMethod::Index, |_, this, key| {
            let mut out = this.clone();
            let i = integer(key)?;
            out.1 = out.1.index(i).map_err(Error::external)?;
            out.2.push(Token::Index(i));
            Ok(out)
        });
        m.add_method("slice", |_, this, values| {
            let mut out = this.clone();
            let (a, b) = bounds(values)?;
            out.1 = out.1.slice(a, b).map_err(Error::external)?;
            out.2.push(Token::Slice(a, b));
            Ok(out)
        });
    }
}
impl UserData for Remote {}

pub(super) fn install(lua: &Lua, callbacks: &Table, bridge: SharedBridge) -> LuaResult<()> {
    let client = Arc::new(Client {
        bridge,
        lua: lua.weak(),
        allocations: Default::default(),
        released: Mutex::default(),
    });
    let target = client.clone();
    lua.set_app_data(lua_runtime_core::host::execution::CallCheck(
        |name, options| {
            mcl_core::EffectStep::parse(name, options)
                .map(|_| ())
                .map_err(Error::runtime)
        },
    ));
    lua.set_app_data(lua_runtime_core::host::execution::ExpressionCheck(|obj| {
        obj.borrow::<Expr>().ok().map(|v| v.1.is_single())
    }));
    lua.set_app_data(lua_runtime_core::host::execution::BlockInputCheck(
        |input| {
            input.is::<Remote>()
                || input.borrow::<Expr>().is_ok_and(|expr| {
                    expr.1
                        .references()
                        .iter()
                        .all(|key| matches!(key, mcl_core::Reference::Block(_)))
                })
        },
    ));
    install_operations(lua, callbacks, move |lua, address, command| {
        let client = target.clone();
        async move {
            use lua_runtime_core::host::execution::Command;
            let remote = |object: &AnyUserData| {
                let msg = object.borrow::<Remote>()?;
                if !Arc::ptr_eq(&client, &msg.0.client) {
                    return Err(Error::runtime("different message targets"));
                }
                Ok(msg.clone())
            };
            // Retain the command (and its leases) until the host consumes the request.
            use lua_runtime_core::host::message as typed;
            let window = async |view: typed::View| -> LuaResult<Vec<Window>> {
                let mut windows = Vec::with_capacity(view.0.len());
                for w in view.0 {
                    windows.push(Window {
                        id: remote(&w.source)?.id().await?,
                        start: w.start,
                        end: w.end,
                    });
                }
                Ok(windows)
            };
            let encode = async |obj: &AnyUserData, uploads: &mut Vec<Remote>| -> LuaResult<Input> {
                if obj.is::<Expr>() {
                    let expr = obj.borrow::<Expr>()?;
                    if !Arc::ptr_eq(&client, &expr.0) {
                        return Err(Error::runtime("different expression targets"));
                    }
                    return Ok(Input::Expression(expr.2.clone()));
                }
                if let Some(view) = typed::origin(obj).or_else(|| typed::view(obj).map(|v| v.0)) {
                    return Ok(Input::Window(window(view).await?));
                }
                if typed::is_value(obj) {
                    let rows = typed::sequence(obj)?
                        .export_json()
                        .map_err(Error::runtime)?;
                    let lease = Remote::new(client.clone(), State::Local(rows));
                    let id = lease.id().await?;
                    uploads.push(lease);
                    return Ok(Input::Messages(id));
                }
                Ok(Input::Messages(remote(obj)?.id().await?))
            };
            let mut uploads = Vec::new();
            let request = async {
                let expected = || {
                    address
                        .clone()
                        .ok_or_else(|| Error::runtime("missing Agent"))
                };
                let op = match &command {
                    Command::Call {
                        name,
                        input,
                        options,
                    } => {
                        mcl_core::EffectStep::parse(name, options.clone())
                            .map_err(Error::runtime)?;
                        Op::Invoke(
                            expected()?,
                            (name.to_string(), options.clone()),
                            encode(input, &mut uploads).await?,
                        )
                    }
                    Command::Evaluate(input) => {
                        let expr = input.borrow::<Expr>()?;
                        if !Arc::ptr_eq(&client, &expr.0) {
                            return Err(Error::runtime("different expression targets"));
                        }
                        Op::Evaluate(expected()?, expr.2.clone())
                    }
                    Command::Materialize(view, _) => {
                        Op::Materialize(expected()?, window(view.clone()).await?)
                    }
                    Command::Single((op, input)) => {
                        let id = match input {
                            Some(obj) => Some(remote(obj)?.id().await?),
                            None => None,
                        };
                        Op::Host(op.clone(), id, address)
                    }
                    Command::Transaction(ops) => {
                        let mut statements = Vec::with_capacity(ops.len());
                        for (op, input) in ops {
                            let value = match input {
                                Some(obj) => Some(encode(obj, &mut uploads).await?),
                                None => None,
                            };
                            statements.push((op.clone(), value));
                        }
                        Op::BlockTransaction(
                            address.ok_or_else(|| Error::runtime("missing Agent"))?,
                            statements,
                        )
                    }
                };
                client.request(op).await
            };
            let result = match request.await {
                Ok(v) => v,
                Err(e) => {
                    return Ok(Err(failure(
                        "host",
                        MessageFailure::new("Unavailable", e.to_string()),
                    )));
                }
            };
            Ok(
                match serde_json::from_value(result).map_err(Error::external)? {
                    HostReply::Invocation(id, rows) => {
                        let end = rows
                            .as_array()
                            .ok_or_else(|| Error::runtime("invalid invocation output"))?
                            .len();
                        let source = lua.create_userdata(Remote::new(client, State::Handle(id)))?;
                        let single = matches!(
                            command,
                            Command::Call {
                                name: "inference",
                                ..
                            }
                        );
                        Ok(typed::materialized(
                            &lua,
                            rows,
                            single,
                            Some(typed::View::new(source, end)),
                        )?)
                    }
                    HostReply::Reference(id, len, single) => {
                        let source = lua.create_userdata(Remote::new(client, State::Handle(id)))?;
                        Ok(typed::reference(&lua, source, len, single)?)
                    }
                    HostReply::Message(id, len) => {
                        let source = lua.create_userdata(Remote::new(client, State::Handle(id)))?;
                        Ok(typed::reference(&lua, source, len, false)?)
                    }
                    HostReply::Value(value) => match command {
                        Command::Materialize(view, single) => {
                            Ok(typed::materialized(&lua, value, single, Some(view))?)
                        }
                        _ => Ok(host_value(&lua, value)?),
                    },
                    HostReply::Failure(e) => Err(e),
                },
            )
        }
    })?;
    let target = client.clone();
    callbacks.set(
        "message_expression",
        lua.create_function(move |_, values| {
            let [LuaValue::String(text)] = args(values)? else {
                return Err(Error::runtime("expected expression text"));
            };
            let text = text.to_str()?.to_string();
            Ok(Expr(
                target.clone(),
                Expression::parse(&text).map_err(Error::external)?,
                vec![Token::Text(text)],
            ))
        })?,
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn message_handles_are_private_bounded_and_revocable() {
        let mut first = Handles::default();
        let mut second = Handles::default();
        let msg = from_table(&json!([{"type":"user","content":"private"}])).unwrap();
        let id = first.insert(msg.clone()).unwrap();
        let other = second.insert(msg.clone()).unwrap();
        assert!(first.get(other).is_err() && second.get(id).is_err());
        second.release(vec![id]);
        assert_eq!(first.get(id).unwrap(), msg);
        for _ in 1..MAX_HANDLES {
            first.insert(msg.clone()).unwrap();
        }
        assert!(first.insert(msg.clone()).is_err());
        first.release(vec![id, id]);
        let new_id = first.insert(msg).unwrap();
        assert_ne!(id, new_id);
        assert!(first.get(id).is_err());
        assert!(from_table(&json!([{"type":"user","content":"x","sequence":null}])).is_err());
        assert!(serde_json::from_value::<Request>(
            json!({"release":[],"op":{"FromTable":[]},"task_id":"another"})
        )
        .is_err());
    }
}
