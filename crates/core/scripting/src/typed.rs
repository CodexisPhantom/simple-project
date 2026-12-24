//! Arguments and answers with a declared type: what the manifest says about an export or a command
//! (scripting.md §8). The check itself is the one of `sixm-security`, which events pass too.

use std::sync::Arc;

use sixm_common::EntityId;
use sixm_proto::limits::MAX_EVENT_FIELDS;
use sixm_security::{
    DeclarationError, ElementType, EncodedPayload, EventSchema, Field, FieldType, Limits, Payload,
    PayloadSchema, PlayerId, SchemaViolation, Value, ViolationKind,
};

use crate::generated::types::{self, Scalar};

/// Named values, in the order they are declared.
#[derive(Debug)]
pub(crate) struct Signature {
    fields: Vec<Field>,
    /// Theirs, to be shared with every payload.
    names: Vec<Arc<str>>,
    schema: PayloadSchema,
}

impl Signature {
    pub(crate) fn declare(fields: Vec<Field>) -> Result<Self, DeclarationError> {
        let schema = PayloadSchema::declare(fields.clone(), None, &Limits::default())?;
        let names = fields
            .iter()
            .map(|field| field.name.as_str().into())
            .collect();
        Ok(Self {
            fields,
            names,
            schema,
        })
    }

    pub(crate) fn fields(&self) -> &[Field] {
        &self.fields
    }

    /// The names of the fields, in the same order.
    pub(crate) fn names(&self) -> &[Arc<str>] {
        &self.names
    }

    /// Checks values in any order, and returns one per field in the declared order: `None` for an
    /// optional one that is missing. A number becomes what the field says it is. The error says
    /// which value does not fit, and why.
    pub(crate) fn check(
        &self,
        given: &[(Arc<str>, Scalar)],
    ) -> Result<Vec<Option<Scalar>>, String> {
        let payload = encode(&self.fields, given, |values| self.schema.encode(values))?;
        // It was read once to check it. The values come from there, so that nothing differs.
        let checked = self.schema.validate(payload.as_bytes());
        let checked = checked.map_err(|violation| explain(&violation, given))?;
        let fields = self.fields.iter();
        let values = fields.map(|field| Some(from_check(checked.get(&field.name)?, &field.ty)));
        Ok(values.collect())
    }
}

/// Writes values in any order with `write`, each as the type its field has. The error says which one
/// does not fit, and why.
pub(crate) fn encode(
    fields: &[Field],
    given: &[(Arc<str>, Scalar)],
    write: impl FnOnce(&[(&str, Value<'_>)]) -> Result<EncodedPayload, SchemaViolation>,
) -> Result<EncodedPayload, String> {
    let type_of = |name: &str| {
        let field = fields.iter().find(|field| field.name == name);
        field.map(|field| &field.ty)
    };
    // Only a list needs elements of its own, so most values need no allocation at all.
    let has_list = given.iter().any(|(_, value)| is_list(value));
    let lists: Vec<Vec<Value<'_>>> = if has_list {
        let lists = given.iter().map(|(name, value)| {
            let is_entities = type_of(name) == Some(&FieldType::List(ElementType::Entity));
            elements(value, is_entities)
        });
        lists.collect()
    } else {
        Vec::new()
    };
    // On the stack: one more than fits, so that `write` says that there are too many.
    let mut values = [("", Value::Bool(false)); MAX_EVENT_FIELDS + 1];
    for (index, (slot, (name, value))) in values.iter_mut().zip(given).enumerate() {
        let list = lists.get(index).map_or(&[][..], Vec::as_slice);
        *slot = (&**name, to_check(value, type_of(name), list));
    }
    let values = &values[..given.len().min(values.len())];
    write(values).map_err(|violation| explain(&violation, given))
}

/// The values of a payload that was checked, for a script.
pub(crate) fn decoded(schema: &EventSchema, checked: &Payload<'_>) -> types::Payload {
    let mut fields = Vec::with_capacity(schema.fields().len());
    for (field, name) in schema.fields().iter().zip(schema.field_names()) {
        if let Some(value) = checked.get(name) {
            fields.push((Arc::clone(name), from_check(value, &field.ty)));
        }
    }
    types::Payload { fields }
}

/// What a value of a script is called in a message.
fn kind(value: &Scalar) -> &'static str {
    match value {
        Scalar::Boolean(_) => "a boolean",
        Scalar::Int(_) => "a whole number",
        Scalar::Float(_) => "a number",
        Scalar::Text(_) => "a string",
        Scalar::Position(_) => "a vector",
        Scalar::Entity(_) => "an entity",
        Scalar::Player(_) => "a player",
        Scalar::Texts(_) | Scalar::Ints(_) | Scalar::Entities(_) => "a list",
    }
}

fn explain(violation: &SchemaViolation, given: &[(Arc<str>, Scalar)]) -> String {
    let field = violation.field.as_str();
    let value = given.iter().find(|(name, _)| &**name == field);
    match (violation.kind, value) {
        (ViolationKind::WrongType { expected, .. }, Some((_, value))) => {
            format!("{field}: expected {expected}, got {}", kind(value))
        }
        (kind, _) if field.is_empty() => kind.to_string(),
        (kind, _) => format!("{field}: {kind}"),
    }
}

fn is_list(value: &Scalar) -> bool {
    matches!(
        value,
        Scalar::Texts(_) | Scalar::Ints(_) | Scalar::Entities(_)
    )
}

/// The elements of a list, or nothing.
fn elements(value: &Scalar, is_entities: bool) -> Vec<Value<'_>> {
    match value {
        Scalar::Texts(texts) => texts.iter().map(|it| Value::Text(it)).collect(),
        Scalar::Ints(numbers) if is_entities => {
            let entities = numbers.iter().map(|it| entity(*it));
            entities.collect()
        }
        Scalar::Ints(numbers) => numbers.iter().map(|it| Value::Int(*it)).collect(),
        Scalar::Entities(entities) => {
            let bits = entities.iter().map(|it| i64::try_from(it.0));
            bits.map(|it| entity(it.unwrap_or(-1))).collect()
        }
        _ => Vec::new(),
    }
}

