//! The manifest schema type language of scripting.md §8.
//!
//! A declaration parses into [`SchemaType`]. The whole-payload caps live here as constants and are
//! enforced on every field map: at most [`MAX_PAYLOAD_FIELDS`] fields, field names at most
//! [`MAX_FIELD_NAME_BYTES`] bytes, at most [`MAX_LIST_ELEMENTS`] elements in a list value, and a
//! serialized payload at most [`MAX_PAYLOAD_BYTES`] bytes. The nesting depth of a declaration is
//! capped too, so an adversarial manifest cannot exhaust the parser's stack.

use crate::error::{Error, Result};

/// Maximum fields in one payload declaration (32, scripting.md §8).
pub const MAX_PAYLOAD_FIELDS: usize = 32;
/// Maximum serialized payload bytes (1 KiB, scripting.md §8).
pub const MAX_PAYLOAD_BYTES: usize = 1024;
/// Maximum bytes in a field name (64, scripting.md §8).
pub const MAX_FIELD_NAME_BYTES: usize = 64;
/// Maximum elements in a declared list (64, scripting.md §8).
pub const MAX_LIST_ELEMENTS: usize = 64;
/// Maximum nesting depth of a declaration, so parsing cannot blow the stack.
pub const MAX_SCHEMA_DEPTH: usize = 16;
/// Maximum enum literals in one declaration.
pub const MAX_ENUM_LITERALS: usize = 64;

/// The integer base types of the schema language.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IntKind {
    /// Unsigned 8-bit.
    U8,
    /// Unsigned 16-bit.
    U16,
    /// Unsigned 32-bit.
    U32,
    /// Signed 64-bit.
    I64,
}

impl IntKind {
    fn name(self) -> &'static str {
        match self {
            Self::U8 => "u8",
            Self::U16 => "u16",
            Self::U32 => "u32",
            Self::I64 => "i64",
        }
    }

    fn bounds(self) -> (i128, i128) {
        match self {
            Self::U8 => (i128::from(u8::MIN), i128::from(u8::MAX)),
            Self::U16 => (i128::from(u16::MIN), i128::from(u16::MAX)),
            Self::U32 => (i128::from(u32::MIN), i128::from(u32::MAX)),
            Self::I64 => (i128::from(i64::MIN), i128::from(i64::MAX)),
        }
    }
}

/// The float base types of the schema language.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FloatKind {
    /// 32-bit float.
    F32,
    /// 64-bit float.
    F64,
}

impl FloatKind {
    fn name(self) -> &'static str {
        match self {
            Self::F32 => "f32",
            Self::F64 => "f64",
        }
    }
}

/// A declared value type in the manifest type grammar.
#[derive(Debug, Clone, PartialEq)]
pub enum SchemaType {
    /// A boolean.
    Bool,
    /// An integer with an optional inclusive range.
    Int {
        /// Base integer type.
        kind: IntKind,
        /// Inclusive lower bound, if refined.
        min: Option<i128>,
        /// Inclusive upper bound, if refined.
        max: Option<i128>,
    },
    /// A finite float with an optional inclusive range.
    Float {
        /// Base float type.
        kind: FloatKind,
        /// Inclusive lower bound, if refined.
        min: Option<f64>,
        /// Inclusive upper bound, if refined.
        max: Option<f64>,
    },
    /// A UTF-8 string with optional byte-length bounds.
    String {
        /// Inclusive minimum length in bytes, if refined.
        min: Option<usize>,
        /// Inclusive maximum length in bytes, if refined.
        max: Option<usize>,
    },
    /// A player id.
    Player,
    /// An entity id.
    Entity,
    /// A `{x, y, z}` vector in metres.
    Vector3,
    /// One of a closed set of string literals.
    Enum(Vec<String>),
    /// A list of at most [`MAX_LIST_ELEMENTS`] elements of the inner type.
    List(Box<SchemaType>),
    /// An optional inner type.
    Optional(Box<SchemaType>),
}

impl SchemaType {
    /// Parse one type declaration, rejecting unknown base names, malformed ranges, bad bounds and
    /// excessive nesting. The returned error is a reason suitable for wrapping in a field-named
    /// manifest error.
    pub fn parse(input: &str) -> std::result::Result<Self, String> {
        parse_type(input.trim(), 0)
    }

    /// A short human-readable spelling used in validation errors.
    pub fn kind_name(&self) -> String {
        match self {
            Self::Bool => "bool".to_owned(),
            Self::Int { kind, .. } => kind.name().to_owned(),
            Self::Float { kind, .. } => kind.name().to_owned(),
            Self::String { .. } => "string".to_owned(),
            Self::Player => "player".to_owned(),
            Self::Entity => "entity".to_owned(),
            Self::Vector3 => "vector3".to_owned(),
            Self::Enum(_) => "enum".to_owned(),
            Self::List(_) => "list".to_owned(),
            Self::Optional(_) => "optional".to_owned(),
        }
    }
}

