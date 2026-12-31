//! Shared, local command builders. Userdata owns its inputs until run completes.
use super::{Callbacks, HostOperation, callback, operation};
use mlua::{
    AnyUserData, Error, Function, Lua, MultiValue, Result, UserData, UserDataFields,
    UserDataMethods,
};

pub type Statement = (HostOperation, Option<AnyUserData>);
#[derive(Clone)]
pub enum Command {
    Call {
        name: &'static str,
        input: AnyUserData,
        options: serde_json::Map<String, serde_json::Value>,
    },
    Evaluate(AnyUserData),
    Materialize(super::message::View, bool),
    Single(HostOperation),
    Transaction(Vec<Statement>),
}

// Adapters have distinct userdata for local sequences and remote leases. Do not
// allow arbitrary userdata (including the builder itself) to enter a command.
pub struct BlockInputCheck(pub fn(&AnyUserData) -> bool);
fn statement(lua: &Lua, key: &str, args: MultiValue) -> Result<Statement> {
    let stmt = operation(lua, key, args)?;
    if let Some(input) = &stmt.1 {
        if super::message::view(input).is_none()
            && !super::message::is_value(input)
            && !lua
                .app_data_ref::<BlockInputCheck>()
                .is_some_and(|check| (check.0)(input))
        {
            return Err(Error::runtime(
                "expected a message sequence or Block expression",
            ));
        }
    }
    Ok(stmt)
}

struct Plan(Command);
impl UserData for Plan {}
struct Transaction(Vec<Statement>);
const WRITES: &[&str] = &[
    "create", "set", "append", "insert", "remove", "clear", "move",
];
impl UserData for Transaction {
    fn add_methods<M: UserDataMethods<Self>>(methods: &mut M) {
        for &name in WRITES {
            methods.add_function(
                name,
                move |lua, (object, args): (AnyUserData, MultiValue)| {
                    let stmt = statement(lua, &format!("block_{name}"), args)?;
                    let mut tx = object.borrow_mut::<Self>()?;
                    if tx.0.len() >= 256 {
                        return Err(Error::runtime("too many Block operations"));
                    }
                    tx.0.push(stmt);
                    drop(tx);
                    Ok(object)
                },
            );
        }
    }
}

pub(super) struct Execution;
struct Messages;
impl UserData for Messages {
    fn add_methods<M: UserDataMethods<Self>>(m: &mut M) {
        m.add_method("eval", |lua, _, values| {
            let [mlua::Value::UserData(input)] = super::args(values)? else {
                return Err(Error::runtime("expected expression"));
            };
            if !lua
                .app_data_ref::<ExpressionCheck>()
                .is_some_and(|check| (check.0)(&input).is_some())
            {
                return Err(Error::runtime("expected expression"));
            }
            Ok(Plan(Command::Evaluate(input)))
        });
        m.add_method("materialize", |_, _, values| {
            let [mlua::Value::UserData(input)] = super::args(values)? else {
                return Err(Error::runtime("expected message reference"));
            };
            let (view, single) = super::message::view(&input)
                .ok_or_else(|| Error::runtime("expected message reference"))?;
            Ok(Plan(Command::Materialize(view, single)))
        });
    }
}
struct Block;
impl UserData for Block {
    fn add_methods<M: UserDataMethods<Self>>(methods: &mut M) {
        methods.add_method("transaction", |_, _, args: MultiValue| {
            let [] = super::args(args)?;
            Ok(Transaction(Vec::new()))
        });
        for &name in WRITES {
            methods.add_method(name, move |lua, _, args| {
                let stmt = statement(lua, &format!("block_{name}"), args)?;
                Ok(Plan(Command::Transaction(vec![stmt])))
            });
        }
        methods.add_method("take", |lua, _, args| {
            Ok(Plan(Command::Single(operation(lua, "block_take", args)?.0)))
        });
    }
}

pub struct ExpressionCheck(pub fn(&AnyUserData) -> Option<bool>);
pub struct CallCheck(pub fn(&str, serde_json::Map<String, serde_json::Value>) -> Result<()>);
fn call(lua: &Lua, name: &'static str, values: MultiValue) -> Result<Plan> {
    use mlua::Value;
    let values = values.into_vec();
    let (input, options) = match values.as_slice() {
        [Value::UserData(input)] => (input, Default::default()),
        [Value::UserData(input), options @ Value::Table(_)] => {
            let serde_json::Value::Object(map) =
                super::data::from_lua_object(lua, options.clone())?
            else {
                unreachable!()
            };
            (input, map)
        }
        _ => {
            return Err(Error::runtime(
                "expected message input and optional call options",
            ));
        }
    };
    let expression = lua
        .app_data_ref::<ExpressionCheck>()
        .and_then(|check| (check.0)(input));
    if name == "toolcall" && !super::message::single(input) && expression != Some(true) {
        return Err(Error::runtime(
            "tools:call requires one message, not a sequence",
        ));
    }
    if expression.is_none()
        && !super::message::is_value(input)
        && super::message::view(input).is_none()
    {
        return Err(Error::runtime("expected message, reference or expression"));
    }
    let validate = lua
        .app_data_ref::<CallCheck>()
        .ok_or_else(|| Error::runtime("call adapter unavailable"))?;
    (validate.0)(name, options.clone())?;
    Ok(Plan(Command::Call {
        name,
        input: input.clone(),
        options,
    }))
}

