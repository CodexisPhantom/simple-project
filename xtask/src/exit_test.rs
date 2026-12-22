//! `cargo xtask exit-test`: does every player see the others where they are? (observability.md §6)
//! It reads the position logs of a session, prints a table and writes `exit-test.json`. The maths
//! is `sixm_telemetry::position_log::compare`, for the bot to assert the same in its own tests.

use std::fmt;
use std::fs;
use std::path::PathBuf;

use anyhow::{Context, Result, bail, ensure};
use sixm_telemetry::position_log::Thresholds;

mod report;
mod session;
mod verdict;

const USAGE: &str = "usage: cargo xtask exit-test --session <dir> [--report p99|histogram] \
                     [--out <file>]\n       [--foot-m <m>] [--vehicle-m <m>] [--join-ticks <n>] \
                     [--grace-ticks <n>]";

/// How the position error is judged. The clock and the joins are judged the same in every mode.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    /// Every sample has to be within the threshold: the exit test.
    Strict,
    /// The 99th percentile has to be: for tuning.
    P99,
    /// As `P99`, and the distribution of the error is printed.
    Histogram,
}

impl fmt::Display for Mode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Strict => "strict",
            Self::P99 => "p99",
            Self::Histogram => "histogram",
        })
    }
}

struct Options {
    session: PathBuf,
    out: PathBuf,
    mode: Mode,
    thresholds: Thresholds,
}

/// Judges the session, and fails if it does not hold what D1 asks for.
pub fn run(args: &[String]) -> Result<()> {
    if args.iter().any(|arg| arg == "--help" || arg == "-h") {
        println!("{}", help());
        return Ok(());
    }
    let options = parse(args)?;
    let logs = session::load(&options.session)?;
    let pairings = session::pair(&options.session, &logs, options.thresholds)?;
    let verdict = verdict::judge(&logs, &pairings, options.mode, options.thresholds);
    let report = report::Report {
        logs: &logs,
        pairings: &pairings,
        verdict: &verdict,
        mode: options.mode,
        thresholds: options.thresholds,
    };
    println!("{}", report.markdown());
    fs::write(&options.out, format!("{:#}\n", report.json()))
        .with_context(|| format!("cannot write {}", options.out.display()))?;
    println!("written to {}", options.out.display());
    ensure!(
        verdict.failures.is_empty(),
        "the session fails:\n- {}",
        verdict.failures.join("\n- ")
    );
    Ok(())
}

fn help() -> String {
    let Thresholds {
        foot_m,
        vehicle_m,
        join_ticks,
        grace_ticks,
    } = Thresholds::default();
    format!(
        "{USAGE}

Compares where each player was (its owner log) with where the others showed it (their observer
logs), for every *.plog file under <dir>. Exits with 0 if the session passes and with 1 if not.

The thresholds are those of D1, in docs/plan/decisions/0001-mvp-scope.md (ADR-0001). An option
changes one of them for a new measurement, and the report then says so:
  --foot-m       error of a player on foot, in metres ({foot_m})
  --vehicle-m    error of a vehicle, in metres ({vehicle_m})
  --join-ticks   ticks until the others see a player that spawned ({join_ticks}, 2 s at 30 Hz)
  --grace-ticks  ticks after a spawn or a change of owner that do not count ({grace_ticks})
The clock of an observer may be wrong by one tick at most (docs/plan/observability.md, 6.1).

  --report p99        judge the 99th percentile of the error, and not every sample
  --report histogram  the same, and print how the error is distributed
  --out <file>        where the JSON report goes (<dir>/exit-test.json)"
    )
}

fn parse(args: &[String]) -> Result<Options> {
    let mut session = None;
    let mut out = None;
    let mut mode = Mode::Strict;
    let mut thresholds = Thresholds::default();
    let mut args = args.iter();
    while let Some(flag) = args.next() {
        let mut value = || {
            args.next()
                .with_context(|| format!("{flag} needs a value\n{USAGE}"))
        };
        match flag.as_str() {
            "--session" => session = Some(PathBuf::from(value()?)),
            "--out" => out = Some(PathBuf::from(value()?)),
            "--report" => {
                mode = match value()?.as_str() {
                    "p99" => Mode::P99,
                    "histogram" => Mode::Histogram,
                    other => bail!("--report is `p99` or `histogram`, not `{other}`"),
                }
            }
            "--foot-m" => thresholds.foot_m = metres(flag, value()?)?,
            "--vehicle-m" => thresholds.vehicle_m = metres(flag, value()?)?,
            "--join-ticks" => thresholds.join_ticks = ticks(flag, value()?)?,
            "--grace-ticks" => thresholds.grace_ticks = ticks(flag, value()?)?,
            _ => bail!("unknown argument `{flag}`\n{USAGE}"),
        }
    }
    let session = session.with_context(|| format!("--session is missing\n{USAGE}"))?;
    Ok(Options {
        out: out.unwrap_or_else(|| session.join("exit-test.json")),
        session,
        mode,
        thresholds,
    })
}

fn metres(flag: &str, value: &str) -> Result<f32> {
    match value.parse::<f32>() {
        Ok(metres) if metres.is_finite() && metres > 0.0 => Ok(metres),
        _ => bail!("{flag} needs a number of metres above 0, not `{value}`"),
    }
}

fn ticks(flag: &str, value: &str) -> Result<u32> {
    value
        .parse()
        .with_context(|| format!("{flag} needs a number of ticks, not `{value}`"))
}
