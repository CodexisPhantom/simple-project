//! Running the tests: each file in a side of its own, one test after the other.

use std::io::Write;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use sixm_proto::ControlMessage;
use sixm_resources::{Backend, ResourcePackage, ResourceState};
use sixm_scripting::api::Scalar;
use sixm_scripting::test::{Answer, Mock, Said, Spec};
use sixm_scripting::{Config, LuaHost, Received, Script, Violation};
use sixm_security::ResourceId;
use sixm_security::capability::Side;
use sixm_telemetry::{Clock, MonotonicUs};

use crate::client::Client;
use crate::clock::SkippingClock;
use crate::files::{self, SpecFile};
use crate::report::{Failure, Report};
use crate::server::{PLAYER, Server};
use crate::{Error, Summary};

/// How long a test may take, in its own time.
const PATIENCE_SECS: i64 = 60;

/// What a script may use in a test. Memory is as in a real one. The time only has to end a loop that
/// never does: a busy machine is no reason for a test to fail.
pub fn budget() -> Config {
    let most = Duration::from_secs(1);
    Config {
        cpu_deadline_server: most,
        cpu_deadline_client: most,
        slice_server: most,
        slice_client: most,
        dev_mode: true,
        ..Config::default()
    }
}

/// One side, without the other.
pub trait World {
    const TICKS_PER_SECOND: i64;

    fn host(&mut self) -> &mut LuaHost;

    /// One tick of a server, or one frame of a client.
    fn tick(&mut self);

    /// Gives a convar a value, as the operator of a server does with `set` and `setr`.
    fn set_convar(&mut self, name: &str, value: &str) -> Result<(), String>;

    /// Has the page of a resource call it. Returns the number of the reply, or why there is none.
    /// `None` on a side without pages.
    fn ask_for_page(&mut self, resource: &str, mock: &Mock) -> Option<Result<u32, String>>;

    /// What the page got for that number, once.
    fn reply_of_page(&mut self, _number: u32) -> Option<Answer> {
        None
    }
}

/// A `MockEvent` without an answer yet.
enum Waiting {
    /// Its handlers run in the next tick, and it is over after that.
    Tick(Answer),
    /// For the reply with this number.
    Page(u32),
}

/// Runs the tests of the resource in `root`, and writes the report to `out`. That a test fails is no
/// error.
pub fn run(root: &Path, out: &mut dyn Write) -> Result<Summary, Error> {
    let packages = files::packages(root)?;
    let specs = files::specs(root)?;
    let mut report = Report::new(out).map_err(Error::Report)?;
    let mut checks = 0;
    for file in &specs {
        let clock = Arc::new(SkippingClock::default());
        checks += match file.side {
            Side::Server => match Server::new(&clock) {
                Ok(server) => run_file(server, &clock, &packages, file, &mut report),
                Err(why) => unread(&mut report, file, &[Failure::new(why)]),
            },
            Side::Client => {
                let client = Client::new(&clock);
                run_file(client, &clock, &packages, file, &mut report)
            }
        }
        .map_err(Error::Report)?;
    }
    report.end(checks).map_err(Error::Report)
}

/// Notes that nothing of a file ran.
fn unread(report: &mut Report<'_>, file: &SpecFile, failures: &[Failure]) -> std::io::Result<u32> {
    report.test(&file.path, "it can be read", failures.first())?;
    Ok(0)
}

/// Runs the tests of one file, and returns how many times they compared something.
fn run_file<W: World>(
    world: W,
    clock: &SkippingClock,
    packages: &[Arc<ResourcePackage>],
    file: &SpecFile,
    report: &mut Report<'_>,
) -> std::io::Result<u32> {
    let mut bench = Bench {
        world,
        clock,
        next: clock.monotonic_us(),
        waiting: Vec::new(),
    };
    let read = bench.start(packages).and_then(|resource| {
        // What its scripts do as soon as they can, they did before the first test.
        bench.tick();
        let errors = bench.world.host().take_errors();
        if !errors.is_empty() {
            return Err(errors.into_iter().map(Failure::from).collect());
        }
        let script = Script {
            file: &file.path,
            source: &file.source,
        };
        let spec = bench.world.host().read_spec(resource, script);
        spec.map(|spec| (resource, spec)).map_err(failures)
    });
    let (resource, spec) = match read {
        Ok(read) => read,
        Err(failures) => return unread(report, file, &failures),
    };
    if spec.names().len() == 0 {
        return unread(report, file, &[Failure::new("it has no Test")]);
    }
    let package = packages.last().map(|it| &**it);
    for (index, name) in spec.names().enumerate() {
        let failures = bench.test(package, resource, &spec, index);
        report.test(&file.path, name, failures.first())?;
    }
    Ok(spec.checks())
}

fn failures(error: sixm_scripting::Error) -> Vec<Failure> {
    vec![match error {
        sixm_scripting::Error::Script(error) => (*error).into(),
        error => Failure::new(error.to_string()),
    }]
}

struct Bench<'a, W> {
    world: W,
    clock: &'a SkippingClock,
    /// When the next tick is due.
    next: MonotonicUs,
    waiting: Vec<(u32, Waiting)>,
}

