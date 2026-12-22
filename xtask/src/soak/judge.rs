//! Whether what a soak run left behind is good enough.

/// Longest tick at the 99th percentile, in µs (budget B5).
const MAX_TICK_US: f64 = 16_600.0;
/// Bytes per second and client of networking.md §10.2, and what they may be exceeded by.
const DOWN_BYTES_PER_S: f64 = 3_950.0;
const UP_BYTES_PER_S: f64 = 1_434.0;
const BYTES_ALLOWANCE: f64 = 1.2;
/// What the memory of the second half may be, relative to the first.
const MEMORY_ALLOWANCE: f64 = 1.1;
/// Once per second, less the time it takes to join.
const TIME_SYNC_SHARE: f64 = 0.95;
/// Metrics lines, one every 10 s, before queues must not overflow any more.
const SETTLED: usize = 3;

/// How a bot ended.
pub struct BotRun {
    pub code: Option<i32>,
    /// Its line of `name=value`.
    pub summary: String,
}

/// Exit code and errors of a bot that was refused.
pub type Refused = (Option<i32>, String);

pub struct Evidence {
    pub seconds: u64,
    pub bots: Vec<BotRun>,
    pub ninth: Refused,
    pub stranger: Refused,
    pub is_server_up: bool,
    pub server_log: String,
    /// Name of each process and its memory in KiB over time.
    pub memory: Vec<(String, Vec<u64>)>,
}

/// One row of the results.
pub struct Check {
    pub what: &'static str,
    pub measured: String,
    pub limit: String,
    pub is_met: bool,
}

/// The value of `name` in a line of `name=value`.
fn field(line: &str, name: &str) -> Option<f64> {
    let mut fields = line.split(' ').filter_map(|field| field.split_once('='));
    fields.find(|(key, _)| *key == name)?.1.parse().ok()
}

/// The largest of `values`, or `None` if one is missing or there are none.
fn largest(values: impl Iterator<Item = Option<f64>>) -> Option<f64> {
    let values: Option<Vec<f64>> = values.collect();
    values?.into_iter().reduce(f64::max)
}

fn at_most(what: &'static str, measured: Option<f64>, limit: f64) -> Check {
    Check {
        what,
        measured: measured.map_or_else(|| "missing".to_owned(), |value| format!("{value:.0}")),
        limit: format!("{limit:.0}"),
        is_met: measured.is_some_and(|value| value <= limit),
    }
}

pub fn judge(evidence: &Evidence) -> Vec<Check> {
    let mut checks = sessions(evidence);
    checks.extend(refusals(evidence));
    checks.extend(server(&evidence.server_log));
    checks.extend(traffic(&evidence.bots));
    checks.push(memory(&evidence.memory));
    checks
}

fn sessions(evidence: &Evidence) -> Vec<Check> {
    let seconds = evidence.seconds as f64;
    let stayed = evidence.bots.iter().filter(|bot| {
        let lasted = field(&bot.summary, "duration_s");
        bot.code == Some(0) && lasted.is_some_and(|lasted| lasted + 1.0 >= seconds)
    });
    let stayed = stayed.count();
    let sessions = evidence.bots.iter().map(|bot| {
        let value = |name| field(&bot.summary, name).unwrap_or(0.0);
        format!("{} ({:.0} s)", value("session"), value("duration_s"))
    });
    let sessions: Vec<_> = sessions.collect();
    let panics = evidence.server_log.matches("panicked").count();
    vec![
        Check {
            what: "sessions that lasted for the whole run",
            measured: format!("{stayed}: {}", sessions.join(", ")),
            limit: format!("{} of {seconds:.0} s", evidence.bots.len()),
            is_met: stayed == evidence.bots.len(),
        },
        Check {
            what: "server at the end",
            measured: if evidence.is_server_up { "up" } else { "gone" }.to_owned(),
            limit: "up, no panic".to_owned(),
            is_met: evidence.is_server_up && panics == 0,
        },
    ]
}

