//! The declared types of event fields and the rules a declaration obeys.
//!
//! The type language is scripting.md §8's; its text form is parsed by
//! `sixm-resources`. A list holds integers, strings or entities and nothing
//! else, so a declaration cannot nest and needs no depth check of its own.

use sixm_proto::limits::{MAX_EVENT_DEPTH, MAX_EVENT_FIELD_NAME, MAX_EVENT_LIST};
use thiserror::Error;

use super::decode::{int_tag, tag};

/// Maximum literals in one enum, the cap `resource.toml` parsing applies too.
pub const MAX_ENUM_LITERALS: usize = 64;

/// The integer types of the schema language.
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
    const fn bounds(self) -> (i64, i64) {
        match self {
            Self::U8 => (0, u8::MAX as i64),
            Self::U16 => (0, u16::MAX as i64),
            Self::U32 => (0, u32::MAX as i64),
            Self::I64 => (i64::MIN, i64::MAX),
        }
    }

    pub(super) const fn name(self) -> &'static str {
        match self {
            Self::U8 => "u8",
            Self::U16 => "u16",
            Self::U32 => "u32",
            Self::I64 => "i64",
        }
    }
}

/// An integer type with inclusive bounds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct IntRange {
    /// Base type.
    pub kind: IntKind,
    /// Smallest accepted value.
    pub min: i64,
    /// Largest accepted value.
    pub max: i64,
}

impl IntRange {
    /// Every value of `kind`.
    pub const fn full(kind: IntKind) -> Self {
        let (min, max) = kind.bounds();
        Self { kind, min, max }
    }
}

/// The float types of the schema language.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FloatKind {
    /// 32-bit.
    F32,
    /// 64-bit.
    F64,
}

/// A float type with inclusive bounds. A value that is not finite is refused
/// whatever the bounds.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FloatRange {
    /// Base type.
    pub kind: FloatKind,
    /// Smallest accepted value.
    pub min: f64,
    /// Largest accepted value.
    pub max: f64,
}

impl FloatRange {
    /// Every finite value of `kind`.
    pub const fn full(kind: FloatKind) -> Self {
        let max = match kind {
            FloatKind::F32 => f32::MAX as f64,
            FloatKind::F64 => f64::MAX,
        };
        Self {
            kind,
            min: -max,
            max,
        }
    }
}

/// Inclusive bounds on a string's length in bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TextBounds {
    /// Shortest accepted length.
    pub min: usize,
    /// Longest accepted length.
    pub max: usize,
}

impl TextBounds {
    /// Any length; the payload cap is then the only bound.
    pub const ANY: Self = Self {
        min: 0,
        max: usize::MAX,
    };
}

/// What a list holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ElementType {
    /// Integers.
    Int(IntRange),
    /// Strings.
    Text(TextBounds),
    /// Entity ids.
    Entity,
}

impl ElementType {
    /// The tag that announces the elements, and the name of their type.
    pub(super) const fn tag_and_name(self) -> (u8, &'static str) {
        match self {
            Self::Int(range) => (int_tag(range.kind), range.kind.name()),
            Self::Text(_) => (tag::TEXT, "string"),
            Self::Entity => (tag::ENTITY, "entity"),
        }
    }
}

/// The declared type of one field.
#[derive(Debug, Clone, PartialEq)]
pub enum FieldType {
    /// A boolean.
    Bool,
    /// An integer.
    Int(IntRange),
    /// A finite float.
    Float(FloatRange),
    /// A UTF-8 string.
    Text(TextBounds),
    /// A player id; the host checks that it exists.
    Player,
    /// An entity id; the host checks that it exists.
    Entity,
    /// A finite `{x, y, z}` position.
    Vector3,
    /// One of these literals.
    Enum(Vec<String>),
    /// At most [`MAX_EVENT_LIST`] elements.
    List(ElementType),
}

impl FieldType {
    /// The name the schema language has for it, without its bounds.
    pub const fn name(&self) -> &'static str {
        match self {
            Self::Bool => "bool",
            Self::Int(range) => range.kind.name(),
            Self::Float(FloatRange {
                kind: FloatKind::F32,
                ..
            }) => "f32",
            Self::Float(_) => "f64",
            Self::Text(_) => "string",
            Self::Player => "player",
            Self::Entity => "entity",
            Self::Vector3 => "vector3",
            Self::Enum(_) => "enum",
            Self::List(_) => "list",
        }
    }
}

