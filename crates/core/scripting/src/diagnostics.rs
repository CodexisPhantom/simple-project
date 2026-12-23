//! What a script that failed looks like to the one who wrote it (scripting.md §7.4): the file and
//! the line inside the package, the calls that led there, and nothing of the machine it ran on.

use std::collections::{BTreeMap, VecDeque};
use std::sync::Arc;

use mlua::Lua;
use sixm_resources::ResourceName;

use crate::budget::Place;
use crate::error::{ErrorKind, ScriptError};
use crate::generated::types::ErrorKind as HostKind;

/// Errors kept of one resource.
const MAX_ERRORS: usize = 16;

/// Between the message of an error and its trace.
const TRACE: &str = "\nstack traceback:\n";

/// The name of the chunk of a file. Luau writes what follows the `@` in front of a line.
pub(crate) fn chunk_name(resource: &ResourceName, file: &str) -> String {
    format!("@{resource}/{file}")
}

fn in_package<'a>(resource: &ResourceName, chunk: &'a str) -> &'a str {
    let file = chunk.strip_prefix(resource.as_str());
    file.and_then(|it| it.strip_prefix('/')).unwrap_or(chunk)
}

/// Where a coroutine comes from. Its own stack does not say.
#[derive(Clone, Debug)]
pub(crate) struct Origin {
    /// What runs in it, for a function without a name.
    body: &'static str,
    /// The line of the trace that says who made it.
    made_at: Option<Arc<str>>,
}

impl Origin {
    pub(crate) const CHUNK: Self = Self::of("main chunk");
    pub(crate) const EXPORT: Self = Self::of("function 'export body'");
    pub(crate) const EVENT: Self = Self::of("function 'event handler'");
    pub(crate) const COMMAND: Self = Self::of("function 'command handler'");
    pub(crate) const PAGE: Self = Self::of("function 'ui callback'");
    pub(crate) const TEST: Self = Self::of("function 'test'");

    const fn of(body: &'static str) -> Self {
        Self {
            body,
            made_at: None,
        }
    }

    /// Of a coroutine that a script of `resource` makes now, in one that came from `maker`.
    pub(crate) fn made(
        body: &'static str,
        lua: &Lua,
        resource: &ResourceName,
        maker: &Self,
    ) -> Self {
        let made_at = innermost(lua, resource, maker).map(Arc::from);
        Self { body, made_at }
    }
}

/// The line of the trace for the script that called the host.
fn innermost(lua: &Lua, resource: &ResourceName, origin: &Origin) -> Option<String> {
    for level in 0.. {
        let found = lua.inspect_stack(level, |debug| {
            let source = debug.source();
            let chunk = source.source.as_deref()?.strip_prefix('@')?;
            let file = in_package(resource, chunk);
            let what = match (debug.names().name, source.line_defined) {
                (Some(name), _) => format!("function '{name}'"),
                (None, _) if lua.inspect_stack(level + 1, |_| ()).is_none() => {
                    origin.body.to_owned()
                }
                (None, line) => format!("function <{file}:{}>", line.unwrap_or(0)),
            };
            Some(format!("{file}:{}  in {what}", debug.current_line()?))
        });
        if let Some(line) = found? {
            return Some(line);
        }
    }
    None
}

/// Rewrites a traceback of Lua: the lines of scripts only, each with its file inside the package.
fn rewrite(trace: &str, resource: &ResourceName, origin: &Origin) -> String {
    let mut out = String::with_capacity(trace.len());
    let mut calls = trace.lines().map(str::trim).peekable();
    while let Some(call) = calls.next() {
        // Those of Lua and of the host have names in brackets.
        if call.starts_with('[') || call == TRACE.trim() {
            continue;
        }
        match call.split_once(": in ") {
            Some((place, what)) => {
                let anonymous = what.strip_prefix("function <");
                let what = match anonymous {
                    Some(_) if calls.peek().is_none() => origin.body.to_owned(),
                    Some(defined) => format!("function <{}", in_package(resource, defined)),
                    None => what.to_owned(),
                };
                out.push_str(&format!("{}  in {what}\n", in_package(resource, place)));
            }
            None => out.extend([call, "\n"]),
        }
    }
    if !out.is_empty()
        && let Some(made_at) = &origin.made_at
    {
        out.push_str(made_at);
    }
    out.truncate(out.trim_end().len());
    out
}

/// Takes the text of an error apart: `<resource>/<file>:<line>: <message>`, then the trace.
pub(crate) fn read(error: &mlua::Error) -> (Place, String) {
    let text = match error {
        mlua::Error::RuntimeError(text) => text.clone(),
        mlua::Error::SyntaxError { message, .. } => message.clone(),
        mlua::Error::CallbackError { traceback, cause } => {
            let cause = cause.to_string();
            format!(
                "{}\n{traceback}",
                cause.trim_start_matches("runtime error: ")
            )
        }
        other => other.to_string(),
    };
    let (text, trace) = text.split_once(TRACE).unwrap_or((&text, ""));
    let (chunk, line, message) = position(text).unwrap_or_else(|| {
        // The host raised it: the first line of a script in the trace is the one that called.
        let calls = trace.lines().map(str::trim_start);
        let mut calls = calls.filter(|call| !call.starts_with('['));
        let (chunk, line, _) = calls.find_map(position).unwrap_or_default();
        (chunk, line, text)
    });
    let place = Place {
        chunk: chunk.to_owned(),
        line,
        trace: trace.to_owned(),
    };
    (place, message.to_owned())
}

