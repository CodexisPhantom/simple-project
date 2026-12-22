//! The payload encoder: the sending side of the layout [`decode`](super::decode)
//! reads.
//!
//! It writes the bytes and leaves every rule about values to the decoder, which
//! reads the result back: a payload that leaves this side is one the other side
//! accepts, and no bound is written twice.

use sixm_common::EntityId;
use sixm_net::PlayerId;
use sixm_proto::limits::{MAX_EVENT_FIELDS, MAX_EVENT_LIST, MAX_EVENT_PAYLOAD};

use super::decode::{find, int_tag, tag};
use super::schema::{ElementType, Field, FieldType, FloatKind, IntKind};
use super::violation::{FieldName, SchemaViolation, ViolationKind};

type Encoded<T> = Result<T, ViolationKind>;

/// One value to send.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Value<'a> {
    /// A boolean.
    Bool(bool),
    /// An integer; the schema gives its width.
    Int(i64),
    /// A float; the schema gives its width, and `f32` rounds.
    Float(f64),
    /// A string, or the literal of an enum.
    Text(&'a str),
    /// A position.
    Position([f32; 3]),
    /// An entity id.
    Entity(EntityId),
    /// A player id.
    Player(PlayerId),
    /// A list. Its elements cannot be lists.
    List(&'a [Value<'a>]),
}

impl Value<'_> {
    /// The tag of the type this value would have on its own, for error messages.
    fn natural_tag(&self) -> u8 {
        match self {
            Self::Bool(value) => u8::from(*value),
            Self::Int(_) => tag::I64,
            Self::Float(_) => tag::F64,
            Self::Text(_) => tag::TEXT,
            Self::Position(_) => tag::VECTOR3,
            Self::Entity(_) => tag::ENTITY,
            Self::Player(_) => tag::PLAYER,
            Self::List(_) => tag::LIST,
        }
    }

    fn mismatch(&self, expected: &'static str) -> ViolationKind {
        ViolationKind::WrongType {
            expected,
            found: self.natural_tag(),
        }
    }
}

/// An encoded payload, held inline: sending an event allocates nothing.
#[derive(Clone, PartialEq, Eq)]
pub struct EncodedPayload {
    bytes: [u8; MAX_EVENT_PAYLOAD],
    len: usize,
}

impl EncodedPayload {
    /// The bytes to send.
    pub fn as_bytes(&self) -> &[u8] {
        &self.bytes[..self.len]
    }
}

impl std::fmt::Debug for EncodedPayload {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "EncodedPayload({} bytes)", self.len)
    }
}

