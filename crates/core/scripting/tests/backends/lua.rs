//! The host that ships, and the resources as scripts.

use std::sync::Arc;

use sixm_scripting::LuaHost;
use sixm_scripting::api::*;
use sixm_telemetry::SystemClock;

use crate::Journal;
use crate::common::roomy;

pub const CHAT: &str = "GetConvar('chat starts')";
pub const BROKEN: &str = "GetConvar('broken starts') error('oh no')";
pub const PHONE: &str = r#"
local function write(line) GetConvar(line) end
write("phone starts")
AddEventHandler("phone:ring", function() write("the first fails") error("oh no") end)
AddEventHandler("phone:ring", function(call, source)
    write(`{call.number} rings for {source or "nobody"}`)
end)
RegisterCommand("dial", function(source, args) write(`{source or "nobody"} dials {args.number}`) end)
exports("add", function(a, b) write(`adds {a} and {b}`) return a + b end)
exports("fail", function() write("fails") error("oh no") end)
SetTimeout(0, function() write("it is time") end)
"#;

/// The scripts write into the journal by asking for a convar of that name, which the program sees.
struct World(Journal);

impl Convars for World {
    fn get(&self, _: &Caller, name: &str) -> HostResult<Option<String>> {
        self.0.write(name);
        Ok(None)
    }
}
impl Entities for World {}
impl Kvp for World {}
impl Players for World {}
impl ServerEntities for World {}

pub fn new(journal: &Journal) -> LuaHost {
    let world = Arc::new(World(journal.clone()));
    LuaHost::server(roomy(), Arc::new(SystemClock), world)
}

crate::suite!(events exports commands callbacks);