/// `<chunk>:<line>: <rest>`.
fn position(text: &str) -> Option<(&str, u32, &str)> {
    let (chunk, rest) = text.split_once(':')?;
    let (line, rest) = rest.split_once(": ")?;
    Some((chunk, line.parse().ok()?, rest))
}

/// The rule behind an error that the host raised, or that a script did.
pub(crate) fn kind_of(message: &str) -> ErrorKind {
    let kind = message.split_once(": ").map(|(kind, _)| kind);
    match kind {
        Some(it) if it == HostKind::CapabilityDenied.as_str() => ErrorKind::CapabilityDenied,
        Some(it) if it == HostKind::SchemaMismatch.as_str() => ErrorKind::Schema,
        _ => ErrorKind::Runtime,
    }
}

impl ScriptError {
    /// Fills in the place: the file inside the package, the line, and the calls.
    pub(crate) fn at(mut self, place: &Place, origin: &Origin) -> Self {
        self.file = in_package(&self.resource, &place.chunk).into();
        self.line = place.line;
        self.trace = rewrite(&place.trace, &self.resource, origin);
        self
    }

    /// One line for a console: the resource, the rule it broke, the place and the message.
    pub fn headline(&self) -> String {
        let Self {
            resource,
            file,
            line,
            message,
            ..
        } = self;
        let kind = match self.kind {
            ErrorKind::Runtime => "error",
            ErrorKind::Budget => "budget error",
            ErrorKind::MemoryLimit => "memory error",
            ErrorKind::Sandbox => "sandbox error",
            ErrorKind::CapabilityDenied => "capability error",
            ErrorKind::Schema => "schema error",
        };
        if file.is_empty() {
            return format!("[{resource}] {kind}: {message}");
        }
        format!("[{resource}] {kind}: {file}:{line}: {message}")
    }

    /// The headline, and below it the calls that led there.
    pub fn report(&self) -> String {
        let mut report = self.headline();
        for call in self.trace.lines() {
            report.push_str("\n  ");
            report.push_str(call);
        }
        report
    }
}

/// The latest errors of each resource, also of one that has stopped.
#[derive(Default)]
pub(crate) struct ErrorLog {
    of: BTreeMap<ResourceName, VecDeque<(u64, ScriptError)>>,
    noted: u64,
}

impl ErrorLog {
    pub(crate) fn note(&mut self, error: ScriptError) {
        self.noted += 1;
        let errors = self.of.entry(error.resource.clone()).or_default();
        if errors.len() == MAX_ERRORS {
            errors.pop_front();
        }
        errors.push_back((self.noted, error));
    }

    /// Those of all resources, oldest first.
    pub(crate) fn all(&self) -> Vec<&ScriptError> {
        let mut all: Vec<_> = self.of.values().flatten().collect();
        all.sort_by_key(|(number, _)| *number);
        all.into_iter().map(|(_, error)| error).collect()
    }
}

#[cfg(test)]
mod tests {
    use sixm_security::capability::Side;

    use super::*;

    fn named(resource: &str, message: &str) -> ScriptError {
        ScriptError {
            resource: ResourceName::parse(resource).expect("name"),
            side: Side::Client,
            file: "client/main.lua".into(),
            line: 3,
            kind: ErrorKind::Runtime,
            message: message.to_owned(),
            trace: String::new(),
        }
    }

    #[test]
    fn the_log_keeps_sixteen_of_each_resource_in_order() {
        let mut log = ErrorLog::default();
        log.note(named("quiet", "first"));
        for number in 0..20 {
            log.note(named("noisy", &number.to_string()));
        }
        log.note(named("quiet", "last"));
        let messages = log.all().into_iter().map(|it| it.message.as_str());
        let messages: Vec<_> = messages.collect();
        assert_eq!(messages.len(), 18);
        assert_eq!((messages[0], messages[17]), ("first", "last"));
        assert_eq!((messages[1], messages[16]), ("4", "19"));
    }

    #[test]
    fn a_trace_has_the_lines_of_scripts_only() {
        let resource = ResourceName::parse("phone").expect("name");
        let trace = "stack traceback:\n\t[C]: in function 'error'\n\tphone/a.lua:7: in function 'x'\
            \n\t[sixm]:10: in function <[sixm]:8>\n\tphone/a.lua:9: in function <phone/a.lua:8>\
            \n\t...\t(skipping 4 levels)\n\tphone/a.lua:12: in function <phone/a.lua:11>";
        let expected = "a.lua:7  in function 'x'\na.lua:9  in function <a.lua:8>\n\
            ...\t(skipping 4 levels)\na.lua:12  in function 'event handler'";
        assert_eq!(rewrite(trace, &resource, &Origin::EVENT), expected);
        assert_eq!(rewrite("", &resource, &Origin::CHUNK), "");
    }
}
