//! Private to one runner exchange. Neither task references nor routing identities are wire inputs.
use super::{Caller, HostRequest, error, host_request};
use crate::types::{HostFrame, RunnerFrame, SharedBridge, ToolExecutionContext};
use app_runtime_plugin::RuntimeEventSender;
use core_plugin::Entity;
use lua_runtime_core::host::data;
use margatroid_message::{AgentMessage, Message};
use mcl_core::{Effect, Expression, MessageAction, MessageFailure};
use mlua::{
    AnyUserData, Error, Lua, MetaMethod, MultiValue, Result as LuaResult, Table, UserData,
    UserDataMethods, Value as LuaValue,
};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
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
    FromTable(Value),
    Inspect(Id, String),
    Add(Id, Id),
    Index(Id, i64),
    Slice(Id, Option<i64>, Option<i64>),
    Eval(Vec<Token>),
    Run(Id, Vec<Step>),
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

fn from_table(value: &Value) -> Result<Message, ToolError> {
    let rows = value
        .as_array()
        .ok_or_else(|| invalid("expected message array"))?;
    if rows.len() > MAX_ITEMS || rows.iter().any(|row| row.get("sequence").is_some()) {
        return Err(invalid("invalid message count or explicit sequence"));
    }
    Message::deserialize(value).map_err(invalid)
}

#[derive(Default)]
struct Handles(HashMap<Id, Message>);

impl Handles {
    fn release(&mut self, ids: Vec<Id>) {
        for id in ids {
            self.0.remove(&id);
        }
    }
    fn get(&self, id: Id) -> Result<Message, ToolError> {
        self.0
            .get(&id)
            .cloned()
            .ok_or_else(|| invalid("unknown message handle"))
    }

    fn insert(&mut self, msg: Message) -> Result<Id, ToolError> {
        if self.0.len() >= MAX_HANDLES
            || msg.len() > MAX_ITEMS
            || self.0.values().map(Message::len).sum::<usize>() + msg.len() > 16 * MAX_ITEMS
        {
            return Err(invalid("message handle budget exceeded"));
        }
        let mut id = [0; 16];
        getrandom::fill(&mut id).map_err(invalid)?;
        if self.0.contains_key(&id) {
            return Err(invalid("message handle collision"));
        }
        self.0.insert(id, msg);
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

    async fn call(&self, action: MessageAction) -> Result<Message, MessageFailure> {
        let (gateway, source, target, session) = host_request(&self.world, |reply| {
            HostRequest::Message(
                Caller(self.owner, self.task.clone(), self.handle.clone()),
                reply,
            )
        })
        .await
        .map_err(|e| MessageFailure::new("Unavailable", e.to_string()))?;
        let key = (target, session);
        if self.target.get_or_init(|| key.clone()) != &key {
            return Err(MessageFailure::new(
                "Unavailable",
                "message target changed during execution",
            ));
        }
        gateway
            .call(source, target, self.cancel.clone(), action)
            .await
    }

    fn get(&self, id: Id) -> Result<Message, ToolError> {
        self.handles.lock().unwrap().get(id)
    }

    async fn dispatch(&self, request: Request) -> Result<Value, ToolError> {
        if self.cancel.is_cancelled() {
            return Err(invalid("message session closed"));
        }
        {
            let mut handles = self.handles.lock().unwrap();
            handles.release(request.release);
            if handles.0.len() >= MAX_HANDLES && !matches!(request.op, Op::Inspect(..)) {
                return Err(invalid("message handle budget exceeded"));
            }
        }
        let msg = match request.op {
            Op::FromTable(value) => from_table(&value)?,
            Op::Inspect(id, method) => return inspect(self.get(id)?, &method),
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
    let mut value =
        json!({"stage":stage,"kind":e.kind,"message":e.message,"retryable":e.retryable});
    if let Some(step) = step {
        value["step"] = step.into();
    }
    if let Some(details) = e.details {
        value["details"] = details;
    }
    value
}

fn inspect(msg: Message, method: &str) -> Result<Value, ToolError> {
    Ok(match method {
        "len" => json!(msg.len()),
        "empty" => json!(msg.empty()),
        "has_data" => json!(msg.has_data()),
        "has_reasoning" => json!(msg.has_reasoning()),
        "has_tool_calls" => json!(msg.has_tool_calls()),
        "to_table" => serde_json::to_value(msg).map_err(invalid)?,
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

fn args<const N: usize>(values: MultiValue) -> LuaResult<[LuaValue; N]> {
    values
        .into_vec()
        .try_into()
        .map_err(|_| Error::runtime(format!("expected {N} arguments")))
}
fn integer(value: LuaValue) -> LuaResult<i64> {
    match value {
        LuaValue::Integer(n) => Ok(n),
        _ => Err(Error::runtime("expected integer index")),
    }
}
fn bounds(values: MultiValue) -> LuaResult<(Option<i64>, Option<i64>)> {
    let [a, b] = args(values)?;
    let bound = |v| {
        if matches!(v, LuaValue::Nil) {
            Ok(None)
        } else {
            integer(v).map(Some)
        }
    };
    Ok((bound(a)?, bound(b)?))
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
        for name in [
            "len",
            "empty",
            "has_data",
            "has_reasoning",
            "has_tool_calls",
            "stop_reason",
            "usage",
            "to_table",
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
        assert!(
            serde_json::from_value::<Request>(
                json!({"release":[],"op":{"Eval":[]},"task_id":"another"})
            )
            .is_err()
        );
    }
}
