//! Private to one runner exchange. Neither task references nor routing identities are wire inputs.
use super::{error, host_request, Caller, HostRequest};
use crate::types::{HostFrame, RunnerFrame, SharedBridge, ToolExecutionContext};
use app_runtime_plugin::RuntimeEventSender;
use core_plugin::Entity;
use lua_runtime_core::host::{
    args, bounds, data, host_value, install_operations, integer, message_failure, table_outcome,
    HostOperation,
};
use margatroid_message::{AgentMessage, MessageSequence};
use mcl_core::{Effect, Expression, MessageAction, MessageFailure};
use mcl_core::{HostAction, HostOutput};
use mlua::{
    AnyUserData, Error, Lua, MetaMethod, MultiValue, Result as LuaResult, Table, UserData,
    UserDataMethods, Value as LuaValue,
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
    Inspect(Id, String),
    Add(Id, Id),
    Index(Id, i64),
    Slice(Id, Option<i64>, Option<i64>),
    Eval(Vec<Token>),
    Run(Id, Vec<Step>),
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
    Message(Id),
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

    async fn call(&self, action: MessageAction) -> Result<MessageSequence, MessageFailure> {
        let (gateway, source, target, _) = self.route(None).await?;
        gateway
            .call(source, target, self.cancel.clone(), action)
            .await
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
                let id = match reserved {
                    Some((id, limit)) if msg.len() <= limit => {
                        handles.live.insert(id, msg);
                        id
                    }
                    _ => handles.insert(msg).map_err(unavailable)?,
                };
                Ok(HostReply::Message(id))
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
                    Op::Inspect(..) | Op::Host(..) | Op::BlockTransaction(..) | Op::Materialize(..)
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
                    Ok(HostReply::Message(id)) => {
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
                                    None,
                                    MessageFailure::new("CommitUnknown", e),
                                ))
                            }
                        }
                    }
                    Ok(_) => return Err(invalid("invalid invocation reply")),
                    Err(e) => HostReply::Failure(failure(&name, None, e)),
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
                    Err(e) => HostReply::Failure(failure("eval", None, e)),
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
                    .unwrap_or_else(|e| HostReply::Failure(failure("materialize", None, e)));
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
                    .unwrap_or_else(|e| HostReply::Failure(failure("host", None, e)));
                return serde_json::to_value(reply).map_err(invalid);
            }
            Op::Host(op, id, expected) => {
                let reply = self
                    .host(op, id, expected)
                    .await
                    .unwrap_or_else(|e| HostReply::Failure(failure("host", None, e)));
                return serde_json::to_value(reply).map_err(invalid);
            }
            Op::FromTable(value) => from_table(&value)?,
            Op::Inspect(id, method) => return inspect(self.get(id)?, &method).await,
            Op::Index(id, i) => self
                .get(id)?
                .index(i)
                .ok_or_else(|| invalid("message index out of bounds"))?,
            Op::Slice(id, a, b) => self.get(id)?.slice(a, b),
            Op::Add(a, b) => {
                let (a, b) = (self.get(a)?, self.get(b)?);
                if a.len() + b.len() > MAX_ITEMS {
                    return Err(invalid("message sequence too long"));
                }
                a.concat(&b)
            }
            Op::Eval(tokens) => match self
                .call(MessageAction::Evaluate(expression(tokens)?))
                .await
            {
                Ok(msg) => msg,
                Err(e) => return Ok(failure("eval", None, e)),
            },
            Op::Run(id, steps) => {
                let msg = self.get(id)?;
                if !(1..=256).contains(&steps.len()) {
                    return Err(invalid("invalid effect count"));
                }
                let mut effects = steps
                    .into_iter()
                    .map(|(name, options)| Effect::new(&name, options));
                let first = effects.next().unwrap().map_err(invalid)?;
                let plan = effects
                    .try_fold(first, |plan, next| plan.then(&next?))
                    .map_err(invalid)?;
                match plan
                    .run(msg, |step, input| {
                        self.call(MessageAction::Execute(step, input))
                    })
                    .await
                {
                    Ok(msg) => msg,
                    Err(e) => return Ok(failure(e.stage, Some(e.step), e.error)),
                }
            }
        };
        Ok(json!(self.handles.lock().unwrap().insert(msg)?))
    }
}

