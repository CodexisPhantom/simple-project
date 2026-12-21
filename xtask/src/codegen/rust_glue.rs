//! Renders the Rust outputs of `scripting.md` §3.2: the API traits, the API version constant and
//! the generated `Capability` enum.

use std::collections::{BTreeMap, BTreeSet};

use super::golden::{GeneratedFile, HEADER};
use super::lua_names::NameMap;
use super::wit_model::{Function, Interface, ReturnType, TypeRef, WitModel};

pub const API_PATH: &str = "crates/core/scripting/src/generated/api.rs";
pub const VERSION_PATH: &str = "crates/core/scripting/src/generated/version.rs";
pub const CAPABILITY_PATH: &str = "crates/core/security/src/generated/capability.rs";

/// Render every output, sorted by path so writes and diffs are deterministic.
pub fn render(model: &WitModel, capabilities: &NameMap) -> Vec<GeneratedFile> {
    let mut files = vec![
        GeneratedFile {
            path: API_PATH.to_string(),
            contents: render_api(model),
        },
        GeneratedFile {
            path: VERSION_PATH.to_string(),
            contents: render_version(model),
        },
        GeneratedFile {
            path: CAPABILITY_PATH.to_string(),
            contents: render_capability(capabilities),
        },
    ];
    files.sort_by(|left, right| left.path.cmp(&right.path));
    files
}

/// Count the `fn ` lines in the rendered `api.rs`; the CLI reports this number.
pub fn api_function_count(files: &[GeneratedFile]) -> usize {
    files
        .iter()
        .find(|file| file.path == API_PATH)
        .map_or(0, |file| {
            file.contents
                .lines()
                .filter(|line| line.contains("fn "))
                .count()
        })
}

fn render_api(model: &WitModel) -> String {
    let interfaces: BTreeMap<&str, &Interface> = model
        .interfaces
        .iter()
        .map(|interface| (interface.name.as_str(), interface))
        .collect();

    let mut output = String::new();
    output.push_str(HEADER);
    output.push_str("\n\n/// The host functions a server-side script sees (`world server`).\n");
    output.push_str("#[rustfmt::skip]\n");
    output.push_str("pub trait ServerApi: Send + Sync {\n");
    render_world_methods(&mut output, model, &interfaces, "server");
    output.push_str("}\n\n");

    output.push_str("/// The host functions a client-side script sees (`world client`).\n");
    output.push_str("#[rustfmt::skip]\n");
    output.push_str("pub trait ClientApi: Send + Sync {\n");
    render_world_methods(&mut output, model, &interfaces, "client");
    output.push_str("}\n\n");

    output.push_str(
        "/// The guest entry points a script implements (the exported `handlers` interface).\n",
    );
    output.push_str("#[rustfmt::skip]\n");
    output.push_str("pub trait Handlers: Send + Sync {\n");
    if let Some(handlers) = interfaces.get("handlers") {
        for function in sorted_functions(handlers) {
            let method = handler_method_name(&function.name);
            output.push_str(&render_method(&method, function));
            output.push('\n');
        }
    }
    output.push_str("}\n");
    output
}

fn render_world_methods(
    output: &mut String,
    model: &WitModel,
    interfaces: &BTreeMap<&str, &Interface>,
    world_name: &str,
) {
    let Some(world) = model.worlds.iter().find(|world| world.name == world_name) else {
        return;
    };
    let names: BTreeSet<&str> = world
        .imports
        .iter()
        .map(|item| item.interface.as_str())
        .collect();
    for name in names {
        let Some(interface) = interfaces.get(name) else {
            continue;
        };
        for function in sorted_functions(interface) {
            let method = method_name(&interface.name, &function.name);
            output.push_str(&render_method(&method, function));
            output.push('\n');
        }
    }
}

fn sorted_functions(interface: &Interface) -> Vec<&Function> {
    let mut functions: Vec<&Function> = interface.functions.iter().collect();
    functions.sort_by(|left, right| left.name.cmp(&right.name));
    functions
}

fn method_name(interface: &str, function: &str) -> String {
    match (interface, function) {
        // The names of the scripting.md §2 public interface examples are kept verbatim; the rest
        // follow the mechanical `<interface>_<function>` rule.
        ("players", "get-all") => "players_list".to_string(),
        ("players", "is-player-ace-allowed") => "players_is_ace_allowed".to_string(),
        ("events", "trigger-client-event") => "events_trigger_client".to_string(),
        ("events", "trigger-server-event") => "events_trigger_server".to_string(),
        ("entities", "get-spawn-status") => "entities_spawn_status".to_string(),
        _ => format!("{}_{}", snake(interface), snake(function)),
    }
}

