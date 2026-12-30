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
    let saved = origin(&a)
        .zip(origin(&b))
        .map(|(left, right)| left.concat(right))
        .transpose()?;
    let (a, b) = (sequence(&a)?, sequence(&b)?);
    if a.len() + b.len() > 65_536 {
        return Err(Error::runtime("message sequence too long"));
    }
    Ok(Sequence(a.concat(&b), saved))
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

/// Reference selection is local. A view holds the source leases alive, not the bodies.
#[derive(Clone)]
pub struct Window {
    pub source: AnyUserData,
    pub start: usize,
    pub end: usize,
}
#[derive(Clone)]
pub struct View(pub Vec<Window>);
struct MessageRef(View);
struct SequenceRef(View);
fn add_refs(_: &Lua, (a, b): (AnyUserData, AnyUserData)) -> Result<SequenceRef> {
    let get = |obj| {
        view(obj)
            .map(|v| v.0)
            .ok_or_else(|| Error::runtime("expected message references"))
    };
    Ok(SequenceRef(get(&a)?.concat(get(&b)?)?))
}
impl UserData for MessageRef {
    fn add_methods<M: UserDataMethods<Self>>(m: &mut M) {
        m.add_meta_function(MetaMethod::Add, add_refs);
    }
}
impl UserData for SequenceRef {
    fn add_methods<M: UserDataMethods<Self>>(m: &mut M) {
        m.add_meta_function(MetaMethod::Add, add_refs);
        m.add_method("len", |_, this, values| {
            let [] = args(values)?;
            Ok(this.0.len())
        });
        m.add_method("empty", |_, this, values| {
            let [] = args(values)?;
            Ok(this.0.len() == 0)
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
    pub fn new(source: AnyUserData, len: usize) -> Self {
        Self(vec![Window {
            source,
            start: 0,
            end: len,
        }])
    }
    fn len(&self) -> usize {
        self.0.iter().map(|w| w.end - w.start).sum()
    }
    fn concat(mut self, other: Self) -> Result<Self> {
        if self.len() + other.len() > 65_536 || self.0.len() + other.0.len() > 256 {
            return Err(Error::runtime("message selection too large"));
        }
        self.0.extend(other.0);
        Ok(self)
    }
    fn offset(&self, i: i64) -> i128 {
        if i < 0 {
            self.len() as i128 + i128::from(i)
        } else {
            i128::from(i)
        }
    }
    fn at(&self, i: i64) -> Result<Self> {
        let index = self.offset(i);
        if !(0..self.len() as i128).contains(&index) {
            return Err(Error::runtime("message index out of bounds"));
        }
        Ok(self.slice(Some(index as i64), Some(index as i64 + 1)))
    }
    fn slice(&self, a: Option<i64>, b: Option<i64>) -> Self {
        let len = self.len();
        let pivot = |i| self.offset(i).clamp(0, len as i128) as usize;
        let start = a.map_or(0, pivot);
        let end = b.map_or(len, pivot);
        let mut offset = 0;
        let mut parts = Vec::new();
        for w in &self.0 {
            let next = offset + w.end - w.start;
            let (left, right) = (start.max(offset), end.min(next));
            if left < right {
                parts.push(Window {
                    source: w.source.clone(),
                    start: w.start + left - offset,
                    end: w.start + right - offset,
                });
            }
            offset = next;
        }
        Self(parts)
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
    let view = View::new(source, len);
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
