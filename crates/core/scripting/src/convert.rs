//! What a script value becomes on its way into the caller, and back (scripting.md §2.4).
//!
//! Nothing is guessed: text is not a number, a number that does not fit is refused, and a table is
//! read without its metatable, so no code of the script runs while the host reads.

use mlua::{Lua, Table, Value, Vector};

use crate::call::{Caller, Fault};
use crate::generated::types::{HandlerId, Vector3};

/// Above it a number of Luau skips integers.
const MAX_EXACT: u64 = 1 << 53;

/// The most elements of a list, and the most values the host looks at in one payload.
pub(crate) const MAX_VALUES: usize = 2048;

/// A value the host reads.
pub(crate) trait FromScript: Sized {
    fn from_script(value: Value, caller: &Caller) -> Result<Self, Fault>;
}

/// A value a script gets.
pub(crate) trait IntoScript {
    fn into_script(self, lua: &Lua) -> mlua::Result<Value>;
}

/// The content of a file, which is one string for a script.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Bytes(pub Vec<u8>);

/// What a value is, for a message. An integer is a number like any other in Luau.
pub(crate) fn kind(value: &Value) -> &'static str {
    match value {
        Value::Integer(_) => "number",
        value => value.type_name(),
    }
}

/// "expected this, got that".
pub(crate) fn unexpected(expected: &str, value: &Value) -> Fault {
    let got = match value {
        Value::Integer(value) => value.to_string(),
        Value::Number(value) => value.to_string(),
        value => kind(value).to_owned(),
    };
    Fault::argument(format!("expected {expected}, got {got}"))
}

/// An integer that a number holds without a doubt.
pub(crate) fn exact(value: &Value) -> Option<i64> {
    match value {
        Value::Integer(value) if value.unsigned_abs() <= MAX_EXACT => Some(*value),
        // The only integer Lua hands over as a float.
        Value::Number(value) if *value == 0.0 => Some(0),
        _ => None,
    }
}

macro_rules! small_integers {
    ($($integer:ty),*) => {$(
        impl FromScript for $integer {
            fn from_script(value: Value, _: &Caller) -> Result<Self, Fault> {
                let fitting = exact(&value).and_then(|it| Self::try_from(it).ok());
                fitting.ok_or_else(|| {
                    let (least, most) = (Self::MIN, Self::MAX);
                    unexpected(&format!("a whole number from {least} to {most}"), &value)
                })
            }
        }

        impl IntoScript for $integer {
            fn into_script(self, _: &Lua) -> mlua::Result<Value> {
                Ok(Value::Integer(self.into()))
            }
        }
    )*};
}
small_integers!(u8, u16, u32, i8, i16, i32);

/// The bits of a number too long for Luau, written as `"0x06843da7060a026b"`.
fn bits(value: &Value) -> Option<u64> {
    let text = value.as_string()?.to_str().ok()?;
    let digits = text.strip_prefix("0x")?;
    // `from_str_radix` takes a sign.
    let is_hex = digits.bytes().all(|it| it.is_ascii_hexdigit());
    is_hex.then(|| u64::from_str_radix(digits, 16).ok())?
}

const LONG: &str = "up to 2^53, or its bits as \"0x…\"";

impl FromScript for u64 {
    fn from_script(value: Value, _: &Caller) -> Result<Self, Fault> {
        let number = exact(&value).and_then(|it| Self::try_from(it).ok());
        let read = number.or_else(|| bits(&value));
        read.ok_or_else(|| unexpected(&format!("a whole number from 0 {LONG}"), &value))
    }
}

impl FromScript for i64 {
    fn from_script(value: Value, _: &Caller) -> Result<Self, Fault> {
        let read = exact(&value).or_else(|| bits(&value).map(u64::cast_signed));
        read.ok_or_else(|| unexpected(&format!("a whole number {LONG}"), &value))
    }
}

impl IntoScript for u64 {
    fn into_script(self, lua: &Lua) -> mlua::Result<Value> {
        if self <= MAX_EXACT {
            return Ok(Value::Integer(self.cast_signed()));
        }
        let text = lua.create_string(format!("{self:#018x}"))?;
        Ok(Value::String(text))
    }
}

