//! The Luau spelling of WIT types and functions, which the stubs and the API docs share.

use super::rust_api::answer;
use super::source::{Source, comment, pascal};
use super::type_defs::{Shape, TypeDef};
use super::wit_model::{Function, Param, TypeRef};

/// Names no WIT type has. Luau has one type of number, so `integer` tells the reader only.
pub const PRELUDE: &str = "\
--- A whole number, which Luau does not check.
export type integer = number
--- Up to 2^53 a number, beyond it the bits as a string such as \"0x06843da7060a026b\".
export type long = number | string
--- What the host calls back.
export type Handler = (...any) -> ...any
";

/// The types of the WIT package, one line of Luau each.
pub fn declarations(source: &Source<'_>) -> String {
    let mut output = String::new();
    for (name, definition) in &source.types {
        // An error is text of the form `kind: message`, and a vector is a type of Luau itself.
        if !matches!(*name, "host-error" | "error-kind" | "vector3") {
            output.push_str(&comment(&definition.docs, "---"));
            let shape = shape(source, definition);
            output.push_str(&format!("export type {} = {shape}\n", pascal(name)));
        }
    }
    output
}

fn shape(source: &Source<'_>, definition: &TypeDef) -> String {
    let of = definition.name.as_str();
    match of {
        "scalar" => {
            return "boolean | number | string | vector | { string } | { number }".to_string();
        }
        "payload" => return "{ [string]: Scalar }".to_string(),
        _ => {}
    }
    let named = |it: &str| source.member_name(of, it);
    match &definition.shape {
        Shape::Alias(ty) => luau_type(ty),
        Shape::Record(fields) => {
            let fields = fields.iter().map(|it| {
                let ty = it.ty.as_ref().map(luau_type).unwrap_or_default();
                // `CreatePed` and `CreateVehicle` say it themselves.
                let is_known = matches!(
                    (of, it.name.as_str()),
                    ("spawn-request" | "create-request", "kind")
                );
                let ty = if is_known { format!("{ty}?") } else { ty };
                format!("{}: {ty}", named(&it.name))
            });
            format!("{{ {} }}", fields.collect::<Vec<_>>().join(", "))
        }
        Shape::Enum(literals) => {
            let literals = literals.iter().map(|it| format!("\"{}\"", named(&it.name)));
            literals.collect::<Vec<_>>().join(" | ")
        }
        Shape::Variant(arms) => {
            let arms = arms.iter().map(|it| {
                let name = named(&it.name);
                match &it.ty {
                    Some(ty) => format!("{{ kind: \"{name}\", {name}: {} }}", luau_type(ty)),
                    None => format!("{{ kind: \"{name}\" }}"),
                }
            });
            arms.collect::<Vec<_>>().join(" | ")
        }
        Shape::Unsupported => "any".to_string(),
    }
}

fn luau_type(ty: &TypeRef) -> String {
    let plain = match ty {
        TypeRef::Bool => "boolean",
        TypeRef::U8 | TypeRef::U16 | TypeRef::U32 => "integer",
        TypeRef::S8 | TypeRef::S16 | TypeRef::S32 => "integer",
        TypeRef::U64 | TypeRef::S64 => "long",
        TypeRef::F32 | TypeRef::F64 => "number",
        TypeRef::Char | TypeRef::String => "string",
        TypeRef::Named(name) if name == "vector3" => "vector",
        TypeRef::Named(name) => return pascal(name),
        TypeRef::List(inner) => match &**inner {
            TypeRef::U8 => "string",
            TypeRef::Tuple(pair) if pair.len() == 2 => {
                return format!("{{ [string]: {} }}", luau_type(&pair[1]));
            }
            inner => return format!("{{ {} }}", luau_type(inner)),
        },
        TypeRef::Option(inner) => return format!("{}?", luau_type(inner)),
        TypeRef::Tuple(items) => {
            let items: Vec<String> = items.iter().map(luau_type).collect();
            return format!("({})", items.join(", "));
        }
    };
    plain.to_string()
}

fn param(param: &Param) -> String {
    let ty = match &param.ty {
        // A function, or what an earlier call answered for one.
        TypeRef::Named(name) if name == "handler-id" => "Handler | HandlerId".to_string(),
        TypeRef::Named(name) if name == "payload" => "Payload?".to_string(),
        ty => luau_type(ty),
    };
    format!("{}: {ty}", param.name.replace('-', "_"))
}

/// `(player: PlayerId, reason: string)` and what comes back.
pub fn signature(function: &Function) -> (String, String) {
    let params: Vec<String> = function.params.iter().map(param).collect();
    let answer = answer(&function.result);
    let answer = answer.map_or_else(|| "()".to_string(), luau_type);
    // The glue of the host waits for the spawn, and gives what comes of it.
    let answer = if answer == "SpawnTicket" {
        "EntityId".to_string()
    } else {
        answer
    };
    (format!("({})", params.join(", ")), answer)
}
