//! The types a manifest declares, for the scripts and the page of its resource.

use std::collections::BTreeSet;
use std::fmt::Write as _;

use crate::manifest::schema::IntKind;
use crate::manifest::{Manifest, SchemaType, UiDirection};

const LUAU_HEADER: &str = "-- written by `sixm types` from resource.toml, do not edit\n";
const TYPESCRIPT_HEADER: &str = "// written by `sixm types` from resource.toml, do not edit\n";

/// The definitions for the scripts: a type for the payload of each event, the arguments of each
/// command and callback, and the function behind each export.
pub(super) fn luau(manifest: &Manifest) -> String {
    let mut text = LUAU_HEADER.to_owned();
    let mut names = BTreeSet::new();
    let mut declare = |kind: &str, name: &str, docs: &str, ty: &str| {
        let name = type_name(&mut names, kind, name);
        let _ = write!(text, "\n--- {docs}\nexport type {name} = {ty}\n");
    };
    for event in &manifest.events {
        // The part before the colon is the resource.
        let local = event.name.split_once(':').map_or("", |(_, local)| local);
        let docs = format!("What the net event `{}` carries.", event.name);
        let ty = luau_table(event.fields.iter());
        declare("Event", local, &docs, &ty);
    }
    for command in &manifest.commands {
        let docs = format!("The arguments of the command `{}`.", command.name);
        let ty = luau_table(command.args.iter().map(|(name, ty)| (name, ty)));
        declare("Command", &command.name, &docs, &ty);
    }
    for export in &manifest.exports {
        let docs = format!("The function behind the export `{}`.", export.name);
        let params = export.params.iter().map(|(_, ty)| luau_type(ty));
        let params: Vec<_> = params.collect();
        let returns = export.returns.as_ref().map(luau_type);
        let returns = returns.unwrap_or_else(|| "()".to_owned());
        let ty = format!("({}) -> {returns}", params.join(", "));
        declare("Export", &export.name, &docs, &ty);
    }
    for message in &manifest.ui_callbacks {
        let (kind, docs) = match message.direction {
            UiDirection::ScriptToPage => ("Message", "What the page gets as"),
            UiDirection::PageToScript => ("Callback", "What the page calls with:"),
        };
        let docs = format!("{docs} `{}`.", message.name);
        declare(
            kind,
            &message.name,
            &docs,
            &luau_table(message.fields.iter()),
        );
    }
    text
}

/// The definitions for the page: what its `message` event brings, and what it may call.
pub(super) fn typescript(manifest: &Manifest) -> String {
    let name = quoted(manifest.name.as_str());
    let of = |direction| {
        let messages = manifest.ui_callbacks.iter();
        messages.filter(move |it| it.direction == direction)
    };
    let payloads = of(UiDirection::ScriptToPage).map(|it| typescript_object(it.fields.iter()));
    let payloads: Vec<_> = payloads.collect();
    let payload = match payloads.as_slice() {
        [] => "never".to_owned(),
        payloads => payloads.join(" | "),
    };
    let mut text = format!(
        "{TYPESCRIPT_HEADER}\n\
         /** The `data` of a `message` event whose `origin` is `https://app.sixm`. */\n\
         interface SixmMessage {{\n  v: 1;\n  seq: number;\n  resource: {name};\n  kind: \"send\";\n  \
         payload: {payload};\n}}\n\n\
         /** What `https://{}.sixm/__callback/<name>` takes as JSON, and the `payload` it answers. */\n\
         interface SixmCallbacks {{\n",
        manifest.name
    );
    for callback in of(UiDirection::PageToScript) {
        let returns = callback.returns.as_ref().map(typescript_type);
        let _ = writeln!(
            text,
            "  {}: {{ request: {}; response: {} }};",
            quoted(&callback.name),
            typescript_object(callback.fields.iter()),
            returns.unwrap_or_else(|| "null".to_owned())
        );
    }
    text + "}\n"
}

/// `phone-call` as `Event_phone_call`, which no other type has.
fn type_name(taken: &mut BTreeSet<String>, kind: &str, name: &str) -> String {
    let safe = |it: char| if it.is_ascii_alphanumeric() { it } else { '_' };
    let mut found = format!("{kind}_{}", name.chars().map(safe).collect::<String>());
    while !taken.insert(found.clone()) {
        found.push('_');
    }
    found
}

fn luau_table<'a>(fields: impl Iterator<Item = (&'a String, &'a SchemaType)>) -> String {
    let fields = fields.map(|(name, ty)| format!("[{}]: {}", quoted(name), luau_type(ty)));
    let fields: Vec<_> = fields.collect();
    match fields.as_slice() {
        [] => "{}".to_owned(),
        fields => format!("{{ {} }}", fields.join(", ")),
    }
}

/// The names are those of the definitions of the API.
fn luau_type(ty: &SchemaType) -> String {
    match ty {
        SchemaType::Bool => "boolean".to_owned(),
        SchemaType::Int { kind, .. } if *kind == IntKind::I64 => "long".to_owned(),
        SchemaType::Int { .. } => "integer".to_owned(),
        SchemaType::Float { .. } => "number".to_owned(),
        SchemaType::String { .. } => "string".to_owned(),
        SchemaType::Player => "PlayerId".to_owned(),
        SchemaType::Entity => "EntityId".to_owned(),
        SchemaType::Vector3 => "vector".to_owned(),
        SchemaType::Enum(literals) => one_of(literals),
        SchemaType::List(inner) => format!("{{ {} }}", luau_type(inner)),
        SchemaType::Optional(inner) => format!("({})?", luau_type(inner)),
    }
}

fn typescript_object<'a>(fields: impl Iterator<Item = (&'a String, &'a SchemaType)>) -> String {
    let fields = fields.map(|(name, ty)| {
        let mark = if matches!(ty, SchemaType::Optional(_)) {
            "?"
        } else {
            ""
        };
        format!("{}{mark}: {}", quoted(name), typescript_type(ty))
    });
    let fields: Vec<_> = fields.collect();
    match fields.as_slice() {
        [] => "Record<string, never>".to_owned(),
        fields => format!("{{ {} }}", fields.join("; ")),
    }
}

fn typescript_type(ty: &SchemaType) -> String {
    match ty {
        SchemaType::Bool => "boolean".to_owned(),
        // A number up to 2^53 and text beyond, as for the scripts.
        SchemaType::Int { kind, .. } if *kind == IntKind::I64 => "number | string".to_owned(),
        SchemaType::Entity => "number | string".to_owned(),
        SchemaType::Int { .. } | SchemaType::Float { .. } | SchemaType::Player => {
            "number".to_owned()
        }
        SchemaType::String { .. } => "string".to_owned(),
        SchemaType::Vector3 => "{ x: number; y: number; z: number }".to_owned(),
        SchemaType::Enum(literals) => one_of(literals),
        SchemaType::List(inner) => format!("({})[]", typescript_type(inner)),
        SchemaType::Optional(inner) => typescript_type(inner),
    }
}

fn one_of(literals: &[String]) -> String {
    let literals: Vec<_> = literals.iter().map(|it| quoted(it)).collect();
    literals.join(" | ")
}

/// A string both languages read. A manifest allows control characters in the names of fields only,
/// where they make no sense, so they are left out.
fn quoted(text: &str) -> String {
    let mut quoted = String::from("\"");
    for character in text.chars().filter(|it| !it.is_control()) {
        if matches!(character, '"' | '\\') {
            quoted.push('\\');
        }
        quoted.push(character);
    }
    quoted + "\""
}
