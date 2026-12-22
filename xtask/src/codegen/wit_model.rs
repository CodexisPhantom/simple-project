//! The WIT model used by codegen, and every validator from `scripting.md` §3.1 step 2.
//!
//! This is the only module that imports `wit-parser`. Everything downstream sees the plain
//! structs below, so swapping the parser crate later touches nothing else.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::fs;
use std::path::Path;

use wit_parser::{PackageId, Resolve, Results, Type, TypeDefKind, WorldItem as ResolvedWorldItem};

use super::golden::GeneratedFile;
use super::lua_names::NameMap;
use super::type_defs::{self, Member, Shape, TypeDef};

/// One validation finding, located with a repository-relative file and a one-based line.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Finding {
    pub path: String,
    pub line: usize,
    pub message: String,
}

impl Finding {
    pub fn new(path: impl Into<String>, line: usize, message: impl Into<String>) -> Self {
        Self {
            path: path.into(),
            line,
            message: message.into(),
        }
    }

    pub fn location(&self) -> String {
        format!("{}:{}", self.path, self.line)
    }
}

impl fmt::Display for Finding {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{}: {}", self.location(), self.message)
    }
}

impl std::error::Error for Finding {}

#[derive(Debug, Clone)]
pub struct WitModel {
    pub package_name: String,
    pub package_version: String,
    pub package_declaration: String,
    pub interfaces: Vec<Interface>,
    pub worlds: Vec<World>,
    pub resource_handles: Vec<LocatedName>,
}

#[derive(Debug, Clone)]
pub struct Interface {
    pub name: String,
    pub docs: String,
    pub file: String,
    pub line: usize,
    pub functions: Vec<Function>,
    /// The types it declares itself. Those it takes with `use` are where they come from.
    pub types: Vec<TypeDef>,
    pub type_names: Vec<LocatedName>,
    pub member_names: Vec<LocatedName>,
}

#[derive(Debug, Clone)]
pub struct Function {
    pub name: String,
    pub line: usize,
    pub documented: bool,
    pub docs: String,
    pub params: Vec<Param>,
    pub result: ReturnType,
}

