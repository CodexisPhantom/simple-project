//! Declared net events: what a resource may exchange, and the check every
//! payload passes before a script sees it.
//!
//! A server holds one [`DeclaredEvents`] per resource. The order of the checks
//! is security.md §5.1's, cheapest first: [`DeclaredEvents::lookup`] refuses an
//! event nobody declared and returns the key of its rate bucket, the caller
//! takes a permit from the [`RateLimiter`](crate::RateLimiter), and only then
//! does [`EventSchema::validate`] read the payload.

pub mod decode;
pub mod encode;
pub mod schema;
pub mod violation;

use std::sync::Arc;

use sixm_common::SessionId;
use sixm_proto::limits::{MAX_EVENT_FIELDS, MAX_EVENT_PAYLOAD};

use crate::config::Limits;
use crate::error::{Error, Result};
use crate::rate::{BucketKey, EventId, RatePolicy, ResourceId};

use decode::Payload;
use encode::{EncodedPayload, Value};
use schema::{DeclarationError, Field, check_field};
use violation::{SchemaViolation, ViolationKind};

/// Which side sends a declared event.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Direction {
    /// A client sends it, the server receives it.
    ClientToServer,
    /// The server sends it, a client receives it.
    ServerToClient,
}

/// An event as a resource declares it, before any check.
#[derive(Debug, Clone, PartialEq)]
pub struct EventDeclaration {
    /// Resource-prefixed name (`bank:deposit`).
    pub name: String,
    /// The sending side.
    pub direction: Direction,
    /// The fields, in any order.
    pub fields: Vec<Field>,
    /// Payload maximum in bytes; `None` is the ceiling of [`Limits`].
    pub max_payload: Option<usize>,
    /// Rate for one client; `None` is the default of [`Limits`].
    pub rate: Option<RatePolicy>,
}

impl EventDeclaration {
    /// A declaration with the default payload maximum and rate.
    pub fn new(name: impl Into<String>, direction: Direction, fields: Vec<Field>) -> Self {
        Self {
            name: name.into(),
            direction,
            fields,
            max_payload: None,
            rate: None,
        }
    }
}

/// What a payload must look like. An event has one, and so have the arguments of an export or a
/// command, which stay in the process.
#[derive(Debug, Clone, PartialEq)]
pub struct PayloadSchema {
    /// Sorted by name, at most [`MAX_EVENT_FIELDS`].
    fields: Vec<Field>,
    /// Their names, to be shared with every payload that is read.
    names: Box<[Arc<str>]>,
    max_payload: usize,
}

impl PayloadSchema {
    /// Checks the declared fields, given in any order, against `limits`. The payload may have
    /// `max_payload` bytes, or as many as `limits` allows.
    pub fn declare(
        mut fields: Vec<Field>,
        max_payload: Option<usize>,
        limits: &Limits,
    ) -> std::result::Result<Self, DeclarationError> {
        let ceiling = limits.max_event_payload_bytes.min(MAX_EVENT_PAYLOAD);
        let max_payload = max_payload.unwrap_or(ceiling);
        check_shape(&mut fields, max_payload, ceiling, limits)?;
        let names = fields
            .iter()
            .map(|field| field.name.as_str().into())
            .collect();
        Ok(Self {
            fields,
            names,
            max_payload,
        })
    }