// Keep each domain's public method set separate even when names overlap.
macro_rules! domains {
    ($($domain:ident $name:literal { $($method:literal => $key:literal),* }),*) => {
        impl UserData for Execution {
            fn add_fields<F:UserDataFields<Self>>(fields:&mut F) {
                fields.add_field_method_get("message",|_,_|Ok(Messages));
                fields.add_field_method_get("block",|_,_|Ok(Block));
                $(fields.add_field_method_get($name,|_,_|Ok($domain));)*
            }
        }
        $(struct $domain;
        impl UserData for $domain {
            fn add_methods<M:UserDataMethods<Self>>(methods:&mut M) {
                $(methods.add_method($method, |lua,_,args| {
                    if $method=="call" {call(lua,$key,args)} else {Ok(Plan(Command::Single(operation(lua,$key,args)?.0)))}
                });)*
            }
        })*
    };
}
domains! {
    Snapshot "snapshot" { "create" => "block_snapshot", "list" => "block_snapshots", "restore" => "block_restore" },
    Config "config" { "get" => "config_get", "set" => "config_set", "delete" => "config_delete", "reset" => "config_reset" },
    Driver "driver" { "ready" => "agent_ready", "set_sync_payload" => "agent_set_sync_payload", "notify" => "agent_notify" },
    Inference "inference" { "call" => "inference", "set_model" => "inference_set_model" },
    Tools "tools" { "call" => "toolcall", "import" => "tools_import", "import_wrapper" => "tools_import_wrapper", "set_wrapper" => "tools_set_wrapper" },
    Turn "turn" { "start" => "turn_start", "finish" => "turn_finish" }
}

pub(super) struct Agent {
    address: String,
    run: Function,
}
impl UserData for Agent {
    fn add_fields<F: UserDataFields<Self>>(fields: &mut F) {
        fields.add_field_method_get("address", |_, this| Ok(this.address.clone()));
        fields.add_field_method_get("run", |_, this| Ok(this.run.clone()));
    }
}
impl Agent {
    pub(super) async fn create(lua: Lua, callbacks: Callbacks, args: MultiValue) -> Result<Self> {
        let create = callback(&callbacks, "agent_create")?;
        let run = Self::runner(&lua, &callbacks)?;
        let row: mlua::Table = create.call_async(args).await?;
        let address = row.get::<String>("address")?;
        Ok(Self { address, run })
    }
    pub(super) fn current(lua: &Lua, host: &super::Margatroid) -> Result<Self> {
        let context = &host.definition.context;
        let address = match host.definition.kind {
            super::HostKind::Tool => &context["agent_info"]["address"],
            super::HostKind::Driver => &context["task_address"],
        }
        .as_str()
        .filter(|v| !v.is_empty())
        .ok_or_else(|| Error::runtime("no current Agent"))?;
        Ok(Self {
            address: address.to_owned(),
            run: Self::runner(lua, &host.callbacks)?,
        })
    }
    fn runner(lua: &Lua, callbacks: &Callbacks) -> Result<Function> {
        let submit = callback(callbacks, "execution_run")?;
        // Throw in Lua, not across a Rust callback: pcall must get the error table.
        lua.load(
            r#"
            local submit, raise, meta = ...
            return function(self, ...)
                local value, err = submit(self, ...)
                if err then
                    meta(err, {__tostring=function(e) return e.message end})
                    raise(err, 2)
                end
                return value
            end
        "#,
        )
        .call((
            submit,
            lua.globals().get::<Function>("error")?,
            lua.globals().get::<Function>("setmetatable")?,
        ))
    }
}

pub(super) fn submission(args: MultiValue) -> Result<(String, Command)> {
    let [mlua::Value::UserData(agent), mlua::Value::UserData(plan)] = super::args(args)? else {
        return Err(Error::runtime("expected agent:run(execution)"));
    };
    let address = agent.borrow::<Agent>()?.address.clone();
    let command = if plan.is::<Plan>() {
        plan.borrow::<Plan>()?.0.clone()
    } else {
        let tx = plan.borrow::<Transaction>()?;
        if tx.0.is_empty() {
            return Err(Error::runtime("empty Block transaction"));
        }
        Command::Transaction(tx.0.clone())
    };
    Ok((address, command))
}

#[macro_export]
macro_rules! decode_block_operation {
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
            _ => None,
        }
    }};
}
