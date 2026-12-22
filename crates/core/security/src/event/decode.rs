//! The payload decoder: attacker-controlled bytes in, borrowed values out.
//!
//! Every read is checked, nothing is allocated, and recursion stops at
//! [`MAX_EVENT_DEPTH`] whatever the payload says. The layout is documented in
//! security.md §3 Data.

use sixm_common::EntityId;
use sixm_net::PlayerId;
use sixm_proto::limits::{MAX_EVENT_DEPTH, MAX_EVENT_FIELDS, MAX_EVENT_LIST};

use super::schema::{
    ElementType, Field, FieldType, FloatKind, FloatRange, IntKind, IntRange, TextBounds,
};
use super::violation::{FieldName, SchemaViolation, ViolationKind};

/// The type tags a value starts with.
pub mod tag {
    /// `false`, with no body.
    pub const FALSE: u8 = 0x00;
    /// `true`, with no body.
    pub const TRUE: u8 = 0x01;
    /// One byte.
    pub const U8: u8 = 0x02;
    /// Two bytes, little-endian like every number here.
    pub const U16: u8 = 0x03;
    /// Four bytes.
    pub const U32: u8 = 0x04;
    /// Eight bytes, two's complement.
    pub const I64: u8 = 0x05;
    /// Four bytes, IEEE 754.
    pub const F32: u8 = 0x06;
    /// Eight bytes, IEEE 754.
    pub const F64: u8 = 0x07;
    /// `u16` length, then UTF-8.
    pub const TEXT: u8 = 0x08;
    /// Four bytes.
    pub const PLAYER: u8 = 0x09;
    /// Four bytes.
    pub const ENTITY: u8 = 0x0A;
    /// Three `f32`.
    pub const VECTOR3: u8 = 0x0B;
    /// One byte, the index of the literal.
    pub const ENUM: u8 = 0x0C;
    /// Element tag, `u8` count, then the bodies.
    pub const LIST: u8 = 0x0D;
    /// A nested table: `u8` count, then named values.
    pub const TABLE: u8 = 0x0E;
}

type Decoded<T> = Result<T, ViolationKind>;

/// One validated value, borrowed from the payload or the schema.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Scalar<'a> {
    /// A boolean.
    Bool(bool),
    /// An integer of any declared width.
    Int(i64),
    /// A finite float of either width.
    Float(f64),
    /// A string.
    Text(&'a str),
    /// The declared literal an enum index names.
    Literal(&'a str),
    /// A position, every component finite.
    Position([f32; 3]),
    /// An entity id; its existence is not checked here.
    Entity(EntityId),
    /// A player id; its existence is not checked here.
    Player(PlayerId),
    /// A list.
    List(ListValue<'a>),
}

/// A validated list, decoded again as it is read.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ListValue<'a> {
    element: ElementType,
    len: u8,
    bytes: &'a [u8],
}

impl<'a> ListValue<'a> {
    /// Number of elements.
    pub fn len(&self) -> usize {
        usize::from(self.len)
    }

    /// Whether the list has no element.
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// The elements, in payload order.
    pub fn iter(&self) -> impl Iterator<Item = Scalar<'a>> + use<'a> {
        let element = self.element;
        let mut reader = Reader(self.bytes);
        // Validation already decoded these bytes, so no element is lost here.
        (0..self.len).map_while(move |_| reader.element(element).ok())
    }
}

/// A payload that matches its schema.
#[derive(Debug, Clone, PartialEq)]
pub struct Payload<'a> {
    fields: &'a [Field],
    values: [Option<Scalar<'a>>; MAX_EVENT_FIELDS],
}

impl<'a> Payload<'a> {
    /// The value of a declared field; `None` when it is optional and absent, or
    /// not declared at all.
    pub fn get(&self, name: &str) -> Option<Scalar<'a>> {
        self.values[find(self.fields, name)?]
    }

    /// The fields present, sorted by name.
    pub fn iter(&self) -> impl Iterator<Item = (&'a str, Scalar<'a>)> + '_ {
        self.fields
            .iter()
            .zip(&self.values)
            .filter_map(|(field, value)| Some((field.name.as_str(), (*value)?)))
    }
}

/// Index of `name` in fields sorted by name.
fn find(fields: &[Field], name: &str) -> Option<usize> {
    fields
        .binary_search_by(|field| field.name.as_str().cmp(name))
        .ok()
}

