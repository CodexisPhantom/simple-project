//! What every renderer reads: the model and its metadata, in an order that does not depend on how
//! the files were read, and the Rust spelling of WIT names and types.

use std::collections::BTreeMap;

use super::lua_names::NameMap;
use super::type_defs::{self, Shape, TypeDef};
use super::wit_model::{Function, Interface, TypeRef, WitModel};

/// Functions without glue. The sandbox has its own `print`, which takes any number of values.
const WITHOUT_GLUE: &[(&str, &str)] = &[("log", "print")];

/// Interfaces the scripting host serves itself; the program around it serves the rest.
pub const SERVED_BY_HOST: &[&str] = &[
    "commands",
    "events",
    "exports",
    "log",
    "resources",
    "state-bags",
    "timers",
];

/// The guest's side of the boundary, which has neither glue nor a global.
const HANDLERS: &str = "handlers";

/// The validated input of a run.
pub struct Source<'a> {
    pub model: &'a WitModel,
    pub capabilities: &'a NameMap,
    pub names: &'a NameMap,
    pub types: BTreeMap<&'a str, &'a TypeDef>,
}

impl<'a> Source<'a> {
    pub fn new(model: &'a WitModel, capabilities: &'a NameMap, names: &'a NameMap) -> Self {
        Self {
            model,
            capabilities,
            names,
            types: type_defs::used(model),
        }
    }

    /// The interfaces a script calls.
    pub fn interfaces(&self) -> Vec<&'a Interface> {
        let mut found: Vec<&Interface> = self
            .model
            .interfaces
            .iter()
            .filter(|it| it.name != HANDLERS && !it.functions.is_empty())
            .collect();
        found.sort_by(|left, right| left.name.cmp(&right.name));
        found
    }

    /// Those a world imports.
    pub fn imports(&self, world: &str) -> Vec<&'a Interface> {
        let world = self.model.worlds.iter().find(|it| it.name == world);
        let mut found = self.interfaces();
        found.retain(|interface| {
            world.is_some_and(|it| it.imports.iter().any(|it| it.interface == interface.name))
        });
        found
    }

    /// The capability a function needs.
    pub fn capability(&self, interface: &Interface, function: &Function) -> Option<&'a str> {
        let entry = self.capabilities.get(&interface.name, &function.name)?;
        (entry.value != "none").then_some(entry.value.as_str())
    }

    /// What a script calls a function.
    pub fn script_name(&self, interface: &Interface, function: &Function) -> &'a str {
        let entry = self.names.get(&interface.name, &function.name);
        entry.map_or("", |entry| entry.value.as_str())
    }

    /// Every name of a function, the one of [`Self::script_name`] first. The glue of the host makes
    /// `CreateVehicle` of the same function as `CreatePed`.
    pub fn script_names(&self, interface: &Interface, function: &Function) -> Vec<&'a str> {
        let name = self.script_name(interface, function);
        let other = (name == "CreatePed").then_some("CreateVehicle");
        std::iter::once(name).chain(other).collect()
    }

    /// What a script calls a field, literal or arm.
    pub fn member_name(&self, type_name: &str, member: &str) -> String {
        type_defs::member_name(self.names, type_name, member).unwrap_or_default()
    }

    /// Whether the Rust type is `Copy`.
    pub fn is_copy(&self, ty: &TypeRef) -> bool {
        match ty {
            TypeRef::String | TypeRef::List(_) => false,
            TypeRef::Option(inner) => self.is_copy(inner),
            TypeRef::Tuple(items) => items.iter().all(|item| self.is_copy(item)),
            TypeRef::Named(name) => match self.types.get(name.as_str()).map(|it| &it.shape) {
                Some(Shape::Alias(inner)) => self.is_copy(inner),
                Some(shape) => {
                    let mut types = shape.members().iter().filter_map(|it| it.ty.as_ref());
                    types.all(|ty| self.is_copy(ty))
                }
                None => false,
            },
            _ => true,
        }
    }
}

/// The functions of an interface that have glue.
pub fn functions(interface: &Interface) -> Vec<&Function> {
    let mut functions: Vec<&Function> = interface
        .functions
        .iter()
        .filter(|it| !WITHOUT_GLUE.contains(&(interface.name.as_str(), it.name.as_str())))
        .collect();
    functions.sort_by(|left, right| left.name.cmp(&right.name));
    functions
}

/// `set-routing-bucket` as `SetRoutingBucket`.
pub fn pascal(name: &str) -> String {
    let mut out = String::new();
    for segment in name.split('-') {
        let mut chars = segment.chars();
        if let Some(first) = chars.next() {
            out.extend(first.to_uppercase());
            out.push_str(chars.as_str());
        }
    }
    out
}

/// `set-routing-bucket` as `set_routing_bucket`.
pub fn snake(name: &str) -> String {
    name.replace('-', "_")
}

/// `players.read` as `PlayersRead`.
pub fn capability_variant(capability: &str) -> String {
    let segments = capability.split('.');
    let spelled = segments.map(|it| if it == "statebag" { "state-bag" } else { it });
    spelled.map(pascal).collect()
}

/// The type a value of `ty` has once it is owned.
pub fn rust_type(ty: &TypeRef) -> String {
    let plain = match ty {
        TypeRef::Bool => "bool",
        TypeRef::U8 => "u8",
        TypeRef::U16 => "u16",
        TypeRef::U32 => "u32",
        TypeRef::U64 => "u64",
        TypeRef::S8 => "i8",
        TypeRef::S16 => "i16",
        TypeRef::S32 => "i32",
        TypeRef::S64 => "i64",
        TypeRef::F32 => "f32",
        TypeRef::F64 => "f64",
        TypeRef::Char => "char",
        TypeRef::String => "String",
        TypeRef::Named(name) => return pascal(name),
        // The bytes of a file are one string of a script, not a table of numbers.
        TypeRef::List(inner) if **inner == TypeRef::U8 => "Bytes",
        TypeRef::List(inner) => return format!("Vec<{}>", rust_type(inner)),
        TypeRef::Option(inner) => return format!("Option<{}>", rust_type(inner)),
        TypeRef::Tuple(items) => {
            let items: Vec<String> = items.iter().map(rust_type).collect();
            return format!("({})", items.join(", "));
        }
    };
    plain.to_string()
}

/// The names of generated types and of `Bytes` in `ty`, for a `use`.
pub fn mentioned(ty: &TypeRef, into: &mut std::collections::BTreeSet<String>) {
    match ty {
        TypeRef::Named(name) => {
            into.insert(pascal(name));
        }
        TypeRef::List(inner) if **inner == TypeRef::U8 => {
            into.insert("Bytes".to_string());
        }
        TypeRef::List(inner) | TypeRef::Option(inner) => mentioned(inner, into),
        TypeRef::Tuple(items) => items.iter().for_each(|item| mentioned(item, into)),
        _ => {}
    }
}

/// `docs` as comment lines, each after `prefix`.
pub fn comment(docs: &str, prefix: &str) -> String {
    let lines = docs.lines().map(|line| format!("{prefix} {}", line.trim()));
    lines.map(|line| format!("{}\n", line.trim_end())).collect()
}
