//! `[[events]]` declarations: namespaced name, direction, rate, burst, payload cap and fields.

use std::collections::{BTreeMap, BTreeSet};

use sixm_security::{
    ElementType, EventDeclaration, Field, FieldType, FloatRange, IntRange, RatePolicy, TextBounds,
};

use crate::error::{Error, Result};
use crate::manifest::ResourceName;
use crate::manifest::schema::{FloatKind, IntKind, MAX_PAYLOAD_BYTES, SchemaType};
use crate::manifest::table::{
    optional_array_tables, optional_fields, optional_u32, reject_unknown_keys, required_string,
};

/// Default per-event inbound rate (8 per second, scripting.md §10.1).
pub const DEFAULT_EVENT_RATE: u32 = 8;
/// Default payload cap in bytes (1 KiB, scripting.md §8).
pub const DEFAULT_MAX_PAYLOAD: u32 = MAX_PAYLOAD_BYTES as u32;

/// Which side sends a declared net event.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Direction {
    /// Client to server (declared and registered by the server).
    ClientToServer,
    /// Server to client (declared and registered by a client).
    ServerToClient,
}

impl Direction {
    /// Parse a manifest direction string.
    pub fn parse(value: &str) -> std::result::Result<Self, String> {
        match value {
            "client_to_server" => Ok(Self::ClientToServer),
            "server_to_client" => Ok(Self::ServerToClient),
            other => Err(format!(
                "unknown direction `{other}`, expected `client_to_server` or `server_to_client`"
            )),
        }
    }

    /// The manifest spelling.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::ClientToServer => "client_to_server",
            Self::ServerToClient => "server_to_client",
        }
    }
}

/// One declared net event.
#[derive(Debug, Clone, PartialEq)]
pub struct EventDecl {
    /// Namespaced event name, `<resource>:<local>`.
    pub name: String,
    /// Sender side.
    pub direction: Direction,
    /// Sustained rate in events per second.
    pub rate: u32,
    /// Token-bucket burst size.
    pub burst: u32,
    /// Maximum encoded payload in bytes.
    pub max_payload: u32,
    /// Field name to declared schema type.
    pub fields: BTreeMap<String, SchemaType>,
}

impl EventDecl {
    /// The declaration as `sixm-security` checks and enforces it. The manifest grammar also spells
    /// types that no event may carry, such as a list of booleans: they are refused here.
    pub fn declaration(&self) -> Result<EventDeclaration> {
        let fields = fields(&self.fields, || format!("event `{}`", self.name), "events")?;
        Ok(EventDeclaration {
            name: self.name.clone(),
            direction: match self.direction {
                Direction::ClientToServer => sixm_security::Direction::ClientToServer,
                Direction::ServerToClient => sixm_security::Direction::ServerToClient,
            },
            fields,
            max_payload: Some(self.max_payload as usize),
            rate: Some(RatePolicy::new(self.rate, self.burst)),
        })
    }
}

/// Declared types as `sixm-security` checks them. `of` says whose they are, for an error at `key`.
pub(super) fn fields<'a>(
    declared: impl IntoIterator<Item = (&'a String, &'a SchemaType)>,
    of: impl Fn() -> String,
    key: &str,
) -> Result<Vec<Field>> {
    let fields = declared.into_iter().map(|(name, ty)| {
        let (ty, optional) = match ty {
            SchemaType::Optional(inner) => (inner.as_ref(), true),
            ty => (ty, false),
        };
        let ty = field_type(ty).ok_or_else(|| Error::Manifest {
            key: key.to_owned(),
            reason: format!(
                "{}: field `{name}`: a payload cannot carry this `{}`",
                of(),
                ty.kind_name()
            ),
        })?;
        Ok(Field {
            name: name.clone(),
            ty,
            optional,
        })
    });
    fields.collect()
}

pub(super) fn pairs(
    declared: &[(String, SchemaType)],
) -> impl Iterator<Item = (&String, &SchemaType)> {
    declared.iter().map(|(name, ty)| (name, ty))
}

