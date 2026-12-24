//! The page of a resource, as its scripts see it: what may go to it and come from it, as the
//! manifest says, and in the JSON a page reads (ui.md §5 and §6). How it gets there is for the
//! program around the host.

use serde_json::{Map, Number, Value};
use sixm_resources::{Manifest, UiDirection, UiMessage};
use sixm_security::ResourceId;

use crate::call::{Caller, HostResult};
use crate::calls::Ticket;
use crate::convert::IntoScript;
use crate::diagnostics::Origin;
use crate::error::{Error, Result};
use crate::export::{returned, undeclared};
use crate::generated::types::{ErrorKind, HandlerId, HostError, Payload, Scalar, Vector3};
use crate::host::LuaHost;
use crate::scheduler::Arguments;
use crate::typed::Signature;

/// Whole numbers a page reads exactly. Those beyond go as text, as they do to scripts.
const MAX_EXACT: u64 = 1 << 53;

/// What the manifest of a resource says about its page.
#[derive(Debug)]
pub struct Page {
    file: String,
    files: Vec<String>,
    /// What scripts send.
    messages: Vec<Declared>,
    /// What the page asks.
    callbacks: Vec<Declared>,
}

#[derive(Debug)]
struct Declared {
    name: String,
    fields: Signature,
    returns: Signature,
}

impl Declared {
    fn of(message: &UiMessage) -> Result<Self> {
        let signature = |fields| {
            let signature = Signature::declare(fields);
            signature.map_err(|why| Error::Declaration {
                of: format!("ui callback `{}`", message.name),
                why,
            })
        };
        Ok(Self {
            name: message.name.clone(),
            fields: signature(message.param_fields()?)?,
            returns: signature(message.return_fields()?)?,
        })
    }
}

impl Page {
    /// `None` for a resource without a page.
    pub(crate) fn declare(manifest: &Manifest) -> Result<Option<Self>> {
        let Some(file) = &manifest.ui_page else {
            return Ok(None);
        };
        let of = |direction| {
            let messages = manifest.ui_callbacks.iter();
            let messages = messages.filter(move |it| it.direction == direction);
            messages.map(Declared::of).collect::<Result<Vec<_>>>()
        };
        Ok(Some(Self {
            file: file.to_string(),
            files: manifest.files.iter().map(ToString::to_string).collect(),
            messages: of(UiDirection::ScriptToPage)?,
            callbacks: of(UiDirection::PageToScript)?,
        }))
    }

    /// The file it is loaded from.
    pub fn file(&self) -> &str {
        &self.file
    }

    /// The files it may load.
    pub fn files(&self) -> &[String] {
        &self.files
    }

    /// The names of what it may ask.
    pub fn callbacks(&self) -> impl Iterator<Item = &str> {
        self.callbacks.iter().map(|it| it.name.as_str())
    }

    fn callback(&self, name: &str) -> Option<&Declared> {
        self.callbacks.iter().find(|it| it.name == name)
    }

    /// The JSON of a message, which has to be one of those the manifest declares.
    pub fn message(&self, message: &Payload) -> HostResult<Vec<u8>> {
        let mut refusals = Vec::new();
        for declared in &self.messages {
            match declared.fields.check(&message.fields) {
                Ok(values) => return Ok(object(&declared.fields, values).to_string().into_bytes()),
                Err(why) => refusals.push(format!("it is no `{}`: {why}", declared.name)),
            }
        }
        if refusals.is_empty() {
            refusals.push("the manifest declares no message from a script to the page".to_owned());
        }
        let why = refusals.join("; ");
        Err(HostError::new(ErrorKind::SchemaMismatch, why))
    }
}

impl Caller {
    /// What its manifest says about its page.
    pub fn page(&self) -> HostResult<&Page> {
        self.declared().page.as_ref().ok_or_else(|| {
            let why = format!("the manifest of `{}` has no ui_page", self.resource());
            HostError::new(ErrorKind::NotFound, why)
        })
    }

    /// The same, for a page that may ask `name`.
    pub fn page_with(&self, name: &str) -> HostResult<&Page> {
        let page = self.page()?;
        let missing = || undeclared(self, "ui callback", name, page.callbacks());
        page.callback(name).map(|_| page).ok_or_else(missing)
    }
}

