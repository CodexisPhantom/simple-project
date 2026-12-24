//! What each resource costs (scripting.md §7.5): counted while it runs, averaged over ten seconds.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::io::{self, BufRead, Write};
use std::sync::atomic::{AtomicU64, Ordering};

use sixm_security::ResourceId;
use sixm_security::capability::Side;
use sixm_telemetry::MonotonicUs;
use sixm_telemetry::console::Form;

use crate::running::{Resource, Running};

/// Ticks the average of the CPU time goes over: 10 s of a server.
const TICKS: f64 = 300.0;

/// Microseconds between two looks at the counters of events.
const SECOND: i64 = 1_000_000;

/// What a resource did so far. It counts itself, on whatever thread it runs.
#[derive(Debug, Default)]
pub(crate) struct Counts {
    /// Its own microseconds since the last sample.
    cpu_us: AtomicU64,
    /// Microseconds of the current run that went to exports of others.
    lent_us: AtomicU64,
    pub(crate) events_in: Count,
    pub(crate) events_out: Count,
    pub(crate) exports: Count,
    pub(crate) errors: Count,
    pub(crate) overruns: Count,
}

#[derive(Debug, Default)]
pub(crate) struct Count(AtomicU64);

impl Count {
    pub(crate) fn add(&self) {
        self.0.fetch_add(1, Ordering::Relaxed);
    }

    fn get(&self) -> u64 {
        self.0.load(Ordering::Relaxed)
    }
}

impl Counts {
    /// A run starts, maybe inside another one of the same resource. What the outer one lent so far
    /// goes back to [`Counts::ended`].
    pub(crate) fn began(&self) -> u64 {
        self.lent_us.swap(0, Ordering::Relaxed)
    }

    /// A run is over that took `took` microseconds. What exports of others used of it is theirs.
    pub(crate) fn ended(&self, took: u64, outer: u64) {
        let lent = self.lent_us.swap(outer, Ordering::Relaxed);
        self.cpu_us
            .fetch_add(took.saturating_sub(lent), Ordering::Relaxed);
    }

    /// Adds `took` microseconds that were spent for it outside a run.
    pub(crate) fn spent(&self, took: u64) {
        self.cpu_us.fetch_add(took, Ordering::Relaxed);
    }

    /// An export of another resource used `took` microseconds of the current run.
    pub(crate) fn lent(&self, took: u64) {
        self.lent_us.fetch_add(took, Ordering::Relaxed);
    }

    /// Takes the CPU time since the last call.
    pub(crate) fn take_cpu(&self) -> u64 {
        self.cpu_us.swap(0, Ordering::Relaxed)
    }
}

/// An average in which what is long ago counts less and less. The first samples count as much as
/// they would in a plain one, so a resource that just started shows no wrong zero.
#[derive(Clone, Copy, Debug, Default)]
struct Average {
    sum: f64,
    weight: f64,
}

impl Average {
    fn add(&mut self, value: f64) {
        let new = 2.0 / (TICKS + 1.0);
        self.sum += new * (value - self.sum);
        self.weight += new * (1.0 - self.weight);
    }

    fn get(self) -> f64 {
        if self.weight == 0.0 {
            return 0.0;
        }
        self.sum / self.weight
    }
}

/// A number that only grows, and by how much it did in the last whole second.
#[derive(Clone, Copy, Debug, Default)]
struct Rate {
    seen: u64,
    last: u64,
}

impl Rate {
    fn look(&mut self, now: u64) {
        self.last = now - self.seen;
        self.seen = now;
    }
}

#[derive(Debug, Default)]
struct Row {
    cpu_us: Average,
    events_in: Rate,
    events_out: Rate,
}

/// What the counters of all resources add up to.
#[derive(Debug, Default)]
pub(crate) struct Profiler {
    rows: BTreeMap<ResourceId, Row>,
    second: MonotonicUs,
}

impl Profiler {
    /// Looks at the resources at the end of a tick.
    pub(crate) fn sample(&mut self, running: &Running, now: MonotonicUs) {
        let is_second = now.0 - self.second.0 >= SECOND;
        if is_second {
            self.second = now;
        }
        running.each(|id, resource| {
            let counts = resource.counts();
            let row = self.rows.entry(id).or_default();
            row.cpu_us.add(counts.take_cpu() as f64);
            if is_second {
                row.events_in.look(counts.events_in.get());
                row.events_out.look(counts.events_out.get());
            }
        });
    }

    pub(crate) fn forget(&mut self, id: ResourceId) {
        self.rows.remove(&id);
    }

