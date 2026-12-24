//! A host without Lua. Its resources implement `handlers` of `wit/api` in Rust, as a WebAssembly
//! guest would, and it records which of those functions it calls.

use std::collections::VecDeque;
use std::sync::Arc;

use sixm_resources::{Backend, Manifest, ResourceName, ResourcePackage, ResourceState};
use sixm_scripting::api::{ErrorKind, HostError, HostResult, Payload, PlayerId, Scalar};
use sixm_scripting::profiler::ProfiledSide;
use sixm_scripting::{ResourceProfile, ScriptBackend, TickReport};
use sixm_security::{CapabilitySet, Field, ResourceId};

use crate::{Journal, payload, phone};

/// What ends a call: a trap in WebAssembly, an error in Luau.
type Ran<T> = Result<T, String>;

/// The interface `handlers`. The names are those of the WIT.
trait Guest {
    fn on_start(&mut self, host: &mut Offers) -> Ran<()>;
    fn on_stop(&mut self) {}
    fn on_tick(&mut self, _delta_milliseconds: u32) {}
    fn on_event(&mut self, _handler: u32, _payload: &Payload) -> Ran<()> {
        Err("no handler".to_owned())
    }
    fn on_command(&mut self, _handler: u32, _ctx: &Payload) -> Ran<()> {
        Err("no handler".to_owned())
    }
    fn on_export(&mut self, _handler: u32, _args: &Payload) -> Ran<HostResult<Payload>> {
        Err("no handler".to_owned())
    }
    fn on_callback(&mut self, _handler: u32, _args: &Payload) -> Ran<HostResult<Payload>> {
        Err("no handler".to_owned())
    }
}