impl IntoScript for i64 {
    fn into_script(self, lua: &Lua) -> mlua::Result<Value> {
        if self.unsigned_abs() <= MAX_EXACT {
            return Ok(Value::Integer(self));
        }
        self.cast_unsigned().into_script(lua)
    }
}

impl FromScript for f64 {
    #[expect(clippy::cast_precision_loss, reason = "it was a number of Luau")]
    fn from_script(value: Value, _: &Caller) -> Result<Self, Fault> {
        match value {
            Value::Integer(value) => Ok(value as Self),
            Value::Number(value) => Ok(value),
            value => Err(unexpected("a number", &value)),
        }
    }
}

impl FromScript for f32 {
    #[expect(clippy::cast_possible_truncation, reason = "the nearest one is meant")]
    fn from_script(value: Value, caller: &Caller) -> Result<Self, Fault> {
        f64::from_script(value, caller).map(|it| it as Self)
    }
}

impl IntoScript for f64 {
    fn into_script(self, _: &Lua) -> mlua::Result<Value> {
        Ok(Value::Number(self))
    }
}

impl IntoScript for f32 {
    fn into_script(self, _: &Lua) -> mlua::Result<Value> {
        Ok(Value::Number(self.into()))
    }
}

impl FromScript for bool {
    fn from_script(value: Value, _: &Caller) -> Result<Self, Fault> {
        match value {
            Value::Boolean(value) => Ok(value),
            value => Err(unexpected("a boolean", &value)),
        }
    }
}

impl IntoScript for bool {
    fn into_script(self, _: &Lua) -> mlua::Result<Value> {
        Ok(Value::Boolean(self))
    }
}

impl FromScript for String {
    fn from_script(value: Value, _: &Caller) -> Result<Self, Fault> {
        let text = value.as_string();
        let text = text.ok_or_else(|| unexpected("a string", &value))?;
        let text = text.to_str();
        let text = text.map_err(|_| Fault::argument("the string is not UTF-8"))?;
        Ok(text.to_owned())
    }
}

impl IntoScript for String {
    fn into_script(self, lua: &Lua) -> mlua::Result<Value> {
        lua.create_string(self).map(Value::String)
    }
}

impl IntoScript for Bytes {
    fn into_script(self, lua: &Lua) -> mlua::Result<Value> {
        lua.create_string(self.0).map(Value::String)
    }
}

impl<T: FromScript> FromScript for Option<T> {
    fn from_script(value: Value, caller: &Caller) -> Result<Self, Fault> {
        if value.is_nil() {
            return Ok(None);
        }
        T::from_script(value, caller).map(Some)
    }
}

impl<T: IntoScript> IntoScript for Option<T> {
    fn into_script(self, lua: &Lua) -> mlua::Result<Value> {
        self.map_or(Ok(Value::Nil), |value| value.into_script(lua))
    }
}

/// The elements of a list with no hole and nothing besides them.
pub(crate) fn elements(value: &Value) -> Result<Vec<Value>, Fault> {
    let table = value.as_table();
    let table = table.ok_or_else(|| unexpected("a list", value))?;
    let count = table.raw_len();
    if count > MAX_VALUES {
        let why = format!("a list has at most {MAX_VALUES} elements, got {count}");
        return Err(Fault::argument(why));
    }
    // What `#` leaves out would be lost without a word. One more than there should be is enough.
    let keys = table.pairs::<Value, Value>().take(count + 1);
    if keys.count() > count {
        let why = "expected a list from 1 up, got a table with other keys or a hole";
        return Err(Fault::argument(why));
    }
    let mut found = Vec::with_capacity(count);
    for index in 1..=count {
        match table.raw_get(index)? {
            Value::Nil => return Err(Fault::argument("the list has a hole").at(&place(index))),
            element => found.push(element),
        }
    }
    Ok(found)
}

/// `[3]`, as a script counts.
pub(crate) fn place(index: usize) -> String {
    format!("[{index}]")
}

impl<T: FromScript> FromScript for Vec<T> {
    fn from_script(value: Value, caller: &Caller) -> Result<Self, Fault> {
        let elements = elements(&value)?.into_iter().zip(1..);
        let read = elements.map(|(element, index)| {
            T::from_script(element, caller).map_err(|fault| fault.at(&place(index)))
        });
        read.collect()
    }
}

