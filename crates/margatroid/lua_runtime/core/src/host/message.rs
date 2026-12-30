//! Immutable, fully materialized values shared by the VM and the tool runner.
use super::{args, bounds, data, integer};
use margatroid_message::{AgentMessage, MessageSequence};
use mlua::{
    AnyUserData, Error, Lua, MetaMethod, MultiValue, Result, UserData, UserDataMethods, Value,
};
use serde_json::json;
use std::sync::Arc;

struct Message(Arc<AgentMessage>, Option<View>);
struct Sequence(MessageSequence, Option<View>);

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
    Ok(Sequence(a.concat(&b), None))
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
            let integer_index = integer(key)?;
            let row = this
                .0
                .index(integer_index)
                .ok_or_else(|| Error::runtime("message index out of bounds"))?;
            let origin = this.1.as_ref().map(|v| v.at(integer_index)).transpose()?;
            Ok(Message(row.items()[0].clone(), origin))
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
            Ok(Self(
                this.0.slice(a, b),
                this.1.as_ref().map(|v| v.slice(a, b)),
            ))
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
            .create_userdata(Sequence(MessageSequence::from_items(rows), None))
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
    lua.create_userdata(Message(Arc::new(message), None))
        .map(Value::UserData)
}

/// One immutable window into a VM sequence or a runner lease. Selecting a row
/// never requests its body, allocates another remote handle, or submits work.
#[derive(Clone)]
pub struct View {
    pub source: AnyUserData,
    pub start: usize,
    pub end: usize,
}
struct MessageRef(View);
struct SequenceRef(View);
impl UserData for MessageRef {}
impl UserData for SequenceRef {
    fn add_methods<M: UserDataMethods<Self>>(m: &mut M) {
        m.add_method("len", |_, this, values| {
            let [] = args(values)?;
            Ok(this.0.end - this.0.start)
        });
        m.add_method("empty", |_, this, values| {
            let [] = args(values)?;
            Ok(this.0.start == this.0.end)
        });
        m.add_meta_method(MetaMethod::Index, |_, this, key| {
            Ok(MessageRef(this.0.at(integer(key)?)?))
        });
        m.add_method("slice", |_, this, values| {
            let (a, b) = bounds(values)?;
            Ok(Self(this.0.slice(a, b)))
        });
    }
}
impl View {
    fn offset(&self, i: i64) -> i128 {
        let base = if i < 0 { self.end } else { self.start };
        base as i128 + i128::from(i)
    }
    fn at(&self, i: i64) -> Result<Self> {
        let index = self.offset(i);
        if !(self.start as i128..self.end as i128).contains(&index) {
            return Err(Error::runtime("message index out of bounds"));
        }
        Ok(Self {
            source: self.source.clone(),
            start: index as usize,
            end: index as usize + 1,
        })
    }
    fn slice(&self, a: Option<i64>, b: Option<i64>) -> Self {
        let pivot = |i| self.offset(i).clamp(self.start as i128, self.end as i128) as usize;
        let start = a.map_or(self.start, pivot);
        Self {
            source: self.source.clone(),
            start,
            end: b.map_or(self.end, pivot).max(start),
        }
    }
}
/// A persisted reply is both a local value and a lease on the original pages.
pub fn origin(object: &AnyUserData) -> Option<View> {
    if let Ok(row) = object.borrow::<Message>() {
        row.1.clone()
    } else {
        object.borrow::<Sequence>().ok()?.1.clone()
    }
}
pub fn single(object: &AnyUserData) -> bool {
    object.is::<Message>() || object.is::<MessageRef>()
}
pub fn reference(lua: &Lua, source: AnyUserData, len: usize, single: bool) -> Result<Value> {
    let view = View {
        source,
        start: 0,
        end: len,
    };
    if single {
        if len != 1 {
            return Err(Error::runtime("expected one message reference"));
        }
        lua.create_userdata(MessageRef(view)).map(Value::UserData)
    } else {
        lua.create_userdata(SequenceRef(view)).map(Value::UserData)
    }
}
pub fn view(object: &AnyUserData) -> Option<(View, bool)> {
    if let Ok(row) = object.borrow::<MessageRef>() {
        Some((row.0.clone(), true))
    } else {
        object
            .borrow::<SequenceRef>()
            .ok()
            .map(|rows| (rows.0.clone(), false))
    }
}
pub fn materialized(
    lua: &Lua,
    rows: serde_json::Value,
    single: bool,
    origin: Option<View>,
) -> Result<Value> {
    let seq: MessageSequence = serde_json::from_value(rows).map_err(Error::external)?;
    if single {
        let [row] = seq.items() else {
            return Err(Error::runtime("expected one message"));
        };
        lua.create_userdata(Message(row.clone(), origin))
            .map(Value::UserData)
    } else {
        lua.create_userdata(Sequence(seq, origin))
            .map(Value::UserData)
    }
}
