//! Renders the glue: one module per interface with one short function per WIT function, and
//! `globals.rs`, which puts them into the state of a side (`scripting.md` §3.2).

use std::collections::BTreeSet;

use super::golden::{GeneratedFile, HEADER};
use super::rust_api::{answer, is_lent};
use super::source::{
    SERVED_BY_HOST, SHARED_BY_HOST, Source, capability_variant, functions, mentioned, pascal,
    rust_type, snake,
};
use super::wit_model::{Function, Interface};

const DIRECTORY: &str = "crates/core/scripting/src/generated";

pub fn render(source: &Source<'_>) -> Vec<GeneratedFile> {
    let interfaces = source.interfaces();
    let mut files = vec![
        GeneratedFile {
            path: format!("{DIRECTORY}.rs"),
            contents: render_mod(&interfaces),
        },
        file("globals", render_globals(source)),
    ];
    let modules = interfaces.into_iter();
    files.extend(modules.map(|it| file(&snake(&it.name), render_module(source, it))));
    files
}

fn file(module: &str, contents: String) -> GeneratedFile {
    GeneratedFile {
        path: format!("{DIRECTORY}/{module}.rs"),
        contents,
    }
}

fn render_mod(interfaces: &[&Interface]) -> String {
    let mut output = format!("{HEADER}\n\n");
    output.push_str(
        "#[allow(unused_variables, reason = \"a body only says that the host lacks the function\")]\n\
         pub mod api;\npub(crate) mod globals;\npub mod types;\npub mod version;\n\n",
    );
    for interface in interfaces {
        output.push_str(&format!("mod {};\n", snake(&interface.name)));
    }
    output
}

fn render_globals(source: &Source<'_>) -> String {
    let mut output = format!(
        "{HEADER}\n\n\
         use std::sync::Arc;\n\n\
         use super::api::{{ClientApi, ServerApi}};\n\
         use crate::call::Functions;\n\
         use crate::events::LocalEvents;\n\
         use crate::host::HostLog;\n\
         use crate::scheduler::Scheduler;\n"
    );
    for (world, api) in [("server", "ServerApi"), ("client", "ClientApi")] {
        output.push_str(&format!(
            "\n/// What a script on the {world} finds, on top of the sandbox. Of two functions with \
             one name the\n/// later one stays.\n\
             pub(crate) fn {world}(\n    api: &Arc<dyn {api}>,\n    \
             events: &Arc<LocalEvents>,\n    log: &Arc<HostLog>,\n    \
             timers: &Arc<Scheduler>,\n) -> Functions {{\n    \
             let mut to = Functions::default();\n"
        ));
        for interface in source.imports(world) {
            let module = snake(&interface.name);
            let is_local = [SERVED_BY_HOST, SHARED_BY_HOST]
                .concat()
                .contains(&interface.name.as_str());
            let from = if is_local { module.as_str() } else { "api" };
            output.push_str(&format!(
                "    super::{module}::install(&mut to, {from}.clone());\n"
            ));
        }
        output.push_str("    to\n}\n");
    }
    output
}

fn render_module(source: &Source<'_>, interface: &Interface) -> String {
    let api = pascal(&interface.name);
    let functions = functions(interface);
    let mut types = BTreeSet::new();
    let params = functions.iter().flat_map(|it| &it.params);
    params.for_each(|param| mentioned(&param.ty, &mut types));
    let types: Vec<String> = types.into_iter().collect();

    let mut output = format!("{HEADER}\n\nuse std::sync::Arc;\n\n");
    let needs_any = functions
        .iter()
        .any(|it| source.capability(interface, it).is_some());
    if needs_any {
        output.push_str("use sixm_security::Capability;\n\n");
    }
    output.push_str(&format!("use super::api::{api};\n"));
    if !types.is_empty() {
        output.push_str(&format!("use super::types::{{{}}};\n", types.join(", ")));
    }
    output.push_str("use crate::call::{Answer, Call, Functions};\n");

    output.push_str(&format!(
        "\n/// Adds the functions of `{}`.\n\
         pub(super) fn install(to: &mut Functions, api: Arc<dyn {api}>) {{\n",
        interface.name
    ));
    for function in &functions {
        let script = source.script_name(interface, function);
        let name = snake(&function.name);
        output.push_str(&format!("    to.add(\"{script}\", &api, {name});\n"));
    }
    output.push_str("}\n");
    for function in functions {
        output.push('\n');
        output.push_str(&render_function(source, interface, function));
    }
    output
}

/// The check, the arguments, the call: every function has these three parts and no other.
fn render_function(source: &Source<'_>, interface: &Interface, function: &Function) -> String {
    let script = source.script_name(interface, function);
    let capability = source.capability(interface, function);
    let needs = capability.map_or_else(
        || "needs no capability".to_string(),
        |capability| format!("needs `{capability}`"),
    );
    let mut output = format!(
        "/// `{script}` is `{}.{}` and {needs}.\n\
         fn {}(api: &dyn {}, call: &mut Call<'_>) -> Answer {{\n",
        interface.name,
        function.name,
        snake(&function.name),
        pascal(&interface.name)
    );
    if let Some(capability) = capability {
        let variant = capability_variant(capability);
        output.push_str(&format!("    call.needs(Capability::{variant})?;\n"));
    }
    let mut arguments = String::new();
    for param in &function.params {
        let (name, ty) = (snake(&param.name), rust_type(&param.ty));
        output.push_str(&format!(
            "    let {name}: {ty} = call.argument(\"{}\")?;\n",
            param.name
        ));
        let lend = if is_lent(&param.ty) { "&" } else { "" };
        arguments.push_str(&format!(", {lend}{name}"));
    }
    let name = snake(&function.name);
    let run = format!("api.{name}(call.caller()?{arguments})?");
    if answer(&function.result).is_some() {
        output.push_str(&format!(
            "    let answer = {run};\n    call.reply(answer)\n}}\n"
        ));
    } else {
        output.push_str(&format!("    {run};\n    call.done()\n}}\n"));
    }
    output
}
