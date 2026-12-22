//! The functions a script gave to the host, by the number the host knows them under.

use std::sync::atomic::{AtomicU32, Ordering};

use mlua::{Function, Lua, Table, Value};

use crate::generated::types::HandlerId;

/// They live in a table of the state, so they count towards its memory and go with it.
pub(crate) struct Handlers {
    functions: Table,
    last: AtomicU32,
}

impl Handlers {
    pub(crate) fn new(lua: &Lua) -> mlua::Result<Self> {
        Ok(Self {
            functions: lua.create_table()?,
            last: AtomicU32::new(0),
        })
    }

    /// Keeps a function.
    pub(crate) fn add(&self, function: Function) -> mlua::Result<HandlerId> {
        let id = self.last.fetch_add(1, Ordering::Relaxed) + 1;
        self.functions.raw_set(id, function)?;
        Ok(HandlerId(id))
    }

    /// The function behind a number, if this state has it.
    pub(crate) fn get(&self, HandlerId(id): HandlerId) -> mlua::Result<Option<Function>> {
        Ok(match self.functions.raw_get(id)? {
            Value::Function(function) => Some(function),
            _ => None,
        })
    }

    /// Forgets a function.
    pub(crate) fn remove(&self, HandlerId(id): HandlerId) -> mlua::Result<()> {
        self.functions.raw_set(id, Value::Nil)
    }

    /// The state they belong to.
    pub(crate) fn lua(&self) -> Option<Lua> {
        self.functions.weak_lua().try_upgrade()
    }
}