/// Both refusals, as the bot shows them and as the server logs them.
fn refusals(evidence: &Evidence) -> Vec<Check> {
    let refusal = |what, (code, errors): &Refused, expected: &str, parts: &[&str]| {
        // The message has two lines, and is the last thing the bot says.
        let told = errors.find(expected).map(|at| &errors[at..]);
        let logged = evidence.server_log.split("WARN ").skip(1).any(|warning| {
            let warning: Vec<_> = warning.lines().take(2).collect();
            let has = |part: &str| warning.iter().any(|line| line.contains(part));
            has("peer=") && parts.iter().all(|part| has(part))
        });
        Check {
            what,
            measured: told.unwrap_or("not refused").trim().replace('\n', " "),
            limit: "exit code 1, and a warning of the server".to_owned(),
            is_met: *code == Some(1) && told.is_some() && logged,
        }
    };
    vec![
        refusal(
            "ninth bot",
            &evidence.ninth,
            "Reject 0x11, CONNECTION_CLOSE 0x11",
            &["code=17"],
        ),
        refusal(
            "bot of another version",
            &evidence.stranger,
            "Reject 0x10, CONNECTION_CLOSE 0x10: SixM protocol mismatch: server speaks",
            &["code=16", "server_protocol=", "client_protocol=255.0"],
        ),
    ]
}

/// The server's own numbers, which it logs every 10 s.
fn server(log: &str) -> Vec<Check> {
    let lines: Vec<_> = log
        .lines()
        .filter(|it| it.contains("event=\"metrics\""))
        .collect();
    let last = |name| lines.last().and_then(|line| field(line, name));
    let dropped = |line: &&str| field(line, "sixm_server_datagrams_dropped_total");
    let settled = lines.get(SETTLED - 1).and_then(dropped);
    let overflow = settled.and_then(|before| Some(lines.last().and_then(dropped)? - before));
    let figure = |name| last(name).map_or_else(|| "?".to_owned(), |value| value.to_string());
    let p99 = last("sixm_server_tick_us_p99");
    vec![
        Check {
            what: "tick p50 / p99 / max, in µs",
            measured: format!(
                "{} / {} / {}",
                figure("sixm_server_tick_us_p50"),
                figure("sixm_server_tick_us_p99"),
                figure("sixm_server_tick_us_max")
            ),
            limit: format!("p99 {MAX_TICK_US:.0}"),
            is_met: p99.is_some_and(|p99| p99 <= MAX_TICK_US),
        },
        at_most(
            "tick overruns",
            last("sixm_server_tick_overruns_total"),
            0.0,
        ),
        at_most("datagrams dropped after 30 s", overflow, 0.0),
    ]
}

fn traffic(bots: &[BotRun]) -> Vec<Check> {
    let per_second = |bot: &BotRun, name| {
        let lasted = field(&bot.summary, "duration_s").filter(|&lasted| lasted > 0.0)?;
        Some(field(&bot.summary, name)? / lasted)
    };
    let most = |name| largest(bots.iter().map(|bot| per_second(bot, name)));
    let fewest = largest(bots.iter().map(|bot| Some(-per_second(bot, "time_syncs")?)));
    let fewest = fewest.map(|negative| -negative);
    vec![
        at_most(
            "bytes/s to a client (budget B6 + 20 %)",
            most("bytes_in"),
            DOWN_BYTES_PER_S * BYTES_ALLOWANCE,
        ),
        at_most(
            "bytes/s from a client (budget B6 + 20 %)",
            most("bytes_out"),
            UP_BYTES_PER_S * BYTES_ALLOWANCE,
        ),
        Check {
            what: "TimeSync per second, at least",
            measured: fewest.map_or_else(|| "missing".to_owned(), |value| format!("{value:.2}")),
            limit: TIME_SYNC_SHARE.to_string(),
            is_met: fewest.is_some_and(|value| value >= TIME_SYNC_SHARE),
        },
        at_most(
            "records lost by a recording",
            largest(
                bots.iter()
                    .map(|bot| field(&bot.summary, "records_dropped")),
            ),
            0.0,
        ),
    ]
}

/// The process whose memory grew the most from the first half of the run to the second.
fn memory(processes: &[(String, Vec<u64>)]) -> Check {
    let growth = processes.iter().map(|(name, samples)| {
        let (first, second) = samples.split_at(samples.len() / 2);
        let peak = |half: &[u64]| half.iter().max().copied();
        let (Some(first), Some(second)) = (peak(first), peak(second)) else {
            return (f64::INFINITY, name, 0, 0);
        };
        (second as f64 / first as f64, name, first, second)
    });
    let worst = growth.max_by(|a, b| a.0.total_cmp(&b.0));
    let (ratio, name, first, second) = worst.unwrap_or((f64::INFINITY, &NOBODY, 0, 0));
    Check {
        what: "memory, second half against first",
        measured: format!("{name}: {first} to {second} KiB"),
        limit: format!("x{MEMORY_ALLOWANCE}"),
        is_met: ratio <= MEMORY_ALLOWANCE,
    }
}

