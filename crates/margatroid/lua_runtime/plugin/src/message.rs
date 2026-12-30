//! Lua message values and operations bound to one host.
use futures_util::future::BoxFuture;
use lua_runtime_core::host::{
    args, bounds, host_value, install_operations, integer, message_failure,
};
#[cfg(test)]
use margatroid_message::AgentMessage;
use margatroid_message::MessageSequence;
use mcl_core::{EffectStep, Expression, MclSource, MessageAction, MessageGateway};
use mcl_core::{HostAction, HostOutput};
use mlua::{AnyUserData, Error, Lua, MetaMethod, Result, Table, UserData, UserDataMethods, Value};
#[cfg(test)]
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
}

#[derive(Clone)]
struct Bound<T>(Arc<dyn Host>, T);
fn failure(stage: &str, e: Failure) -> serde_json::Value {
    message_failure(
        stage,
        &e.kind,
        &e.message,
        e.retryable,
        e.details,
        e.request_id,
    )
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
    }
}
impl UserData for Bound<MessageSequence> {}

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
                        Err(e) => Ok(Err(failure(name, e))),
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
                        Err(e) => Ok(Err(failure("eval", e))),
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
                        Err(e) => Ok(Err(failure("materialize", e))),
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
                    let len = msg.len();
                    Ok(typed::reference(
                        &lua,
                        lua.create_userdata(Bound(target, msg))?,
                        len,
                        false,
                    )?)
                }
                Ok(HostOutput::Value(value)) => Ok(host_value(&lua, value)?),
                Err(e) => Err(failure("host", e)),
            })
        }
    })?;
    let target = host.clone();
    callbacks.set(
        "message_expression",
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
        fn host(
            &self,
            action: HostAction,
        ) -> BoxFuture<'static, std::result::Result<HostOutput, Failure>> {
            match action {
                HostAction::Materialize(rows) => Box::pin(async move {
                    tokio::task::spawn_blocking(move || rows.export_json())
                        .await
                        .unwrap()
                        .map(HostOutput::Value)
                        .map_err(|e| Failure::new("ReadFailed", e))
                }),
                HostAction::Invoke {
                    step,
                    input: mcl_core::MessageInput::Messages(input),
                } => {
                    self.0.lock().unwrap().push(step.name());
                    Box::pin(async move {
                        if let EffectStep::Inference { turn, .. } = step {
                            assert_eq!(turn.as_deref(), Some("turn"));
                            assert_eq!(input.len(), 1);
                            Ok(HostOutput::Message(serde_json::from_value(json!([{"type":"assistant","content":"answer","stop_reason":"completed"}])).unwrap()))
                        } else {
                            assert!(matches!(
                                input.items()[0].as_ref(),
                                AgentMessage::Assistant { .. }
                            ));
                            Err(Failure::new("Closed", "closed"))
                        }
                    })
                }
                _ => panic!("unexpected command"),
            }
        }
    }
    fn bind(lua: &Lua, host: Arc<Example>) -> Result<()> {
        let object = Margatroid::install(
            lua,
            HostDefinition {
                kind: HostKind::Driver,
                context: json!({"task_address":"/example"}),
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
        let host = Arc::new(Example::default());
        bind(&lua, host.clone())?;
        let source = lua.create_userdata(Bound(host as Arc<dyn Host>, msg))?;
        lua.globals().set(
            "msg",
            lua_runtime_core::host::message::reference(&lua, source, 2, false)?,
        )?;
        lua.load(
            r#"
            local a=margatroid:current_agent()
            local one=(msg+msg):slice(1,3)[0]
            assert(not pcall(function() one:content() end))
            local ok,err=pcall(a.run,a,margatroid.execution.message:materialize(one))
            assert(not ok and err.message:find('missing page'))
        "#,
        )
        .exec_async()
        .await?;
        assert_eq!(*pages.1.lock().unwrap(), vec![vec![1]]);
        Ok(())
    }

    #[tokio::test]
    async fn explicit_boundaries_and_short_circuit() -> Result<()> {
        let lua = Lua::new();
        let host = Arc::new(Example::default());
        bind(&lua, host.clone())?;
        lua.load(
            r#"
            agent=margatroid:current_agent()
            exc=margatroid.execution
            ctx=margatroid.message:expression('ctx')
            assert(not pcall(function() ctx:eval() end))
            select_input=exc.message:eval((ctx+ctx)[-1])
        "#,
        )
        .exec()?;
        assert!(host.0.lock().unwrap().is_empty());
        lua.load(r#"
            local ref=agent:run(select_input)
            local msg=agent:run(exc.message:materialize(ref))
            assert(msg:content()=='input')
            local opts={turn='turn'}
            local infer=exc.inference:call(ref,opts)
            opts.turn='changed'
            local answer=agent:run(infer)
            local ok,err=pcall(agent.run,agent,exc.tools:call(answer))
            assert(not ok and err.kind=='Closed' and err.stage=='toolcall')
            assert(agent:run(infer):stop_reason()=='completed')
            local found,e=pcall(agent.run,agent,exc.message:eval(margatroid.message:expression('absent')))
            assert(not found and e.stage=='eval')
            assert(not pcall(function() return ctx+msg end))
            assert(not pcall(function() return msg+ctx end))
            assert(not pcall(function() return infer >> infer end))
        "#).exec_async().await?;
        assert_eq!(
            *host.0.lock().unwrap(),
            ["eval", "inference", "toolcall", "inference", "eval"]
        );
        bind(&lua, Arc::new(Example::default()))?;
        lua.load(
            "assert(not pcall(function() return ctx + margatroid.message:expression('ctx') end))",
        )
        .exec()
    }
}