fn handler_method_name(function: &str) -> String {
    snake(function)
}

fn render_method(name: &str, function: &Function) -> String {
    let mut params = String::from("&self");
    for param in &function.params {
        params.push_str(", ");
        params.push_str(&snake(&param.name));
        params.push_str(": ");
        params.push_str(&rust_type(&param.ty, true));
    }
    let result = rust_return(&function.result);
    let single = match &result {
        Some(result) => format!("    fn {name}({params}) -> {result};"),
        None => format!("    fn {name}({params});"),
    };
    if single.chars().count() <= 100 {
        return single;
    }

    let head = format!("    fn {name}({params})");
    if head.chars().count() <= 100 {
        return match &result {
            Some(result) => format!("{head}\n        -> {result};"),
            None => format!("{head};"),
        };
    }

    let mut lines = vec![format!("    fn {name}("), "        &self,".to_string()];
    for param in &function.params {
        lines.push(format!(
            "        {}: {},",
            snake(&param.name),
            rust_type(&param.ty, true)
        ));
    }
    match &result {
        Some(result) => lines.push(format!("    ) -> {result};")),
        None => lines.push("    );".to_string()),
    }
    lines.join("\n")
}

fn rust_return(result: &ReturnType) -> Option<String> {
    match result {
        ReturnType::Unit => None,
        ReturnType::Value(ty) => Some(rust_type(ty, false)),
        ReturnType::Result { ok, err } => {
            let ok = ok
                .as_deref()
                .map_or_else(|| "()".to_string(), |ty| rust_type(ty, false));
            if err.is_some() {
                Some(format!("Result<{ok}>"))
            } else {
                Some(format!("Result<{ok}, ()>"))
            }
        }
    }
}

fn rust_type(ty: &TypeRef, borrowed: bool) -> String {
    match ty {
        TypeRef::Bool => "bool".to_string(),
        TypeRef::U8 => "u8".to_string(),
        TypeRef::U16 => "u16".to_string(),
        TypeRef::U32 => "u32".to_string(),
        TypeRef::U64 => "u64".to_string(),
        TypeRef::S8 => "i8".to_string(),
        TypeRef::S16 => "i16".to_string(),
        TypeRef::S32 => "i32".to_string(),
        TypeRef::S64 => "i64".to_string(),
        TypeRef::F32 => "f32".to_string(),
        TypeRef::F64 => "f64".to_string(),
        TypeRef::Char => "char".to_string(),
        TypeRef::String => {
            if borrowed {
                "&str".to_string()
            } else {
                "String".to_string()
            }
        }
        TypeRef::Named(name) => pascal(name),
        TypeRef::List(inner) => {
            if borrowed {
                format!("&[{}]", rust_type(inner, false))
            } else {
                format!("Vec<{}>", rust_type(inner, false))
            }
        }
        TypeRef::Option(inner) => format!("Option<{}>", rust_type(inner, borrowed)),
        TypeRef::Tuple(items) => {
            let rendered: Vec<String> = items.iter().map(|item| rust_type(item, false)).collect();
            if rendered.len() == 1 {
                format!("({},)", rendered[0])
            } else {
                format!("({})", rendered.join(", "))
            }
        }
    }
}

fn pascal(name: &str) -> String {
    let mut out = String::new();
    for (index, segment) in name.split('-').enumerate() {
        if segment.is_empty() {
            continue;
        }
        if index > 0 || out.is_empty() {
            let mut chars = segment.chars();
            if let Some(first) = chars.next() {
                out.extend(first.to_uppercase());
                out.push_str(chars.as_str());
            }
        }
    }
    out
}

fn snake(name: &str) -> String {
    name.replace('-', "_")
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

fn render_capability(capabilities: &NameMap) -> String {
    let named: BTreeSet<String> = capabilities
        .iter()
        .map(|(_, entry)| entry.value.clone())
        .filter(|value| value != "none")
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
    output
}

fn capability_variant(capability: &str) -> String {
    let mut out = String::new();
    for segment in capability.split('.') {
        if segment == "statebag" {
            out.push_str("StateBag");
            continue;
        }
        for part in segment.split('-') {
            let mut chars = part.chars();
            if let Some(first) = chars.next() {
                out.extend(first.to_uppercase());
                out.push_str(chars.as_str());
            }
        }
    }
    out
}
