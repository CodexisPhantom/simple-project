//! Commands of the console and the chat (scripting.md §10.3): who has which, and what a typed line
//! means. A handler is a thread that starts in this tick, like that of an event.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};
use std::time::Duration;

use mlua::Value;
use sixm_common::logging::Throttle;
use sixm_resources::ResourceName;
use sixm_resources::manifest::CommandDecl;
use sixm_security::{ElementType, Field, FieldType, ResourceId};

use crate::scheduler::Arguments;
use crate::call::{Caller, HostResult, too_much};
use crate::convert::IntoScript;
use crate::diagnostics::Origin;
use crate::error::{Error, Result};
use crate::export::undeclared;
use crate::generated::api::{Commands, Players};
use crate::generated::types::{
    CommandId, ErrorKind, HandlerId, HostError, Payload, PlayerId, Scalar, Vector3,
};
use crate::running::Running;
use crate::scheduler::Scheduler;
use crate::typed::Signature;

/// Bytes of a line. A longer one is not read.
const MAX_LINE: usize = 1024;

/// Suggestions one command may have, and the bytes of each.
const MAX_SUGGESTIONS: usize = 64;
const MAX_SUGGESTION: usize = 64;

/// A command of the manifest.
#[derive(Debug)]
pub(crate) struct Command {
    name: String,
    args: Signature,
    is_restricted: bool,
}

impl Command {
    pub(crate) fn declare(declared: &CommandDecl) -> Result<Self> {
        let args = Signature::declare(declared.arg_fields()?);
        let args = args.map_err(|why| Error::Declaration {
            of: format!("command `{}`", declared.name),
            why,
        })?;
        Ok(Self {
            name: declared.name.clone(),
            args,
            is_restricted: declared.restricted,
        })
    }

    /// `phone <sub: dial|hangup> [number: u32]`.
    fn usage(&self) -> String {
        let args = self.args.fields().iter().map(|field| {
            let ty = match &field.ty {
                FieldType::Enum(words) => words.join("|"),
                FieldType::List(element) => format!("{}...", element_name(element)),
                ty => ty.name().to_owned(),
            };
            match field.optional {
                true => format!(" [{}: {ty}]", field.name),
                false => format!(" <{}: {ty}>", field.name),
            }
        });
        std::iter::once(self.name.clone()).chain(args).collect()
    }
}

fn element_name(element: &ElementType) -> &'static str {
    match element {
        ElementType::Int(_) => "number",
        ElementType::Text(_) => "string",
        ElementType::Entity => "entity",
    }
}

/// A command a console can offer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CommandInfo {
    /// What is typed.
    pub name: String,
    /// The resource that has it.
    pub resource: ResourceName,
    /// The name with its arguments and their types.
    pub usage: String,
    /// Whether not everybody may run it.
    pub is_restricted: bool,
    /// What the resource says may follow.
    pub suggestions: Vec<String>,
}

struct Registered {
    resource: ResourceId,
    handler: HandlerId,
    suggestions: Vec<String>,
}

pub(crate) struct LocalCommands {
    running: Weak<Running>,
    scheduler: Arc<Scheduler>,
    /// Knows what a player may do.
    players: Arc<dyn Players>,
    commands: Mutex<BTreeMap<String, Registered>>,
    /// Lines of players that may not run the command, since the last time somebody asked.
    refused: AtomicU32,
    refused_log: Throttle,
}

impl LocalCommands {
    pub(crate) fn new(
        running: &Arc<Running>,
        scheduler: Arc<Scheduler>,
        players: Arc<dyn Players>,
    ) -> Self {
        Self {
            running: Arc::downgrade(running),
            scheduler,
            players,
            commands: Mutex::default(),
            refused: AtomicU32::new(0),
            refused_log: Throttle::new(Duration::from_secs(1)),
        }
    }

    fn commands(&self) -> MutexGuard<'_, BTreeMap<String, Registered>> {
        self.commands.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// How many lines of players were refused since the last time.
    pub(crate) fn take_refused(&self) -> u32 {
        self.refused.swap(0, Ordering::Relaxed)
    }

    /// Drops the commands of a resource.
    pub(crate) fn forget(&self, resource: ResourceId) {
        self.commands().retain(|_, it| it.resource != resource);
    }

    pub(crate) fn all(&self) -> Vec<CommandInfo> {
        let Some(running) = self.running.upgrade() else {
            return Vec::new();
        };
        let commands = self.commands();
        let infos = commands.iter().filter_map(|(name, it)| {
            let caller = running.get(it.resource)?.caller;
            let command = caller.command(name)?;
            Some(CommandInfo {
                name: name.clone(),
                resource: caller.resource().clone(),
                usage: command.usage(),
                is_restricted: command.is_restricted,
                suggestions: it.suggestions.clone(),
            })
        });
        infos.collect()
    }