/// A script says only that something is a number. One that is no entity stays one.
fn entity(number: i64) -> Value<'static> {
    let bits = u32::try_from(number);
    bits.map_or(Value::Int(number), |bits| {
        Value::Entity(EntityId::from_bits(bits))
    })
}

fn to_check<'a>(value: &'a Scalar, ty: Option<&FieldType>, list: &'a [Value<'a>]) -> Value<'a> {
    match (value, ty) {
        (Scalar::Int(value), Some(FieldType::Player)) => {
            let id = u32::try_from(*value);
            id.map_or(Value::Int(*value), |id| Value::Player(PlayerId(id)))
        }
        (Scalar::Int(value), Some(FieldType::Entity)) => entity(*value),
        (Scalar::Int(value), Some(FieldType::Float(_))) => Value::Float(*value as f64),
        (Scalar::Int(value), _) => Value::Int(*value),
        (Scalar::Boolean(value), _) => Value::Bool(*value),
        (Scalar::Float(value), _) => Value::Float(*value),
        (Scalar::Text(value), _) => Value::Text(value),
        (Scalar::Position(types::Vector3 { x, y, z }), _) => Value::Position([*x, *y, *z]),
        (Scalar::Entity(id), _) => entity(i64::try_from(id.0).unwrap_or(-1)),
        (Scalar::Player(id), _) => Value::Player(PlayerId(id.0)),
        (Scalar::Texts(_) | Scalar::Ints(_) | Scalar::Entities(_), _) => Value::List(list),
    }
}

fn from_check(value: sixm_security::Scalar<'_>, ty: &FieldType) -> Scalar {
    use sixm_security::Scalar as Checked;
    match value {
        Checked::Bool(value) => Scalar::Boolean(value),
        Checked::Int(value) => Scalar::Int(value),
        Checked::Float(value) => Scalar::Float(value),
        Checked::Text(value) | Checked::Literal(value) => Scalar::Text(value.to_owned()),
        Checked::Position([x, y, z]) => Scalar::Position(types::Vector3 { x, y, z }),
        Checked::Entity(id) => Scalar::Entity(types::EntityId(id.bits().into())),
        Checked::Player(id) => Scalar::Player(types::PlayerId(id.0)),
        Checked::List(list) => {
            let items = list.iter().map(|it| from_check(it, ty));
            match ty {
                FieldType::List(ElementType::Text(_)) => Scalar::Texts(
                    items
                        .filter_map(|it| match it {
                            Scalar::Text(text) => Some(text),
                            _ => None,
                        })
                        .collect(),
                ),
                FieldType::List(ElementType::Entity) => Scalar::Entities(
                    items
                        .filter_map(|it| match it {
                            Scalar::Entity(entity) => Some(entity),
                            _ => None,
                        })
                        .collect(),
                ),
                _ => Scalar::Ints(
                    items
                        .filter_map(|it| match it {
                            Scalar::Int(number) => Some(number),
                            _ => None,
                        })
                        .collect(),
                ),
            }
        }
    }
}