static NOBODY: String = String::new();

#[cfg(test)]
mod tests {
    use super::*;

    const METRICS: &str = "INFO sixm_server::listen: event=\"metrics\" \
        sixm_server_tick_us_p50=1000 sixm_server_tick_us_p99=2000 sixm_server_tick_us_max=3435 \
        sixm_server_tick_overruns_total=0 sixm_server_datagrams_dropped_total=";

    fn good() -> Evidence {
        let bot = |session| BotRun {
            code: Some(0),
            summary: format!(
                "session={session} duration_s=60.0 time_syncs=60 bytes_in=120000 bytes_out=60000 \
                 records_dropped=0"
            ),
        };
        let refusal = |text: &str| (Some(1), format!("error: refused with {text}"));
        let metrics = [0, 2, 5, 5, 5].map(|dropped| format!("{METRICS}{dropped}"));
        let warnings = "WARN sixm_net: session=0 peer=127.0.0.1:1 server_protocol=0.1 \
            client_protocol=0.1 code=17 full\n\
            WARN sixm_net: mismatch.\nUpdate. session=0 peer=127.0.0.1:2 server_protocol=0.1 client_protocol=255.0 \
            code=16\n";
        Evidence {
            seconds: 60,
            bots: (1..=8).map(bot).collect(),
            ninth: refusal("Reject 0x11, CONNECTION_CLOSE 0x11: full"),
            stranger: refusal(
                "Reject 0x10, CONNECTION_CLOSE 0x10: SixM protocol mismatch: server speaks 0.1",
            ),
            is_server_up: true,
            server_log: warnings.to_owned() + &metrics.join("\n"),
            memory: vec![("server".to_owned(), vec![100, 200, 210, 220])],
        }
    }

    fn failed(change: impl FnOnce(&mut Evidence)) -> Vec<&'static str> {
        let mut evidence = good();
        change(&mut evidence);
        let checks = judge(&evidence);
        let failed = checks.iter().filter(|check| !check.is_met);
        failed.map(|check| check.what).collect()
    }

    #[test]
    fn a_good_run_passes() {
        assert_eq!(failed(|_| {}), [""; 0]);
    }

    #[test]
    fn each_fault_fails_its_check() {
        type Change = fn(&mut Evidence);
        let faults: [(&str, Change); 12] = [
            ("sessions that lasted", |it| it.bots[3].code = Some(1)),
            ("sessions that lasted", |it| it.seconds = 62),
            ("server at the end", |it| it.is_server_up = false),
            ("server at the end", |it| {
                it.server_log += "\nthread panicked"
            }),
            ("ninth bot", |it| it.ninth.0 = Some(0)),
            ("ninth bot", |it| {
                it.server_log = it.server_log.replace("code=17", "code=18");
            }),
            ("bot of another version", |it| it.stranger.1.clear()),
            ("tick p50", |it| {
                it.server_log = it.server_log.replace("p99=2000", "p99=16601");
            }),
            ("tick overruns", |it| {
                it.server_log = it
                    .server_log
                    .replace("overruns_total=0", "overruns_total=1");
            }),
            ("datagrams dropped", |it| {
                it.server_log += &format!("\n{METRICS}6");
            }),
            ("bytes/s to a client", |it| {
                it.bots[7].summary = it.bots[7].summary.replace("in=120000", "in=284401");
            }),
            ("memory", |it| it.memory[0].1[3] = 221),
        ];
        for (expected, fault) in faults {
            let failed = failed(fault);
            assert!(
                failed.len() == 1 && failed[0].starts_with(expected),
                "{expected}: {failed:?}"
            );
        }
    }

    #[test]
    fn nothing_measured_is_no_success() {
        let failed = failed(|it| {
            it.server_log = String::new();
            it.bots[0].summary.clear();
            it.memory.clear();
        });
        // Only the server, whose log says nothing bad, is still up.
        assert_eq!(failed.len(), judge(&good()).len() - 1, "{failed:?}");
    }
}