fn failure(stage: &str, step: Option<usize>, e: MessageFailure) -> Value {
    message_failure(
        stage,
        step,
        &e.kind,
        &e.message,
        e.retryable,
        e.details,
        e.request_id,
    )
}

async fn inspect(msg: MessageSequence, method: &str) -> Result<Value, ToolError> {
    match method {
        "len" => return Ok(json!(msg.len())),
        "empty" => return Ok(json!(msg.empty())),
        "to_table" => {
            return tokio::task::spawn_blocking(move || msg.export_json())
                .await
                .map_err(invalid)?
                .map_err(invalid)
        }
        "has_data" | "has_reasoning" | "has_tool_calls" => {
            let check: fn(&AgentMessage) -> bool = match method {
                "has_data" => AgentMessage::has_data,
                "has_reasoning" => AgentMessage::has_reasoning,
                _ => AgentMessage::has_tool_calls,
            };
            return tokio::task::spawn_blocking(move || msg.try_any(check))
                .await
                .map_err(invalid)?
                .map(Value::Bool)
                .map_err(invalid);
        }
        "kind" | "content" | "tag" | "stop_reason" | "usage" => (),
        _ => return Err(invalid("unknown message method")),
    }
    let msg = tokio::task::spawn_blocking(move || msg.materialize())
        .await
        .map_err(invalid)?
        .map_err(invalid)?;
    Ok(match method {
        "kind" | "content" | "tag" => {
            let [one] = msg.items() else {
                return Err(invalid("expected one message"));
            };
            lua_runtime_core::message_property!(one.as_ref(), method, AgentMessage)
        }
        "stop_reason" | "usage" => {
            let [one] = msg.items() else {
                return Err(invalid("expected one assistant message"));
            };
            let AgentMessage::Assistant {
                stop_reason, usage, ..
            } = one.as_ref()
            else {
                return Err(invalid("expected one assistant message"));
            };
            if method == "usage" {
                json!(usage)
            } else {
                json!(stop_reason)
            }
        }
        _ => return Err(invalid("unknown message method")),
    })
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
        if !matches!(op, Op::Inspect(..))
            && self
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

    async fn outcome(self: &Arc<Self>, op: Op) -> LuaResult<Outcome> {
        let result = self.request(op).await?;
        Ok(Outcome(if result.is_object() {
            Err(result)
        } else {
            Ok(self.remote(result)?)
        }))
    }

    fn remote(self: &Arc<Self>, value: Value) -> LuaResult<Remote> {
        Ok(Remote::new(
            self.clone(),
            State::Handle(serde_json::from_value(value).map_err(Error::external)?),
        ))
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
    async fn derive(&self, op: Op) -> LuaResult<Self> {
        let client = &self.0.client;
        client.remote(client.request(op).await?)
    }
}

struct Outcome(Result<Remote, Value>);
impl UserData for Outcome {
    fn add_methods<M: UserDataMethods<Self>>(m: &mut M) {
        m.add_method("unwrap", |lua, this, values| {
            let [] = args(values)?;
            match &this.0 {
                Ok(msg) => Ok((
                    LuaValue::UserData(lua.create_userdata(msg.clone())?),
                    LuaValue::Nil,
                )),
                Err(e) => Ok((LuaValue::Nil, data::to_lua(lua, e.clone())?)),
            }
        });
    }
}

struct Plan(Vec<Step>);
impl UserData for Plan {
    fn add_methods<M: UserDataMethods<Self>>(m: &mut M) {
        m.add_meta_function(
            MetaMethod::Shr,
            |_, (lhs, rhs): (AnyUserData, AnyUserData)| {
                let a = lhs.borrow::<Self>()?;
                let b = rhs.borrow::<Self>()?;
                if a.0.len() + b.0.len() > 256 {
                    return Err(Error::runtime("effect pipeline exceeds 256 steps"));
                }
                Ok(Self(a.0.iter().chain(&b.0).cloned().collect()))
            },
        );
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
        m.add_async_method("eval", |_, this, values| async move {
            let [] = args(values)?;
            this.0.outcome(Op::Eval(this.2.clone())).await
        });
    }
}

impl UserData for Remote {
    fn add_methods<M: UserDataMethods<Self>>(m: &mut M) {
        m.add_async_meta_function(
            MetaMethod::Add,
            |_, (lhs, rhs): (AnyUserData, AnyUserData)| async move {
                let a = lhs.borrow::<Self>()?.clone();
                let b = rhs.borrow::<Self>()?.clone();
                if !Arc::ptr_eq(&a.0.client, &b.0.client) {
                    return Err(Error::runtime("different message targets"));
                }
                a.derive(Op::Add(a.id().await?, b.id().await?)).await
            },
        );
        m.add_async_meta_method(MetaMethod::Index, |_, this, key| async move {
            let i = integer(key)?;
            this.derive(Op::Index(this.id().await?, i)).await
        });
        m.add_async_method("slice", |_, this, values| async move {
            let (a, b) = bounds(values)?;
            this.derive(Op::Slice(this.id().await?, a, b)).await
        });
        m.add_async_method("run", |_, this, values| async move {
            let [LuaValue::UserData(plan)] = args(values)? else {
                return Err(Error::runtime("expected Effect"));
            };
            let steps = plan.borrow::<Plan>()?.0.clone();
            this.0
                .client
                .outcome(Op::Run(this.id().await?, steps))
                .await
        });
        m.add_async_method("to_table", |lua, this, values| async move {
            let [] = args(values)?;
            let result = async {
                this.0
                    .client
                    .request(Op::Inspect(this.id().await?, "to_table".into()))
                    .await
            }
            .await;
            table_outcome(&lua, result)
        });
        for name in [
            "len",
            "empty",
            "has_data",
            "has_reasoning",
            "has_tool_calls",
            "kind",
            "content",
            "tag",
            "stop_reason",
            "usage",
        ] {
            m.add_async_method(name, move |lua, this, values| async move {
                let [] = args(values)?;
                let value = this
                    .0
                    .client
                    .request(Op::Inspect(this.id().await?, name.into()))
                    .await?;
                if value.is_null() {
                    Ok(LuaValue::Nil)
                } else {
                    data::to_lua(&lua, value)
                }
            });
        }
    }
}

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
                        None,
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
                    HostReply::Message(id) => Ok(LuaValue::UserData(
                        lua.create_userdata(Remote::new(client, State::Handle(id)))?,
                    )),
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
        "mcl_expression",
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
    callbacks.set(
        "mcl_effect",
        lua.create_function(|lua, values: MultiValue| {
            let values = values.into_vec();
            let (name, options) = match values.as_slice() {
                [LuaValue::String(name)] => (name, Map::new()),
                [LuaValue::String(name), LuaValue::Table(t)] => {
                    let Value::Object(options) =
                        data::from_lua_object(lua, LuaValue::Table(t.clone()))?
                    else {
                        return Err(Error::runtime("expected options object"));
                    };
                    (name, options)
                }
                _ => {
                    return Err(Error::runtime(
                        "expected effect name and optional options table",
                    ));
                }
            };
            let name = name.to_str()?.to_string();
            Effect::new(&name, options.clone()).map_err(Error::runtime)?;
            Ok(Plan(vec![(name, options)]))
        })?,
    )?;
    callbacks.set(
        "message_from_table",
        lua.create_function(move |lua, values| {
            let [LuaValue::Table(table)] = args(values)? else {
                return Err(Error::runtime("expected message array"));
            };
            let value = data::from_lua(lua, LuaValue::Table(table))?;
            from_table(&value).map_err(Error::external)?;
            Ok(Remote::new(client.clone(), State::Local(value)))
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
            json!({"release":[],"op":{"Eval":[]},"task_id":"another"})
        )
        .is_err());
    }
}
