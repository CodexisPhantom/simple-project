//! The types the interfaces declare: one table for all of them, and the rules they follow so that
//! a script has one spelling and one shape for each.

use std::collections::{BTreeMap, BTreeSet};

use super::lua_names::NameMap;
use super::wit_model::{Finding, ReturnType, TypeRef, WitModel};

/// One type a WIT interface declares.
#[derive(Debug, Clone)]
pub struct TypeDef {
    pub name: String,
    pub path: String,
    pub line: usize,
    pub docs: String,
    pub shape: Shape,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Shape {
    Alias(TypeRef),
    Record(Vec<Member>),
    Enum(Vec<Member>),
    Variant(Vec<Member>),
    /// Nothing v1 converts, such as `flags`.
    Unsupported,
}

impl Shape {
    pub fn members(&self) -> &[Member] {
        match self {
            Self::Record(members) | Self::Enum(members) | Self::Variant(members) => members,
            Self::Alias(_) | Self::Unsupported => &[],
        }
    }
}

/// A field, a literal or an arm.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Member {
    pub name: String,
    pub ty: Option<TypeRef>,
}

/// Every type a function of a script can meet, by name. A type of the same name and shape in two
/// interfaces is one type.
pub fn used(model: &WitModel) -> BTreeMap<&str, &TypeDef> {
    let mut declared: BTreeMap<&str, &TypeDef> = BTreeMap::new();
    for definition in definitions(model) {
        declared.entry(&definition.name).or_insert(definition);
    }
    let mut wanted = BTreeSet::new();
    for interface in &model.interfaces {
        for function in &interface.functions {
            function
                .params
                .iter()
                .for_each(|param| names(&param.ty, &mut wanted));
            match &function.result {
                ReturnType::Unit => {}
                ReturnType::Value(ty) => names(ty, &mut wanted),
                ReturnType::Result { ok, err } => {
                    let both = ok.iter().chain(err);
                    both.for_each(|ty| names(ty, &mut wanted));
                }
            }
        }
    }
    let mut reached = BTreeMap::new();
    while let Some(name) = wanted.pop_first() {
        let Some((name, definition)) = declared.get_key_value(name.as_str()) else {
            continue;
        };
        if reached.insert(*name, *definition).is_some() {
            continue;
        }
        let mut inner = BTreeSet::new();
        if let Shape::Alias(ty) = &definition.shape {
            names(ty, &mut inner);
        }
        let types = definition
            .shape
            .members()
            .iter()
            .filter_map(|it| it.ty.as_ref());
        types.for_each(|ty| names(ty, &mut inner));
        wanted.extend(
            inner
                .into_iter()
                .filter(|it| !reached.contains_key(it.as_str())),
        );
    }
    reached
}

/// The declarations in an order that does not depend on how the interfaces were read.
fn definitions(model: &WitModel) -> Vec<&TypeDef> {
    let mut all: Vec<&TypeDef> = model.interfaces.iter().flat_map(|it| &it.types).collect();
    all.sort_by(|left, right| (&left.name, &left.path).cmp(&(&right.name, &right.path)));
    all
}

fn names(ty: &TypeRef, into: &mut BTreeSet<String>) {
    match ty {
        TypeRef::Named(name) => {
            into.insert(name.clone());
        }
        TypeRef::List(inner) | TypeRef::Option(inner) => names(inner, into),
        TypeRef::Tuple(items) => items.iter().for_each(|item| names(item, into)),
        _ => {}
    }
}

/// How a script spells a member: what `wit/lua-names.toml` says, or the WIT name when that is one
/// word and so leaves nothing to decide.
pub fn member_name(lua_names: &NameMap, type_name: &str, member: &str) -> Option<String> {
    match lua_names.member(type_name, member) {
        Some(entry) => Some(entry.value.clone()),
        None if member.contains('-') => None,
        None => Some(member.to_string()),
    }
}

/// One shape per name, a spelling for every member, and nothing the conversions do not know.
pub fn validate(model: &WitModel, lua_names: &NameMap) -> Vec<Finding> {
    let mut findings = Vec::new();
    let mut shapes: BTreeMap<&str, &TypeDef> = BTreeMap::new();
    for definition in definitions(model) {
        let first = shapes.entry(&definition.name).or_insert(definition);
        if first.shape != definition.shape {
            let message = format!(
                "type `{}` differs from the one at {}:{}; a script sees one type per name",
                definition.name, first.path, first.line
            );
            findings.push(Finding::new(&definition.path, definition.line, message));
        }
    }

    let used = used(model);
    for (name, definition) in &used {
        let mut wrong = |message| {
            findings.push(Finding::new(&definition.path, definition.line, message));
        };
        if definition.shape == Shape::Unsupported {
            wrong(format!("type `{name}` has no conversion to a script value"));
        }
        for member in definition.shape.members() {
            if member_name(lua_names, name, &member.name).is_none() {
                wrong(format!(
                    "member `{name}.{}` has no name in a [type.{name}] table of wit/lua-names.toml",
                    member.name
                ));
            }
        }
    }
    findings.extend(validate_signatures(model, &used));

    for ((type_name, member), entry) in lua_names.members() {
        let known = shapes.get(type_name).is_some_and(|definition| {
            let mut members = definition.shape.members().iter();
            members.any(|it| it.name == member)
        });
        if !known {
            let message = format!("entry `{type_name}.{member}` has no WIT type member");
            findings.push(Finding::new(lua_names.path(), entry.line, message));
        }
        if entry.value.is_empty() {
            let message = format!("name for `{type_name}.{member}` is empty");
            findings.push(Finding::new(lua_names.path(), entry.line, message));
        }
    }
    findings
}

/// Every type in a signature has to be one the conversions know.
fn validate_signatures(model: &WitModel, used: &BTreeMap<&str, &TypeDef>) -> Vec<Finding> {
    let mut findings = Vec::new();
    for interface in &model.interfaces {
        for function in &interface.functions {
            let mut types: Vec<&TypeRef> = function.params.iter().map(|it| &it.ty).collect();
            match &function.result {
                ReturnType::Unit => {}
                ReturnType::Value(ty) => types.push(ty),
                ReturnType::Result { ok, err } => {
                    types.extend(ok.as_deref());
                    if err.as_deref() != Some(&TypeRef::Named("host-error".to_string())) {
                        findings.push(Finding::new(
                            &interface.file,
                            function.line,
                            format!(
                                "function `{}.{}` must fail with `host-error`",
                                interface.name, function.name
                            ),
                        ));
                    }
                }
            }
            for ty in types {
                if !is_known(ty, used) {
                    findings.push(Finding::new(
                        &interface.file,
                        function.line,
                        format!(
                            "function `{}.{}` uses {ty:?}, which has no conversion",
                            interface.name, function.name
                        ),
                    ));
                }
            }
        }
    }
    findings
}

fn is_known(ty: &TypeRef, used: &BTreeMap<&str, &TypeDef>) -> bool {
    match ty {
        TypeRef::Named(name) => used.contains_key(name.as_str()),
        TypeRef::List(inner) => match &**inner {
            // A table with names, which is what a script expects of it.
            TypeRef::Tuple(pair) => match &pair[..] {
                [TypeRef::String, value] => is_known(value, used),
                _ => false,
            },
            other => is_known(other, used),
        },
        TypeRef::Option(inner) => is_known(inner, used),
        TypeRef::Char | TypeRef::Tuple(_) => false,
        _ => true,
    }
}
