//! The payload of an event, an export or a command: a table of a script with a plain value per
//! name (scripting.md §2.4 and §4.2).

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
        fields.sort_unstable_by(|(left, _): &(String, _), (right, _)| left.cmp(right));
        Ok(Self { fields })
    }
}

fn name(key: &Value) -> Result<String, Fault> {
    let name = key
        .as_string()
        .and_then(|it| Some(it.to_str().ok()?.to_owned()));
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
        self.fields.into_script(lua)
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
        match self {
            Self::Boolean(value) => value.into_script(lua),
            Self::Int(value) => value.into_script(lua),
            Self::Float(value) => value.into_script(lua),
            Self::Text(value) => value.into_script(lua),
            Self::Position(value) => value.into_script(lua),
            Self::Entity(value) => value.into_script(lua),
            Self::Player(value) => value.into_script(lua),
            Self::Texts(values) => values.into_script(lua),
            Self::Ints(values) => values.into_script(lua),
            Self::Entities(values) => values.into_script(lua),
        }
    }
}