impl<T: IntoScript> IntoScript for Vec<T> {
    fn into_script(self, lua: &Lua) -> mlua::Result<Value> {
        let table = lua.create_table_with_capacity(self.len(), 0)?;
        for value in self {
            table.raw_push(value.into_script(lua)?)?;
        }
        Ok(Value::Table(table))
    }
}

/// Named values are a table with names, not a list of pairs.
impl<T: IntoScript> IntoScript for Vec<(String, T)> {
    fn into_script(self, lua: &Lua) -> mlua::Result<Value> {
        let table = lua.create_table_with_capacity(0, self.len())?;
        for (name, value) in self {
            table.raw_set(name, value.into_script(lua)?)?;
        }
        Ok(Value::Table(table))
    }
}

impl FromScript for Vector3 {
    fn from_script(value: Value, caller: &Caller) -> Result<Self, Fault> {
        match &value {
            Value::Vector(it) => Ok(Self {
                x: it.x(),
                y: it.y(),
                z: it.z(),
            }),
            Value::Table(table) => Ok(Self {
                x: field(table, "x", caller)?,
                y: field(table, "y", caller)?,
                z: field(table, "z", caller)?,
            }),
            value => Err(unexpected("a vector", value)),
        }
    }
}

impl IntoScript for Vector3 {
    fn into_script(self, _: &Lua) -> mlua::Result<Value> {
        Ok(Value::Vector(Vector::new(self.x, self.y, self.z)))
    }
}

/// A function, or the number an earlier call answered for one.
impl FromScript for HandlerId {
    fn from_script(value: Value, caller: &Caller) -> Result<Self, Fault> {
        if let Value::Function(function) = value {
            return Ok(caller.handlers().add(function)?);
        }
        if let Some(id) = exact(&value).and_then(|it| u32::try_from(it).ok()) {
            if caller.handlers().get(Self(id))?.is_some() {
                return Ok(Self(id));
            }
            return Err(Fault::argument(format!("there is no handler {id}")));
        }
        Err(unexpected("a function", &value))
    }
}

impl IntoScript for HandlerId {
    fn into_script(self, lua: &Lua) -> mlua::Result<Value> {
        self.0.into_script(lua)
    }
}

/// A field of a record.
pub(crate) fn field<T: FromScript>(table: &Table, name: &str, caller: &Caller) -> Result<T, Fault> {
    T::from_script(table.raw_get(name)?, caller).map_err(|fault| fault.at(name))
}

/// The table a record or variant is.
pub(crate) fn as_table(value: &Value) -> Result<&Table, Fault> {
    value.as_table().ok_or_else(|| unexpected("a table", value))
}

/// One of a few words, which the message lists.
pub(crate) fn word<T: Copy>(value: &Value, words: &[(&str, T)]) -> Result<T, Fault> {
    let text = value.as_string().map(|it| it.to_string_lossy());
    let found = words
        .iter()
        .find(|(word, _)| Some(*word) == text.as_deref());
    found.map(|(_, meant)| *meant).ok_or_else(|| {
        let known: Vec<String> = words
            .iter()
            .map(|(word, _)| format!("\"{word}\""))
            .collect();
        let got = text.map_or_else(
            || kind(value).to_owned(),
            |it| {
                let start: String = it.chars().take(40).collect();
                format!("\"{start}\"")
            },
        );
        Fault::argument(format!("expected {}, got {got}", known.join(" or ")))
    })
}