/// One declared field.
#[derive(Debug, Clone, PartialEq)]
pub struct Field {
    /// The name, with a dot between nesting levels (`target.id`).
    pub name: String,
    /// The type of its value.
    pub ty: FieldType,
    /// Whether the payload may leave it out.
    pub optional: bool,
}

impl Field {
    /// A field every payload must carry.
    pub fn required(name: impl Into<String>, ty: FieldType) -> Self {
        Self {
            name: name.into(),
            ty,
            optional: false,
        }
    }

    /// A field a payload may leave out.
    pub fn optional(name: impl Into<String>, ty: FieldType) -> Self {
        Self {
            name: name.into(),
            ty,
            optional: true,
        }
    }
}

/// Why an event cannot be declared.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum DeclarationError {
    /// The declared payload maximum is zero or over the ceiling.
    #[error("max_payload {declared} is outside 1..{ceiling} bytes")]
    MaxPayload {
        /// Declared maximum.
        declared: usize,
        /// The most an event may declare.
        ceiling: usize,
    },
    /// Too many fields.
    #[error("{count} fields, over the {max}-field maximum")]
    TooManyFields {
        /// Declared fields.
        count: usize,
        /// The cap.
        max: usize,
    },
    /// The name is too long, or one of its levels is empty.
    #[error("field name `{field}` must be 1 to {max} bytes with no empty level")]
    FieldName {
        /// The declared name.
        field: String,
        /// The cap in bytes.
        max: usize,
    },
    /// The name has too many levels.
    #[error("field `{field}` is {depth} levels deep, over the {MAX_EVENT_DEPTH}-level maximum")]
    TooDeep {
        /// The declared name.
        field: String,
        /// Its levels.
        depth: usize,
    },
    /// Two fields have the same name.
    #[error("field `{field}` is declared twice")]
    DuplicateField {
        /// The declared name.
        field: String,
    },
    /// The bounds of a type accept nothing, or pass what the type can hold.
    #[error("field `{field}` has invalid bounds")]
    Bounds {
        /// The declared name.
        field: String,
    },
    /// An enum has no literal or too many.
    #[error("field `{field}` must have 1 to {MAX_ENUM_LITERALS} enum literals, not {count}")]
    EnumLiterals {
        /// The declared name.
        field: String,
        /// Declared literals.
        count: usize,
    },
}

/// Checks one field against the caps and its own bounds.
pub(super) fn check_field(field: &Field, max_name: usize) -> Result<(), DeclarationError> {
    let name = || field.name.clone();
    let max_name = max_name.min(MAX_EVENT_FIELD_NAME);
    if field.name.len() > max_name || field.name.split('.').any(str::is_empty) {
        return Err(DeclarationError::FieldName {
            field: name(),
            max: max_name,
        });
    }
    let depth = field.name.split('.').count();
    if depth > MAX_EVENT_DEPTH {
        return Err(DeclarationError::TooDeep {
            field: name(),
            depth,
        });
    }
    let bounds_ok = match &field.ty {
        FieldType::Int(range) | FieldType::List(ElementType::Int(range)) => int_ok(range),
        FieldType::Text(bounds) | FieldType::List(ElementType::Text(bounds)) => {
            bounds.min <= bounds.max
        }
        FieldType::Float(range) => float_ok(range),
        FieldType::Enum(literals) => {
            if literals.is_empty() || literals.len() > MAX_ENUM_LITERALS {
                return Err(DeclarationError::EnumLiterals {
                    field: name(),
                    count: literals.len(),
                });
            }
            true
        }
        FieldType::Bool
        | FieldType::Player
        | FieldType::Entity
        | FieldType::Vector3
        | FieldType::List(ElementType::Entity) => true,
    };
    if bounds_ok {
        Ok(())
    } else {
        Err(DeclarationError::Bounds { field: name() })
    }
}

fn int_ok(range: &IntRange) -> bool {
    let (low, high) = range.kind.bounds();
    low <= range.min && range.min <= range.max && range.max <= high
}

fn float_ok(range: &FloatRange) -> bool {
    let full = FloatRange::full(range.kind);
    // A NaN bound fails every comparison.
    full.min <= range.min && range.min <= range.max && range.max <= full.max
}

const _: () = assert!(MAX_EVENT_LIST <= u8::MAX as usize && MAX_ENUM_LITERALS <= u8::MAX as usize);