fn parse_type(input: &str, depth: usize) -> std::result::Result<SchemaType, String> {
    if input.is_empty() {
        return Err("schema type is empty".to_owned());
    }
    if depth > MAX_SCHEMA_DEPTH {
        return Err(format!(
            "schema nesting exceeds the {MAX_SCHEMA_DEPTH}-level cap"
        ));
    }
    if let Some(inner) = strip_container(input, "list") {
        let element = parse_type(inner, depth + 1)?;
        return Ok(SchemaType::List(Box::new(element)));
    }
    if let Some(inner) = strip_container(input, "optional") {
        let inner = parse_type(inner, depth + 1)?;
        return Ok(SchemaType::Optional(Box::new(inner)));
    }
    if let Some(inner) = strip_container(input, "enum") {
        return parse_enum(inner);
    }

    let (base, refinement) = match input.split_once(':') {
        Some((base, refinement)) => (base.trim(), Some(refinement.trim())),
        None => (input.trim(), None),
    };
    match base {
        "bool" => reject_refinement(base, refinement, SchemaType::Bool),
        "player" => reject_refinement(base, refinement, SchemaType::Player),
        "entity" => reject_refinement(base, refinement, SchemaType::Entity),
        "vector3" => reject_refinement(base, refinement, SchemaType::Vector3),
        "u8" => parse_int(IntKind::U8, refinement),
        "u16" => parse_int(IntKind::U16, refinement),
        "u32" => parse_int(IntKind::U32, refinement),
        "i64" => parse_int(IntKind::I64, refinement),
        "f32" => parse_float(FloatKind::F32, refinement),
        "f64" => parse_float(FloatKind::F64, refinement),
        "string" => parse_string(refinement),
        other => Err(format!("unknown schema type `{other}`")),
    }
}

fn strip_container<'a>(input: &'a str, name: &str) -> Option<&'a str> {
    let (open, close) = match name {
        "list" | "optional" => ('<', '>'),
        "enum" => ('(', ')'),
        _ => return None,
    };
    let rest = input.strip_prefix(name)?;
    let rest = rest.strip_prefix(open)?;
    let inner = rest.strip_suffix(close)?;
    if inner.trim().is_empty() {
        return Some("");
    }
    Some(inner.trim())
}

fn reject_refinement(
    base: &str,
    refinement: Option<&str>,
    value: SchemaType,
) -> std::result::Result<SchemaType, String> {
    if refinement.is_some() {
        return Err(format!("type `{base}` does not take a `:min..max` range"));
    }
    Ok(value)
}

fn parse_int(kind: IntKind, refinement: Option<&str>) -> std::result::Result<SchemaType, String> {
    let Some((min_raw, max_raw)) = parse_range(refinement, kind.name())? else {
        return Ok(SchemaType::Int {
            kind,
            min: None,
            max: None,
        });
    };
    let (low, high) = kind.bounds();
    let min = min_raw
        .parse::<i128>()
        .map_err(|_| format!("invalid integer bound `{min_raw}` for `{}`", kind.name()))?;
    let max = max_raw
        .parse::<i128>()
        .map_err(|_| format!("invalid integer bound `{max_raw}` for `{}`", kind.name()))?;
    if min > max {
        return Err(format!(
            "range {min}..{max} for `{}` has minimum above maximum",
            kind.name()
        ));
    }
    if min < low || max > high {
        return Err(format!(
            "range {min}..{max} for `{}` is outside the type's range",
            kind.name()
        ));
    }
    Ok(SchemaType::Int {
        kind,
        min: Some(min),
        max: Some(max),
    })
}

fn parse_float(
    kind: FloatKind,
    refinement: Option<&str>,
) -> std::result::Result<SchemaType, String> {
    let Some((min_raw, max_raw)) = parse_range(refinement, kind.name())? else {
        return Ok(SchemaType::Float {
            kind,
            min: None,
            max: None,
        });
    };
    let min = min_raw
        .parse::<f64>()
        .map_err(|_| format!("invalid float bound `{min_raw}` for `{}`", kind.name()))?;
    let max = max_raw
        .parse::<f64>()
        .map_err(|_| format!("invalid float bound `{max_raw}` for `{}`", kind.name()))?;
    if !min.is_finite() || !max.is_finite() {
        return Err(format!("float bounds for `{}` must be finite", kind.name()));
    }
    if kind == FloatKind::F32 && (!(min as f32).is_finite() || !(max as f32).is_finite()) {
        return Err(format!(
            "float bounds {min}..{max} for `f32` exceed the finite f32 range"
        ));
    }
    if min > max {
        return Err(format!(
            "range {min}..{max} for `{}` has minimum above maximum",
            kind.name()
        ));
    }
    Ok(SchemaType::Float {
        kind,
        min: Some(min),
        max: Some(max),
    })
}