    /// Runs a line as if `source` typed it, `None` for the console. `by` is the script that asks.
    pub(crate) fn run(
        &self,
        by: Option<&Caller>,
        source: Option<PlayerId>,
        line: &str,
    ) -> HostResult<()> {
        let refuse = |kind, why| Err(HostError::new(kind, why));
        if line.len() > MAX_LINE {
            let why = format!("the line is longer than {MAX_LINE} bytes");
            return refuse(ErrorKind::InvalidArgument, why);
        }
        let line = line.trim();
        let (name, rest) = line.split_once(char::is_whitespace).unwrap_or((line, ""));
        let found = self
            .commands()
            .get(name)
            .map(|it| (it.resource, it.handler));
        let running = self.running.upgrade();
        let found = found.and_then(|(id, handler)| Some((running?.get(id)?.caller, handler)));
        let Some((to, handler)) = found else {
            return refuse(ErrorKind::NotFound, format!("there is no command `{name}`"));
        };
        let Some(command) = to.command(name) else {
            return refuse(ErrorKind::NotFound, format!("there is no command `{name}`"));
        };
        if command.is_restricted {
            let grant = format!("command.{name}");
            // Otherwise a resource without grants could kick through one that has them.
            if let Some(by) = by.filter(|by| !by.capabilities().grants_command(name)) {
                return Err(by.denied(&grant));
            }
            if let Some(player) = source {
                let allowed = self.players.is_player_ace_allowed(&to, player, &grant);
                if !allowed.unwrap_or(false) {
                    self.refused.fetch_add(1, Ordering::Relaxed);
                    if self.refused_log.allow() {
                        tracing::warn!(session = player.0, ace = grant, "command refused");
                    }
                    let why = format!("player {} may not run `{name}`", player.0);
                    return refuse(ErrorKind::CapabilityDenied, why);
                }
            }
        }
        let args = read(command.args.fields(), rest).and_then(|args| {
            let args = args.into_iter().map(|(name, value)| (name.into(), value));
            let args: Vec<_> = args.collect();
            let checked = command.args.check(&args)?;
            let names = command.args.names().iter().cloned();
            let named = names.zip(checked);
            let fields = named.filter_map(|(name, value)| Some((name, value?)));
            Ok(Payload {
                fields: fields.collect(),
            })
        });
        let args = args.map_err(|why| {
            let why = format!("{why}; usage: {}", command.usage());
            HostError::new(ErrorKind::InvalidArgument, why)
        })?;
        self.queue(&to, handler, source, args, line)
    }

    fn queue(
        &self,
        to: &Caller,
        handler: HandlerId,
        source: Option<PlayerId>,
        args: Payload,
        line: &str,
    ) -> HostResult<()> {
        let make = || {
            let handlers = to.handlers();
            let (Some(lua), Some(function)) = (handlers.lua(), handlers.get(handler)?) else {
                return Ok(Vec::new());
            };
            let source = source.map_or(Ok(Value::Nil), |player| player.into_script(&lua))?;
            let args = args.into_script(&lua)?;
            let line = Value::String(lua.create_string(line)?);
            let arguments = Arguments::Three([source, args, line]);
            Ok(vec![(function, arguments)])
        };
        let runs = make().map_err(too_much)?;
        let most = to.max_pending();
        let added = self
            .scheduler
            .add_handlers(to.id(), &Origin::COMMAND, runs, most);
        added.map(|_| ())
    }
}

impl Caller {
    fn command(&self, name: &str) -> Option<&Command> {
        let mut commands = self.declared().commands.iter();
        commands.find(|command| command.name == name)
    }
}

impl Commands for LocalCommands {
    fn register(&self, caller: &Caller, name: &str, handler: HandlerId) -> HostResult<CommandId> {
        let refusal = || {
            let Some(command) = caller.command(name) else {
                let declared = caller.declared().commands.iter();
                let declared = declared.map(|command| command.name.as_str());
                return Some(undeclared(caller, "command", name, declared));
            };
            let is_granted = caller.capabilities().grants_command(name);
            if command.is_restricted && !is_granted {
                return Some(caller.denied(&format!("command.{name}")));
            }
            let taken = self.commands().get(name).map(|it| it.resource);
            taken.filter(|id| *id != caller.id()).map(|_| {
                let why = format!("another resource has the command `{name}`");
                HostError::new(ErrorKind::InvalidArgument, why)
            })
        };
        if let Some(refusal) = refusal() {
            caller.release(handler);
            return Err(refusal);
        }
        let registered = Registered {
            resource: caller.id(),
            handler,
            suggestions: Vec::new(),
        };
        let before = self.commands().insert(name.to_owned(), registered);
        if let Some(before) = before.filter(|before| before.handler != handler) {
            caller.release(before.handler);
        }
        Ok(CommandId(handler.0))
    }