impl<W: World> Bench<'_, W> {
    /// Starts the packages, with all their manifests ask for. The last one is under test.
    fn start(&mut self, packages: &[Arc<ResourcePackage>]) -> Result<ResourceId, Vec<Failure>> {
        let mut last = ResourceId(0);
        let host = self.world.host();
        for package in packages {
            let name = &package.manifest.name;
            let capabilities = package.manifest.declared(host.side());
            Backend::note(host, name, &ResourceState::Starting);
            let started = Backend::start(host, package, capabilities);
            last = started.map_err(|why| {
                let errors = host.take_errors();
                let mut failures: Vec<_> = errors.into_iter().map(Failure::from).collect();
                failures.push(Failure::new(why));
                failures
            })?;
            Backend::note(host, name, &ResourceState::Started);
            if host.side() == Side::Client {
                // The server says so to a real one, which may send events to it from then on.
                host.hear(&ControlMessage::ResourceStarted {
                    resource: last.0,
                    name: name.to_string(),
                });
            }
        }
        Ok(last)
    }

    /// Runs what is due, without waiting for the time.
    fn tick(&mut self) {
        self.clock.skip_to(self.next);
        self.next.0 += 1_000_000 / W::TICKS_PER_SECOND;
        self.world.tick();
    }

    /// Runs a test to its end, and returns why it failed: its own error, and those of whatever else
    /// ran in the resource meanwhile.
    fn test(
        &mut self,
        package: Option<&ResourcePackage>,
        resource: ResourceId,
        spec: &Spec,
        index: usize,
    ) -> Vec<Failure> {
        let ticket = match self.world.host().start_test(spec, index) {
            Ok(ticket) => ticket,
            Err(error) => return vec![Failure::new(error.to_string())],
        };
        let mut failures = Vec::new();
        for _ in 0..PATIENCE_SECS * W::TICKS_PER_SECOND {
            self.tick();
            let errors = self.world.host().take_errors();
            failures.extend(errors.into_iter().map(Failure::from));
            if let Some(ended) = self.world.host().end_of_test(ticket) {
                // Its error is among those.
                debug_assert!(ended.is_ok() || !failures.is_empty());
                return failures;
            }
            if !self.world.host().is_test_alive(ticket) {
                failures.push(Failure::new("the resource stopped"));
                return failures;
            }
            self.answer(spec);
            for mock in spec.take_mocks() {
                let waiting = self.say(package, resource, &mock);
                self.waiting.push((mock.id, waiting));
            }
        }
        let why = format!("it did not end within {PATIENCE_SECS} seconds");
        failures.push(Failure::new(why));
        failures
    }

    /// Answers what was said before this tick.
    fn answer(&mut self, spec: &Spec) {
        let world = &mut self.world;
        self.waiting.retain(|(id, waiting)| {
            let answer = match waiting {
                Waiting::Tick(answer) => Some(answer.clone()),
                Waiting::Page(number) => world.reply_of_page(*number),
            };
            let is_waiting = answer.is_none();
            if let Some(answer) = answer {
                spec.answer(*id, answer);
            }
            is_waiting
        });
    }

    /// Has the other side say something: the page, unless the manifest declares an event of this
    /// name.
    fn say(
        &mut self,
        package: Option<&ResourcePackage>,
        resource: ResourceId,
        mock: &Mock,
    ) -> Waiting {
        if let Said::Convar(value) = &mock.said {
            let set = self.world.set_convar(&mock.name, value);
            return Waiting::Tick(set.map(|()| None));
        }
        let manifest = package.map(|it| &it.manifest);
        let is_event = manifest.is_some_and(|it| it.events.iter().any(|it| it.name == mock.name));
        let page = manifest.filter(|it| it.ui_page.is_some() && !is_event);
        if let Some(manifest) = page
            && let Some(asked) = self.world.ask_for_page(manifest.name.as_str(), mock)
        {
            return match asked {
                Ok(number) => Waiting::Page(number),
                Err(code) => Waiting::Tick(Err(code)),
            };
        }
        let Said::Fields(fields) = &mock.said else {
            let why = "an event has a table of fields, and only a page sends text";
            return Waiting::Tick(Err(why.to_owned()));
        };
        let host = self.world.host();
        Waiting::Tick(match host.say(resource, PLAYER, &mock.name, fields) {
            Ok(Received::Delivered) => Ok(Some(Scalar::Boolean(true))),
            Ok(received) => Err(refusal(received).to_owned()),
            Err(error) => Err(error.to_string()),
        })
    }
}

fn refusal(received: Received) -> &'static str {
    match received {
        Received::Refused(Violation::Rate) | Received::Disconnect(Violation::Rate) => {
            "rate_limited"
        }
        Received::Refused(Violation::Schema) | Received::Disconnect(Violation::Schema) => {
            "invalid_payload"
        }
        Received::Delivered | Received::Dropped | Received::Declined => {
            "nobody receives it: RegisterNetEvent was not called"
        }
    }
}