    /// Decodes a payload, or names the field that breaks the schema.
    ///
    /// The length is checked before any byte is read, and nothing is allocated
    /// whether the payload is accepted or refused.
    pub fn validate<'a>(
        &'a self,
        payload: &'a [u8],
    ) -> std::result::Result<Payload<'a>, SchemaViolation> {
        if payload.len() > self.max_payload {
            return Err(SchemaViolation::payload(ViolationKind::PayloadTooLarge {
                len: payload.len(),
                max: self.max_payload,
            }));
        }
        decode::decode(&self.fields, payload)
    }

    /// Encodes named values, in any order, into a payload that
    /// [`validate`](Self::validate) accepts. A field of a nested table goes by its
    /// dotted name. Allocates nothing.
    pub fn encode(
        &self,
        values: &[(&str, Value<'_>)],
    ) -> std::result::Result<EncodedPayload, SchemaViolation> {
        let payload = encode::encode(&self.fields, values, self.max_payload)?;
        self.validate(payload.as_bytes())?;
        Ok(payload)
    }
}

/// A checked declaration, ready to validate payloads.
#[derive(Debug, Clone, PartialEq)]
pub struct EventSchema {
    name: Arc<str>,
    direction: Direction,
    payload: PayloadSchema,
    rate: RatePolicy,
}

impl EventSchema {
    /// Checks a declaration against `limits`.
    ///
    /// The protocol caps hold even when `limits` is configured above them: both
    /// ends compile them in.
    pub fn declare(declaration: EventDeclaration, limits: &Limits) -> Result<Self> {
        let EventDeclaration {
            name,
            direction,
            fields,
            max_payload,
            rate,
        } = declaration;
        let payload = match PayloadSchema::declare(fields, max_payload, limits) {
            Ok(payload) => payload,
            Err(reason) => {
                return Err(Error::InvalidEvent {
                    event: name,
                    reason,
                });
            }
        };
        Ok(Self {
            name: name.into(),
            direction,
            payload,
            rate: rate.unwrap_or(RatePolicy::new(
                limits.event_rate_per_sec,
                limits.event_burst,
            )),
        })
    }

    /// The declared name.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// The same, to be kept without a copy.
    pub fn shared_name(&self) -> &Arc<str> {
        &self.name
    }

    /// The sending side.
    pub fn direction(&self) -> Direction {
        self.direction
    }

    /// The declared fields, sorted by name.
    pub fn fields(&self) -> &[Field] {
        &self.payload.fields
    }

    /// The names of the fields, in the order of [`fields`](Self::fields).
    pub fn field_names(&self) -> &[Arc<str>] {
        &self.payload.names
    }

    /// Longest accepted payload in bytes.
    pub fn max_payload(&self) -> usize {
        self.payload.max_payload
    }

    /// The policy of this event's bucket.
    pub fn rate(&self) -> &RatePolicy {
        &self.rate
    }

    /// [`PayloadSchema::validate`] of its payload.
    pub fn validate<'a>(
        &'a self,
        payload: &'a [u8],
    ) -> std::result::Result<Payload<'a>, SchemaViolation> {
        self.payload.validate(payload)
    }

    /// [`PayloadSchema::encode`] of its payload.
    pub fn encode(
        &self,
        values: &[(&str, Value<'_>)],
    ) -> std::result::Result<EncodedPayload, SchemaViolation> {
        self.payload.encode(values)
    }
}

/// Sorts the fields and checks everything a declaration can get wrong.
fn check_shape(
    fields: &mut [Field],
    max_payload: usize,
    ceiling: usize,
    limits: &Limits,
) -> std::result::Result<(), DeclarationError> {
    if max_payload == 0 || max_payload > ceiling {
        return Err(DeclarationError::MaxPayload {
            declared: max_payload,
            ceiling,
        });
    }
    let max_fields = limits.max_event_fields.min(MAX_EVENT_FIELDS);
    if fields.len() > max_fields {
        return Err(DeclarationError::TooManyFields {
            count: fields.len(),
            max: max_fields,
        });
    }
    for field in fields.iter() {
        check_field(field, limits.max_event_field_name_bytes)?;
    }
    fields.sort_by(|a, b| a.name.cmp(&b.name));
    match fields.windows(2).find(|pair| pair[0].name == pair[1].name) {
        Some(pair) => Err(DeclarationError::DuplicateField {
            field: pair[0].name.clone(),
        }),
        None => Ok(()),
    }
}

/// Every event one resource declares. An [`EventId`] is an index into it, in
/// declaration order.
#[derive(Debug, Clone, PartialEq)]
pub struct DeclaredEvents {
    resource: ResourceId,
    events: Vec<EventSchema>,
}

/// An event that may be received, with the bucket to charge before its payload
/// is read.
#[derive(Debug, Clone, Copy)]
pub struct Lookup<'a> {
    /// What the payload must look like, and the policy of the bucket.
    pub schema: &'a EventSchema,
    /// The bucket of this event for this client.
    pub bucket: BucketKey,
}

impl DeclaredEvents {
    /// Checks every declaration of a resource; the first bad one is an error.
    pub fn declare(
        resource: ResourceId,
        declarations: impl IntoIterator<Item = EventDeclaration>,
        limits: &Limits,
    ) -> Result<Self> {
        let mut events: Vec<EventSchema> = Vec::new();
        for declaration in declarations {
            let schema = EventSchema::declare(declaration, limits)?;
            if events.iter().any(|event| event.name == schema.name) {
                return Err(Error::DuplicateEvent {
                    event: schema.name.to_string(),
                });
            }
            events.push(schema);
        }
        Ok(Self { resource, events })
    }

    /// The declaring resource.
    pub fn resource(&self) -> ResourceId {
        self.resource
    }

    /// The declared events, each at the index its [`EventId`] holds.
    pub fn events(&self) -> &[EventSchema] {
        &self.events
    }

    /// The id of a declared name, for the sending side and for registration.
    pub fn id(&self, name: &str) -> Result<EventId> {
        self.events
            .iter()
            .position(|event| event.name() == name)
            .and_then(|index| u32::try_from(index).ok())
            .map(EventId)
            .ok_or_else(|| Error::UndeclaredEvent {
                event: name.to_owned(),
            })
    }

    /// Finds the event a message names, for a message travelling in
    /// `direction`, and the bucket it is charged to.
    pub fn lookup(
        &self,
        event: EventId,
        direction: Direction,
        client: SessionId,
    ) -> Result<Lookup<'_>> {
        let schema = usize::try_from(event.0)
            .ok()
            .and_then(|index| self.events.get(index))
            .ok_or(Error::UndeclaredEventId(event))?;
        if schema.direction != direction {
            return Err(Error::WrongDirection(event));
        }
        Ok(Lookup {
            schema,
            bucket: BucketKey::Event {
                resource: self.resource,
                event,
                client,
            },
        })
    }
}