#[derive(Debug, Clone)]
pub struct Param {
    pub name: String,
    pub ty: TypeRef,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReturnType {
    Unit,
    Value(TypeRef),
    Result {
        ok: Option<Box<TypeRef>>,
        err: Option<Box<TypeRef>>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TypeRef {
    Bool,
    U8,
    U16,
    U32,
    U64,
    S8,
    S16,
    S32,
    S64,
    F32,
    F64,
    Char,
    String,
    Named(String),
    List(Box<TypeRef>),
    Option(Box<TypeRef>),
    Tuple(Vec<TypeRef>),
}

#[derive(Debug, Clone)]
pub struct World {
    pub name: String,
    pub file: String,
    pub line: usize,
    pub imports: Vec<WorldItem>,
    pub exports: Vec<WorldItem>,
}

#[derive(Debug, Clone)]
pub struct WorldItem {
    pub interface: String,
    pub line: usize,
    pub package_matches: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocatedName {
    pub path: String,
    pub line: usize,
    pub name: String,
}

const EXPECTED_HANDLERS: &[&str] = &[
    "on-start",
    "on-stop",
    "on-tick",
    "on-event",
    "on-command",
    "on-export",
    "on-callback",
];

#[derive(Debug, Default)]
struct RawPackage {
    files: Vec<RawFile>,
}

#[derive(Debug)]
struct RawFile {
    path: String,
    package_lines: Vec<(usize, String)>,
    interfaces: BTreeMap<String, RawInterface>,
    worlds: BTreeMap<String, RawWorld>,
}

#[derive(Debug, Default)]
struct RawInterface {
    line: usize,
    functions: BTreeMap<String, RawFunction>,
    type_lines: BTreeMap<String, usize>,
    member_lines: BTreeMap<(String, String), usize>,
}

#[derive(Debug)]
struct RawFunction {
    line: usize,
    documented: bool,
}

#[derive(Debug)]
struct RawWorld {
    file: String,
    line: usize,
    imports: Vec<RawReference>,
    exports: Vec<RawReference>,
}

#[derive(Debug)]
struct RawReference {
    line: usize,
    target: String,
}

/// Parse `wit/api` under `root` into the plain model, reporting source-located findings.
pub fn parse(root: &Path) -> Result<WitModel, Vec<Finding>> {
    let raw = scan_raw(root)?;
    let mut findings = precheck_raw(&raw);
    if !findings.is_empty() {
        findings.sort();
        return Err(findings);
    }

    let api_dir = root.join("wit").join("api");
    let mut resolve = Resolve::new();
    let (package_id, _) = resolve.push_dir(&api_dir).map_err(|error| {
        vec![Finding::new(
            "wit/api",
            1,
            format!("WIT parse failed: {error:#}"),
        )]
    })?;

    build_model(&resolve, package_id, &raw).map_err(|mut findings| {
        findings.sort();
        findings
    })
}

fn build_model(
    resolve: &Resolve,
    package_id: PackageId,
    raw: &RawPackage,
) -> Result<WitModel, Vec<Finding>> {
    let package = &resolve.packages[package_id];
    let package_name = format!("{}:{}", package.name.namespace, package.name.name);
    let package_version = package
        .name
        .version
        .as_ref()
        .map(ToString::to_string)
        .unwrap_or_default();
    let package_declaration = if package_version.is_empty() {
        package_name.clone()
    } else {
        format!("{package_name}@{package_version}")
    };

    let raw_interfaces: BTreeMap<&str, (&RawFile, &RawInterface)> = raw
        .files
        .iter()
        .flat_map(|file| {
            file.interfaces
                .iter()
                .map(move |(name, interface)| (name.as_str(), (file, interface)))
        })
        .collect();

    let mut interfaces = Vec::new();
    let mut resource_handles = Vec::new();
    for (name, id) in &package.interfaces {
        let resolved = &resolve.interfaces[*id];
        let raw_entry = raw_interfaces.get(name.as_str());
        let file = raw_entry
            .map(|(raw_file, _)| raw_file.path.clone())
            .unwrap_or_else(|| format!("wit/api/{name}.wit"));
        let line = raw_entry.map_or(1, |(_, raw_interface)| raw_interface.line);
        let raw_functions = raw_entry.map(|(_, raw_interface)| &raw_interface.functions);
        let raw_types = raw_entry.map(|(_, raw_interface)| &raw_interface.type_lines);
        let raw_members = raw_entry.map(|(_, raw_interface)| &raw_interface.member_lines);

        let mut functions = Vec::new();
        for (function_name, function) in &resolved.functions {
            let raw_function = raw_functions.and_then(|map| map.get(function_name));
            let function_line = raw_function.map_or(line, |raw_fn| raw_fn.line);
            let documented =
                !function.docs.is_empty() && raw_function.is_none_or(|raw_fn| raw_fn.documented);
            let params = function
                .params
                .iter()
                .map(|(param_name, ty)| Param {
                    name: param_name.clone(),
                    ty: convert_type(resolve, ty),
                })
                .collect();
            let result = convert_results(resolve, &function.results);
            functions.push(Function {
                name: function_name.clone(),
                line: function_line,
                documented,
                docs: docs(&function.docs),
                params,
                result,
            });
        }

        let mut types = Vec::new();
        let mut type_names = Vec::new();
        let mut member_names = Vec::new();
        for (type_name, type_id) in &resolved.types {
            let definition = &resolve.types[*type_id];
            let type_line = raw_types
                .and_then(|lines| lines.get(type_name))
                .copied()
                .unwrap_or(line);
            let located = LocatedName {
                path: file.clone(),
                line: type_line,
                name: type_name.clone(),
            };
            type_names.push(located.clone());
            if let Some(shape) = convert_definition(resolve, type_name, &definition.kind) {
                types.push(TypeDef {
                    name: type_name.clone(),
                    path: file.clone(),
                    line: type_line,
                    docs: docs(&definition.docs),
                    shape,
                });
            }
            let members: Vec<&str> = match &definition.kind {
                TypeDefKind::Resource => {
                    resource_handles.push(located);
                    Vec::new()
                }
                TypeDefKind::Record(record) => record
                    .fields
                    .iter()
                    .map(|field| field.name.as_str())
                    .collect(),
                TypeDefKind::Enum(enumeration) => enumeration
                    .cases
                    .iter()
                    .map(|case| case.name.as_str())
                    .collect(),
                TypeDefKind::Variant(variant) => variant
                    .cases
                    .iter()
                    .map(|case| case.name.as_str())
                    .collect(),
                TypeDefKind::Flags(flags) => {
                    flags.flags.iter().map(|flag| flag.name.as_str()).collect()
                }
                _ => Vec::new(),
            };
            for member in members {
                let member_line = raw_members
                    .and_then(|lines| lines.get(&(type_name.clone(), member.to_string())))
                    .copied()
                    .unwrap_or(type_line);
                member_names.push(LocatedName {
                    path: file.clone(),
                    line: member_line,
                    name: member.to_string(),
                });
            }
        }

        interfaces.push(Interface {
            name: name.clone(),
            docs: docs(&resolved.docs),
            file,
            line,
            functions,
            types,
            type_names,
            member_names,
        });
    }

    let raw_worlds: BTreeMap<&str, &RawWorld> = raw
        .files
        .iter()
        .flat_map(|file| {
            file.worlds
                .iter()
                .map(move |(name, world)| (name.as_str(), world))
        })
        .collect();

    let mut worlds = Vec::new();
    for (world_name, id) in &package.worlds {
        let resolved = &resolve.worlds[*id];
        let raw_world = raw_worlds.get(world_name.as_str()).copied();
        let file = raw_world
            .map(|world| world.file.clone())
            .unwrap_or_else(|| "wit/api/world.wit".to_string());
        let line = raw_world.map_or(1, |world| world.line);
        let imports = convert_world_items(
            resolve,
            package_id,
            resolved.imports.iter(),
            raw_world,
            raw_world.map(|world| world.imports.as_slice()),
        );
        let exports = convert_world_items(
            resolve,
            package_id,
            resolved.exports.iter(),
            raw_world,
            raw_world.map(|world| world.exports.as_slice()),
        );
        worlds.push(World {
            name: world_name.clone(),
            file,
            line,
            imports,
            exports,
        });
    }

    Ok(WitModel {
        package_name,
        package_version,
        package_declaration,
        interfaces,
        worlds,
        resource_handles,
    })
}

fn convert_world_items<'a>(
    resolve: &Resolve,
    package_id: PackageId,
    items: impl Iterator<Item = (&'a wit_parser::WorldKey, &'a ResolvedWorldItem)>,
    raw_world: Option<&RawWorld>,
    raw_refs: Option<&[RawReference]>,
) -> Vec<WorldItem> {
    let mut result = Vec::new();
    for (key, item) in items {
        let ResolvedWorldItem::Interface(id) = item else {
            continue;
        };
        let interface = &resolve.interfaces[*id];
        let name = interface
            .name
            .clone()
            .or_else(|| match key {
                wit_parser::WorldKey::Name(name) => Some(name.clone()),
                wit_parser::WorldKey::Interface(_) => None,
            })
            .unwrap_or_default();
        let line = raw_refs
            .and_then(|refs| refs.iter().find(|reference| reference.target == name))
            .map_or(raw_world.map_or(1, |world| world.line), |reference| {
                reference.line
            });
        result.push(WorldItem {
            interface: name,
            line,
            package_matches: interface.package == Some(package_id),
        });
    }
    result
}

fn docs(docs: &wit_parser::Docs) -> String {
    docs.contents.as_deref().unwrap_or("").trim().to_string()
}

/// What `name` is made of, or none when the interface only takes it from another one.
fn convert_definition(resolve: &Resolve, name: &str, kind: &TypeDefKind) -> Option<Shape> {
    let member = |name: &String, ty: Option<&Type>| Member {
        name: name.clone(),
        ty: ty.map(|ty| convert_type(resolve, ty)),
    };
    Some(match kind {
        TypeDefKind::Type(Type::Id(id)) if resolve.types[*id].name.as_deref() == Some(name) => {
            return None;
        }
        TypeDefKind::Type(inner) => Shape::Alias(convert_type(resolve, inner)),
        TypeDefKind::Record(record) => {
            let fields = record.fields.iter();
            Shape::Record(fields.map(|it| member(&it.name, Some(&it.ty))).collect())
        }
        TypeDefKind::Enum(literals) => {
            let cases = literals.cases.iter();
            Shape::Enum(cases.map(|it| member(&it.name, None)).collect())
        }
        TypeDefKind::Variant(variant) => {
            let cases = variant.cases.iter();
            Shape::Variant(cases.map(|it| member(&it.name, it.ty.as_ref())).collect())
        }
        _ => Shape::Unsupported,
    })
}

fn convert_type(resolve: &Resolve, ty: &Type) -> TypeRef {
    match ty {
        Type::Bool => TypeRef::Bool,
        Type::U8 => TypeRef::U8,
        Type::U16 => TypeRef::U16,
        Type::U32 => TypeRef::U32,
        Type::U64 => TypeRef::U64,
        Type::S8 => TypeRef::S8,
        Type::S16 => TypeRef::S16,
        Type::S32 => TypeRef::S32,
        Type::S64 => TypeRef::S64,
        Type::F32 => TypeRef::F32,
        Type::F64 => TypeRef::F64,
        Type::Char => TypeRef::Char,
        Type::String => TypeRef::String,
        Type::Id(id) => {
            let definition = &resolve.types[*id];
            if let Some(name) = &definition.name {
                return TypeRef::Named(name.clone());
            }
            match &definition.kind {
                TypeDefKind::Type(inner) => convert_type(resolve, inner),
                TypeDefKind::Option(inner) => {
                    TypeRef::Option(Box::new(convert_type(resolve, inner)))
                }
                TypeDefKind::List(inner) => TypeRef::List(Box::new(convert_type(resolve, inner))),
                TypeDefKind::Tuple(tuple) => TypeRef::Tuple(
                    tuple
                        .types
                        .iter()
                        .map(|inner| convert_type(resolve, inner))
                        .collect(),
                ),
                TypeDefKind::Result(result) => TypeRef::Named(format!(
                    "result<{}, {}>",
                    result
                        .ok
                        .as_ref()
                        .map(|ok| render_debug_type(resolve, ok))
                        .unwrap_or_else(|| "_".to_string()),
                    result
                        .err
                        .as_ref()
                        .map(|err| render_debug_type(resolve, err))
                        .unwrap_or_else(|| "_".to_string()),
                )),
                other => TypeRef::Named(format!("{other:?}")),
            }
        }
    }
}

fn render_debug_type(resolve: &Resolve, ty: &Type) -> String {
    match ty {
        Type::Id(id) => resolve.types[*id]
            .name
            .clone()
            .unwrap_or_else(|| "anonymous".to_string()),
        other => format!("{other:?}"),
    }
}

fn convert_results(resolve: &Resolve, results: &Results) -> ReturnType {
    match results {
        Results::Named(params) if params.is_empty() => ReturnType::Unit,
        Results::Named(params) => ReturnType::Value(TypeRef::Tuple(
            params
                .iter()
                .map(|(_, ty)| convert_type(resolve, ty))
                .collect(),
        )),
        Results::Anon(Type::Id(id)) => match &resolve.types[*id].kind {
            TypeDefKind::Result(result) => ReturnType::Result {
                ok: result
                    .ok
                    .as_ref()
                    .map(|ty| Box::new(convert_type(resolve, ty))),
                err: result
                    .err
                    .as_ref()
                    .map(|ty| Box::new(convert_type(resolve, ty))),
            },
            _ => ReturnType::Value(convert_type(resolve, &Type::Id(*id))),
        },
        Results::Anon(ty) => ReturnType::Value(convert_type(resolve, ty)),
    }
}

fn scan_raw(root: &Path) -> Result<RawPackage, Vec<Finding>> {
    let api_dir = root.join("wit").join("api");
    let read_dir = fs::read_dir(&api_dir).map_err(|error| {
        vec![Finding::new(
            "wit/api",
            1,
            format!("reading {}: {error}", api_dir.display()),
        )]
    })?;
    let mut paths: Vec<_> = read_dir
        .map(|entry| entry.map(|entry| entry.path()))
        .collect::<std::io::Result<Vec<_>>>()
        .map_err(|error| vec![Finding::new("wit/api", 1, error.to_string())])?
        .into_iter()
        .filter(|path| path.extension().and_then(|ext| ext.to_str()) == Some("wit"))
        .collect();
    paths.sort();
    if paths.is_empty() {
        return Err(vec![Finding::new("wit/api", 1, "no .wit files found")]);
    }
    let mut files = Vec::new();
    for path in paths {
        let file_name = path
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("unknown.wit");
        let relative = format!("wit/api/{file_name}");
        let text = fs::read_to_string(&path).map_err(|error| {
            vec![Finding::new(
                relative.clone(),
                1,
                format!("reading {relative}: {error}"),
            )]
        })?;
        files.push(scan_file(&relative, &text));
    }
    Ok(RawPackage { files })
}

fn scan_file(path: &str, text: &str) -> RawFile {
    let mut file = RawFile {
        path: path.to_string(),
        package_lines: Vec::new(),
        interfaces: BTreeMap::new(),
        worlds: BTreeMap::new(),
    };

    let mut depth: i32 = 0;
    let mut current_interface: Option<String> = None;
    let mut current_world: Option<String> = None;
    let mut current_members: Option<(String, i32)> = None;
    let mut doc_pending = false;

    for (index, raw) in text.lines().enumerate() {
        let line_no = index + 1;
        let trimmed = raw.trim();
        if trimmed.starts_with("///") {
            doc_pending = true;
            continue;
        }
        if trimmed.starts_with("//") || trimmed.is_empty() {
            doc_pending = false;
            continue;
        }
        let code = strip_line_comment(raw).trim();
        if code.is_empty() {
            doc_pending = false;
            continue;
        }

        if code.starts_with("package ") {
            file.package_lines
                .push((line_no, code.trim_end_matches(';').trim().to_string()));
        }

        let opens = code.matches('{').count() as i32;
        let closes = code.matches('}').count() as i32;

        if let Some((type_name, body_depth)) = current_members.as_ref()
            && *body_depth == depth
            && !code.starts_with('}')
            && let Some(member) = leading_ident(code)
            && let Some(interface_name) = current_interface.as_deref()
            && let Some(interface) = file.interfaces.get_mut(interface_name)
        {
            interface
                .member_lines
                .insert((type_name.clone(), member.to_string()), line_no);
        }

        if current_interface.is_none()
            && current_world.is_none()
            && depth == 0
            && let Some(name) = block_name(code, "interface")
        {
            let raw_interface = file.interfaces.entry(name.clone()).or_default();
            raw_interface.line = line_no;
            current_interface = Some(name);
        } else if current_interface.is_none()
            && current_world.is_none()
            && depth == 0
            && let Some(name) = block_name(code, "world")
        {
            file.worlds.insert(
                name.clone(),
                RawWorld {
                    file: path.to_string(),
                    line: line_no,
                    imports: Vec::new(),
                    exports: Vec::new(),
                },
            );
            current_world = Some(name);
        } else if let Some(world_name) = current_world.as_deref() {
            if let Some(rest) = code.strip_prefix("import ") {
                if let Some(world) = file.worlds.get_mut(world_name) {
                    world.imports.push(RawReference {
                        line: line_no,
                        target: rest.trim_end_matches(';').trim().to_string(),
                    });
                }
            } else if let Some(rest) = code.strip_prefix("export ")
                && let Some(world) = file.worlds.get_mut(world_name)
            {
                world.exports.push(RawReference {
                    line: line_no,
                    target: rest.trim_end_matches(';').trim().to_string(),
                });
            }
        } else if let Some(interface_name) = current_interface.as_deref() {
            if let Some((keyword, rest)) = code.split_once(char::is_whitespace)
                && matches!(
                    keyword,
                    "type" | "record" | "enum" | "variant" | "flags" | "resource"
                )
                && let Some(name) = declared_name(rest)
                && let Some(interface) = file.interfaces.get_mut(interface_name)
            {
                interface.type_lines.insert(name.clone(), line_no);
                if matches!(keyword, "record" | "enum" | "variant" | "flags") && opens > closes {
                    current_members = Some((name, depth + opens - closes));
                }
            }
            if let Some(function_name) = leading_ident(code)
                && let Some(after_colon) =
                    code[function_name.len()..].trim_start().strip_prefix(':')
                && after_colon
                    .trim_start()
                    .strip_prefix("func")
                    .is_some_and(|rest| rest.trim_start().starts_with('('))
                && let Some(interface) = file.interfaces.get_mut(interface_name)
            {
                interface.functions.insert(
                    function_name.to_string(),
                    RawFunction {
                        line: line_no,
                        documented: doc_pending,
                    },
                );
            }
        }

        doc_pending = false;
        depth += opens - closes;
        if depth <= 0 {
            depth = 0;
            current_interface = None;
            current_world = None;
            current_members = None;
        } else if current_members
            .as_ref()
            .is_some_and(|(_, body_depth)| depth < *body_depth)
        {
            current_members = None;
        }
    }

    file
}

fn declared_name(rest: &str) -> Option<String> {
    let token = rest.trim_start().split(char::is_whitespace).next()?;
    let token = token.split('=').next()?;
    let name = token.trim_end_matches([';', '{', '=']);
    if name.is_empty() {
        None
    } else {
        Some(name.to_string())
    }
}

fn block_name(code: &str, keyword: &str) -> Option<String> {
    let rest = code.strip_prefix(keyword)?.trim_start();
    let (head, _) = rest.split_once('{')?;
    let name = head.trim();
    if name.is_empty() {
        None
    } else {
        Some(name.to_string())
    }
}

fn leading_ident(text: &str) -> Option<&str> {
    let end = text
        .char_indices()
        .find(|(_, ch)| !(ch.is_ascii_lowercase() || ch.is_ascii_digit() || *ch == '-'))
        .map_or(text.len(), |(index, _)| index);
    if end == 0 { None } else { Some(&text[..end]) }
}

fn strip_line_comment(line: &str) -> &str {
    match line.find("//") {
        Some(index) => &line[..index],
        None => line,
    }
}

fn precheck_raw(raw: &RawPackage) -> Vec<Finding> {
    let mut findings = Vec::new();
    let interfaces: BTreeSet<&str> = raw
        .files
        .iter()
        .flat_map(|file| file.interfaces.keys().map(String::as_str))
        .collect();

    for file in &raw.files {
        for (line, _) in &file.package_lines {
            if file.path != "wit/api/world.wit" {
                findings.push(Finding::new(
                    &file.path,
                    *line,
                    format!(
                        "only wit/api/world.wit may declare the package, found it in {}",
                        file.path
                    ),
                ));
            }
        }
        for (world_name, world) in &file.worlds {
            for (kind, refs) in [("imports", &world.imports), ("exports", &world.exports)] {
                for reference in refs {
                    if !interfaces.contains(reference.target.as_str()) {
                        findings.push(Finding::new(
                            &world.file,
                            reference.line,
                            format!(
                                "world `{world_name}` {kind} `{}`, which is not an interface of this package",
                                reference.target
                            ),
                        ));
                    }
                }
            }
        }
    }
    findings
}

/// The five validator groups of `scripting.md` §3.1 step 2. Returns every finding.
pub fn validate(model: &WitModel, capabilities: &NameMap, lua_names: &NameMap) -> Vec<Finding> {
    let mut findings = Vec::new();
    let mut known_functions: BTreeMap<(String, String), (&str, usize)> = BTreeMap::new();

    for world in &model.worlds {
        for (kind, items) in [("imports", &world.imports), ("exports", &world.exports)] {
            for item in items {
                if !item.package_matches {
                    findings.push(Finding::new(
                        &world.file,
                        item.line,
                        format!(
                            "world `{}` {kind} `{}`, which is not an interface of package {}",
                            world.name, item.interface, model.package_name
                        ),
                    ));
                }
            }
        }
        if world.name.to_ascii_lowercase().contains("lua") {
            findings.push(Finding::new(
                &world.file,
                world.line,
                format!("world name `{}` must not mention Lua", world.name),
            ));
        }
    }

    for interface in &model.interfaces {
        if interface.name.to_ascii_lowercase().contains("lua") {
            findings.push(Finding::new(
                &interface.file,
                interface.line,
                format!("interface name `{}` must not mention Lua", interface.name),
            ));
        }
        for type_name in &interface.type_names {
            if type_name.name.to_ascii_lowercase().contains("lua") {
                findings.push(Finding::new(
                    &type_name.path,
                    type_name.line,
                    format!("type name `{}` must not mention Lua", type_name.name),
                ));
            }
        }
        for member in &interface.member_names {
            if member.name.to_ascii_lowercase().contains("lua") {
                findings.push(Finding::new(
                    &member.path,
                    member.line,
                    format!("type member name `{}` must not mention Lua", member.name),
                ));
            }
        }
        for function in &interface.functions {
            known_functions.insert(
                (interface.name.clone(), function.name.clone()),
                (&interface.file, function.line),
            );
            if !function.documented {
                findings.push(Finding::new(
                    &interface.file,
                    function.line,
                    format!(
                        "function `{}.{}` has no /// doc comment",
                        interface.name, function.name
                    ),
                ));
            }
            if function.name.to_ascii_lowercase().contains("lua") {
                findings.push(Finding::new(
                    &interface.file,
                    function.line,
                    format!(
                        "function name `{}.{}` must not mention Lua",
                        interface.name, function.name
                    ),
                ));
            }
            for param in &function.params {
                if param.name.to_ascii_lowercase().contains("lua") {
                    findings.push(Finding::new(
                        &interface.file,
                        function.line,
                        format!(
                            "parameter name `{}` of function `{}.{}` must not mention Lua",
                            param.name, interface.name, function.name
                        ),
                    ));
                }
            }

            let key = format!("{}.{}", interface.name, function.name);
            if capabilities.get(&interface.name, &function.name).is_none() {
                findings.push(Finding::new(
                    &interface.file,
                    function.line,
                    format!("function `{key}` has no capability line in wit/capabilities.toml"),
                ));
            }

            match lua_names.get(&interface.name, &function.name) {
                None => findings.push(Finding::new(
                    &interface.file,
                    function.line,
                    format!("function `{key}` has no Lua name in wit/lua-names.toml"),
                )),
                Some(entry) if entry.value.is_empty() => findings.push(Finding::new(
                    lua_names.path(),
                    entry.line,
                    format!("Lua name for `{key}` is empty"),
                )),
                Some(entry) if interface.name == "handlers" && entry.value != "none" => {
                    findings.push(Finding::new(
                        lua_names.path(),
                        entry.line,
                        format!("handler `{key}` has no Lua global and must map to `none`"),
                    ));
                }
                Some(entry) if interface.name != "handlers" && entry.value == "none" => {
                    findings.push(Finding::new(
                        lua_names.path(),
                        entry.line,
                        format!("function `{key}` must have a Lua name"),
                    ));
                }
                Some(_) => {}
            }
        }
    }

    for ((interface, function), entry) in capabilities.iter() {
        if !known_functions.contains_key(&(interface.to_string(), function.to_string())) {
            findings.push(Finding::new(
                capabilities.path(),
                entry.line,
                format!("entry `{interface}.{function}` has no WIT function"),
            ));
        }
        if entry.value.is_empty() {
            findings.push(Finding::new(
                capabilities.path(),
                entry.line,
                format!("capability for `{interface}.{function}` is empty"),
            ));
        } else if !valid_capability(&entry.value) {
            findings.push(Finding::new(
                capabilities.path(),
                entry.line,
                format!(
                    "capability for `{interface}.{function}` must be `none` or dot-separated [a-z][a-z0-9-]* segments, got `{}`",
                    entry.value
                ),
            ));
        }
    }
    for ((interface, function), entry) in lua_names.iter() {
        if !known_functions.contains_key(&(interface.to_string(), function.to_string())) {
            findings.push(Finding::new(
                lua_names.path(),
                entry.line,
                format!("entry `{interface}.{function}` has no WIT function"),
            ));
        }
    }

    for resource in &model.resource_handles {
        findings.push(Finding::new(
            &resource.path,
            resource.line,
            format!(
                "WIT `resource` handle `{}` is forbidden where a plain integer will do",
                resource.name
            ),
        ));
    }

    validate_handlers(model, &mut findings);
    findings.extend(type_defs::validate(model, lua_names));
    finish(findings)
}

fn validate_handlers(model: &WitModel, findings: &mut Vec<Finding>) {
    let Some(interface) = model
        .interfaces
        .iter()
        .find(|interface| interface.name == "handlers")
    else {
        findings.push(Finding::new(
            "wit/api/handlers.wit",
            1,
            "interface `handlers` is missing",
        ));
        return;
    };
    let expected: BTreeSet<&str> = EXPECTED_HANDLERS.iter().copied().collect();
    let actual: BTreeSet<&str> = interface
        .functions
        .iter()
        .map(|function| function.name.as_str())
        .collect();
    let missing: Vec<&str> = expected.difference(&actual).copied().collect();
    let extra: Vec<&str> = actual.difference(&expected).copied().collect();
    if !missing.is_empty() || !extra.is_empty() {
        let details = [
            (!missing.is_empty()).then(|| format!("missing {}", missing.join(", "))),
            (!extra.is_empty()).then(|| format!("unexpected {}", extra.join(", "))),
        ]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join("; ");
        findings.push(Finding::new(
            &interface.file,
            interface.line,
            format!("interface `handlers` must declare exactly the {EXPECTED_HANDLERS_COUNT} entry points: {details}"),
        ));
    }
    for function in &interface.functions {
        if !expected.contains(function.name.as_str()) {
            findings.push(Finding::new(
                &interface.file,
                function.line,
                format!(
                    "interface `handlers` declares unexpected entry point `{}`",
                    function.name
                ),
            ));
        }
    }
}

fn valid_capability(value: &str) -> bool {
    value == "none"
        || value.split('.').all(|segment| {
            let mut chars = segment.chars();
            matches!(chars.next(), Some(ch) if ch.is_ascii_lowercase())
                && chars.all(|ch| ch.is_ascii_lowercase() || ch.is_ascii_digit() || ch == '-')
        })
}

const EXPECTED_HANDLERS_COUNT: usize = EXPECTED_HANDLERS.len();

pub fn validate_schema_version(root: &Path, model: &WitModel) -> Vec<Finding> {
    let path = "wit/schema-version";
    match fs::read_to_string(root.join(path)) {
        Ok(text) => {
            let version = text.trim();
            if version == model.package_version {
                Vec::new()
            } else {
                vec![Finding::new(
                    path,
                    1,
                    format!(
                        "schema version `{version}` differs from WIT package version `{}`",
                        model.package_version
                    ),
                )]
            }
        }
        Err(error) => vec![Finding::new(path, 1, format!("reading {path}: {error}"))],
    }
}

pub fn validate_generated(files: &[GeneratedFile]) -> Vec<Finding> {
    let mut findings = Vec::new();
    for file in files {
        let budget = if file.path.ends_with("globals.rs") {
            200
        } else {
            400
        };
        let lines = file.contents.lines().count();
        if lines > budget {
            findings.push(Finding::new(
                &file.path,
                budget + 1,
                format!("generated file has {lines} lines, over its {budget}-line budget"),
            ));
        }
    }
    finish(findings)
}

fn finish(mut findings: Vec<Finding>) -> Vec<Finding> {
    findings.sort_by(|left, right| {
        (&left.path, left.line, &left.message).cmp(&(&right.path, right.line, &right.message))
    });
    findings.dedup();
    findings
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicU64, Ordering};

    static NEXT: AtomicU64 = AtomicU64::new(0);

    pub struct Fixture {
        pub root: PathBuf,
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.root);
        }
    }

