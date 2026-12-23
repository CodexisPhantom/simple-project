//! Playing against a server: one bot, or several side by side, and the files of each.

use std::convert::Infallible;
use std::fs::{self, File};
use std::io::{self, Write};
use std::path::Path;
use std::sync::Arc;
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

use serde_json::{Value, json};
use sixm_common::Config;
use sixm_net::record::{CaptureRole, RecordMetrics, Recording};
use sixm_net::sim::{LinkConfig, SimConfig, SimTransport};
use sixm_net::{CertificateVerifier, NetConfig, NetError, QuinnTransport};
use sixm_telemetry::SystemClock;
use sixm_telemetry::metrics::{Registry, export, names, sampler};
use tokio::runtime::Builder;
use tokio::time::Instant;

use crate::args::Options;
use crate::capture;
use crate::live::{LiveDriver, Sighting, Stay};
use crate::ram;
use crate::report::Report;
use crate::run::{self, RunError};
use crate::scenario::cheat::Cheat;

/// How long one bot waits for the one before it, so that their numbers are those of the sessions.
const APART: Duration = Duration::from_millis(50);

/// A developer-mode server makes a certificate for each run, and a bot has nothing to protect: it
/// sends no credential.
pub(crate) struct AnyCertificate;

impl CertificateVerifier for AnyCertificate {
    fn verify(&self, _: &[u8]) -> Result<(), String> {
        Ok(())
    }
}

/// How the run of one bot went.
pub struct Played {
    pub name: String,
    pub result: Result<Report, RunError>,
    stays: Vec<Stay>,
    sightings: Vec<Sighting>,
}

/// Plays all bots of a run, each in a thread of its own.
pub fn play(options: &Options) -> Vec<Played> {
    let bots = options.each();
    let mut played: Vec<_> = thread::scope(|scope| {
        let start = |bot| scope.spawn(move || play_one(bot));
        let threads: Vec<_> = bots.iter().map(start).collect();
        let join = |thread: thread::ScopedJoinHandle<'_, _>| thread.join();
        let ends = threads.into_iter().map(join);
        ends.map(|end| end.unwrap_or_else(|panic| std::panic::resume_unwind(panic)))
            .collect()
    });
    for index in 0..played.len() {
        measure_latencies(&mut played, index);
    }
    for (bot, played) in bots.iter().zip(&mut played) {
        if let Some(out) = &bot.out
            && let Err(error) = write_summary(out, bot, played)
        {
            played.result = Err(RunError::File(error));
        }
    }
    played
}

fn play_one(options: &Options) -> Played {
    thread::sleep(APART * u32::from(options.part));
    if options.bots > 1 {
        thread::sleep(options.scenario.head_start(options.part));
    }
    let mut driver = LiveDriver::default();
    let result = play_with(&mut driver, options);
    Played {
        name: options.name.clone(),
        result: result.map(|mut report| {
            report.jitter = Some(driver.jitter);
            report
        }),
        stays: driver.stays,
        sightings: driver.sightings,
    }
}

fn play_with(driver: &mut LiveDriver, options: &Options) -> Result<Report, RunError> {
    let registry = Registry::new();
    let out = options.out.as_deref();
    let metrics = out
        .map(|out| {
            fs::create_dir_all(out)?;
            MetricsLog::start(&out.join("metrics.jsonl"), &registry)
        })
        .transpose()?;
    let runtime = Builder::new_multi_thread()
        .worker_threads(1)
        .enable_all()
        .build()
        .map_err(NetError::from)?;
    let start_recording = |path| {
        let metrics = RecordMetrics::register(&registry, CaptureRole::Client)?;
        Ok::<_, RunError>(capture::start(path, options, metrics)?)
    };
    let record = options.record.as_deref();
    let recording = record.map(start_recording).transpose()?;
    let recorder = recording.as_ref().map(Recording::handle);
    driver.record_into(recorder.clone());
    let played = runtime.block_on(async {
        let quic = QuinnTransport::client(NetConfig::default(), Arc::new(AnyCertificate))?;
        let mut transport = SimTransport::new(quic, options.link, Arc::new(SystemClock));
        if let Some(recorder) = recorder {
            transport = transport.with_recorder(recorder);
        }
        run::run(&transport, driver, options, &registry).await
    });
    let recorded = recording.map(capture::finish);
    let samples = metrics.map(MetricsLog::finish).transpose()?;
    let mut report = played?;
    let cheat = options.scenario.cheat(options.part);
    if cheat.is_some_and(Cheat::is_ended) && report.ended.is_none() {
        return Err(RunError::FloodGoesOn);
    }
    tracing::info!(stats = ?report.counts.slowest_frame, "the slowest frame");
    let does_something = |link: &SimConfig| [link.up, link.down] != [LinkConfig::default(); 2];
    report.link = Some(options.link).filter(does_something);
    report.recorded = recorded;
    report.metrics = samples;
    report.peak_ram_mb = ram::read().map(|ram| ram.peak_mb);
    Ok(report)
}