/// Decodes `bytes` against `fields`, which are sorted by name and at most
/// [`MAX_EVENT_FIELDS`]. The caller has checked the payload's length.
pub(super) fn decode<'a>(
    fields: &'a [Field],
    bytes: &'a [u8],
) -> Result<Payload<'a>, SchemaViolation> {
    let mut decoder = Decoder {
        reader: Reader(bytes),
        path: FieldName::EMPTY,
        payload: Payload {
            fields,
            values: [None; MAX_EVENT_FIELDS],
        },
    };
    decoder.table(1).map_err(|kind| SchemaViolation {
        field: decoder.path,
        kind,
    })?;
    let left = decoder.reader.0.len();
    if left > 0 {
        return Err(SchemaViolation::payload(ViolationKind::TrailingBytes(left)));
    }
    let payload = decoder.payload;
    for (field, value) in fields.iter().zip(&payload.values) {
        if value.is_none() && !field.optional {
            let mut name = FieldName::EMPTY;
            // A declared name fits: the schema checked its length.
            name.push(&field.name);
            return Err(SchemaViolation {
                field: name,
                kind: ViolationKind::MissingField,
            });
        }
    }
    Ok(payload)
}

struct Decoder<'a> {
    reader: Reader<'a>,
    /// Name of the value being read; on an error it is left where it stood.
    path: FieldName,
    payload: Payload<'a>,
}

impl Decoder<'_> {
    /// Reads one table. Calls itself for a nested one, at most
    /// [`MAX_EVENT_DEPTH`] deep.
    fn table(&mut self, depth: usize) -> Decoded<()> {
        if depth > MAX_EVENT_DEPTH {
            return Err(ViolationKind::TooDeep {
                depth,
                max: MAX_EVENT_DEPTH,
            });
        }
        let count = usize::from(self.reader.u8()?);
        if count > MAX_EVENT_FIELDS {
            return Err(ViolationKind::TooManyFields {
                count,
                max: MAX_EVENT_FIELDS,
            });
        }
        // An empty nested table would be an undeclared name nobody reports.
        if count == 0 && depth > 1 {
            return Err(ViolationKind::EmptyTable);
        }
        for _ in 0..count {
            let parent = self.path.len();
            let name = self.reader.name()?;
            if !self.path.push(name) {
                return Err(ViolationKind::NameTooLong);
            }
            match self.reader.u8()? {
                tag::TABLE => self.table(depth + 1)?,
                value_tag => self.field(value_tag)?,
            }
            self.path.truncate(parent);
        }
        Ok(())
    }

    fn field(&mut self, value_tag: u8) -> Decoded<()> {
        let fields = self.payload.fields;
        let index = find(fields, self.path.as_str()).ok_or(ViolationKind::UnknownField)?;
        if self.payload.values[index].is_some() {
            return Err(ViolationKind::DuplicateField);
        }
        let value = self.reader.value(&fields[index].ty, value_tag)?;
        self.payload.values[index] = Some(value);
        Ok(())
    }
}

