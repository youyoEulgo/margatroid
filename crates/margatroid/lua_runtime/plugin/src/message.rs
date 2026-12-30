//! Lua message values and operations bound to one host.
use futures_util::future::BoxFuture;
use lua_runtime_core::host::{
    args, bounds, data, host_value, install_operations, integer, message_failure, table_outcome,
};
use margatroid_message::{AgentMessage, MessageSequence};
use mcl_core::{Effect, EffectStep, Expression, MclSource, MessageAction, MessageGateway};
use mcl_core::{HostAction, HostOutput};
use mlua::{
    AnyUserData, Error, Lua, MetaMethod, MultiValue, Result, Table, UserData, UserDataMethods,
    Value,
};
use serde_json::json;
use std::sync::Arc;

pub use mcl_core::MessageFailure as Failure;

pub type Computation = BoxFuture<'static, std::result::Result<MessageSequence, Failure>>;

/// Implementations own the execution identity, admission and cleanup of each operation.
pub trait Host: Send + Sync + 'static {
    fn address(&self) -> Option<&str> {
        None
    }
    fn host(
        &self,
        _action: HostAction,
    ) -> BoxFuture<'static, std::result::Result<HostOutput, Failure>> {
        Box::pin(async { Err(Failure::new("Unavailable", "host operation unavailable")) })
    }
    fn evaluate(&self, expression: Expression) -> Computation;
    fn execute(&self, step: Arc<EffectStep>, input: MessageSequence) -> Computation;
}

pub(crate) struct GatewayHost {
    pub gateway: MessageGateway,
    pub identity: lua_runtime_core::LuaExecutionIdentity,
}

impl GatewayHost {
    fn source(&self) -> MclSource {
        MclSource::Entity {
            entity: self.identity.source,
            address: self.identity.address.clone(),
            instance: Some(self.identity.instance.clone()),
        }
    }
    fn call(&self, action: MessageAction) -> Computation {
        let gateway = self.gateway.clone();
        let owner = self.identity.source;
        let source = self.source();
        let cancel = self.identity.cancel.child_token();
        Box::pin(async move { gateway.call(source, owner, cancel, action).await })
    }
}

impl Host for GatewayHost {
    fn address(&self) -> Option<&str> {
        Some(&self.identity.address)
    }
    fn host(
        &self,
        action: HostAction,
    ) -> BoxFuture<'static, std::result::Result<HostOutput, Failure>> {
        let gateway = self.gateway.clone();
        let owner = self.identity.source;
        let source = self.source();
        let cancel = self.identity.cancel.child_token();
        Box::pin(async move { gateway.host(source, owner, cancel, action).await })
    }

    fn evaluate(&self, expression: Expression) -> Computation {
        self.call(MessageAction::Evaluate(expression))
    }

    fn execute(&self, step: Arc<EffectStep>, input: MessageSequence) -> Computation {
        self.call(MessageAction::Execute(step, input))
    }
}

#[derive(Clone)]
struct Bound<T>(Arc<dyn Host>, T);
struct Plan(Effect);
struct Outcome(std::result::Result<Bound<MessageSequence>, serde_json::Value>);