/// Fills in how long after the bot `index` joined and left another one of the run heard of it.
fn measure_latencies(played: &mut [Played], index: usize) {
    let others = played.iter().enumerate().filter(|(it, _)| *it != index);
    let sightings: Vec<_> = others.flat_map(|(_, it)| &it.sightings).copied().collect();
    // Who comes later hears of the ones that are there already, so the first one counts.
    let first = |session, is_there, since: Instant| {
        let of_it = |it: &&Sighting| it.session == session && it.is_there == is_there;
        let at = sightings.iter().filter(of_it).map(|it| it.at).min()?;
        u64::try_from(at.saturating_duration_since(since).as_millis()).ok()
    };
    let Played { result, stays, .. } = &mut played[index];
    let Ok(report) = result else {
        return;
    };
    for (visited, stay) in report.visits.iter_mut().zip(stays) {
        visited.join_ms = first(stay.session, true, stay.from);
        visited.leave_ms = stay
            .until
            .and_then(|until| first(stay.session, false, until));
    }
}

/// Writes `summary.json`, also for a bot that failed.
fn write_summary(out: &Path, options: &Options, played: &Played) -> io::Result<()> {
    let mut summary = match &played.result {
        Ok(report) => report.json(),
        Err(error) => [("error".to_owned(), error.to_string().into())]
            .into_iter()
            .collect(),
    };
    summary.insert("name".to_owned(), options.name.clone().into());
    summary.insert("scenario".to_owned(), options.scenario.to_string().into());
    summary.insert("part".to_owned(), options.part.into());
    fs::create_dir_all(out)?;
    let summary = format!("{:#}\n", json!(summary));
    fs::write(out.join("summary.json"), summary)
}

/// Writes the metrics into a file, a line per interval and one at the end.
struct MetricsLog {
    stop: mpsc::Sender<Infallible>,
    thread: thread::JoinHandle<io::Result<Value>>,
}

impl MetricsLog {
    fn start(path: &Path, registry: &Registry) -> Result<Self, RunError> {
        let mut file = File::create(path)?;
        let metrics = registry.reader();
        let ram = match ram::read() {
            Some(_) => Some(registry.gauge(names::CLIENT_RAM_PRIVATE_MB)?),
            None => None,
        };
        let interval = Config::default().with_env_overrides().metrics_interval_ms;
        let interval = Duration::from_millis(interval);
        let (stop, stopped) = mpsc::channel();
        let write = move || {
            let (mut samples, mut last) = (Vec::new(), String::new());
            sampler::run(interval, &SystemClock, &stopped, |due| {
                if let Some((gauge, ram)) = ram.filter(|_| due.ram).zip(ram::read()) {
                    gauge.set(ram.private_mb);
                }
                if due.line {
                    metrics.snapshot(&mut samples);
                    last = export::json_line(&samples);
                    writeln!(file, "{last}")?;
                }
                Ok::<_, io::Error>(())
            })?;
            Ok(serde_json::from_str(&last)?)
        };
        let thread = thread::Builder::new().name("metrics".to_owned());
        Ok(Self {
            stop,
            thread: thread.spawn(write)?,
        })
    }

    /// Writes the last line, and gives what is in it.
    fn finish(self) -> io::Result<Value> {
        drop(self.stop);
        self.thread
            .join()
            .unwrap_or_else(|_| Err(io::Error::other("the thread of the metrics panicked")))
    }
}