/// A cursor over the bytes left to read.
struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    fn take(&mut self, len: usize) -> Decoded<&'a [u8]> {
        let (head, tail) = self
            .0
            .split_at_checked(len)
            .ok_or(ViolationKind::Truncated)?;
        self.0 = tail;
        Ok(head)
    }

    fn array<const N: usize>(&mut self) -> Decoded<[u8; N]> {
        let (head, tail) = self
            .0
            .split_first_chunk::<N>()
            .ok_or(ViolationKind::Truncated)?;
        self.0 = tail;
        Ok(*head)
    }

    fn u8(&mut self) -> Decoded<u8> {
        self.array::<1>().map(|[byte]| byte)
    }

    fn u32(&mut self) -> Decoded<u32> {
        self.array().map(u32::from_le_bytes)
    }

    fn f32(&mut self) -> Decoded<f32> {
        self.array().map(f32::from_le_bytes)
    }

    /// One level of a field name. A dot is refused so that a nested field has
    /// one spelling only.
    fn name(&mut self) -> Decoded<&'a str> {
        let len = usize::from(self.u8()?);
        let name = std::str::from_utf8(self.take(len)?).map_err(|_| ViolationKind::InvalidName)?;
        if name.is_empty() || name.contains('.') {
            return Err(ViolationKind::InvalidName);
        }
        Ok(name)
    }

    fn value(&mut self, ty: &'a FieldType, found: u8) -> Decoded<Scalar<'a>> {
        let expect = |expected: u8| {
            if found == expected {
                Ok(())
            } else {
                Err(ViolationKind::WrongType {
                    expected: ty.name(),
                    found,
                })
            }
        };
        match ty {
            FieldType::Bool => {
                if found == tag::TRUE {
                    return Ok(Scalar::Bool(true));
                }
                expect(tag::FALSE)?;
                Ok(Scalar::Bool(false))
            }
            FieldType::Int(range) => {
                expect(int_tag(range.kind))?;
                self.int(range)
            }
            FieldType::Float(range) => {
                expect(match range.kind {
                    FloatKind::F32 => tag::F32,
                    FloatKind::F64 => tag::F64,
                })?;
                self.float(range)
            }
            FieldType::Text(bounds) => {
                expect(tag::TEXT)?;
                self.text(bounds)
            }
            FieldType::Player => {
                expect(tag::PLAYER)?;
                Ok(Scalar::Player(PlayerId(self.u32()?)))
            }
            FieldType::Entity => {
                expect(tag::ENTITY)?;
                self.entity()
            }
            FieldType::Vector3 => {
                expect(tag::VECTOR3)?;
                let position = [self.f32()?, self.f32()?, self.f32()?];
                if position.iter().all(|component| component.is_finite()) {
                    Ok(Scalar::Position(position))
                } else {
                    Err(ViolationKind::OutOfRange)
                }
            }
            FieldType::Enum(literals) => {
                expect(tag::ENUM)?;
                let index = self.u8()?;
                literals
                    .get(usize::from(index))
                    .map(|literal| Scalar::Literal(literal))
                    .ok_or(ViolationKind::UnknownLiteral(index))
            }
            FieldType::List(element) => {
                expect(tag::LIST)?;
                self.list(*element)
            }
        }
    }

    fn list(&mut self, element: ElementType) -> Decoded<Scalar<'a>> {
        let (expected, name) = match element {
            ElementType::Int(range) => (int_tag(range.kind), range.kind.name()),
            ElementType::Text(_) => (tag::TEXT, "string"),
            ElementType::Entity => (tag::ENTITY, "entity"),
        };
        let found = self.u8()?;
        if found != expected {
            return Err(ViolationKind::WrongType {
                expected: name,
                found,
            });
        }
        let len = self.u8()?;
        if usize::from(len) > MAX_EVENT_LIST {
            return Err(ViolationKind::TooManyElements {
                count: usize::from(len),
                max: MAX_EVENT_LIST,
            });
        }
        let start = self.0;
        for _ in 0..len {
            self.element(element)?;
        }
        Ok(Scalar::List(ListValue {
            element,
            len,
            bytes: &start[..start.len() - self.0.len()],
        }))
    }

    fn element(&mut self, element: ElementType) -> Decoded<Scalar<'a>> {
        match element {
            ElementType::Int(range) => self.int(&range),
            ElementType::Text(bounds) => self.text(&bounds),
            ElementType::Entity => self.entity(),
        }
    }

    fn int(&mut self, range: &IntRange) -> Decoded<Scalar<'a>> {
        let value = match range.kind {
            IntKind::U8 => i64::from(self.u8()?),
            IntKind::U16 => i64::from(u16::from_le_bytes(self.array()?)),
            IntKind::U32 => i64::from(self.u32()?),
            IntKind::I64 => i64::from_le_bytes(self.array()?),
        };
        if (range.min..=range.max).contains(&value) {
            Ok(Scalar::Int(value))
        } else {
            Err(ViolationKind::OutOfRange)
        }
    }

    fn float(&mut self, range: &FloatRange) -> Decoded<Scalar<'a>> {
        let value = match range.kind {
            FloatKind::F32 => f64::from(self.f32()?),
            FloatKind::F64 => f64::from_le_bytes(self.array()?),
        };
        // The bounds are finite, so this refuses NaN and both infinities.
        if (range.min..=range.max).contains(&value) {
            Ok(Scalar::Float(value))
        } else {
            Err(ViolationKind::OutOfRange)
        }
    }

    fn text(&mut self, bounds: &TextBounds) -> Decoded<Scalar<'a>> {
        let len = usize::from(u16::from_le_bytes(self.array()?));
        if !(bounds.min..=bounds.max).contains(&len) {
            return Err(ViolationKind::TextLength {
                len,
                min: bounds.min,
                max: bounds.max,
            });
        }
        std::str::from_utf8(self.take(len)?)
            .map(Scalar::Text)
            .map_err(|_| ViolationKind::InvalidText)
    }

    fn entity(&mut self) -> Decoded<Scalar<'a>> {
        let raw = self.u32()?;
        let index = raw & ((1 << EntityId::INDEX_BITS) - 1);
        // 32 - 20 leaves 12 bits, exactly a generation.
        EntityId::new(index, (raw >> EntityId::INDEX_BITS) as u16)
            .map(Scalar::Entity)
            .ok_or(ViolationKind::OutOfRange)
    }
}

const fn int_tag(kind: IntKind) -> u8 {
    match kind {
        IntKind::U8 => tag::U8,
        IntKind::U16 => tag::U16,
        IntKind::U32 => tag::U32,
        IntKind::I64 => tag::I64,
    }
}

#[cfg(test)]
mod tests {
    use super::{ViolationKind, decode, tag};

    /// The length check would stop this payload first; the decoder must hold
    /// on its own, on a thread with little stack.
    #[test]
    fn ten_thousand_nested_tables_stop_at_the_cap() {
        let bytes: Vec<u8> = [1, 1, b'a', tag::TABLE].repeat(10_000);
        let refused = std::thread::Builder::new()
            .stack_size(64 * 1024)
            .spawn(move || decode(&[], &bytes).map(|_| ()).unwrap_err())
            .expect("spawn")
            .join()
            .expect("no overflow");
        assert_eq!(refused.field.as_str(), "a.a.a.a");
        assert_eq!(refused.kind, ViolationKind::TooDeep { depth: 5, max: 4 });
    }
}
