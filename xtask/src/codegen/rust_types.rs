//! Renders `types.rs`: the WIT types, and for most of them how a script value becomes one
//! (`scripting.md` §2.4).

use super::golden::{GeneratedFile, HEADER};
use super::source::{Source, comment, pascal, rust_type, snake};
use super::type_defs::{Member, Shape, TypeDef};
use super::wit_model::TypeRef;

pub const TYPES_PATH: &str = "crates/core/scripting/src/generated/types.rs";

/// Types a script spells in a way of its own: a vector of Luau, a function, a plain table. Their
/// conversions are written by hand in `convert.rs` and `payload.rs`.
const BY_HAND: &[&str] = &["handler-id", "host-error", "payload", "scalar", "vector3"];

pub fn render(source: &Source<'_>) -> GeneratedFile {
    let mut output =
        format!("{HEADER}\n\nuse crate::convert::{{id, literals, record, variant}};\n");
    for (name, definition) in &source.types {
        output.push('\n');
        output.push_str(&if BY_HAND.contains(name) {
            render_plain(source, definition)
        } else {
            render_converted(source, definition)
        });
    }
    GeneratedFile {
        path: TYPES_PATH.to_string(),
        contents: output,
    }
}

/// A type whose conversion a macro of `convert.rs` writes.
fn render_converted(source: &Source<'_>, definition: &TypeDef) -> String {
    let of = &definition.name;
    let name = pascal(of);
    let docs = comment(&docs(definition), "    ///");
    let (kind, body) = match &definition.shape {
        Shape::Alias(ty) => return format!("id! {{\n{docs}    {name}({})\n}}\n", rust_type(ty)),
        Shape::Record(_) => ("record", ": "),
        Shape::Enum(_) => ("literals", ""),
        Shape::Variant(_) => ("variant", "("),
        Shape::Unsupported => return String::new(),
    };
    let members: String = definition
        .shape
        .members()
        .iter()
        .map(|member| {
            let spelled = source.member_name(of, &member.name);
            let rust = match (body, &member.ty) {
                (": ", Some(ty)) => format!("{}: {}", snake(&member.name), rust_type(ty)),
                (_, Some(ty)) => format!("{}({})", pascal(&member.name), rust_type(ty)),
                (_, None) => pascal(&member.name),
            };
            format!("        {rust} = \"{spelled}\",\n")
        })
        .collect();
    format!("{kind}! {{\n{docs}    {name} {{\n{members}    }}\n}}\n")
}

/// Only the type.
fn render_plain(source: &Source<'_>, definition: &TypeDef) -> String {
    let name = pascal(&definition.name);
    let docs = comment(&docs(definition), "///");
    let is_copy = source.is_copy(&TypeRef::Named(definition.name.clone()));
    let copy = if is_copy { "Copy, " } else { "" };
    let derive = format!("{docs}#[derive(Clone, {copy}Debug, PartialEq)]\n");
    let lines = |render: fn(&Member) -> String| -> String {
        definition.shape.members().iter().map(render).collect()
    };
    match &definition.shape {
        Shape::Alias(ty) => format!("{derive}pub struct {name}(pub {});\n", rust_type(ty)),
        Shape::Record(_) => {
            let mut fields = lines(|it| {
                let ty = it.ty.as_ref().map(rust_type).unwrap_or_default();
                format!("    pub {}: {ty},\n", snake(&it.name))
            });
            // The names of an event's fields are those of its manifest, shared instead of copied.
            if definition.name == "payload" {
                fields = fields.replace("(String,", "(std::sync::Arc<str>,");
            }
            format!("{derive}pub struct {name} {{\n{fields}}}\n")
        }
        _ => {
            let arms = lines(|it| match &it.ty {
                Some(ty) => format!("    {}({}),\n", pascal(&it.name), rust_type(ty)),
                None => format!("    {},\n", pascal(&it.name)),
            });
            format!("{derive}pub enum {name} {{\n{arms}}}\n")
        }
    }
}

fn docs(definition: &TypeDef) -> String {
    if definition.docs.is_empty() {
        format!("`{}` of the WIT package.", definition.name)
    } else {
        definition.docs.clone()
    }
}
