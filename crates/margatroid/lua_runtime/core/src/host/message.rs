//! Immutable, fully materialized values shared by the VM and the tool runner.
use super::{args, bounds, data, integer};
use margatroid_message::{AgentMessage, MessageSequence};
use mlua::{
    AnyUserData, Error, Lua, MetaMethod, MultiValue, Result, UserData, UserDataMethods, Value,
};
use serde_json::json;
use std::sync::Arc;

struct Message(Arc<AgentMessage>);
struct Sequence(MessageSequence);

pub fn is_value(object: &AnyUserData) -> bool {
    object.is::<Message>() || object.is::<Sequence>()
}

pub fn sequence(object: &AnyUserData) -> Result<MessageSequence> {
    if object.is::<Message>() {
        Ok(MessageSequence::from_items(vec![
            object.borrow::<Message>()?.0.clone(),
        ]))
    } else {
        Ok(object.borrow::<Sequence>()?.0.clone())
    }
}

fn add(_: &Lua, (a, b): (AnyUserData, AnyUserData)) -> Result<Sequence> {
    let (a, b) = (sequence(&a)?, sequence(&b)?);
    if a.len() + b.len() > 65_536 {
        return Err(Error::runtime("message sequence too long"));
    }
    Ok(Sequence(a.concat(&b)))
}
impl UserData for Message {
    fn add_methods<M: UserDataMethods<Self>>(m: &mut M) {
        m.add_meta_function(MetaMethod::Add, add);
        for name in [
            "content",
            "tag",
            "kind",
            "stop_reason",
            "usage",
            "has_data",
            "has_tool_calls",
            "has_reasoning",
            "to_table",
        ] {
            m.add_method(name, move |lua, this, values| {
                let [] = args(values)?;
                let row = this.0.as_ref();
                let value = match name {
                    "to_table" => serde_json::to_value(row).map_err(Error::external)?,
                    "has_data" => json!(row.has_data()),
                    "has_reasoning" => json!(row.has_reasoning()),
                    "has_tool_calls" => json!(row.has_tool_calls()),
                    "usage" | "stop_reason" => {
                        let AgentMessage::Assistant {
                            usage, stop_reason, ..
                        } = row
                        else {
                            return Err(Error::runtime("expected assistant message"));
                        };
                        if name == "usage" {
                            json!(usage)
                        } else {
                            json!(stop_reason)
                        }
                    }
                    _ => crate::message_property!(row, name, AgentMessage),
                };
                if value.is_null() {
                    Ok(Value::Nil)
                } else {
                    data::to_lua(lua, value)
                }
            });
        }
    }
}
impl UserData for Sequence {
    fn add_methods<M: UserDataMethods<Self>>(m: &mut M) {
        m.add_meta_function(MetaMethod::Add, add);
        m.add_meta_method(MetaMethod::Index, |_, this, key| {
            let row = this
                .0
                .index(integer(key)?)
                .ok_or_else(|| Error::runtime("message index out of bounds"))?;
            Ok(Message(row.items()[0].clone()))
        });
        m.add_method("len", |_, this, values| {
            let [] = args(values)?;
            Ok(this.0.len())
        });
        m.add_method("empty", |_, this, values| {
            let [] = args(values)?;
            Ok(this.0.empty())
        });
        m.add_method("slice", |_, this, values| {
            let (a, b) = bounds(values)?;
            Ok(Self(this.0.slice(a, b)))
        });
        m.add_method("to_table", |lua, this, values| {
            let [] = args(values)?;
            data::to_lua(lua, this.0.export_json().map_err(Error::runtime)?)
        });
    }
}

pub(super) fn construct(lua: &Lua, name: &str, values: MultiValue) -> Result<Value> {
    if name == "sequence" {
        let [Value::Table(t)] = args(values)? else {
            return Err(Error::runtime("expected message array"));
        };
        let len = t.raw_len();
        if len > 65_536 || t.clone().pairs::<Value, Value>().count() != len {
            return Err(Error::runtime("expected dense message array"));
        }
        let mut rows = Vec::with_capacity(len);
        for i in 1..=len {
            rows.push(t.raw_get::<AnyUserData>(i)?.borrow::<Message>()?.0.clone());
        }
        return lua
            .create_userdata(Sequence(MessageSequence::from_items(rows)))
            .map(Value::UserData);
    }
    let [input] = args(values)?;
    let mut row = match input {
        Value::String(text) => json!({"content":text.to_str()?.as_ref()}),
        Value::Table(_) => data::from_lua_object(lua, input)?,
        _ => return Err(Error::runtime("expected message text or fields")),
    };
    if row.get("type").is_some() {
        return Err(Error::runtime("message constructor determines type"));
    }
    row["type"] = json!(name);
    let message = serde_json::from_value(row).map_err(Error::external)?;
    lua.create_userdata(Message(Arc::new(message)))
        .map(Value::UserData)
}
