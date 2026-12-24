//! The payload of an event, an export or a command: a table of a script with a plain value per
//! name (scripting.md §2.4 and §4.2).

use std::sync::Arc;

use mlua::{Lua, Value};
use sixm_proto::limits::{
    MAX_EVENT_FIELD_NAME, MAX_EVENT_FIELDS, MAX_EVENT_LIST, MAX_EVENT_PAYLOAD,
};

use crate::call::{Caller, Fault};
use crate::convert::{self, FromScript, IntoScript, elements, exact, unexpected};
use crate::generated::types::{Payload, Scalar, Vector3};

/// A script that has nothing to say leaves the payload out.
impl FromScript for Payload {
    fn from_script(value: Value, caller: &Caller) -> Result<Self, Fault> {
        if value.is_nil() {
            return Ok(Self { fields: Vec::new() });
        }
        let table = convert::as_table(&value)?;
        let mut fields = Vec::new();
        // One more than fits is enough to say no, however large the table is.
        for pair in table.pairs::<Value, Value>().take(MAX_EVENT_FIELDS + 1) {
            let (key, value) = pair?;
            let name = name(&key)?;
            if fields.len() == MAX_EVENT_FIELDS {
                let why = format!("a payload has at most {MAX_EVENT_FIELDS} fields");
                return Err(Fault::argument(why));
            }
            let value = Scalar::from_script(value, caller).map_err(|fault| fault.at(&name))?;
            fields.push((name, value));
        }
        // The order of a table is an accident, and a payload should not depend on it.
        fields.sort_unstable_by(|(left, _): &(Arc<str>, _), (right, _)| left.cmp(right));
        Ok(Self { fields })
    }
}

fn name(key: &Value) -> Result<Arc<str>, Fault> {
    let name = key
        .as_string()
        .and_then(|it| Some(Arc::<str>::from(&*it.to_str().ok()?)));
    let name = name.ok_or_else(|| {
        let why = "the fields of a payload have names, as in { count = 1 }";
        Fault::argument(why)
    })?;
    if name.len() > MAX_EVENT_FIELD_NAME {
        let why = format!("the name of a field is longer than {MAX_EVENT_FIELD_NAME} bytes");
        return Err(Fault::argument(why));
    }
    Ok(name)
}

impl IntoScript for Payload {
    fn into_script(self, lua: &Lua) -> mlua::Result<Value> {
        (&self).into_script(lua)
    }
}

/// For the handlers of an event: each has a table of its own, and none needs a copy of the payload.
impl IntoScript for &Payload {
    fn into_script(self, lua: &Lua) -> mlua::Result<Value> {
        let table = lua.create_table_with_capacity(0, self.fields.len())?;
        for (name, value) in &self.fields {
            table.raw_set(&**name, value.into_script(lua)?)?;
        }
        Ok(Value::Table(table))
    }
}

/// A script cannot say that a number is an entity or a player: the declaration of the event does.
impl FromScript for Scalar {
    fn from_script(value: Value, caller: &Caller) -> Result<Self, Fault> {
        match &value {
            Value::Boolean(value) => Ok(Self::Boolean(*value)),
            Value::Integer(_) | Value::Number(_) => match exact(&value) {
                Some(value) => Ok(Self::Int(value)),
                None => f64::from_script(value, caller).map(Self::Float),
            },
            Value::String(text) if text.as_bytes().len() > MAX_EVENT_PAYLOAD => {
                let why = format!("the string is longer than {MAX_EVENT_PAYLOAD} bytes");
                Err(Fault::argument(why))
            }
            Value::String(_) => String::from_script(value, caller).map(Self::Text),
            Value::Vector(_) => Vector3::from_script(value, caller).map(Self::Position),
            Value::Table(_) => list(&value, caller),
            value => Err(unexpected(
                "a boolean, number, string, vector or list",
                value,
            )),
        }
    }
}

/// All text or all whole numbers.
fn list(value: &Value, caller: &Caller) -> Result<Scalar, Fault> {
    let table = convert::as_table(value)?;
    if table.raw_len() == 0 && !table.is_empty() {
        let why = "a table in a payload is a list; for a field of it write a name with a dot, \
                   as in { [\"target.id\"] = 1 }";
        return Err(Fault::argument(why));
    }
    if table.raw_len() > MAX_EVENT_LIST {
        let why = format!("a list in a payload has at most {MAX_EVENT_LIST} elements");
        return Err(Fault::argument(why));
    }
    let is_text = elements(value)?.iter().any(|it| it.is_string());
    if is_text {
        let texts = Vec::<String>::from_script(value.clone(), caller)?;
        if texts.iter().map(String::len).sum::<usize>() > MAX_EVENT_PAYLOAD {
            let why = format!("the strings are longer than {MAX_EVENT_PAYLOAD} bytes");
            return Err(Fault::argument(why));
        }
        return Ok(Scalar::Texts(texts));
    }
    Vec::<i64>::from_script(value.clone(), caller).map(Scalar::Ints)
}

impl IntoScript for Scalar {
    fn into_script(self, lua: &Lua) -> mlua::Result<Value> {
        (&self).into_script(lua)
    }
}

impl IntoScript for &Scalar {
    fn into_script(self, lua: &Lua) -> mlua::Result<Value> {
        match self {
            Scalar::Boolean(value) => (*value).into_script(lua),
            Scalar::Int(value) => (*value).into_script(lua),
            Scalar::Float(value) => (*value).into_script(lua),
            Scalar::Text(value) => lua.create_string(value).map(Value::String),
            Scalar::Position(value) => (*value).into_script(lua),
            Scalar::Entity(value) => (*value).into_script(lua),
            Scalar::Player(value) => (*value).into_script(lua),
            Scalar::Texts(values) => sequence(lua, values, |it| {
                lua.create_string(it).map(Value::String)
            }),
            Scalar::Ints(values) => sequence(lua, values, |it| (*it).into_script(lua)),
            Scalar::Entities(values) => sequence(lua, values, |it| (*it).into_script(lua)),
        }
    }
}

fn sequence<T>(
    lua: &Lua,
    values: &[T],
    mut element: impl FnMut(&T) -> mlua::Result<Value>,
) -> mlua::Result<Value> {
    let table = lua.create_table_with_capacity(values.len(), 0)?;
    for value in values {
        table.raw_push(element(value)?)?;
    }
    Ok(Value::Table(table))
}