fn field_type(ty: &SchemaType) -> Option<FieldType> {
    Some(match ty {
        SchemaType::Bool => FieldType::Bool,
        SchemaType::Float { kind, min, max } => {
            let kind = match kind {
                FloatKind::F32 => sixm_security::FloatKind::F32,
                FloatKind::F64 => sixm_security::FloatKind::F64,
            };
            let full = FloatRange::full(kind);
            FieldType::Float(FloatRange {
                kind,
                min: min.unwrap_or(full.min),
                max: max.unwrap_or(full.max),
            })
        }
        SchemaType::Player => FieldType::Player,
        SchemaType::Vector3 => FieldType::Vector3,
        SchemaType::Enum(literals) => FieldType::Enum(literals.clone()),
        SchemaType::List(element) => FieldType::List(element_type(element)?),
        SchemaType::Optional(_) => return None,
        SchemaType::Int { .. } | SchemaType::String { .. } | SchemaType::Entity => {
            match element_type(ty)? {
                ElementType::Int(range) => FieldType::Int(range),
                ElementType::Text(bounds) => FieldType::Text(bounds),
                ElementType::Entity => FieldType::Entity,
            }
        }
    })
}

fn element_type(ty: &SchemaType) -> Option<ElementType> {
    Some(match ty {
        SchemaType::Int { kind, min, max } => {
            let kind = match kind {
                IntKind::U8 => sixm_security::IntKind::U8,
                IntKind::U16 => sixm_security::IntKind::U16,
                IntKind::U32 => sixm_security::IntKind::U32,
                IntKind::I64 => sixm_security::IntKind::I64,
            };
            let full = IntRange::full(kind);
            // The parser keeps the bounds inside the type, so both fit.
            let bound = |value: Option<i128>, full| match value {
                Some(value) => i64::try_from(value).ok(),
                None => Some(full),
            };
            ElementType::Int(IntRange {
                kind,
                min: bound(*min, full.min)?,
                max: bound(*max, full.max)?,
            })
        }
        SchemaType::String { min, max } => ElementType::Text(TextBounds {
            min: min.unwrap_or(TextBounds::ANY.min),
            max: max.unwrap_or(TextBounds::ANY.max),
        }),
        SchemaType::Entity => ElementType::Entity,
        _ => return None,
    })
}

pub(super) fn parse_events(
    table: &toml::Table,
    resource_name: &ResourceName,
) -> Result<Vec<EventDecl>> {
    let raw_events = optional_array_tables(table, "events")?;
    if raw_events.len() > super::MAX_EVENTS {
        return Err(Error::Manifest {
            key: "events".to_owned(),
            reason: format!(
                "{} declared events exceed the {}-event manifest cap",
                raw_events.len(),
                super::MAX_EVENTS
            ),
        });
    }
    let mut events = Vec::with_capacity(raw_events.len());
    let mut names = BTreeSet::new();
    for (index, raw) in raw_events.into_iter().enumerate() {
        let context = format!("events[{index}]");
        let event = parse_event(raw, resource_name, &context)?;
        if !names.insert(event.name.clone()) {
            return Err(Error::Manifest {
                key: "events".to_owned(),
                reason: format!("{context}: duplicate event name `{}`", event.name),
            });
        }
        events.push(event);
    }
    Ok(events)
}

fn parse_event(
    table: &toml::Table,
    resource_name: &ResourceName,
    context: &str,
) -> Result<EventDecl> {
    reject_unknown_keys(
        table,
        &[
            "name",
            "direction",
            "rate",
            "burst",
            "max_payload",
            "fields",
        ],
        context,
    )?;
    let name = required_string(table, "name")?.to_owned();
    validate_event_name(&name, resource_name, context)?;
    let direction_text = required_string(table, "direction")?;
    let direction = Direction::parse(direction_text).map_err(|reason| Error::Manifest {
        key: "events".to_owned(),
        reason: format!("{context} `{name}`: {reason}"),
    })?;
    let rate = optional_u32(table, "rate")?.unwrap_or(DEFAULT_EVENT_RATE);
    if rate == 0 {
        return Err(Error::Manifest {
            key: "events".to_owned(),
            reason: format!("{context} `{name}`: rate must be at least 1"),
        });
    }
    let burst = match optional_u32(table, "burst")? {
        Some(burst) => burst,
        None => rate.checked_mul(2).ok_or_else(|| Error::Manifest {
            key: "events".to_owned(),
            reason: format!("{context} `{name}`: default burst overflows u32"),
        })?,
    };
    if burst == 0 {
        return Err(Error::Manifest {
            key: "events".to_owned(),
            reason: format!("{context} `{name}`: burst must be at least 1"),
        });
    }
    let max_payload = optional_u32(table, "max_payload")?.unwrap_or(DEFAULT_MAX_PAYLOAD);
    if max_payload == 0 || max_payload > DEFAULT_MAX_PAYLOAD {
        return Err(Error::Manifest {
            key: "events".to_owned(),
            reason: format!(
                "{context} `{name}`: max_payload {max_payload} must be between 1 and {DEFAULT_MAX_PAYLOAD} bytes"
            ),
        });
    }
    let fields = optional_fields(table, "fields", &format!("{context} `{name}`"))?;
    Ok(EventDecl {
        name,
        direction,
        rate,
        burst,
        max_payload,
        fields,
    })
}