impl LuaHost {
    /// Asks a script what its page asks: `handler` is what the script gave for the callback `name`,
    /// and `body` the JSON of the page. It runs in the next tick. The error says what is wrong with
    /// the body.
    pub fn ask_for_page(
        &mut self,
        resource: ResourceId,
        name: &str,
        handler: HandlerId,
        body: &[u8],
    ) -> HostResult<Ticket> {
        let caller = self.resource(resource)?.caller;
        let page = caller.page_with(name)?;
        let given = fields(body).map_err(|why| HostError::new(ErrorKind::InvalidArgument, why))?;
        let given = given.into_iter().map(|(name, value)| (name.into(), value));
        let given: Vec<_> = given.collect();
        let checked = page.callback(name).map(|it| (it, it.fields.check(&given)));
        let Some((declared, checked)) = checked else {
            return Err(HostError::new(ErrorKind::NotFound, name));
        };
        let values = checked.map_err(|why| HostError::new(ErrorKind::SchemaMismatch, why))?;
        let names = declared.fields.names().iter().cloned();
        let fields = names.zip(values);
        let fields = fields.filter_map(|(name, value)| Some((name, value?)));
        let payload = Payload {
            fields: fields.collect(),
        };
        let gone = || HostError::new(ErrorKind::NotFound, format!("`{name}` has no handler"));
        let function = caller.handlers().get(handler).ok().flatten();
        let (function, lua) = function.zip(caller.handlers().lua()).ok_or_else(gone)?;
        let payload = payload.into_script(&lua).map_err(crate::call::too_much)?;
        let arguments = Arguments::One(payload);
        self.call_later(&caller, &Origin::PAGE, function, arguments)
    }

    /// The answer to a question of [`ask_for_page`](Self::ask_for_page), once the script gave it:
    /// JSON, or `None` when the script failed, which the log says more about.
    pub fn answer_for_page(
        &mut self,
        resource: ResourceId,
        name: &str,
        ticket: Ticket,
    ) -> Option<Option<Vec<u8>>> {
        let Ok(mut values) = self.calls.take(ticket)? else {
            return Some(None);
        };
        let caller = self.resource(resource).ok()?.caller;
        let declared = caller.page().ok()?.callback(name)?;
        let value = returned(&caller, &declared.returns, values.pop_front());
        Some(match value {
            Ok(value) => {
                let value = value.map_or(Value::Null, json);
                Some(value.to_string().into_bytes())
            }
            Err(error) => {
                let what = format!("what the ui callback `{name}` answered: {}", error.message);
                let vm = self.vm(resource)?;
                let error = vm.host_error(&HostError::new(error.kind, what));
                self.failed(resource, error);
                None
            }
        })
    }
}

/// An object with a value per field that has one.
fn object(signature: &Signature, values: Vec<Option<Scalar>>) -> Value {
    let names = signature.fields().iter().map(|field| field.name.clone());
    let values = names.zip(values);
    let values = values.filter_map(|(name, value)| Some((name, json(value?))));
    Value::Object(values.collect::<Map<_, _>>())
}

fn json(value: Scalar) -> Value {
    let float = |it: f64| Number::from_f64(it).map_or(Value::Null, Value::Number);
    let bits = |it: u64| match it <= MAX_EXACT {
        true => Value::from(it),
        false => Value::from(it.to_string()),
    };
    match value {
        Scalar::Boolean(value) => value.into(),
        Scalar::Int(value) if value.unsigned_abs() > MAX_EXACT => value.to_string().into(),
        Scalar::Int(value) => value.into(),
        Scalar::Float(value) => float(value),
        Scalar::Text(value) => value.into(),
        Scalar::Position(Vector3 { x, y, z }) => {
            let axes = [("x", x), ("y", y), ("z", z)];
            let axes = axes.map(|(name, it)| (name.to_owned(), float(it.into())));
            Value::Object(axes.into_iter().collect())
        }
        Scalar::Entity(id) => bits(id.0),
        Scalar::Player(id) => id.0.into(),
        Scalar::Texts(values) => values.into(),
        Scalar::Ints(values) => values.into_iter().map(|it| json(Scalar::Int(it))).collect(),
        Scalar::Entities(values) => values.into_iter().map(|it| bits(it.0)).collect(),
    }
}