fn failure(stage: &str, step: Option<usize>, e: Failure) -> serde_json::Value {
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

impl UserData for Outcome {
    fn add_methods<M: UserDataMethods<Self>>(m: &mut M) {
        m.add_method("unwrap", |lua, this, values| {
            let [] = args(values)?;
            match &this.0 {
                Ok(msg) => Ok((
                    Value::UserData(lua.create_userdata(msg.clone())?),
                    Value::Nil,
                )),
                Err(e) => Ok((Value::Nil, data::to_lua(lua, e.clone())?)),
            }
        });
    }
}
impl UserData for Plan {
    fn add_methods<M: UserDataMethods<Self>>(m: &mut M) {
        m.add_meta_function(
            MetaMethod::Shr,
            |_, (lhs, rhs): (AnyUserData, AnyUserData)| {
                let left = lhs.borrow::<Self>()?.0.clone();
                left.then(&rhs.borrow::<Self>()?.0)
                    .map(Self)
                    .map_err(Error::runtime)
            },
        );
    }
}
impl UserData for Bound<Expression> {
    fn add_methods<M: UserDataMethods<Self>>(m: &mut M) {
        m.add_meta_function(
            MetaMethod::Add,
            |_, (lhs, rhs): (AnyUserData, AnyUserData)| {
                let this = lhs.borrow::<Self>()?.clone();
                let other = rhs.borrow::<Self>()?;
                if !Arc::ptr_eq(&this.0, &other.0) {
                    return Err(Error::runtime("different expression targets"));
                }
                Ok(Self(
                    this.0.clone(),
                    this.1.concat(&other.1).map_err(Error::external)?,
                ))
            },
        );
        m.add_meta_method(MetaMethod::Index, |_, this, key| {
            Ok(Self(
                this.0.clone(),
                this.1.index(integer(key)?).map_err(Error::external)?,
            ))
        });
        m.add_method("slice", |_, this, values| {
            let (a, b) = bounds(values)?;
            Ok(Self(
                this.0.clone(),
                this.1.slice(a, b).map_err(Error::external)?,
            ))
        });
        m.add_async_function(
            "eval",
            |_, (object, values): (AnyUserData, MultiValue)| async move {
                let this = object.borrow::<Self>()?.clone();
                let [] = args(values)?;
                let result = this.0.evaluate(this.1.clone()).await;
                Ok(Outcome(
                    result
                        .map(|msg| Bound(this.0.clone(), msg))
                        .map_err(|e| failure("eval", None, e)),
                ))
            },
        );
    }
}
async fn materialize(msg: MessageSequence) -> Result<MessageSequence> {
    tokio::task::spawn_blocking(move || msg.materialize())
        .await
        .map_err(Error::external)?
        .map_err(Error::runtime)
}

impl UserData for Bound<MessageSequence> {
    fn add_methods<M: UserDataMethods<Self>>(m: &mut M) {
        m.add_meta_function(
            MetaMethod::Add,
            |_, (lhs, rhs): (AnyUserData, AnyUserData)| {
                let this = lhs.borrow::<Self>()?.clone();
                let other = rhs.borrow::<Self>()?;
                if !Arc::ptr_eq(&this.0, &other.0) {
                    return Err(Error::runtime("different message targets"));
                }
                if this.1.len().saturating_add(other.1.len()) > 65_536 {
                    return Err(Error::runtime("message sequence too long"));
                }
                Ok(Self(this.0.clone(), this.1.concat(&other.1)))
            },
        );
        m.add_meta_method(MetaMethod::Index, |_, this, key| {
            let msg = this
                .1
                .index(integer(key)?)
                .ok_or_else(|| Error::runtime("message index out of bounds"))?;
            Ok(Self(this.0.clone(), msg))
        });
        m.add_method("slice", |_, this, values| {
            let (a, b) = bounds(values)?;
            Ok(Self(this.0.clone(), this.1.slice(a, b)))
        });
        m.add_async_function(
            "run",
            |_, (object, values): (AnyUserData, MultiValue)| async move {
                let this = object.borrow::<Self>()?.clone();
                let [Value::UserData(plan)] = args(values)? else {
                    return Err(Error::runtime("expected Effect"));
                };
                let plan = plan.borrow::<Plan>()?.0.clone();
                let result = plan
                    .run(this.1.clone(), |step, msg| this.0.execute(step, msg))
                    .await;
                Ok(Outcome(
                    result
                        .map(|msg| Self(this.0.clone(), msg))
                        .map_err(|e| failure(e.stage, Some(e.step), e.error)),
                ))
            },
        );
        m.add_method("len", |_, this, values| {
            let [] = args(values)?;
            Ok(this.1.len())
        });
        m.add_method("empty", |_, this, values| {
            let [] = args(values)?;
            Ok(this.1.empty())
        });
        for (name, check) in [
            (
                "has_data",
                AgentMessage::has_data as fn(&AgentMessage) -> bool,
            ),
            ("has_reasoning", AgentMessage::has_reasoning),
            ("has_tool_calls", AgentMessage::has_tool_calls),
        ] {
            m.add_async_method(name, move |_, this, values| async move {
                let [] = args(values)?;
                let msg = this.1.clone();
                tokio::task::spawn_blocking(move || msg.try_any(check))
                    .await
                    .map_err(Error::external)?
                    .map_err(Error::runtime)
            });
        }
        for name in ["kind", "content", "tag"] {
            m.add_async_method(name, move |lua, this, values| async move {
                let [] = args(values)?;
                let msg = materialize(this.1.clone()).await?;
                let [one] = msg.items() else {
                    return Err(Error::runtime("expected one message"));
                };
                let value = lua_runtime_core::message_property!(one.as_ref(), name, AgentMessage);
                if value.is_null() {
                    Ok(Value::Nil)
                } else {
                    data::to_lua(&lua, value)
                }
            });
        }
        for name in ["stop_reason", "usage"] {
            m.add_async_method(name, move |lua, this, values| async move {
                let [] = args(values)?;
                let msg = materialize(this.1.clone()).await?;
                if let [one] = msg.items()
                    && let AgentMessage::Assistant {
                        stop_reason, usage, ..
                    } = one.as_ref()
                {
                    return match name {
                        "stop_reason" if stop_reason.is_some() => {
                            data::to_lua(&lua, json!(stop_reason))
                        }
                        "usage" if usage.is_some() => data::to_lua(&lua, json!(usage)),
                        _ => Ok(Value::Nil),
                    };
                }
                Err(Error::runtime("expected one assistant message"))
            });
        }
        m.add_async_method("to_table", |lua, this, values| async move {
            let [] = args(values)?;
            let msg = this.1.clone();
            let result = tokio::task::spawn_blocking(move || msg.export_json())
                .await
                .map_err(Error::external)
                .and_then(|r| r.map_err(Error::runtime));
            table_outcome(&lua, result)
        });
    }
}

pub fn install(lua: &Lua, callbacks: &Table, host: Arc<dyn Host>) -> Result<()> {
    let target = host.clone();
    lua.set_app_data(lua_runtime_core::host::execution::CallCheck(
        |name, options| {
            mcl_core::EffectStep::parse(name, options)
                .map(|_| ())
                .map_err(Error::runtime)
        },
    ));
    lua.set_app_data(lua_runtime_core::host::execution::ExpressionCheck(|obj| {
        obj.borrow::<Bound<Expression>>()
            .ok()
            .map(|v| v.1.is_single())
    }));
    lua.set_app_data(lua_runtime_core::host::execution::BlockInputCheck(
        |input| {
            input.is::<Bound<MessageSequence>>()
                || input.borrow::<Bound<Expression>>().is_ok_and(|expr| {
                    expr.1
                        .references()
                        .iter()
                        .all(|key| matches!(key, mcl_core::Reference::Block(_)))
                })
        },
    ));
    install_operations(lua, callbacks, move |lua, address, command| {
        let target = target.clone();
        async move {
            use lua_runtime_core::host::execution::Command;
            use mcl_core::{BlockInput, BlockOperation};
            if address
                .as_deref()
                .zip(target.address())
                .is_some_and(|(a, b)| a != b)
            {
                return Err(Error::runtime("different Agent target"));
            }
            let mut remaining = 65536usize;
            let sequence = |object: AnyUserData| {
                let bound = object.borrow::<Bound<MessageSequence>>()?;
                if !Arc::ptr_eq(&target, &bound.0) {
                    return Err(Error::runtime("different message targets"));
                }
                Ok(bound.1.clone())
            };
            use lua_runtime_core::host::message as typed;
            let select = |v: typed::View| -> Result<MessageSequence> {
                let mut parts = Vec::with_capacity(v.0.len());
                for w in v.0 {
                    let source = w.source.borrow::<Bound<MessageSequence>>()?;
                    if !Arc::ptr_eq(&target, &source.0) {
                        return Err(Error::runtime("different message targets"));
                    }
                    parts.push(source.1.slice(Some(w.start as i64), Some(w.end as i64)));
                }
                Ok(MessageSequence::join(parts))
            };
            let input = |obj: AnyUserData| -> Result<BlockInput> {
                if obj.is::<Bound<Expression>>() {
                    let expr = obj.borrow::<Bound<Expression>>()?;
                    if !Arc::ptr_eq(&target, &expr.0) {
                        return Err(Error::runtime("different expression targets"));
                    }
                    return Ok(BlockInput::Expression(expr.1.clone()));
                }
                let rows = if let Some(v) =
                    typed::origin(&obj).or_else(|| typed::view(&obj).map(|v| v.0))
                {
                    select(v)?
                } else if typed::is_value(&obj) {
                    typed::sequence(&obj)?
                } else {
                    sequence(obj)?
                };
                Ok(BlockInput::Messages(rows))
            };
            let action = match command {
                Command::Call {
                    name,
                    input: arg,
                    options,
                } => {
                    let step = EffectStep::parse(name, options).map_err(Error::runtime)?;
                    let action = HostAction::Invoke {
                        step,
                        input: input(arg)?,
                    };
                    return match target.host(action).await {
                        Ok(HostOutput::Message(msg)) => {
                            let len = msg.len();
                            let source = lua.create_userdata(Bound(target, msg.clone()))?;
                            let rows = match tokio::task::spawn_blocking(move || msg.export_json())
                                .await
                                .map_err(|e| e.to_string())
                                .and_then(|value| value)
                            {
                                Ok(rows) => rows,
                                Err(error) => {
                                    return Ok(Err(failure(
                                        name,
                                        None,
                                        Failure::new("CommitUnknown", error),
                                    )));
                                }
                            };
                            Ok(Ok(typed::materialized(
                                &lua,
                                rows,
                                name == "inference",
                                Some(typed::View::new(source, len)),
                            )?))
                        }
                        Ok(_) => Err(Error::runtime("invalid invocation result")),
                        Err(e) => Ok(Err(failure(name, None, e))),
                    };
                }
                Command::Evaluate(input) => {
                    let expr = input.borrow::<Bound<Expression>>()?.clone();
                    if !Arc::ptr_eq(&target, &expr.0) {
                        return Err(Error::runtime("different expression targets"));
                    }
                    let single = expr.1.is_single();
                    return match target.evaluate(expr.1).await {
                        Ok(msg) => {
                            let len = msg.len();
                            let source = lua.create_userdata(Bound(target, msg))?;
                            Ok(Ok(typed::reference(&lua, source, len, single)?))
                        }
                        Err(e) => Ok(Err(failure("eval", None, e))),
                    };
                }
                Command::Materialize(view, single) => {
                    return match target
                        .host(HostAction::Materialize(select(view.clone())?))
                        .await
                    {
                        Ok(HostOutput::Value(rows)) => {
                            Ok(Ok(typed::materialized(&lua, rows, single, Some(view))?))
                        }
                        Ok(_) => Err(Error::runtime("invalid materialize response")),
                        Err(e) => Ok(Err(failure("materialize", None, e))),
                    };
                }
                Command::Single((op, input)) => {
                    let message = input.map(sequence).transpose()?;
                    lua_runtime_core::decode_host_action!(op, message, HostAction)
                        .ok_or_else(|| Error::runtime("invalid host operation"))?
                }
                Command::Transaction(ops) => {
                    let mut statements = Vec::with_capacity(ops.len());
                    for (op, arg) in ops {
                        let message = arg.map(&input).transpose()?;
                        if let Some(BlockInput::Messages(rows)) = &message {
                            remaining = remaining
                                .checked_sub(rows.len())
                                .ok_or_else(|| Error::runtime("too many input messages"))?;
                        }
                        statements.push(
                            lua_runtime_core::decode_block_operation!(op, message, BlockOperation)
                                .ok_or_else(|| Error::runtime("invalid Block operation"))?,
                        );
                    }
                    HostAction::BlockTransaction(statements)
                }
            };
            Ok(match target.host(action).await {
                Ok(HostOutput::Message(msg)) => {
                    Ok(Value::UserData(lua.create_userdata(Bound(target, msg))?))
                }
                Ok(HostOutput::Value(value)) => Ok(host_value(&lua, value)?),
                Err(e) => Err(failure("host", None, e)),
            })
        }
    })?;
    let target = host.clone();
    callbacks.set(
        "mcl_expression",
        lua.create_function(move |_, values| {
            let [Value::String(text)] = args(values)? else {
                return Err(Error::runtime("expected expression text"));
            };
            Ok(Bound(
                target.clone(),
                Expression::parse(&text.to_str()?).map_err(Error::external)?,
            ))
        })?,
    )?;
    callbacks.set(
        "mcl_effect",
        lua.create_function(|lua, values: MultiValue| {
            let mut values = values.into_vec();
            let options = if values.len() == 2 {
                let Some(Value::Table(table)) = values.pop() else {
                    return Err(Error::runtime("expected options table"));
                };
                let serde_json::Value::Object(options) =
                    data::from_lua_object(lua, Value::Table(table))?
                else {
                    return Err(Error::runtime("expected options object"));
                };
                options
            } else {
                Default::default()
            };
            let [Value::String(name)] = values.as_slice() else {
                return Err(Error::runtime("expected effect name"));
            };
            Effect::new(&name.to_str()?, options)
                .map(Plan)
                .map_err(Error::runtime)
        })?,
    )?;
    callbacks.set(
        "message_from_table",
        lua.create_function(move |lua, values| {
            let [Value::Table(table)] = args(values)? else {
                return Err(Error::runtime("expected message array"));
            };
            let value = data::from_lua(lua, Value::Table(table))?;
            let rows = value
                .as_array()
                .ok_or_else(|| Error::runtime("expected message array"))?;
            if rows.len() > 65_536 || rows.iter().any(|row| row.get("sequence").is_some()) {
                return Err(Error::runtime("invalid message count or explicit sequence"));
            }
            Ok(Bound(
                host.clone(),
                serde_json::from_value::<MessageSequence>(value).map_err(Error::external)?,
            ))
        })?,
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use lua_runtime_core::host::{HostDefinition, HostKind, Margatroid};
    use mcl_core::Reference;
    use std::sync::Mutex;

    #[derive(Default)]
    struct Example(Mutex<Vec<&'static str>>);
    impl Host for Example {
        fn evaluate(&self, expression: Expression) -> Computation {
            self.0.lock().unwrap().push("eval");
            Box::pin(async move {
                let msg =
                    serde_json::from_value(json!([{"type":"user","content":"input"}])).unwrap();
                expression
                    .eval(&[(Reference::Block("ctx".into()), msg)].into())
                    .map_err(|e| Failure {
                        kind: "Missing".into(),
                        message: e.to_string(),
                        retryable: false,
                        request_id: None,
                        details: None,
                    })
            })
        }
        fn execute(&self, step: Arc<EffectStep>, input: MessageSequence) -> Computation {
            self.0.lock().unwrap().push(step.name());
            Box::pin(async move {
                if let EffectStep::Inference { turn, .. } = step.as_ref() {
                    assert_eq!(turn.as_deref(), Some("turn"));
                    assert_eq!(input.len(), 1);
                    Ok(serde_json::from_value(
                        json!([{"type":"assistant","content":"answer","stop_reason":"completed"}]),
                    )
                    .unwrap())
                } else {
                    assert!(matches!(
                        materialize(input).await.unwrap().items()[0].as_ref(),
                        AgentMessage::Assistant { .. }
                    ));
                    Err(Failure {
                        kind: "Closed".into(),
                        message: "closed".into(),
                        retryable: false,
                        request_id: None,
                        details: None,
                    })
                }
            })
        }
    }
    fn bind(lua: &Lua, host: Arc<Example>) -> Result<()> {
        let object = Margatroid::install(
            lua,
            HostDefinition {
                kind: HostKind::Driver,
                context: json!({}),
            },
        )?;
        let callbacks = lua.create_table()?;
        install(lua, &callbacks, host)?;
        Margatroid::enable(&object, callbacks)
    }
    #[test]
    fn materialized_values_have_distinct_shapes_without_host_calls() -> Result<()> {
        let lua = Lua::new();
        let host = Arc::new(Example::default());
        bind(&lua, host.clone())?;
        lua.load(r#"
            local msg = margatroid.message
            local fields = {content='hello',tag={id=1}}
            local user = msg:user(fields)
            fields.tag.id = 2
            assert(user:tag().id == 1 and user:content() == 'hello')
            local answer = msg:assistant({content='ok',stop_reason='completed'})
            local tool = msg:tool_call({tool_name='name',tool_call_id='id',failed=false,content='result'})
            local seq = msg:sequence({user}) + answer + tool
            assert(seq:len()==3 and seq[-1]:kind()=='tool_call')
            assert(seq[1]:stop_reason()=='completed' and seq:slice(1,2):len()==1)
            assert(seq:to_table()[2].content=='ok' and seq[0]:to_table().content=='hello')
            assert(not pcall(function() return seq[3] end))
            assert(not pcall(function() msg:sequence({seq}) end))
            assert(not pcall(function() msg:user({type='system',content='x'}) end))
        "#).exec()?;
        assert!(host.0.lock().unwrap().is_empty());
        Ok(())
    }

    #[tokio::test]
    async fn deferred_reads_are_blocking_pool_only_and_report_failures() -> Result<()> {
        struct Pages(std::thread::ThreadId, Mutex<Vec<Vec<usize>>>);
        impl margatroid_message::PageSource<Arc<AgentMessage>> for Pages {
            fn load(
                &self,
                indices: &[usize],
            ) -> std::result::Result<Vec<Arc<AgentMessage>>, String> {
                assert_ne!(self.0, std::thread::current().id());
                self.1.lock().unwrap().push(indices.to_vec());
                Err("missing page".into())
            }
        }
        let pages = Arc::new(Pages(std::thread::current().id(), Mutex::default()));
        let lua = Lua::new();
        let msg = MessageSequence::deferred(pages.clone(), 2);
        lua.globals()
            .set("msg", Bound(Arc::new(Example::default()), msg))?;
        lua.load(
            r#"
            assert(msg:len()==2 and not msg:empty())
            local one = (msg+msg):slice(1,3)[0]
            assert(one:len()==1)
            local rows,err = one:to_table():unwrap()
            assert(not rows and err.message:find('missing page'))
            for _,name in ipairs({'has_data','content','usage'}) do
                local ok,e = pcall(function() return one[name](one) end)
                assert(not ok and tostring(e):find('missing page'))
            end
        "#,
        )
        .exec_async()
        .await?;
        assert_eq!(*pages.1.lock().unwrap(), vec![vec![1]; 4]);
        Ok(())
    }

    #[tokio::test]
    async fn explicit_boundaries_and_short_circuit() -> Result<()> {
        let lua = Lua::new();
        let host = Arc::new(Example::default());
        bind(&lua, host.clone())?;
        lua.load(
            r#"
            m = margatroid.mcl
            ctx = m:expression('ctx')
            opts = {turn='turn'}
            infer = m:effect('inference',opts)
            opts.turn = 'changed'
            pipe = infer >> m:effect('toolcall') >> infer
            repeated = infer >> infer
        "#,
        )
        .exec()?;
        assert!(host.0.lock().unwrap().is_empty());
        lua.load(
            r#"
            local result = (ctx + ctx)[-1]:eval()
            local msg, err = result:unwrap()
            assert(not err and msg:len()==1 and not msg:empty())
            local t, conversion_error=msg:to_table():unwrap()
            assert(not conversion_error and msg:kind()=='user' and msg:content()=='input')
            assert(not msg:has_data() and not msg:has_reasoning())
            t[1].content='changed'
            assert(result:unwrap():to_table():unwrap()[1].content=='input')
            assert((msg + msg):slice(1,nil):len()==1)
            local out, failure = msg:run(pipe):unwrap()
            assert(not out and failure.stage=='toolcall' and failure.step==2)
            local answer = assert(msg:run(infer):unwrap())
            assert(answer:stop_reason()=='completed' and not answer:has_tool_calls())
            local missing, reason = m:expression('absent'):eval():unwrap()
            assert(missing==nil and reason.stage=='eval' and reason.step==nil)
            assert(margatroid.message:from_table({}):empty())
            assert(not pcall(function() return ctx + msg end))
            assert(not pcall(function() return msg + ctx end))
            assert(not pcall(function() msg:run() end))
            assert(not pcall(function() msg:run(infer, infer) end))
            assert(not pcall(function() ctx:run(infer) end))
            assert(not pcall(function() result:run(infer) end))
            assert(not pcall(function() m:effect('eval') end))
        "#,
        )
        .exec_async()
        .await?;
        assert_eq!(
            *host.0.lock().unwrap(),
            ["eval", "inference", "toolcall", "inference", "eval"]
        );
        bind(&lua, Arc::new(Example::default()))?;
        lua.load("assert(not pcall(function() return ctx + margatroid.mcl:expression('ctx') end))")
            .exec()
    }
}