    pub fn fixture(tag: &str) -> Fixture {
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        let root =
            std::env::temp_dir().join(format!("sixm-wit-model-{}-{tag}-{id}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        copy_dir(&super::super::repo_root().join("wit"), &root.join("wit"));
        Fixture { root }
    }

    fn copy_dir(source: &Path, destination: &Path) {
        fs::create_dir_all(destination).unwrap();
        for entry in fs::read_dir(source).unwrap() {
            let entry = entry.unwrap();
            let path = entry.path();
            if path.is_dir() {
                copy_dir(&path, &destination.join(entry.file_name()));
            } else {
                let text = fs::read_to_string(&path).unwrap();
                fs::write(
                    destination.join(entry.file_name()),
                    text.replace("\r\n", "\n"),
                )
                .unwrap();
            }
        }
    }

    fn line_of(text: &str, needle: &str) -> usize {
        text.lines()
            .position(|line| line.contains(needle))
            .unwrap_or_else(|| panic!("missing `{needle}`"))
            + 1
    }

    pub fn validate_root(root: &Path) -> Result<(), Vec<Finding>> {
        let model = parse(root)?;
        let capabilities =
            NameMap::load(root, "wit/capabilities.toml").map_err(|finding| vec![finding])?;
        let lua_names =
            NameMap::load(root, "wit/lua-names.toml").map_err(|finding| vec![finding])?;
        let findings = validate(&model, &capabilities, &lua_names);
        if findings.is_empty() {
            Ok(())
        } else {
            Err(findings)
        }
    }

    pub fn read(root: &Path, relative: &str) -> String {
        fs::read_to_string(root.join(relative)).unwrap()
    }

    pub fn write(root: &Path, relative: &str, text: &str) {
        fs::write(root.join(relative), text).unwrap();
    }

    #[test]
    fn missing_doc_fails_with_file_and_line() {
        let fixture = fixture("doc");
        let relative = "wit/api/log.wit";
        let original = read(&fixture.root, relative);
        let changed = original.replace(
            "    /// Writes one message at info level, prefixed with the resource name.\n",
            "",
        );
        assert_ne!(original, changed);
        write(&fixture.root, relative, &changed);
        let expected_line = line_of(&changed, "print: func");
        let findings = validate_root(&fixture.root).unwrap_err();
        assert!(
            findings.iter().any(|finding| {
                finding.path == relative
                    && finding.line == expected_line
                    && finding.message.contains("log.print")
                    && finding.message.contains("doc comment")
            }),
            "expected doc finding at {relative}:{expected_line}, got {findings:?}"
        );
    }

    #[test]
    fn missing_capability_fails_with_file_and_line() {
        let fixture = fixture("capability");
        let wit = read(&fixture.root, "wit/api/log.wit");
        let expected_line = line_of(&wit, "print: func");
        let caps_path = "wit/capabilities.toml";
        let caps = read(&fixture.root, caps_path);
        let changed = caps.replace("print = \"none\"\n", "");
        assert_ne!(caps, changed);
        write(&fixture.root, caps_path, &changed);
        let findings = validate_root(&fixture.root).unwrap_err();
        assert!(
            findings.iter().any(|finding| {
                finding.path == "wit/api/log.wit"
                    && finding.line == expected_line
                    && finding.message.contains("log.print")
                    && finding.message.contains("capabilities.toml")
            }),
            "expected capability finding at wit/api/log.wit:{expected_line}, got {findings:?}"
        );
    }

    #[test]
    fn missing_lua_name_fails_with_file_and_line() {
        let fixture = fixture("lua-name");
        let wit = read(&fixture.root, "wit/api/log.wit");
        let expected_line = line_of(&wit, "print: func");
        let names_path = "wit/lua-names.toml";
        let names = read(&fixture.root, names_path);
        let changed = names.replace("print = \"print\"\n", "");
        assert_ne!(names, changed);
        write(&fixture.root, names_path, &changed);
        let findings = validate_root(&fixture.root).unwrap_err();
        assert!(
            findings.iter().any(|finding| {
                finding.path == "wit/api/log.wit"
                    && finding.line == expected_line
                    && finding.message.contains("log.print")
                    && finding.message.contains("lua-names.toml")
            }),
            "expected Lua name finding at wit/api/log.wit:{expected_line}, got {findings:?}"
        );
    }

    #[test]
    fn foreign_import_fails_with_file_and_line() {
        let fixture = fixture("import");
        let relative = "wit/api/world.wit";
        let world = read(&fixture.root, relative);
        let expected_line = line_of(&world, "import types;");
        let changed = world.replace("  import types;", "  import foreign;");
        assert_ne!(world, changed);
        write(&fixture.root, relative, &changed);
        let findings = validate_root(&fixture.root).unwrap_err();
        assert!(
            findings.iter().any(|finding| {
                finding.path == relative
                    && finding.line == expected_line
                    && finding.message.contains("foreign")
                    && finding.message.contains("not an interface")
            }),
            "expected import finding at {relative}:{expected_line}, got {findings:?}"
        );
    }

    #[test]
    fn missing_handlers_entry_fails_with_file_and_line() {
        let fixture = fixture("handlers");
        let relative = "wit/api/handlers.wit";
        let handlers = read(&fixture.root, relative);
        let changed = handlers.replace(
            "    /// Called every script tick, before threads are resumed.\n    on-tick: func(delta-milliseconds: u32);\n",
            "",
        );
        assert_ne!(handlers, changed);
        write(&fixture.root, relative, &changed);
        let expected_line = line_of(&changed, "interface handlers");
        let findings = validate_root(&fixture.root).unwrap_err();
        assert!(
            findings.iter().any(|finding| {
                finding.path == relative
                    && finding.line == expected_line
                    && finding.message.contains("handlers")
                    && finding.message.contains("on-tick")
            }),
            "expected handlers finding at {relative}:{expected_line}, got {findings:?}"
        );
    }

    #[test]
    fn lua_name_in_wit_fails_with_file_and_line() {
        let fixture = fixture("lua-lint");
        let relative = "wit/api/log.wit";
        let log = read(&fixture.root, relative);
        let changed = log.replace("    print: func", "    lua-print: func");
        assert_ne!(log, changed);
        write(&fixture.root, relative, &changed);
        let expected_line = line_of(&changed, "lua-print: func");
        let findings = validate_root(&fixture.root).unwrap_err();
        assert!(
            findings.iter().any(|finding| {
                finding.path == relative
                    && finding.line == expected_line
                    && finding.message.contains("lua-print")
                    && finding.message.contains("must not mention Lua")
            }),
            "expected name-lint finding at {relative}:{expected_line}, got {findings:?}"
        );
    }

    #[test]
    fn resource_handle_fails_with_file_and_line() {
        let fixture = fixture("resource");
        let relative = "wit/api/types.wit";
        let types = read(&fixture.root, relative);
        let changed = types.replace(
            "interface types {\n",
            "interface types {\n    /// A forbidden handle.\n    resource bag;\n",
        );
        assert_ne!(types, changed);
        write(&fixture.root, relative, &changed);
        let expected_line = line_of(&changed, "resource bag;");
        let findings = validate_root(&fixture.root).unwrap_err();
        assert!(
            findings.iter().any(|finding| {
                finding.path == relative
                    && finding.line == expected_line
                    && finding.message.contains("resource")
                    && finding.message.contains("bag")
            }),
            "expected resource finding at {relative}:{expected_line}, got {findings:?}"
        );
    }

    #[test]
    fn tab_after_keyword_cleans_declared_name() {
        let fixture = fixture("tab-keyword");
        let relative = "wit/api/types.wit";
        let types = read(&fixture.root, relative);
        let changed = types.replace(
            "interface types {\n",
            "interface types {\n    /// A forbidden handle.\n    resource\tbag;\n",
        );
        assert_ne!(types, changed);
        write(&fixture.root, relative, &changed);
        let expected_line = line_of(&changed, "resource\tbag;");
        let findings = validate_root(&fixture.root).unwrap_err();
        assert!(
            findings.iter().any(|finding| {
                finding.path == relative
                    && finding.line == expected_line
                    && finding.message.contains("`bag`")
                    && !finding.message.contains("bag;")
            }),
            "expected cleaned resource finding at {relative}:{expected_line}, got {findings:?}"
        );
    }

    #[test]
    fn func_with_space_before_paren_is_scanned_at_function_line() {
        let fixture = fixture("func-space");
        let relative = "wit/api/log.wit";
        let original = read(&fixture.root, relative);
        let changed = original
            .replace(
                "    /// Writes one message at info level, prefixed with the resource name.\n",
                "",
            )
            .replace(
                "    print: func(message: string);",
                "    print: func (message: string);",
            );
        assert_ne!(original, changed);
        write(&fixture.root, relative, &changed);
        let expected_line = line_of(&changed, "print: func (");
        let findings = validate_root(&fixture.root).unwrap_err();
        assert!(
            findings.iter().any(|finding| {
                finding.path == relative
                    && finding.line == expected_line
                    && finding.message.contains("log.print")
                    && finding.message.contains("doc comment")
            }),
            "expected doc finding at {relative}:{expected_line}, got {findings:?}"
        );
    }

    #[test]
    fn lua_in_param_name_fails_with_file_and_line() {
        let fixture = fixture("lua-param");
        let relative = "wit/api/log.wit";
        let original = read(&fixture.root, relative);
        let changed = original.replace(
            "print: func(message: string);",
            "print: func(lua-message: string);",
        );
        assert_ne!(original, changed);
        write(&fixture.root, relative, &changed);
        let expected_line = line_of(&changed, "lua-message");
        let findings = validate_root(&fixture.root).unwrap_err();
        assert!(
            findings.iter().any(|finding| {
                finding.path == relative
                    && finding.line == expected_line
                    && finding.message.contains("lua-message")
                    && finding.message.contains("must not mention Lua")
            }),
            "expected param-name finding at {relative}:{expected_line}, got {findings:?}"
        );
    }

    #[test]
    fn lua_in_record_field_fails_with_file_and_line() {
        let fixture = fixture("lua-field");
        let relative = "wit/api/types.wit";
        let original = read(&fixture.root, relative);
        let changed =
            original.replace("        kind: error-kind,", "        lua-kind: error-kind,");
        assert_ne!(original, changed);
        write(&fixture.root, relative, &changed);
        let expected_line = line_of(&changed, "lua-kind:");
        let findings = validate_root(&fixture.root).unwrap_err();
        assert!(
            findings.iter().any(|finding| {
                finding.path == relative
                    && finding.line == expected_line
                    && finding.message.contains("lua-kind")
                    && finding.message.contains("must not mention Lua")
            }),
            "expected field-name finding at {relative}:{expected_line}, got {findings:?}"
        );
    }

    #[test]
    fn lua_in_enum_case_fails_with_file_and_line() {
        let fixture = fixture("lua-enum");
        let relative = "wit/api/types.wit";
        let original = read(&fixture.root, relative);
        let changed = original.replace(
            "        capability-denied,",
            "        lua-capability-denied,",
        );
        assert_ne!(original, changed);
        write(&fixture.root, relative, &changed);
        let expected_line = line_of(&changed, "lua-capability-denied");
        let findings = validate_root(&fixture.root).unwrap_err();
        assert!(
            findings.iter().any(|finding| {
                finding.path == relative
                    && finding.line == expected_line
                    && finding.message.contains("lua-capability-denied")
                    && finding.message.contains("must not mention Lua")
            }),
            "expected enum-case finding at {relative}:{expected_line}, got {findings:?}"
        );
    }

    #[test]
    fn invalid_capability_value_fails_with_file_and_line() {
        let fixture = fixture("invalid-capability");
        let caps_path = "wit/capabilities.toml";
        let original = read(&fixture.root, caps_path);
        let changed = original.replace("coords = \"game.read\"", "coords = \"game read\"");
        assert_ne!(original, changed);
        write(&fixture.root, caps_path, &changed);
        let expected_line = line_of(&changed, "game read");
        let findings = validate_root(&fixture.root).unwrap_err();
        assert!(
            findings.iter().any(|finding| {
                finding.path == caps_path
                    && finding.line == expected_line
                    && finding.message.contains("game read")
                    && finding.message.contains("capability")
            }),
            "expected capability finding at {caps_path}:{expected_line}, got {findings:?}"
        );
    }

    #[test]
    fn generated_file_size_budget_fails_with_file_and_line() {
        let globals = GeneratedFile {
            path: "crates/core/scripting/src/generated/globals.rs".to_string(),
            contents: "x\n".repeat(201),
        };
        let findings = validate_generated(&[globals]);
        assert!(
            findings.iter().any(|finding| {
                finding.path.ends_with("globals.rs")
                    && finding.line == 201
                    && finding.message.contains("200-line budget")
            }),
            "expected size finding, got {findings:?}"
        );

        let api = GeneratedFile {
            path: "crates/core/scripting/src/generated/api.rs".to_string(),
            contents: "x\n".repeat(401),
        };
        let findings = validate_generated(&[api]);
        assert!(
            findings.iter().any(|finding| {
                finding.path.ends_with("api.rs")
                    && finding.line == 401
                    && finding.message.contains("400-line budget")
            }),
            "expected api size finding, got {findings:?}"
        );
    }
}
