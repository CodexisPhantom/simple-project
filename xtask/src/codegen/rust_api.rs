//! Renders what the rest of the workspace implements and reads: the traits in `api.rs`, the API
//! version constant and the `Capability` enum (`scripting.md` §3.2).

use std::collections::BTreeSet;

use super::golden::{GeneratedFile, HEADER};
use super::source::{
    SERVED_BY_HOST, Source, capability_variant, comment, functions, mentioned, pascal, rust_type,
    snake,
};
use super::wit_model::{Function, Interface, ReturnType, TypeRef, WitModel};

pub const API_PATH: &str = "crates/core/scripting/src/generated/api.rs";
pub const VERSION_PATH: &str = "crates/core/scripting/src/generated/version.rs";
pub const CAPABILITY_PATH: &str = "crates/core/security/src/generated/capability.rs";

pub fn render(source: &Source<'_>) -> Vec<GeneratedFile> {
    [
        (API_PATH, render_api(source)),
        (VERSION_PATH, render_version(source.model)),
        (CAPABILITY_PATH, render_capability(source)),
    ]
    .map(|(path, contents)| GeneratedFile {
        path: path.to_string(),
        contents,
    })
    .into()
}

/// Count the `fn ` lines in the rendered `api.rs`; the CLI reports this number.
pub fn api_function_count(files: &[GeneratedFile]) -> usize {
    let api = files.iter().find(|file| file.path == API_PATH);
    api.map_or(0, |file| {
        let lines = file.contents.lines();
        lines.filter(|line| line.contains("fn ")).count()
    })
}

fn render_api(source: &Source<'_>) -> String {
    let interfaces = source.interfaces();
    let mut types = BTreeSet::new();
    for function in interfaces.iter().flat_map(|it| functions(it)) {
        for param in &function.params {
            mentioned(&param.ty, &mut types);
        }
        if let Some(ty) = answer(&function.result) {
            mentioned(ty, &mut types);
        }
    }
    types.remove("Bytes");
    let types: Vec<String> = types.into_iter().collect();

    let mut output = format!("{HEADER}\n\n");
    output.push_str(&format!("use super::types::{{{}}};\n", types.join(", ")));
    output.push_str("use crate::call::{Caller, HostResult, missing};\n");
    output.push_str("use crate::convert::Bytes;\n");
    for interface in interfaces {
        output.push('\n');
        output.push_str(&comment(&interface.docs, "///"));
        let name = pascal(&interface.name);
        output.push_str(&format!("pub trait {name}: Send + Sync {{\n"));
        for function in functions(interface) {
            output.push_str(&comment(&function.docs, "    ///"));
            output.push_str(&render_method(interface, function));
        }
        output.push_str("}\n");
    }
    for (world, name) in [("server", "ServerApi"), ("client", "ClientApi")] {
        output.push_str(&render_world(source, world, name));
    }
    output
}

/// The traits one side has to implement.
fn render_world(source: &Source<'_>, world: &str, name: &str) -> String {
    let mut imports = source.imports(world);
    imports.retain(|it| !SERVED_BY_HOST.contains(&it.name.as_str()));
    let traits: Vec<String> = imports.iter().map(|it| pascal(&it.name)).collect();
    let traits = traits.join(" + ");
    format!(
        "\n/// Everything a script on the {world} reaches outside its host (`world {world}`).\n\
         pub trait {name}: {traits} {{}}\n\
         impl<T: {traits}> {name} for T {{}}\n"
    )
}

/// What a function answers when nothing goes wrong.
pub fn answer(result: &ReturnType) -> Option<&TypeRef> {
    match result {
        ReturnType::Unit => None,
        ReturnType::Value(ty) => Some(ty),
        ReturnType::Result { ok, .. } => ok.as_deref(),
    }
}

/// Text and lists are lent; the rest is small, or something the host keeps.
fn param_type(ty: &TypeRef) -> String {
    match ty {
        TypeRef::String => "&str".to_string(),
        TypeRef::List(inner) if **inner != TypeRef::U8 => format!("&[{}]", rust_type(inner)),
        ty => rust_type(ty),
    }
}

/// Whether the glue passes a reference to what it read.
pub fn is_lent(ty: &TypeRef) -> bool {
    param_type(ty).starts_with('&')
}

fn render_method(interface: &Interface, function: &Function) -> String {
    let params: String = function
        .params
        .iter()
        .map(|param| format!(", {}: {}", snake(&param.name), param_type(&param.ty)))
        .collect();
    let result = answer(&function.result).map_or_else(|| "()".to_string(), rust_type);
    let name = snake(&function.name);
    let head = format!("    fn {name}(&self, caller: &Caller{params}) -> HostResult<{result}>");
    let body = format!("missing(\"{}.{}\")", interface.name, function.name);
    let line = format!("{head} {{ {body} }}\n");
    if line.len() <= 101 {
        line
    } else {
        format!("{head} {{\n        {body}\n    }}\n")
    }
}

fn render_version(model: &WitModel) -> String {
    format!(
        "{HEADER}\n\n\
/// The version of the `sixm:api` WIT package the generated code was built from.\n\
pub const API_VERSION: &str = \"{}\";\n\n\
/// Alias of [`API_VERSION`], for the protocol handshake.\n\
pub const SIXM_API_VERSION: &str = API_VERSION;\n\n\
/// The WIT package identifier, including its version.\n\
pub const API_PACKAGE: &str = \"{}\";\n",
        model.package_version, model.package_declaration
    )
}

fn render_capability(source: &Source<'_>) -> String {
    let named: BTreeSet<&str> = source
        .capabilities
        .iter()
        .map(|(_, entry)| entry.value.as_str())
        .filter(|value| *value != "none")
        .chain(super::ASKED_BY_THE_HOST)
        .collect();

    let mut output = String::new();
    output.push_str(HEADER);
    output.push_str(
        "\n\n/// A capability a resource can be granted, generated from `wit/capabilities.toml`.\n",
    );
    output.push_str("#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]\n");
    output.push_str("pub enum Capability {\n");
    for capability in &named {
        output.push_str(&format!("    /// `{capability}`\n"));
        output.push_str(&format!("    {},\n", capability_variant(capability)));
    }
    output.push_str("}\n");

    // Two interfaces may offer one function, on one side each. It needs the same on both.
    let mut needed = BTreeSet::new();
    for interface in source.interfaces() {
        for function in functions(interface) {
            if let Some(capability) = source.capability(interface, function) {
                let names = source.script_names(interface, function).into_iter();
                needed.extend(names.map(|name| (name, capability)));
            }
        }
    }
    output
        .push_str("\n/// What the functions of scripts need, by name. The others need nothing.\n");
    output.push_str(&format!(
        "pub const NEEDED_BY: [(&str, Capability); {}] = [\n",
        needed.len()
    ));
    for (function, capability) in needed {
        let variant = capability_variant(capability);
        output.push_str(&format!("    (\"{function}\", Capability::{variant}),\n"));
    }
    output.push_str("];\n");
    output
}
