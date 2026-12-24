//! Where a script failed, as its author reads it (scripting.md §7.4).

mod common;

use std::sync::Arc;
use std::time::Duration;

use common::{Lines, declaring, manifest};
use sixm_scripting::api::*;
use sixm_scripting::{Config, Error, ErrorKind, LuaHost, Script};
use sixm_security::{CapabilitySet, ResourceId};
use sixm_telemetry::SystemClock;

struct World;
impl Convars for World {}
impl Entities for World {}
impl Kvp for World {}
impl Players for World {}
impl ServerEntities for World {}
impl Ui for World {}

/// A server and a client, each with its folder.
fn both() -> [(LuaHost, &'static str); 2] {
    let config = Config {
        cpu_deadline_server: Duration::from_secs(20),
        cpu_deadline_client: Duration::from_secs(20),
        slice_server: Duration::from_secs(20),
        slice_client: Duration::from_secs(20),
        ..Config::default()
    };
    let clock = Arc::new(SystemClock);
    [
        (
            LuaHost::server(config.clone(), clock.clone(), Arc::new(World)),
            "server/main.lua",
        ),
        (
            LuaHost::client(config, clock, Arc::new(World)),
            "client/main.lua",
        ),
    ]
}

fn start(host: &mut LuaHost, file: &str, source: &str) -> Result<ResourceId, Error> {
    let side = file.split('/').next().expect("a folder");
    let export = format!("[[exports]]\nname = \"ring\"\nside = \"{side}\"\n");
    let manifest = declaring("phone", &export);
    let script = Script { file, source };
    host.start(&manifest, CapabilitySet::default(), &[script])
}

/// `lines` of a script, each at its number, and nothing on the others.
fn at_lines(lines: &[(usize, &str)]) -> String {
    let last = lines.iter().map(|(number, _)| *number).max().unwrap_or(0);
    let line = |number| {
        let found = lines.iter().find(|(at, _)| *at == number);
        found.map_or("", |(_, text)| *text)
    };
    let text: Vec<_> = (1..=last).map(line).collect();
    text.join("\n")
}

#[test]
fn an_error_shows_its_line_and_the_calls_up_to_the_thread() {
    let source = at_lines(&[
        (12, "CreateThread(function()"),
        (30, "    Wait(0)"),
        (40, "    local function loadContacts(phone)"),
        (42, "        return phone.contacts.count"),
        (43, "    end"),
        (57, "    local count = loadContacts({}) + 1"),
        (58, "end)"),
    ]);
    for (mut host, file) in both() {
        let lines = Lines::default();
        tracing::subscriber::with_default(lines.clone(), || {
            start(&mut host, file, &source).expect("it starts");
            // The thread waits once, and a tick later it goes on.
            for _ in 0..5 {
                host.tick();
            }
        });
        let expected = format!(
            "[phone] error: {file}:42: attempt to index nil with 'count'\n  \
             {file}:42  in function 'loadContacts'\n  \
             {file}:57  in function 'CreateThread body'\n  \
             {file}:12  in main chunk"
        );
        let errors = host.take_errors();
        assert_eq!(errors.len(), 1);
        let error = &errors[0];
        assert_eq!((&*error.file, error.line), (file, 42));
        assert_eq!((error.side, error.kind), (host.side(), ErrorKind::Runtime));
        assert_eq!(error.report(), expected);
        assert_eq!(
            Some(&*error.headline()),
            expected.lines().next(),
            "one line for a console"
        );
        assert_eq!(lines.taken(), [format!("ERROR {expected}")]);
    }
}

#[test]
fn a_trace_says_what_ran() {
    let source = "\
AddEventHandler('it:happened', function() error('in an event') end)
local function late() error('in a timeout') end
local function plan() SetTimeout(0, late) return 1 end
SetTimeout(0, function() local _ = plan() end)
exports('ring', function() error('in an export') end)
CreateThread(function()
    CreateThread(function() error('in a thread') end)
    TriggerEvent('it:happened', {})
    exports.phone:ring()
end)";
    for (mut host, file) in both() {
        start(&mut host, file, source).expect("it starts");
        for _ in 0..200 {
            host.tick();
            std::thread::sleep(Duration::from_millis(1));
            if host.errors().len() == 5 {
                break;
            }
        }
        let errors = host.take_errors();
        let trace = |message: &str| {
            let found = errors.iter().find(|it| it.message == message);
            let trace = &found
                .unwrap_or_else(|| panic!("{message}: {errors:#?}"))
                .trace;
            trace.replace(file, "main.lua")
        };
        assert_eq!(
            trace("in an event"),
            "main.lua:1  in function 'event handler'"
        );
        assert_eq!(
            trace("in a timeout"),
            "main.lua:2  in function 'late'\nmain.lua:3  in function 'plan'"
        );
        assert_eq!(
            trace("in an export"),
            "main.lua:5  in function 'export body'"
        );
        assert_eq!(
            trace("in a thread"),
            "main.lua:7  in function 'CreateThread body'\n\
             main.lua:7  in function 'CreateThread body'"
        );
        // The caller of the export learns whose error it was, and has a trace of its own.
        let calls: Vec<_> = errors.iter().filter(|it| it.line == 9).collect();
        assert_eq!(calls.len(), 1, "{errors:#?}");
        assert!(calls[0].trace.ends_with(":6  in main chunk"));
    }
}

#[test]
fn a_file_that_cannot_be_read_says_where_and_nothing_runs() {
    let source = "print('it runs')\nlocal answer =\n";
    for (mut host, file) in both() {
        let lines = Lines::default();
        let started =
            tracing::subscriber::with_default(lines.clone(), || start(&mut host, file, source));
        let Err(Error::Script(error)) = started else {
            panic!("{started:?}");
        };
        assert_eq!((&*error.file, error.line), (file, 3));
        let expected = format!("[phone] error: {file}:3: Expected identifier when parsing");
        assert!(error.report().starts_with(&expected), "{}", error.report());
        assert_eq!(error.trace, "");
        assert_eq!(lines.taken(), [format!("ERROR {}", error.report())]);
        assert_eq!(host.errors(), [&*error], "the overlay shows it too");
    }
}

#[test]
fn errors_of_a_resource_do_not_push_out_those_of_another() {
    let [(mut host, _), _] = both();
    let quiet = Script {
        file: "main.lua",
        source: "error('once')",
    };
    let started = host.start(&manifest("quiet"), CapabilitySet::default(), &[quiet]);
    assert!(started.is_err());
    let source = "for i = 1, 40 do CreateThread(function() error('again ' .. i) end) end";
    start(&mut host, "server/main.lua", source).expect("it starts");
    host.tick();
    host.tick();
    let errors = host.errors();
    let messages: Vec<_> = errors.iter().map(|it| it.message.as_str()).collect();
    assert_eq!(messages.len(), 17);
    assert_eq!((messages[0], messages[16]), ("once", "again 40"));
}

/// What all states hold together is said once, and nothing is refused (scripting.md §4.3).
#[test]
fn more_memory_than_planned_is_told_once_and_the_resources_start() {
    let config = Config {
        planned_memory_server: 1 << 20,
        ..Config::default()
    };
    let mut host = LuaHost::server(config, Arc::new(SystemClock), Arc::new(World));
    let lines = Lines::default();
    tracing::subscriber::with_default(lines.clone(), || {
        for name in ["one", "two", "three", "four"] {
            host.start(&manifest(name), CapabilitySet::default(), &[])
                .expect("it starts");
        }
    });
    let told: Vec<_> = lines.taken();
    let told: Vec<_> = told.iter().filter(|line| line.contains("MiB")).collect();
    assert_eq!(told.len(), 1, "{told:?}");
    assert!(
        told[0].contains("more than the 1 MiB that are planned for"),
        "{told:?}"
    );
}