    /// The row of a resource that runs. `threads` is how many of its threads wait.
    pub(crate) fn profile(
        &self,
        id: ResourceId,
        resource: &Resource,
        now: MonotonicUs,
        threads: usize,
    ) -> ResourceProfile {
        let unseen = Row::default();
        let row = self.rows.get(&id).unwrap_or(&unseen);
        let counts = resource.counts();
        let whole = |number: usize| u64::try_from(number).unwrap_or(u64::MAX);
        ResourceProfile {
            t: u64::try_from(now.0 / 1000).unwrap_or(0),
            side: resource.caller.side().into(),
            resource: resource.caller.resource().to_string(),
            cpu_ms_per_tick: row.cpu_us.get().round() / 1000.0,
            memory_bytes: whole(resource.vm.used_memory()),
            memory_cap: whole(resource.vm.max_memory()),
            threads: whole(threads),
            events_in: row.events_in.last,
            events_out: row.events_out.last,
            exports: counts.exports.get(),
            errors: counts.errors.get(),
            budget_exceeded: counts.overruns.get(),
        }
    }
}

impl Resource {
    fn counts(&self) -> &Counts {
        self.vm.meter().counts()
    }
}

/// [`Side`] as a record names it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ProfiledSide {
    /// The server.
    Server,
    /// The game of a player.
    Client,
}

impl From<Side> for ProfiledSide {
    fn from(side: Side) -> Self {
        match side {
            Side::Server => Self::Server,
            Side::Client => Self::Client,
        }
    }
}

/// What one resource costs on one side.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct ResourceProfile {
    /// Milliseconds on the clock of the process.
    pub t: u64,
    /// Where it runs.
    pub side: ProfiledSide,
    /// Its name.
    pub resource: String,
    /// The average over about 300 ticks, without what exports of others used.
    pub cpu_ms_per_tick: f64,
    /// What its state holds.
    pub memory_bytes: u64,
    /// What it may hold.
    pub memory_cap: u64,
    /// Threads and timeouts that wait.
    pub threads: u64,
    /// Events that its handlers got in the last second.
    pub events_in: u64,
    /// Events it triggered in the last second.
    pub events_out: u64,
    /// Calls that its exports answered since it started.
    pub exports: u64,
    /// Its errors since it started.
    pub errors: u64,
    /// How often one of its threads went over the CPU budget since it started.
    pub budget_exceeded: u64,
}

impl ResourceProfile {
    /// The record as one line of JSON, without the line break.
    pub fn json_line(&self) -> String {
        // Numbers, a name and no map: there is nothing in it that JSON cannot say.
        serde_json::to_string(self).unwrap_or_default()
    }

    /// Reads what [`ResourceProfile::json_line`] wrote.
    pub fn parse(line: &str) -> Result<Self, serde_json::Error> {
        serde_json::from_str(line)
    }

    /// What matters most right after a change, in one line.
    pub fn summary(&self) -> String {
        format!(
            "{}: {:.3} ms per tick, {:.1} MiB, {} threads, {} errors",
            self.resource,
            self.cpu_ms_per_tick,
            mebibytes(self.memory_bytes),
            self.threads,
            self.errors
        )
    }
}

fn mebibytes(bytes: u64) -> f64 {
    bytes as f64 / f64::from(1 << 20)
}

/// Copies the records a server streams to `output` as they come: as JSON a line each, or as one
/// table per look. The end of a look is an empty line, and the end of `input` ends it all.
pub fn follow(input: impl BufRead, form: Form, mut output: impl Write) -> io::Result<()> {
    let mut look = Vec::new();
    for line in input.lines() {
        let line = line?;
        match form {
            Form::Json if !line.is_empty() => writeln!(output, "{line}")?,
            Form::Json => output.flush()?,
            Form::Table if !line.is_empty() => {
                look.push(ResourceProfile::parse(&line).map_err(io::Error::from)?);
            }
            Form::Table => {
                writeln!(output, "{}", table(&look))?;
                output.flush()?;
                look.clear();
            }
        }
    }
    Ok(())
}

const TITLES: [&str; 9] = [
    "resource", "cpu ms", "memory", "threads", "in/s", "out/s", "exports", "errors", "over",
];