fn parse_string(refinement: Option<&str>) -> std::result::Result<SchemaType, String> {
    let Some((min_raw, max_raw)) = parse_range(refinement, "string")? else {
        return Ok(SchemaType::String {
            min: None,
            max: None,
        });
    };
    let min = min_raw
        .parse::<usize>()
        .map_err(|_| format!("invalid string length bound `{min_raw}`"))?;
    let max = max_raw
        .parse::<usize>()
        .map_err(|_| format!("invalid string length bound `{max_raw}`"))?;
    if min > max {
        return Err(format!(
            "range {min}..{max} for `string` has minimum above maximum"
        ));
    }
    if max > MAX_PAYLOAD_BYTES {
        return Err(format!(
            "string maximum {max} exceeds the {MAX_PAYLOAD_BYTES}-byte payload cap"
        ));
    }
    Ok(SchemaType::String {
        min: Some(min),
        max: Some(max),
    })
}

fn parse_range<'a>(
    refinement: Option<&'a str>,
    base: &str,
) -> std::result::Result<Option<(&'a str, &'a str)>, String> {
    let Some(refinement) = refinement else {
        return Ok(None);
    };
    let (min, max) = refinement
        .split_once("..")
        .ok_or_else(|| format!("range for `{base}` must be `min..max`"))?;
    let min = min.trim();
    let max = max.trim();
    if min.is_empty() || max.is_empty() {
        return Err(format!("range for `{base}` must have both bounds"));
    }
    if max.contains("..") {
        return Err(format!("range for `{base}` has more than one `..`"));
    }
    Ok(Some((min, max)))
}

fn parse_enum(inner: &str) -> std::result::Result<SchemaType, String> {
    if inner.is_empty() {
        return Err("enum must declare at least one literal".to_owned());
    }
    let mut literals = Vec::new();
    for raw in inner.split(',') {
        let literal = raw.trim();
        if literal.is_empty() {
            return Err("enum contains an empty literal".to_owned());
        }
        if literal.len() > MAX_FIELD_NAME_BYTES {
            return Err(format!(
                "enum literal `{literal}` exceeds the {MAX_FIELD_NAME_BYTES}-byte cap"
            ));
        }
        if literal.chars().any(char::is_whitespace) {
            return Err(format!("enum literal `{literal}` contains whitespace"));
        }
        if literals.iter().any(|existing| existing == literal) {
            return Err(format!("enum literal `{literal}` is duplicated"));
        }
        literals.push(literal.to_owned());
        if literals.len() > MAX_ENUM_LITERALS {
            return Err(format!("enum has more than {MAX_ENUM_LITERALS} literals"));
        }
    }
    Ok(SchemaType::Enum(literals))
}

/// Parse a `fields`/`params`/`args` table into the declared types, in the order they are written,
/// enforcing the whole-payload caps.
pub fn parse_fields(
    value: &toml::Value,
    key: &str,
    context: &str,
) -> Result<Vec<(String, SchemaType)>> {
    let table = value.as_table().ok_or_else(|| Error::Manifest {
        key: key.to_owned(),
        reason: format!("{context}: expected a table of field name to schema type"),
    })?;
    if table.len() > MAX_PAYLOAD_FIELDS {
        return Err(Error::Manifest {
            key: key.to_owned(),
            reason: format!(
                "{context}: {} fields exceed the {MAX_PAYLOAD_FIELDS}-field payload cap",
                table.len()
            ),
        });
    }
    let mut fields = Vec::with_capacity(table.len());
    for (name, raw) in table {
        if name.len() > MAX_FIELD_NAME_BYTES {
            return Err(Error::Manifest {
                key: key.to_owned(),
                reason: format!(
                    "{context}: field name `{name}` is {} bytes, over the {MAX_FIELD_NAME_BYTES}-byte cap",
                    name.len()
                ),
            });
        }
        let declaration = raw.as_str().ok_or_else(|| Error::Manifest {
            key: key.to_owned(),
            reason: format!("{context}: field `{name}` must be a schema type string"),
        })?;
        let ty = SchemaType::parse(declaration).map_err(|reason| Error::Manifest {
            key: key.to_owned(),
            reason: format!("{context}: field `{name}`: {reason}"),
        })?;
        fields.push((name.clone(), ty));
    }
    Ok(fields)
}

#[cfg(test)]
mod tests {
    use super::{SchemaType, parse_fields};

    fn err_reason(input: &str) -> String {
        SchemaType::parse(input).expect_err(input)
    }