/// What a guest told the host when it started: names, and the numbers it knows them by.
#[derive(Default)]
struct Offers {
    events: Vec<(&'static str, u32)>,
    commands: Vec<(&'static str, u32)>,
    exports: Vec<(&'static str, u32)>,
    timeouts: Vec<u32>,
}

fn find(offers: &[(&str, u32)], name: &str) -> Option<u32> {
    let found = offers.iter().find(|offer| offer.0 == name);
    found.map(|offer| offer.1)
}

/// `chat` and `broken` only start, or not.
struct Simple(Journal, &'static str);

impl Guest for Simple {
    fn on_start(&mut self, _: &mut Offers) -> Ran<()> {
        self.0.write(format!("{} starts", self.1));
        match self.1 {
            "broken" => Err("oh no".to_owned()),
            _ => Ok(()),
        }
    }
}

struct Phone(Journal);

const FAILS: u32 = 1;
const WORKS: u32 = 2;

fn int(payload: &Payload, name: &str) -> i64 {
    match get(payload, name) {
        Some(Scalar::Int(value)) => *value,
        other => panic!("{name} is {other:?}"),
    }
}

fn get<'a>(payload: &'a Payload, name: &str) -> Option<&'a Scalar> {
    let found = payload.fields.iter().find(|field| &*field.0 == name);
    found.map(|field| &field.1)
}

/// The player a payload of the host is about.
fn source(payload: &Payload) -> String {
    match get(payload, "source") {
        Some(Scalar::Player(player)) => player.0.to_string(),
        _ => "nobody".to_owned(),
    }
}

impl Guest for Phone {
    fn on_start(&mut self, host: &mut Offers) -> Ran<()> {
        self.0.write("phone starts");
        host.events = vec![("phone:ring", FAILS), ("phone:ring", WORKS)];
        host.commands = vec![("dial", WORKS)];
        host.exports = vec![("add", WORKS), ("fail", FAILS)];
        host.timeouts = vec![WORKS];
        Ok(())
    }

    fn on_event(&mut self, handler: u32, payload: &Payload) -> Ran<()> {
        if handler == FAILS {
            self.0.write("the first fails");
            return Err("oh no".to_owned());
        }
        let (number, source) = (int(payload, "number"), source(payload));
        self.0.write(format!("{number} rings for {source}"));
        Ok(())
    }

    fn on_command(&mut self, _: u32, ctx: &Payload) -> Ran<()> {
        let Some(Scalar::Text(number)) = get(ctx, "number") else {
            return Err("no number".to_owned());
        };
        self.0.write(format!("{} dials {number}", source(ctx)));
        Ok(())
    }

    fn on_export(&mut self, handler: u32, args: &Payload) -> Ran<HostResult<Payload>> {
        if handler == FAILS {
            self.0.write("fails");
            return Err("oh no".to_owned());
        }
        let (a, b) = (int(args, "a"), int(args, "b"));
        self.0.write(format!("adds {a} and {b}"));
        Ok(Ok(payload(&[("result", a + b)])))
    }

    fn on_callback(&mut self, _: u32, _: &Payload) -> Ran<HostResult<Payload>> {
        self.0.write("it is time");
        Ok(Ok(Payload { fields: Vec::new() }))
    }
}

struct Running {
    id: ResourceId,
    package: Arc<ResourcePackage>,
    guest: Box<dyn Guest>,
    offers: Offers,
    exports: u64,
    errors: u64,
}

#[derive(Clone, Copy)]
enum Due {
    Event,
    Command,
    Callback,
}

pub struct RecordBackend {
    journal: Journal,
    running: Vec<Running>,
    due: VecDeque<(ResourceId, Due, u32, Payload)>,
    /// The functions of `handlers` it called, in order.
    calls: Vec<&'static str>,
    last: u32,
}

pub fn new(journal: &Journal) -> RecordBackend {
    RecordBackend {
        journal: journal.clone(),
        running: Vec::new(),
        due: VecDeque::new(),
        calls: Vec::new(),
        last: 0,
    }
}

fn refuse<T>(kind: ErrorKind, why: &str) -> HostResult<T> {
    Err(HostError::new(kind, why))
}

/// The arguments by the names of the manifest. Whether each value fits is the business of
/// `sixm-security`, and not tried again here.
fn named(fields: &[Field], args: Payload) -> HostResult<Payload> {
    let named = args.fields.into_iter().map(|(name, value)| {
        let position = name.parse::<usize>().ok().and_then(|it| it.checked_sub(1));
        let field = position.and_then(|it| fields.get(it));
        (
            field.map_or(name, |field| field.name.as_str().into()),
            value,
        )
    });
    let payload = Payload {
        fields: named.collect(),
    };
    let is_missing = |field: &&Field| !field.optional && get(&payload, &field.name).is_none();
    match fields.iter().find(is_missing) {
        Some(field) => refuse(ErrorKind::SchemaMismatch, &field.name),
        None => Ok(payload),
    }
}

fn with_source(payload: &Payload, source: Option<PlayerId>) -> Payload {
    let mut payload = payload.clone();
    let source = source.map(|it| ("source".into(), Scalar::Player(it)));
    payload.fields.extend(source);
    payload
}

impl RecordBackend {
    fn running(&mut self, id: ResourceId) -> HostResult<&mut Running> {
        let found = self.running.iter_mut().find(|it| it.id == id);
        found.ok_or_else(|| HostError::new(ErrorKind::NotStarted, "it is gone"))
    }
}

impl Backend for RecordBackend {
    fn check(&mut self, _: &ResourcePackage) -> Result<(), String> {
        Ok(())
    }

    fn start(
        &mut self,
        package: &Arc<ResourcePackage>,
        _: CapabilitySet,
    ) -> Result<ResourceId, String> {
        let journal = self.journal.clone();
        let mut guest: Box<dyn Guest> = match package.manifest.name.as_str() {
            "phone" => Box::new(Phone(journal)),
            "chat" => Box::new(Simple(journal, "chat")),
            "broken" => Box::new(Simple(journal, "broken")),
            other => return Err(format!("nobody wrote `{other}`")),
        };
        let mut offers = Offers::default();
        self.calls.push("on-start");
        guest.on_start(&mut offers)?;
        self.last += 1;
        let id = ResourceId(self.last);
        let nothing = || Payload { fields: Vec::new() };
        let timeouts = offers.timeouts.iter();
        let timeouts = timeouts.map(|handler| (id, Due::Callback, *handler, nothing()));
        self.due.extend(timeouts);
        self.running.push(Running {
            id,
            package: Arc::clone(package),
            guest,
            offers,
            exports: 0,
            errors: 0,
        });
        Ok(id)
    }

    fn stop(&mut self, id: ResourceId) {
        if let Ok(running) = self.running(id) {
            running.guest.on_stop();
            self.calls.push("on-stop");
        }
        self.running.retain(|it| it.id != id);
    }

    fn take_ended(&mut self) -> Vec<(ResourceId, String)> {
        Vec::new()
    }

    fn note(&mut self, _: &ResourceName, _: &ResourceState) {}
}

impl ScriptBackend for RecordBackend {
    fn tick(&mut self) -> TickReport {
        for running in &mut self.running {
            self.calls.push("on-tick");
            running.guest.on_tick(33);
        }
        let mut report = TickReport::default();
        for (id, due, handler, payload) in std::mem::take(&mut self.due) {
            let Ok(running) = self.running(id) else {
                continue;
            };
            let guest = &mut running.guest;
            let (name, ran) = match due {
                Due::Event => ("on-event", guest.on_event(handler, &payload)),
                Due::Command => ("on-command", guest.on_command(handler, &payload)),
                Due::Callback => {
                    let ran = guest.on_callback(handler, &payload);
                    ("on-callback", ran.map(|_| ()))
                }
            };
            running.errors += u64::from(ran.is_err());
            report.threads_resumed += 1;
            report.threads_killed += u32::from(ran.is_err());
            self.calls.push(name);
        }
        report
    }

    fn dispatch_event(
        &mut self,
        resource: ResourceId,
        event: &str,
        payload: &Payload,
        source: Option<PlayerId>,
    ) -> HostResult<()> {
        let handlers = self.running(resource)?.offers.events.iter();
        let handlers = handlers.filter(|offer| offer.0 == event);
        let due = handlers.map(|offer| {
            let payload = with_source(payload, source);
            (resource, Due::Event, offer.1, payload)
        });
        let due: Vec<_> = due.collect();
        self.due.extend(due);
        Ok(())
    }

    fn call_export(
        &mut self,
        resource: ResourceId,
        name: &str,
        args: Payload,
    ) -> HostResult<Payload> {
        let running = self.running(resource)?;
        let exports = &running.package.manifest.exports;
        let declared = exports.iter().find(|export| export.name == name);
        let handler = find(&running.offers.exports, name);
        let Some((declared, handler)) = declared.zip(handler) else {
            return refuse(ErrorKind::NotFound, name);
        };
        let args = named(&declared.param_fields().expect("fields"), args)?;
        let ran = running.guest.on_export(handler, &args);
        match &ran {
            Ok(_) => running.exports += 1,
            Err(_) => running.errors += 1,
        }
        self.calls.push("on-export");
        ran.unwrap_or_else(|why| refuse(ErrorKind::ExportFailed, &why))
    }

    fn run_command(&mut self, source: Option<PlayerId>, line: &str) -> HostResult<()> {
        let mut words = line.split_whitespace();
        let name = words.next().unwrap_or_default();
        let found = self.running.iter().find_map(|running| {
            let handler = find(&running.offers.commands, name)?;
            let commands = &running.package.manifest.commands;
            let declared = commands.iter().find(|command| command.name == name)?;
            Some((running.id, handler, declared.arg_fields().expect("fields")))
        });
        let Some((id, handler, fields)) = found else {
            return refuse(ErrorKind::NotFound, name);
        };
        let words = words.zip(1..);
        let words = words.map(|(word, place): (_, u32)| {
            (place.to_string().into(), Scalar::Text(word.to_owned()))
        });
        let fields_given = words.collect();
        let args = named(
            &fields,
            Payload {
                fields: fields_given,
            },
        );
        // Whoever types it is not a script, and gets the other kind.
        let wrong = |error: HostError| HostError::new(ErrorKind::InvalidArgument, error.message);
        let args = args.map_err(wrong)?;
        let ctx = with_source(&args, source);
        self.due.push_back((id, Due::Command, handler, ctx));
        Ok(())
    }

    fn snapshot(&self) -> Vec<ResourceProfile> {
        let rows = self.running.iter().map(|running| {
            let Manifest { name, .. } = &running.package.manifest;
            ResourceProfile {
                t: 0,
                side: ProfiledSide::Server,
                resource: name.to_string(),
                cpu_ms_per_tick: 0.0,
                memory_bytes: 0,
                memory_cap: 0,
                threads: 0,
                events_in: 0,
                events_out: 0,
                exports: running.exports,
                errors: running.errors,
                budget_exceeded: 0,
            }
        });
        rows.collect()
    }
}

crate::suite!(events exports commands callbacks);

/// The functions of `handlers`, in the order of the WIT.
fn entry_points() -> Vec<&'static str> {
    let wit = include_str!("../../../../../wit/api/handlers.wit");
    let lines = wit.lines().filter_map(|line| line.split_once(": func("));
    lines.map(|(name, _)| name.trim()).collect()
}

/// A function added to `handlers` fails this until [`Guest`] has it and a method of the trait leads
/// to it.
#[test]
fn each_function_of_a_guest_is_called_through_the_trait() {
    let mut host = new(&Journal::default());
    let phone = phone(&mut host);
    host.tick();
    let nothing = || payload(&[("number", 1)]);
    let fired = host.dispatch_event(phone, "phone:ring", &nothing(), None);
    fired.expect("it is fired");
    host.run_command(None, "dial 112").expect("there is one");
    host.tick();
    let sum = host.call_export(phone, "add", payload(&[("a", 1), ("b", 2)]));
    sum.expect("an answer");
    host.stop(phone);

    let mut called = std::mem::take(&mut host.calls);
    called.sort_unstable();
    called.dedup();
    let mut all = entry_points();
    assert_eq!(all.len(), 7, "{all:?}");
    all.sort_unstable();
    assert_eq!(called, all);
}