/// Shows `profiles` to an operator, the busiest first.
pub fn table(profiles: &[ResourceProfile]) -> String {
    let mut profiles: Vec<_> = profiles.iter().collect();
    profiles.sort_by(|a, b| b.cpu_ms_per_tick.total_cmp(&a.cpu_ms_per_tick));
    let rows = profiles.into_iter().map(|it| {
        [
            it.resource.clone(),
            format!("{:.3}", it.cpu_ms_per_tick),
            format!(
                "{:.1}/{:.0} MiB",
                mebibytes(it.memory_bytes),
                mebibytes(it.memory_cap)
            ),
            it.threads.to_string(),
            it.events_in.to_string(),
            it.events_out.to_string(),
            it.exports.to_string(),
            it.errors.to_string(),
            it.budget_exceeded.to_string(),
        ]
    });
    let rows: Vec<_> = std::iter::once(TITLES.map(str::to_owned))
        .chain(rows)
        .collect();
    let width = |column: usize| rows.iter().map(|row| row[column].len()).max().unwrap_or(0);
    let widths: [usize; TITLES.len()] = std::array::from_fn(width);
    let mut text = String::new();
    for row in rows {
        let [name, numbers @ ..] = &row;
        let _ = write!(text, "{name:<0$}", widths[0]);
        for (number, width) in numbers.iter().zip(&widths[1..]) {
            let _ = write!(text, "  {number:>width$}");
        }
        text.push('\n');
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_average_forgets_slowly_and_starts_right() {
        let mut average = Average::default();
        assert_eq!(average.get(), 0.0);
        average.add(100.0);
        assert!((average.get() - 100.0).abs() < 1e-9, "not a 300th of it");
        average.add(0.0);
        // Weights 2/301 and 2/301 * 299/301: 100 * 299 / (299 + 301).
        assert!((average.get() - 100.0 * 299.0 / 600.0).abs() < 1e-9);
        for _ in 0..3000 {
            average.add(40.0);
        }
        assert!((average.get() - 40.0).abs() < 1e-6);
    }

    #[test]
    fn a_run_pays_for_itself_and_not_for_the_exports_it_calls() {
        let (bank, phone) = (Counts::default(), Counts::default());
        // The phone runs 100 µs. In it, the bank answers for 60, and 20 of those are an export of
        // the phone again.
        let outer = phone.began();
        let inside_bank = bank.began();
        let inside_phone = phone.began();
        phone.ended(20, inside_phone);
        bank.lent(20);
        bank.ended(60, inside_bank);
        phone.lent(60);
        phone.ended(100, outer);
        assert_eq!((phone.take_cpu(), bank.take_cpu()), (60, 40));
        assert_eq!((phone.take_cpu(), bank.take_cpu()), (0, 0), "taken once");
    }

    #[test]
    fn a_rate_is_what_the_last_second_added() {
        let mut rate = Rate::default();
        rate.look(5);
        rate.look(7);
        assert_eq!(rate.last, 2);
        rate.look(7);
        assert_eq!(rate.last, 0);
    }

    fn phone() -> ResourceProfile {
        ResourceProfile {
            t: 1_234_567,
            side: ProfiledSide::Server,
            resource: "phone".to_owned(),
            cpu_ms_per_tick: 0.12,
            memory_bytes: 3_145_728,
            memory_cap: 16_777_216,
            threads: 6,
            events_in: 3,
            events_out: 5,
            exports: 0,
            errors: 0,
            budget_exceeded: 0,
        }
    }

    #[test]
    fn a_record_is_the_line_of_the_plan() {
        let line = concat!(
            r#"{"t":1234567,"side":"server","resource":"phone","cpu_ms_per_tick":0.12,"#,
            r#""memory_bytes":3145728,"memory_cap":16777216,"threads":6,"events_in":3,"#,
            r#""events_out":5,"exports":0,"errors":0,"budget_exceeded":0}"#
        );
        assert_eq!(phone().json_line(), line);
        assert_eq!(ResourceProfile::parse(line).expect("reads"), phone());
    }

    #[test]
    fn the_busiest_is_on_top_and_numbers_line_up() {
        let bank = ResourceProfile {
            resource: "bank".to_owned(),
            cpu_ms_per_tick: 1.5,
            errors: 1234,
            ..phone()
        };
        let expected = "\
resource  cpu ms      memory  threads  in/s  out/s  exports  errors  over
bank       1.500  3.0/16 MiB        6     3      5        0    1234     0
phone      0.120  3.0/16 MiB        6     3      5        0       0     0
";
        assert_eq!(table(&[phone(), bank]), expected);
    }

    #[test]
    fn a_stream_is_shown_look_by_look() {
        let line = phone().json_line();
        let stream = format!("{line}\n\n{line}\n{line}\n\n");
        let shown = |form| {
            let mut output = Vec::new();
            follow(stream.as_bytes(), form, &mut output).expect("it reads");
            String::from_utf8(output).expect("text")
        };
        assert_eq!(shown(Form::Json), format!("{line}\n{line}\n{line}\n"));
        let one = table(&[phone()]);
        let two = table(&[phone(), phone()]);
        assert_eq!(shown(Form::Table), format!("{one}\n{two}\n"));
        assert!(follow(&b"not JSON\n"[..], Form::Table, Vec::new()).is_err());
    }
}