/// A number with a name, so that a player is not an entity.
macro_rules! id {
    ($(#[$docs:meta])* $name:ident($inner:ty)) => {
        $(#[$docs])*
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
        pub struct $name(pub $inner);

        impl $crate::convert::FromScript for $name {
            fn from_script(
                value: mlua::Value,
                caller: &$crate::call::Caller,
            ) -> Result<Self, $crate::call::Fault> {
                <$inner>::from_script(value, caller).map(Self)
            }
        }

        impl $crate::convert::IntoScript for $name {
            fn into_script(self, lua: &mlua::Lua) -> mlua::Result<mlua::Value> {
                self.0.into_script(lua)
            }
        }
    };
}
pub(crate) use id;

/// A table with a value per field.
macro_rules! record {
    ($(#[$docs:meta])* $name:ident { $($field:ident: $ty:ty = $key:literal,)* }) => {
        $(#[$docs])*
        #[derive(Clone, Debug, PartialEq)]
        pub struct $name {
            $(#[doc = concat!("`", $key, "` in a script.")] pub $field: $ty,)*
        }

        impl $crate::convert::FromScript for $name {
            fn from_script(
                value: mlua::Value,
                caller: &$crate::call::Caller,
            ) -> Result<Self, $crate::call::Fault> {
                let table = $crate::convert::as_table(&value)?;
                Ok(Self { $($field: $crate::convert::field(table, $key, caller)?,)* })
            }
        }

        impl $crate::convert::IntoScript for $name {
            fn into_script(self, lua: &mlua::Lua) -> mlua::Result<mlua::Value> {
                let table = lua.create_table()?;
                $(table.raw_set($key, self.$field.into_script(lua)?)?;)*
                Ok(mlua::Value::Table(table))
            }
        }
    };
}
pub(crate) use record;

/// A string out of a closed set.
macro_rules! literals {
    ($(#[$docs:meta])* $name:ident { $($word:ident = $text:literal,)* }) => {
        $(#[$docs])*
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
        pub enum $name {
            $(#[doc = concat!("`\"", $text, "\"` in a script.")] $word,)*
        }

        impl $name {
            /// What a script writes.
            pub const fn as_str(self) -> &'static str {
                match self { $(Self::$word => $text,)* }
            }
        }

        impl $crate::convert::FromScript for $name {
            fn from_script(
                value: mlua::Value,
                _: &$crate::call::Caller,
            ) -> Result<Self, $crate::call::Fault> {
                $crate::convert::word(&value, &[$(($text, Self::$word),)*])
            }
        }

        impl $crate::convert::IntoScript for $name {
            fn into_script(self, lua: &mlua::Lua) -> mlua::Result<mlua::Value> {
                lua.create_string(self.as_str()).map(mlua::Value::String)
            }
        }
    };
}
pub(crate) use literals;

/// A table whose `kind` says which arm it is; what the arm carries has the name of the arm.
macro_rules! variant {
    ($(#[$docs:meta])* $name:ident { $($arm:ident $(($ty:ty))? = $text:literal,)* }) => {
        $(#[$docs])*
        #[derive(Clone, Debug, PartialEq)]
        pub enum $name {
            $(#[doc = concat!("`kind = \"", $text, "\"` in a script.")] $arm $(($ty))?,)*
        }

        impl $crate::convert::FromScript for $name {
            fn from_script(
                value: mlua::Value,
                caller: &$crate::call::Caller,
            ) -> Result<Self, $crate::call::Fault> {
                type Read = fn(
                    &mlua::Table,
                    &$crate::call::Caller,
                ) -> Result<$name, $crate::call::Fault>;
                let table = $crate::convert::as_table(&value)?;
                let read = $crate::convert::word::<Read>(&table.raw_get("kind")?, &[$((
                    $text,
                    $crate::convert::arm!($name, $arm, $text $(, $ty)?),
                ),)*]);
                read.map_err(|fault| fault.at("kind"))?(table, caller)
            }
        }

        impl $crate::convert::IntoScript for $name {
            fn into_script(self, lua: &mlua::Lua) -> mlua::Result<mlua::Value> {
                let table = lua.create_table()?;
                match self {
                    $($crate::convert::pattern!(it, $arm $(, $ty)?) => {
                        table.raw_set("kind", $text)?;
                        $(
                            let it: $ty = it;
                            table.raw_set($text, it.into_script(lua)?)?;
                        )?
                    })*
                }
                Ok(mlua::Value::Table(table))
            }
        }
    };
}
pub(crate) use variant;

/// How `variant` reads one arm.
macro_rules! arm {
    ($name:ident, $arm:ident, $text:literal) => {
        |_, _| Ok($name::$arm)
    };
    ($name:ident, $arm:ident, $text:literal, $ty:ty) => {
        |table, caller| $crate::convert::field::<$ty>(table, $text, caller).map($name::$arm)
    };
}
pub(crate) use arm;

/// How `variant` matches one arm.
macro_rules! pattern {
    ($it:ident, $arm:ident) => {
        Self::$arm
    };
    ($it:ident, $arm:ident, $ty:ty) => {
        Self::$arm($it)
    };
}
pub(crate) use pattern;