/// Writes `values` in the order of `fields`, which are sorted by name.
///
/// The result has the right shape. Its values are not checked against their
/// bounds: the caller decodes it for that.
pub(super) fn encode(
    fields: &[Field],
    values: &[(&str, Value<'_>)],
    max: usize,
) -> Result<EncodedPayload, SchemaViolation> {
    if values.len() > MAX_EVENT_FIELDS {
        return Err(SchemaViolation::payload(ViolationKind::TooManyFields {
            count: values.len(),
            max: MAX_EVENT_FIELDS,
        }));
    }
    let mut present = [None; MAX_EVENT_FIELDS];
    for (name, value) in values {
        let refuse = |kind| Err(SchemaViolation::field(name, kind));
        let Some(index) = find(fields, name) else {
            return refuse(ViolationKind::UnknownField);
        };
        if present[index].replace(*value).is_some() {
            return refuse(ViolationKind::DuplicateField);
        }
    }
    let mut writer = Writer {
        payload: EncodedPayload {
            bytes: [0; MAX_EVENT_PAYLOAD],
            len: 0,
        },
        max: max.min(MAX_EVENT_PAYLOAD),
        path: FieldName::EMPTY,
    };
    match writer.table(fields, &present[..fields.len()], 0) {
        Ok(()) => Ok(writer.payload),
        Err(kind) => Err(SchemaViolation {
            field: writer.path,
            kind,
        }),
    }
}

struct Writer {
    payload: EncodedPayload,
    max: usize,
    /// The field being written; on an error it is left where it stood.
    path: FieldName,
}

impl Writer {
    /// Writes the table of `fields`, whose names share their first `prefix`
    /// bytes. Calls itself for a nested one: a declared name has a bounded number
    /// of levels.
    ///
    /// The fields of one nested table are neighbours, because names that share a
    /// prefix are when sorted.
    fn table(
        &mut self,
        fields: &[Field],
        values: &[Option<Value<'_>>],
        prefix: usize,
    ) -> Encoded<()> {
        let count_at = self.payload.len;
        self.put(&[0])?;
        let mut index = 0;
        while index < fields.len() {
            let name = &fields[index].name[prefix..];
            let Some((level, _)) = name.split_once('.') else {
                if let Some(value) = &values[index] {
                    self.path = FieldName::of(&fields[index].name);
                    self.name(count_at, name)?;
                    self.value(&fields[index].ty, value)?;
                }
                index += 1;
                continue;
            };
            let inside = |field: &Field| {
                let rest = field.name[prefix..].strip_prefix(level);
                rest.is_some_and(|rest| rest.starts_with('.'))
            };
            let len = fields[index..].iter().take_while(|f| inside(f)).count();
            let group = index..index + len;
            // A table of absent optional fields is left out: an empty one is refused.
            if let Some(first) = values[group.clone()].iter().position(Option::is_some) {
                self.path = FieldName::of(&fields[index + first].name);
                self.name(count_at, level)?;
                self.put(&[tag::TABLE])?;
                let prefix = prefix + level.len() + 1;
                self.table(&fields[group.clone()], &values[group], prefix)?;
            }
            index += len;
        }
        Ok(())
    }

    /// Counts one more entry in the table that starts at `count_at`, and writes
    /// its name.
    fn name(&mut self, count_at: usize, name: &str) -> Encoded<()> {
        // At most 32 fields of at most 64 bytes: neither number passes a byte.
        self.payload.bytes[count_at] += 1;
        self.put(&[name.len() as u8])?;
        self.put(name.as_bytes())
    }

    fn put(&mut self, bytes: &[u8]) -> Encoded<()> {
        let end = self.payload.len + bytes.len();
        if end > self.max {
            return Err(ViolationKind::PayloadTooLarge {
                len: end,
                max: self.max,
            });
        }
        self.payload.bytes[self.payload.len..end].copy_from_slice(bytes);
        self.payload.len = end;
        Ok(())
    }

    fn value(&mut self, ty: &FieldType, value: &Value<'_>) -> Encoded<()> {
        match (ty, value) {
            (FieldType::Bool, Value::Bool(value)) => {
                self.put(&[if *value { tag::TRUE } else { tag::FALSE }])
            }
            (FieldType::Int(range), Value::Int(value)) => {
                self.put(&[int_tag(range.kind)])?;
                self.int(range.kind, *value)
            }
            (FieldType::Float(range), Value::Float(value)) => match range.kind {
                FloatKind::F32 => {
                    self.put(&[tag::F32])?;
                    self.put(&(*value as f32).to_le_bytes())
                }
                FloatKind::F64 => {
                    self.put(&[tag::F64])?;
                    self.put(&value.to_le_bytes())
                }
            },
            (FieldType::Text(_), Value::Text(value)) => {
                self.put(&[tag::TEXT])?;
                self.text(value)
            }
            (FieldType::Player, Value::Player(player)) => {
                self.put(&[tag::PLAYER])?;
                self.put(&player.0.to_le_bytes())
            }
            (FieldType::Entity, Value::Entity(entity)) => {
                self.put(&[tag::ENTITY])?;
                self.entity(*entity)
            }
            (FieldType::Vector3, Value::Position(position)) => {
                self.put(&[tag::VECTOR3])?;
                position
                    .iter()
                    .try_for_each(|component| self.put(&component.to_le_bytes()))
            }
            (FieldType::Enum(literals), Value::Text(value)) => {
                let index = literals.iter().position(|literal| literal == value);
                let index = index
                    .and_then(|index| u8::try_from(index).ok())
                    .ok_or(ViolationKind::NotALiteral)?;
                self.put(&[tag::ENUM, index])
            }
            (FieldType::List(element), Value::List(values)) => self.list(*element, values),
            _ => Err(value.mismatch(ty.name())),
        }
    }

    fn list(&mut self, element: ElementType, values: &[Value<'_>]) -> Encoded<()> {
        if values.len() > MAX_EVENT_LIST {
            return Err(ViolationKind::TooManyElements {
                count: values.len(),
                max: MAX_EVENT_LIST,
            });
        }
        let (element_tag, name) = element.tag_and_name();
        self.put(&[tag::LIST, element_tag, values.len() as u8])?;
        for value in values {
            match (element, value) {
                (ElementType::Int(range), Value::Int(value)) => self.int(range.kind, *value)?,
                (ElementType::Text(_), Value::Text(value)) => self.text(value)?,
                (ElementType::Entity, Value::Entity(entity)) => self.entity(*entity)?,
                _ => return Err(value.mismatch(name)),
            }
        }
        Ok(())
    }

    /// Only what does not fit the width is refused here; the decoder checks the
    /// declared range.
    fn int(&mut self, kind: IntKind, value: i64) -> Encoded<()> {
        let narrow = |_| ViolationKind::OutOfRange;
        match kind {
            IntKind::U8 => self.put(&u8::try_from(value).map_err(narrow)?.to_le_bytes()),
            IntKind::U16 => self.put(&u16::try_from(value).map_err(narrow)?.to_le_bytes()),
            IntKind::U32 => self.put(&u32::try_from(value).map_err(narrow)?.to_le_bytes()),
            IntKind::I64 => self.put(&value.to_le_bytes()),
        }
    }

    fn text(&mut self, value: &str) -> Encoded<()> {
        // A length that does not fit cannot fit the payload either.
        let len = u16::try_from(value.len()).unwrap_or(u16::MAX);
        self.put(&len.to_le_bytes())?;
        self.put(value.as_bytes())
    }

    fn entity(&mut self, entity: EntityId) -> Encoded<()> {
        let raw = entity.index() | u32::from(entity.generation()) << EntityId::INDEX_BITS;
        self.put(&raw.to_le_bytes())
    }
}