/// The fields of what a page sent. `null` is a page that has nothing to say.
fn fields(body: &[u8]) -> std::result::Result<Vec<(String, Scalar)>, String> {
    let fields = match serde_json::from_slice(body).map_err(|error| error.to_string())? {
        Value::Object(fields) => fields,
        Value::Null => return Ok(Vec::new()),
        _ => return Err("expected an object with a value per field".to_owned()),
    };
    let fields = fields.into_iter().filter(|(_, value)| !value.is_null());
    let fields = fields.map(|(name, value)| match scalar(value) {
        Some(value) => Ok((name, value)),
        None => Err(format!(
            "{name}: expected a boolean, number, string, {{ x, y, z }} or list"
        )),
    });
    fields.collect()
}

impl Payload {
    /// What a page would write for the same fields.
    pub fn to_json(&self) -> Value {
        let fields = self.fields.iter();
        let fields = fields.map(|(name, value)| (name.to_string(), json(value.clone())));
        Value::Object(fields.collect())
    }
}

impl Scalar {
    /// The value of a script for one in JSON. `None` when no field can hold it.
    pub fn from_json(value: Value) -> Option<Self> {
        scalar(value)
    }
}

fn scalar(value: Value) -> Option<Scalar> {
    Some(match value {
        Value::Bool(value) => Scalar::Boolean(value),
        Value::Number(value) => number(&value)?,
        Value::String(value) => Scalar::Text(value),
        Value::Array(values) if values.iter().all(Value::is_string) => {
            let texts = values.into_iter().filter_map(|it| match it {
                Value::String(text) => Some(text),
                _ => None,
            });
            Scalar::Texts(texts.collect())
        }
        Value::Array(values) => {
            Scalar::Ints(values.iter().map(Value::as_i64).collect::<Option<_>>()?)
        }
        Value::Object(axes) if axes.len() == 3 => {
            #[expect(
                clippy::cast_possible_truncation,
                reason = "a position has 32 bits per axis"
            )]
            let axis = |name| Some(axes.get(name)?.as_f64()? as f32);
            Scalar::Position(Vector3 {
                x: axis("x")?,
                y: axis("y")?,
                z: axis("z")?,
            })
        }
        Value::Object(_) | Value::Null => return None,
    })
}

fn number(value: &Number) -> Option<Scalar> {
    match value.as_i64() {
        Some(value) => Some(Scalar::Int(value)),
        None => value.as_f64().map(Scalar::Float),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_page_and_a_script_mean_the_same_values() {
        let body = br#"{"at":{"x":1.5,"y":-2,"z":0},"count":3,"left":null,"open":true,
            "part":0.25,"title":"caf\u00e9","ids":[1,2],"names":["a"]}"#;
        let fields = fields(body).expect("an object");
        let at = Scalar::Position(Vector3 {
            x: 1.5,
            y: -2.0,
            z: 0.0,
        });
        let value = |name: &str| {
            let found = fields.iter().find(|(it, _)| it == name);
            found.map(|(_, value)| value.clone())
        };
        assert_eq!(value("at"), Some(at));
        assert_eq!(value("count"), Some(Scalar::Int(3)));
        assert_eq!(value("left"), None);
        assert_eq!(value("title"), Some(Scalar::Text("café".to_owned())));
        let back: Map<_, _> = fields.into_iter().map(|(n, v)| (n, json(v))).collect();
        let mut expected: Value = serde_json::from_slice(body).expect("JSON");
        expected.as_object_mut().expect("an object").remove("left");
        expected["at"] = serde_json::json!({ "x": 1.5, "y": -2.0, "z": 0.0 });
        assert_eq!(Value::Object(back), expected);
    }

    #[test]
    fn what_no_field_can_hold_is_refused() {
        for body in [
            "[1]",
            "3",
            "{\"a\":{}}",
            "{\"a\":[1.5]}",
            "{\"a\":[1,\"b\"]}",
            "{",
        ] {
            assert!(fields(body.as_bytes()).is_err(), "{body}");
        }
        assert_eq!(fields(b"null"), Ok(Vec::new()));
    }

    #[test]
    fn a_number_a_page_would_round_goes_as_text() {
        let large = (1_i64 << 53) + 1;
        assert_eq!(json(Scalar::Int(large)), Value::from(large.to_string()));
        assert_eq!(json(Scalar::Int(-large)), Value::from((-large).to_string()));
        assert_eq!(json(Scalar::Int(1 << 53)), Value::from(1_i64 << 53));
    }
}