fn validate_event_name(name: &str, resource_name: &ResourceName, context: &str) -> Result<()> {
    let Some((prefix, local)) = name.split_once(':') else {
        return Err(Error::Manifest {
            key: "events".to_owned(),
            reason: format!(
                "{context}: event name `{name}` is not namespaced as `<resource>:<name>`"
            ),
        });
    };
    if prefix != resource_name.as_str() {
        return Err(Error::Manifest {
            key: "events".to_owned(),
            reason: format!(
                "{context}: event name `{name}` must start with the resource name `{}`",
                resource_name.as_str()
            ),
        });
    }
    if local.is_empty()
        || !local.bytes().all(|byte| {
            byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'_' || byte == b'-'
        })
    {
        return Err(Error::Manifest {
            key: "events".to_owned(),
            reason: format!(
                "{context}: event name `{name}` has an invalid local part, expected [a-z0-9_-]+"
            ),
        });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::Direction;
    use crate::manifest::Manifest;

    fn base(extra: &str) -> String {
        format!("manifest_version = 1\nname = \"phone\"\nversion = \"1.0.0\"\n{extra}")
    }

    #[test]
    fn parses_event_defaults_and_burst() {
        let manifest = Manifest::parse(&base(
            "[[events]]\nname = \"phone:send\"\ndirection = \"client_to_server\"\n",
        ))
        .unwrap();
        let event = &manifest.events[0];
        assert_eq!(event.direction, Direction::ClientToServer);
        assert_eq!(event.rate, super::DEFAULT_EVENT_RATE);
        assert_eq!(event.burst, super::DEFAULT_EVENT_RATE * 2);
        assert_eq!(event.max_payload, super::DEFAULT_MAX_PAYLOAD);
    }

    #[test]
    fn rejects_bad_event_name_without_namespace() {
        let err = Manifest::parse(&base(
            "[[events]]\nname = \"send\"\ndirection = \"client_to_server\"\n",
        ))
        .unwrap_err();
        assert!(err.to_string().contains("events"), "{err}");
        assert!(err.to_string().contains("namespaced"), "{err}");
    }

    #[test]
    fn rejects_event_name_with_foreign_prefix() {
        let err = Manifest::parse(&base(
            "[[events]]\nname = \"other:send\"\ndirection = \"client_to_server\"\n",
        ))
        .unwrap_err();
        assert!(err.to_string().contains("events"), "{err}");
        assert!(err.to_string().contains("phone"), "{err}");
    }

    #[test]
    fn rejects_bad_direction() {
        let err = Manifest::parse(&base(
            "[[events]]\nname = \"phone:send\"\ndirection = \"sideways\"\n",
        ))
        .unwrap_err();
        assert!(err.to_string().contains("events"), "{err}");
        assert!(err.to_string().contains("direction"), "{err}");
    }

    #[test]
    fn rejects_zero_rate_zero_burst_and_oversized_payload() {
        for (line, needle) in [
            ("rate = 0", "rate"),
            ("burst = 0", "burst"),
            ("max_payload = 0", "max_payload"),
            ("max_payload = 2048", "max_payload"),
        ] {
            let err = Manifest::parse(&base(&format!(
                "[[events]]\nname = \"phone:send\"\ndirection = \"client_to_server\"\n{line}\n"
            )))
            .unwrap_err();
            assert!(err.to_string().contains("events"), "{err}");
            assert!(err.to_string().contains(needle), "{err}");
        }
    }

    #[test]
    fn rejects_duplicate_event_names_and_both_directions() {
        let err = Manifest::parse(&base(
            "[[events]]\nname = \"phone:send\"\ndirection = \"client_to_server\"\n\
             [[events]]\nname = \"phone:send\"\ndirection = \"server_to_client\"\n",
        ))
        .unwrap_err();
        assert!(err.to_string().contains("events"), "{err}");
        assert!(err.to_string().contains("duplicate event name"), "{err}");
    }

    #[test]
    fn rejects_unknown_key_inside_events() {
        let err = Manifest::parse(&base(
            "[[events]]\nname = \"phone:send\"\ndirection = \"client_to_server\"\nui_pages = 1\n",
        ))
        .unwrap_err();
        assert!(err.to_string().contains("unknown key ui_pages"), "{err}");
    }
}
