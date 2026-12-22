//! Why a payload was refused, and which field did it.

use std::fmt;

use sixm_proto::limits::MAX_EVENT_FIELD_NAME;
use thiserror::Error;

/// The dotted name of a payload field, held inline.
///
/// A refused payload must not cost an allocation, and the name may come from
/// the payload itself, so it cannot borrow from the schema either.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct FieldName {
    bytes: [u8; MAX_EVENT_FIELD_NAME],
    len: u8,
}

impl FieldName {
    pub(super) const EMPTY: Self = Self {
        bytes: [0; MAX_EVENT_FIELD_NAME],
        len: 0,
    };

    /// A whole dotted name, cut to the cap.
    pub(super) fn of(name: &str) -> Self {
        let mut field = Self::EMPTY;
        field.push(&name[..name.floor_char_boundary(MAX_EVENT_FIELD_NAME)]);
        field
    }

    /// The name; empty when the refusal is about the payload as a whole.
    pub fn as_str(&self) -> &str {
        // Only whole `&str`s are appended, so this never falls back.
        std::str::from_utf8(&self.bytes[..self.len()]).unwrap_or_default()
    }

    /// Whether the refusal is about the payload as a whole.
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// Length in bytes.
    pub fn len(&self) -> usize {
        usize::from(self.len)
    }

    /// Appends one level, with a dot when it is not the first. Leaves the name
    /// unchanged and returns `false` when the result passes the cap.
    pub(super) fn push(&mut self, level: &str) -> bool {
        let dot = usize::from(!self.is_empty());
        let start = self.len() + dot;
        let end = start + level.len();
        if end > MAX_EVENT_FIELD_NAME {
            return false;
        }
        if dot == 1 {
            self.bytes[start - 1] = b'.';
        }
        self.bytes[start..end].copy_from_slice(level.as_bytes());
        // `end` is at most 64.
        self.len = end as u8;
        true
    }

    /// Drops everything after the first `len` bytes, a length read earlier
    /// from this same name.
    pub(super) fn truncate(&mut self, len: usize) {
        if len < self.len() {
            self.bytes[len..].fill(0);
            self.len = len as u8;
        }
    }
}

impl fmt::Debug for FieldName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(self.as_str(), f)
    }
}

/// A payload that does not match its declared schema.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SchemaViolation {
    /// The offending field, empty when no single field is at fault.
    pub field: FieldName,
    /// What is wrong with it.
    pub kind: ViolationKind,
}

impl SchemaViolation {
    pub(super) const fn payload(kind: ViolationKind) -> Self {
        Self {
            field: FieldName::EMPTY,
            kind,
        }
    }

    pub(super) fn field(name: &str, kind: ViolationKind) -> Self {
        Self {
            field: FieldName::of(name),
            kind,
        }
    }
}

impl fmt::Display for SchemaViolation {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.field.is_empty() {
            write!(f, "payload: {}", self.kind)
        } else {
            // The name can be the sender's: escaped, it cannot forge a log line.
            write!(
                f,
                "field `{}`: {}",
                self.field.as_str().escape_debug(),
                self.kind
            )
        }
    }
}

impl std::error::Error for SchemaViolation {}

/// The reasons a payload is refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum ViolationKind {
    /// The payload is longer than the event declares. Nothing was read, or the
    /// named field is the one that does not fit.
    #[error("{len} bytes, over the {max}-byte maximum")]
    PayloadTooLarge {
        /// Length received, or reached.
        len: usize,
        /// Declared maximum.
        max: usize,
    },
    /// The payload ends inside a value.
    #[error("truncated")]
    Truncated,
    /// Bytes remain after the last field.
    #[error("{0} trailing bytes")]
    TrailingBytes(usize),
    /// A table announces more fields than a payload may hold.
    #[error("{count} fields, over the {max}-field maximum")]
    TooManyFields {
        /// Announced fields.
        count: usize,
        /// The cap.
        max: usize,
    },
    /// Tables are nested past the cap.
    #[error("nested {depth} levels deep, over the {max}-level maximum")]
    TooDeep {
        /// The level that was refused.
        depth: usize,
        /// The cap.
        max: usize,
    },
    /// A name on the wire is empty, holds a dot, or is not UTF-8.
    #[error("holds an invalid field name")]
    InvalidName,
    /// The full dotted name passes the cap.
    #[error("holds a field whose name is over the {MAX_EVENT_FIELD_NAME}-byte maximum")]
    NameTooLong,
    /// A nested table with no field in it.
    #[error("empty table")]
    EmptyTable,
    /// The schema does not declare this field.
    #[error("not declared")]
    UnknownField,
    /// A required field is absent.
    #[error("missing")]
    MissingField,
    /// The field appears twice.
    #[error("sent twice")]
    DuplicateField,
    /// The value has another type than the declared one.
    #[error("wrong type: expected {expected}, got tag {found:#04x}")]
    WrongType {
        /// The declared type.
        expected: &'static str,
        /// The type tag received.
        found: u8,
    },
    /// A number is outside its declared range, or is not finite.
    #[error("number out of range")]
    OutOfRange,
    /// A string's byte length is outside its declared bounds.
    #[error("{len} bytes, outside {min}..{max}")]
    TextLength {
        /// Received length.
        len: usize,
        /// Declared minimum.
        min: usize,
        /// Declared maximum.
        max: usize,
    },
    /// A string is not UTF-8.
    #[error("not UTF-8")]
    InvalidText,
    /// An enum index names no declared literal.
    #[error("no enum literal has index {0}")]
    UnknownLiteral(u8),
    /// A string to send is none of the declared literals.
    #[error("not one of the declared literals")]
    NotALiteral,
    /// A list has more elements than a list may hold.
    #[error("{count} elements, over the {max}-element maximum")]
    TooManyElements {
        /// Announced elements.
        count: usize,
        /// The cap.
        max: usize,
    },
}

#[cfg(test)]
mod tests {
    use super::{FieldName, SchemaViolation, ViolationKind};

    #[test]
    fn a_name_grows_and_shrinks_by_level() {
        let mut name = FieldName::EMPTY;
        assert!(name.push("target"));
        let parent = name.len();
        assert!(name.push("id"));
        assert_eq!(name.as_str(), "target.id");
        name.truncate(parent);
        assert_eq!(name.as_str(), "target");
        assert!(!name.push(&"x".repeat(58)), "6 + 1 + 58 is 65 bytes");
        assert!(name.push(&"x".repeat(57)));
        assert_eq!(name.len(), 64);
    }

    #[test]
    fn a_name_from_the_wire_cannot_forge_a_log_line() {
        let mut field = FieldName::EMPTY;
        assert!(field.push("a\nERROR b"));
        let violation = SchemaViolation {
            field,
            kind: ViolationKind::UnknownField,
        };
        assert_eq!(violation.to_string(), "field `a\\nERROR b`: not declared");
    }
}