    #[test]
    fn parses_every_declared_form() {
        assert_eq!(SchemaType::parse("bool").unwrap(), SchemaType::Bool);
        assert_eq!(SchemaType::parse("player").unwrap(), SchemaType::Player);
        assert_eq!(SchemaType::parse("entity").unwrap(), SchemaType::Entity);
        assert_eq!(SchemaType::parse("vector3").unwrap(), SchemaType::Vector3);
        assert_eq!(
            SchemaType::parse("u32").unwrap(),
            SchemaType::Int {
                kind: super::IntKind::U32,
                min: None,
                max: None
            }
        );
        assert_eq!(
            SchemaType::parse("u32:0..100000").unwrap(),
            SchemaType::Int {
                kind: super::IntKind::U32,
                min: Some(0),
                max: Some(100_000)
            }
        );
        assert_eq!(
            SchemaType::parse("i64:0..9999999999").unwrap(),
            SchemaType::Int {
                kind: super::IntKind::I64,
                min: Some(0),
                max: Some(9_999_999_999)
            }
        );
        assert_eq!(
            SchemaType::parse("f32:-1.5..2.5").unwrap(),
            SchemaType::Float {
                kind: super::FloatKind::F32,
                min: Some(-1.5),
                max: Some(2.5)
            }
        );
        assert_eq!(
            SchemaType::parse("string:1..280").unwrap(),
            SchemaType::String {
                min: Some(1),
                max: Some(280)
            }
        );
        assert_eq!(
            SchemaType::parse("enum(dial,hangup)").unwrap(),
            SchemaType::Enum(vec!["dial".to_owned(), "hangup".to_owned()])
        );
        assert_eq!(
            SchemaType::parse("list<string:1..64>").unwrap(),
            SchemaType::List(Box::new(SchemaType::String {
                min: Some(1),
                max: Some(64)
            }))
        );
        assert_eq!(
            SchemaType::parse("optional<u32>").unwrap(),
            SchemaType::Optional(Box::new(SchemaType::Int {
                kind: super::IntKind::U32,
                min: None,
                max: None
            }))
        );
    }

    #[test]
    fn rejects_unknown_and_malformed_types() {
        assert!(err_reason("widget").contains("unknown schema type"));
        assert!(err_reason("u32:1..").contains("both bounds"));
        assert!(err_reason("u32:5..1").contains("minimum above maximum"));
        assert!(err_reason("u8:0..300").contains("outside the type's range"));
        assert!(err_reason("string:0..2048").contains("payload cap"));
        assert!(err_reason("enum()").contains("at least one literal"));
        assert!(err_reason("enum(a,a)").contains("duplicated"));
        assert!(err_reason("bool:0..1").contains("does not take"));
        assert!(err_reason("list<>").contains("empty"));
        assert!(
            err_reason(&format!("{}u32{}", "list<".repeat(20), ">".repeat(20))).contains("nesting")
        );
    }

    #[test]
    fn rejects_mismatched_container_delimiters() {
        for input in [
            "enum<a,b)",
            "enum(a,b>",
            "list(a,b>",
            "list<u32]",
            "optional[u32]",
            "optional<u32]",
        ] {
            assert!(
                err_reason(input).contains("unknown schema type"),
                "{input}: {}",
                err_reason(input)
            );
        }
    }

    #[test]
    fn rejects_f32_bounds_that_overflow_f32() {
        let err = err_reason("f32:0..1e100");
        assert!(err.contains("f32"), "{err}");
        assert!(err.contains("finite f32 range"), "{err}");
        let err = err_reason("f32:-1e100..0");
        assert!(err.contains("finite f32 range"), "{err}");
        assert!(SchemaType::parse("f64:0..1e100").is_ok());
    }

    #[test]
    fn fields_enforce_count_name_and_declaration_caps() {
        let mut table = toml::Table::new();
        for index in 0..=super::MAX_PAYLOAD_FIELDS {
            table.insert(format!("f{index}"), toml::Value::String("u32".to_owned()));
        }
        let err = parse_fields(&toml::Value::Table(table), "events", "event fields").unwrap_err();
        assert!(err.to_string().contains("events"), "{err}");
        assert!(err.to_string().contains("32-field"), "{err}");

        let mut table = toml::Table::new();
        table.insert("x".repeat(65), toml::Value::String("u32".to_owned()));
        let err = parse_fields(&toml::Value::Table(table), "events", "event fields").unwrap_err();
        assert!(err.to_string().contains("events"), "{err}");
        assert!(err.to_string().contains("64-byte"), "{err}");

        let mut table = toml::Table::new();
        table.insert(
            "amount".to_owned(),
            toml::Value::String("mystery".to_owned()),
        );
        let err = parse_fields(&toml::Value::Table(table), "events", "event fields").unwrap_err();
        assert!(err.to_string().contains("events"), "{err}");
        assert!(err.to_string().contains("unknown schema type"), "{err}");
    }
}