    fn execute(&self, caller: &Caller, source: Option<PlayerId>, line: &str) -> HostResult<()> {
        self.run(Some(caller), source, line)
    }

    fn suggest(&self, caller: &Caller, name: &str, values: &[String]) -> HostResult<()> {
        let is_long = values.iter().any(|value| value.len() > MAX_SUGGESTION);
        if values.len() > MAX_SUGGESTIONS || is_long {
            let why = format!(
                "a command has at most {MAX_SUGGESTIONS} suggestions of {MAX_SUGGESTION} bytes"
            );
            return Err(HostError::new(ErrorKind::InvalidArgument, why));
        }
        let mut commands = self.commands();
        let own = commands.get_mut(name);
        let Some(own) = own.filter(|it| it.resource == caller.id()) else {
            let why = format!("`{}` registered no command `{name}`", caller.resource());
            return Err(HostError::new(ErrorKind::NotFound, why));
        };
        own.suggestions = values.to_vec();
        Ok(())
    }
}

/// Reads what follows the name of a command: a word per argument, or several in quotes. A position
/// takes three, a list the rest, and a string at the end the rest of the line as it is.
fn read(fields: &[Field], line: &str) -> std::result::Result<Vec<(String, Scalar)>, String> {
    let mut words = Words(line);
    let mut args = Vec::new();
    for (index, field) in fields.iter().enumerate() {
        let is_last = index + 1 == fields.len();
        if words.0.trim().is_empty() {
            // A missing one is for the check, which knows whether it is optional.
            break;
        }
        let value = match &field.ty {
            FieldType::Text(_) if is_last => Scalar::Text(words.rest()?),
            FieldType::Vector3 => {
                let mut axis = || float::<f32>(&field.name, words.next()?.as_deref());
                let (x, y, z) = (axis()?, axis()?, axis()?);
                Scalar::Position(Vector3 { x, y, z })
            }
            FieldType::List(element) => {
                let mut texts = Vec::new();
                while let Some(word) = words.next()? {
                    texts.push(word);
                }
                match element {
                    ElementType::Text(_) => Scalar::Texts(texts),
                    ElementType::Int(_) | ElementType::Entity => {
                        let numbers = texts.iter().map(|text| whole(&field.name, text));
                        Scalar::Ints(numbers.collect::<std::result::Result<_, _>>()?)
                    }
                }
            }
            ty => one(&field.name, ty, words.next()?.unwrap_or_default())?,
        };
        args.push((field.name.clone(), value));
    }
    match words.next()? {
        Some(word) => Err(format!("`{word}` is one argument too many")),
        None => Ok(args),
    }
}

fn one(name: &str, ty: &FieldType, word: String) -> std::result::Result<Scalar, String> {
    Ok(match ty {
        FieldType::Bool => match word.as_str() {
            "true" => Scalar::Boolean(true),
            "false" => Scalar::Boolean(false),
            _ => return Err(format!("{name}: expected true or false, got `{word}`")),
        },
        FieldType::Float(_) => Scalar::Float(float(name, Some(&word))?),
        FieldType::Int(_) | FieldType::Player | FieldType::Entity => {
            Scalar::Int(whole(name, &word)?)
        }
        _ => Scalar::Text(word),
    })
}

fn whole(name: &str, word: &str) -> std::result::Result<i64, String> {
    let number = word.parse();
    number.map_err(|_| format!("{name}: expected a whole number, got `{word}`"))
}

fn float<T: std::str::FromStr>(name: &str, word: Option<&str>) -> std::result::Result<T, String> {
    let word = word.unwrap_or_default();
    let number = word.parse();
    number.map_err(|_| format!("{name}: expected a number, got `{word}`"))
}

/// What is left of a line.
struct Words<'a>(&'a str);

impl Words<'_> {
    fn next(&mut self) -> std::result::Result<Option<String>, String> {
        self.0 = self.0.trim_start();
        if self.0.is_empty() {
            return Ok(None);
        }
        if let Some(quoted) = self.0.strip_prefix('"') {
            let (word, rest) = quoted.split_once('"').ok_or("a quote is not closed")?;
            self.0 = rest;
            return Ok(Some(word.to_owned()));
        }
        let end = self.0.find(char::is_whitespace).unwrap_or(self.0.len());
        let (word, rest) = self.0.split_at(end);
        self.0 = rest;
        Ok(Some(word.to_owned()))
    }

    /// Everything up to the end. Quotes around all of it go, and others are part of it.
    fn rest(&mut self) -> std::result::Result<String, String> {
        let rest = std::mem::take(&mut self.0).trim();
        let inner = rest.strip_prefix('"').and_then(|it| it.strip_suffix('"'));
        let inner = inner.filter(|it| !it.contains('"'));
        Ok(inner.unwrap_or(rest).to_owned())
    }
}
