//! The step-up load test of docs/plan/performance.md, "M9 method": bots join in steps until a
//! budget stays broken. Here are the rule that says when, and the report; `sixm-bot --load-test`
//! looks at the processes and feeds them in.
//!
//! A step is: the bots join, the server settles, and then it is measured for [`Plan::step`]. What
//! happens while they join is in no figure of the step.

use std::fmt::Write as _;
use std::time::Duration;

use crate::metrics::export::escape_json;
use crate::metrics::steps::{self, StepCost};
use crate::metrics::{HistogramSnapshot, Sample};

/// Of `summary.json`.
pub const SCHEMA: u32 = 1;

/// Who measured each figure of a step, as `summary.json` says it.
const SOURCES: &[(&str, &str)] = &[
    (
        "tick, overruns, script, server_players, records_dropped",
        "server metrics",
    ),
    (
        "tick_steps, tick_steps_pct_of_tick",
        "server metrics: the eight steps of the tick, the most expensive first",
    ),
    (
        "client_bytes_per_s, server_tx_bytes_per_s",
        "server metrics: datagram payload, without the control stream and QUIC",
    ),
    (
        "server_rss_mb, server_cpu_cores",
        "the operating system, about the server process",
    ),
    (
        "joined, stayed, bots_rx_bytes_per_s, bots_ticks_per_s",
        "bots",
    ),
    (
        "bots_rss_mb, bots_cpu_cores",
        "the operating system, about the bot process",
    ),
];

/// What a step may not go above.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Ceilings {
    /// B5: CPU time of a tick, at its 99th percentile.
    pub tick_p99_us: u64,
    /// B6: datagram bytes per second of one client, at the 99th percentile of the clients.
    pub client_bytes_per_s: u64,
    /// Memory of the server process.
    pub rss_mb: u64,
}

impl Default for Ceilings {
    fn default() -> Self {
        Self {
            tick_p99_us: 16_600,
            client_bytes_per_s: 20_480,
            rss_mb: 8 * 1024,
        }
    }
}

/// How a run goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Plan {
    /// Bots of the first step.
    pub start: u32,
    /// Bots each step adds.
    pub add: u32,
    /// Bots of the last step.
    pub max: u32,
    /// How long a step is measured.
    pub step: Duration,
    /// From the last join of a step to the start of its measurement.
    pub settle: Duration,
    /// How long the bots of a step may take to get in.
    pub join: Duration,
    /// How long a budget has to be broken without a break to end the run.
    pub break_after: Duration,
    pub ceilings: Ceilings,
}

impl Default for Plan {
    /// The numbers of the method.
    fn default() -> Self {
        Self {
            start: 8,
            add: 8,
            max: 2000,
            step: Duration::from_secs(120),
            settle: Duration::from_secs(5),
            join: Duration::from_secs(60),
            break_after: Duration::from_secs(30),
            ceilings: Ceilings::default(),
        }
    }
}

/// The memory and the CPU time of a process, as the operating system has them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Usage {
    /// Since it started.
    pub cpu: Duration,
    pub rss_mb: u64,
}

/// The metrics of the server. Counters and histograms go from its start.
#[derive(Clone, Copy, Debug)]
pub struct Server {
    pub players: u64,
    pub tick_us: HistogramSnapshot,
    pub script_us: HistogramSnapshot,
    /// A value per client and second.
    pub client_bytes_per_s: HistogramSnapshot,
    /// In the last second.
    pub tx_bytes_per_s: u64,
    pub overruns: u64,
    pub records_dropped: u64,
    /// The time of each step of the tick, in the order of [`steps::NAMES`].
    pub steps: [HistogramSnapshot; steps::NAMES.len()],
}

/// What the bots know of themselves. All but `os` go from the start of the run.
#[derive(Clone, Copy, Debug, Default)]
pub struct Bots {
    /// Those the server let in.
    pub joined: u32,
    /// Those that were refused or whose session ended.
    pub lost: u32,
    /// Bytes of datagrams they got.
    pub rx_bytes: u64,
    /// Ticks they ran, all together. A bot that keeps up runs 30 a second.
    pub ticks: u64,
    pub os: Option<Usage>,
}

/// One look at both processes.
#[derive(Clone, Copy, Debug)]
pub struct Look {
    /// Since the run began.
    pub at: Duration,
    pub server: Server,
    pub server_os: Option<Usage>,
    pub bots: Bots,
}

/// A budget of a [`Ceilings`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Budget {
    TickP99,
    ClientBandwidth,
    ServerRss,
}

impl Budget {
    const ALL: [Self; 3] = [Self::TickP99, Self::ClientBandwidth, Self::ServerRss];

    pub fn name(self) -> &'static str {
        match self {
            Self::TickP99 => "tick p99",
            Self::ClientBandwidth => "bandwidth per client p99",
            Self::ServerRss => "server RSS",
        }
    }
}

/// Why a run ended before its last step.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Broke {
    Budget(Budget),
    /// A bot did not get in, or did not stay. What was measured with fewer says nothing.
    Bots,
}

impl Broke {
    pub fn name(self) -> &'static str {
        match self {
            Self::Budget(budget) => budget.name(),
            Self::Bots => "bots not in or dropped",
        }
    }
}

/// The measurements of one step.
#[derive(Clone, Copy, Debug)]
pub struct Figures {
    pub measured: Duration,
    /// Ticks the percentiles are of.
    pub ticks: u64,
    pub tick_mean_us: f64,
    /// A percentile is the upper bound of the bucket it is in, or the maximum if that is lower.
    pub tick_p50_us: u64,
    pub tick_p99_us: u64,
    /// The bound of the last bucket that was hit, unless the longest tick of the run was here.
    pub tick_max_us: u64,
    pub overruns: u64,
    pub cpu_us_per_player_per_tick: f64,
    pub script_mean_us: f64,
    pub script_p99_us: u64,
    pub client_mean_bytes_per_s: f64,
    pub client_p99_bytes_per_s: u64,
    /// All clients together.
    pub server_tx_bytes_per_s: f64,
    /// Per bot.
    pub bots_rx_bytes_per_s: f64,
    /// Records the bandwidth budget of the server left out.
    pub records_dropped: u64,
    /// The most.
    pub server_rss_mb: Option<u64>,
    pub server_cpu_cores: Option<f64>,
    pub bots_rss_mb: Option<u64>,
    pub bots_cpu_cores: Option<f64>,
    /// Per bot; 30 when they keep up.
    pub bots_ticks_per_s: f64,
}

/// A step of the run.
#[derive(Clone, Debug)]
pub struct Row {
    pub step: u32,
    pub asked: u32,
    pub joined: u32,
    /// In at the end of the step.
    pub stayed: u32,
    /// The fewest the server had while it was measured.
    pub server_players: u64,
    /// `None` when the bots did not all get in.
    pub figures: Option<Figures>,
    /// What each step of the tick cost while it was measured, the most expensive first. Empty
    /// without figures.
    pub tick_steps: Vec<StepCost>,
    /// Budgets the figures of the step are above.
    pub over: Vec<Budget>,
    /// All bots in from the start to the end, a whole step measured, and no budget broken.
    pub good: bool,
}

/// What the runner has to do after a look.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Next {
    /// Look again in a second.
    Look,
    /// Bring the bots up to this many, and look again.
    Join(u32),
    /// The run is over.
    Stop,
}

enum Phase {
    Joining { since: Option<Duration> },
    Settling { since: Duration },
    Measuring(Box<Window>),
    Over,
}

/// The step that is being measured.
struct Window {
    first: Look,
    last: Look,
    server_players: u64,
    server_rss_mb: Option<u64>,
    bots_rss_mb: Option<u64>,
    /// Added up over the looks.
    tx_bytes_per_s: u64,
    looks: u32,
}

/// The rule of a run.
pub struct StepUp {
    plan: Plan,
    asked: u32,
    phase: Phase,
    /// How long each budget has been broken without a break, over the steps.
    over_for: [Duration; 3],
    rows: Vec<Row>,
    broke: Option<Broke>,
}

impl StepUp {
    /// Begins with [`Self::asked`] bots, which the runner has to start.
    pub fn new(plan: Plan) -> Self {
        Self {
            plan,
            asked: plan.start.min(plan.max),
            phase: Phase::Joining { since: None },
            over_for: [Duration::ZERO; 3],
            rows: Vec::new(),
            broke: None,
        }
    }

    pub fn asked(&self) -> u32 {
        self.asked
    }

    pub fn rows(&self) -> &[Row] {
        &self.rows
    }

    /// Why the run ended early, and in which step.
    pub fn broke(&self) -> Option<(Broke, u32)> {
        let step = self.rows.last().map_or(1, |row| row.step);
        self.broke.map(|broke| (broke, step))
    }

    /// The players of the last good step.
    pub fn last_good(&self) -> Option<u32> {
        let good = self.rows.iter().rev().find(|row| row.good);
        good.map(|row| row.asked)
    }

    pub fn look(&mut self, look: &Look) -> Next {
        let is_short = look.bots.lost > 0;
        match std::mem::replace(&mut self.phase, Phase::Over) {
            Phase::Over => Next::Stop,
            Phase::Joining { since } => {
                let since = since.unwrap_or(look.at);
                if is_short || look.at.saturating_sub(since) > self.plan.join {
                    return self.stop_without_figures(look);
                }
                let asked = self.asked;
                let is_in = look.bots.joined >= asked && look.server.players >= u64::from(asked);
                self.phase = if is_in {
                    Phase::Settling { since: look.at }
                } else {
                    Phase::Joining { since: Some(since) }
                };
                Next::Look
            }
            Phase::Settling { since } => {
                if is_short || look.server.players < u64::from(self.asked) {
                    return self.stop_without_figures(look);
                }
                self.phase = if look.at.saturating_sub(since) < self.plan.settle {
                    Phase::Settling { since }
                } else {
                    Phase::Measuring(Box::new(Window {
                        first: *look,
                        last: *look,
                        server_players: look.server.players,
                        server_rss_mb: look.server_os.map(|os| os.rss_mb),
                        bots_rss_mb: look.bots.os.map(|os| os.rss_mb),
                        tx_bytes_per_s: 0,
                        looks: 0,
                    }))
                };
                Next::Look
            }
            Phase::Measuring(window) => self.measure(window, look),
        }
    }

    fn measure(&mut self, mut window: Box<Window>, look: &Look) -> Next {
        let ceilings = self.plan.ceilings;
        let passed = look.at.saturating_sub(window.last.at);
        let ticks = look.server.tick_us.since(&window.last.server.tick_us);
        let sent = look
            .server
            .client_bytes_per_s
            .since(&window.last.server.client_bytes_per_s);
        let rss = look.server_os.map(|os| os.rss_mb);
        let is_over = [
            // A server that did not tick at all since the last look is as far over as can be.
            ticks.count() == 0 || ticks.percentile(0.99) > ceilings.tick_p99_us,
            // The server counts bandwidth once a second of its own, so a look may fall between
            // two: it says nothing, and what was broken stays broken.
            match sent.count() {
                0 => !self.over_for[1].is_zero(),
                _ => sent.percentile(0.99) > ceilings.client_bytes_per_s,
            },
            rss.is_some_and(|rss| rss > ceilings.rss_mb),
        ];
        let mut broken = None;
        for ((budget, over_for), is_over) in
            Budget::ALL.into_iter().zip(&mut self.over_for).zip(is_over)
        {
            *over_for = if is_over {
                *over_for + passed
            } else {
                Duration::ZERO
            };
            if is_over && *over_for >= self.plan.break_after {
                broken = broken.or(Some(budget));
            }
        }

        window.last = *look;
        window.server_players = window.server_players.min(look.server.players);
        window.server_rss_mb = window.server_rss_mb.max(rss);
        window.bots_rss_mb = window.bots_rss_mb.max(look.bots.os.map(|os| os.rss_mb));
        window.tx_bytes_per_s += look.server.tx_bytes_per_s;
        window.looks += 1;

        let is_short = look.bots.lost > 0 || look.server.players < u64::from(self.asked);
        let is_done = look.at.saturating_sub(window.first.at) >= self.plan.step;
        if !(is_short || is_done || broken.is_some()) {
            self.phase = Phase::Measuring(window);
            return Next::Look;
        }

        let figures = figures(&window, self.asked);
        let mut over = self.over(&figures);
        if let Some(budget) = broken
            && !over.contains(&budget)
        {
            over.push(budget);
        }
        self.broke = if is_short {
            Some(Broke::Bots)
        } else {
            broken.map(Broke::Budget)
        };
        let good = is_done && self.broke.is_none() && over.is_empty();
        let tick_steps = step_costs(&window);
        self.row(
            look,
            window.server_players,
            Some((figures, tick_steps)),
            over,
            good,
        );
        if self.broke.is_some() || self.asked >= self.plan.max {
            return Next::Stop;
        }
        self.asked = self.asked.saturating_add(self.plan.add).min(self.plan.max);
        self.phase = Phase::Joining { since: None };
        Next::Join(self.asked)
    }

    fn over(&self, figures: &Figures) -> Vec<Budget> {
        let ceilings = self.plan.ceilings;
        let is_over = [
            figures.ticks == 0 || figures.tick_p99_us > ceilings.tick_p99_us,
            figures.client_p99_bytes_per_s > ceilings.client_bytes_per_s,
            figures
                .server_rss_mb
                .is_some_and(|rss| rss > ceilings.rss_mb),
        ];
        let budgets = Budget::ALL.into_iter().zip(is_over);
        budgets
            .filter_map(|(budget, is_over)| is_over.then_some(budget))
            .collect()
    }

    fn stop_without_figures(&mut self, look: &Look) -> Next {
        self.broke = Some(Broke::Bots);
        self.row(look, look.server.players, None, Vec::new(), false);
        Next::Stop
    }

    fn row(
        &mut self,
        look: &Look,
        server_players: u64,
        measured: Option<(Figures, Vec<StepCost>)>,
        over: Vec<Budget>,
        good: bool,
    ) {
        let (figures, tick_steps) =
            measured.map_or_else(Default::default, |(figures, steps)| (Some(figures), steps));
        self.rows.push(Row {
            step: u32::try_from(self.rows.len()).unwrap_or(u32::MAX - 1) + 1,
            asked: self.asked,
            joined: look.bots.joined,
            stayed: look.bots.joined.saturating_sub(look.bots.lost),
            server_players,
            figures,
            tick_steps,
            over,
            good,
        });
    }

    /// The rows as a table in Markdown.
    pub fn table(&self) -> String {
        let mut table = "\
| step | bots asked / joined / stayed | tick p50 / p99 / max (µs) | overruns | µs per player and tick \
| script µs per tick, mean / p99 | B/s per client, mean / p99 | bots got B/s | server RSS (MiB) \
| CPU cores, server / bots | bot ticks/s | good |
|---|---|---|---|---|---|---|---|---|---|---|---|
"
        .to_owned();
        for row in &self.rows {
            let bots = format!("{} / {} / {}", row.asked, row.joined, row.stayed);
            let good = match row.good {
                true => "yes".to_owned(),
                false => {
                    let over: Vec<_> = row.over.iter().map(|budget| budget.name()).collect();
                    let comma = if over.is_empty() { "" } else { ": " };
                    format!("no{comma}{}", over.join(", "))
                }
            };
            // Writing to a `String` does not fail.
            let _ = match &row.figures {
                None => writeln!(
                    table,
                    "| {} | {bots} | - | - | - | - | - | - | - | - | - | {good} |",
                    row.step
                ),
                Some(it) => writeln!(
                    table,
                    "| {} | {bots} | {} / {} / {} | {} | {:.1} | {:.0} / {} | {:.0} / {} | {:.0} \
                     | {} | {} / {} | {:.1} | {good} |",
                    row.step,
                    it.tick_p50_us,
                    it.tick_p99_us,
                    it.tick_max_us,
                    it.overruns,
                    it.cpu_us_per_player_per_tick,
                    it.script_mean_us,
                    it.script_p99_us,
                    it.client_mean_bytes_per_s,
                    it.client_p99_bytes_per_s,
                    it.bots_rx_bytes_per_s,
                    it.server_rss_mb.map_or("-".to_owned(), |mb| mb.to_string()),
                    cores(it.server_cpu_cores),
                    cores(it.bots_cpu_cores),
                    it.bots_ticks_per_s,
                ),
            };
        }
        table
    }

    /// `summary.json`: what the run was, `about` which the runner says what only it knows, then its
    /// steps and its result.
    pub fn summary(&self, about: &[(&str, Fact)]) -> String {
        let plan = &self.plan;
        let seconds = |time: Duration| Fact::Float(Some(time.as_secs_f64()));
        let mut facts: Vec<(&str, Fact)> = vec![("schema", Fact::Number(SCHEMA.into()))];
        facts.extend(about.iter().cloned());
        facts.extend([
            ("start", Fact::Number(plan.start.into())),
            ("add", Fact::Number(plan.add.into())),
            ("max_bots", Fact::Number(plan.max.into())),
            ("step_s", seconds(plan.step)),
            ("settle_s", seconds(plan.settle)),
            ("break_after_s", seconds(plan.break_after)),
            (
                "ceilings",
                Fact::Object(vec![
                    ("tick_p99_us", Fact::Number(plan.ceilings.tick_p99_us)),
                    (
                        "client_bytes_per_s",
                        Fact::Number(plan.ceilings.client_bytes_per_s),
                    ),
                    ("server_rss_mb", Fact::Number(plan.ceilings.rss_mb)),
                ]),
            ),
            (
                "sources",
                Fact::Object(
                    SOURCES
                        .iter()
                        .map(|&(what, who)| (what, Fact::Text(who.to_owned())))
                        .collect(),
                ),
            ),
            (
                "steps",
                Fact::List(self.rows.iter().map(row_fact).collect()),
            ),
            (
                "last_good_players",
                self.last_good()
                    .map_or(Fact::None, |players| Fact::Number(players.into())),
            ),
            (
                "broke",
                self.broke().map_or(Fact::None, |(broke, step)| {
                    Fact::Object(vec![
                        ("what", Fact::Text(broke.name().to_owned())),
                        ("step", Fact::Number(step.into())),
                    ])
                }),
            ),
        ]);
        let mut json = String::new();
        write_json(&Fact::Object(facts), &mut json);
        json.push('\n');
        json
    }
}

/// A value of `summary.json`.
#[derive(Clone, Debug, PartialEq)]
pub enum Fact<'a> {
    None,
    Bool(bool),
    Number(u64),
    /// Written with one digit after the point.
    Float(Option<f64>),
    Text(String),
    List(Vec<Fact<'a>>),
    Object(Vec<(&'a str, Fact<'a>)>),
    /// JSON that is written already.
    Json(String),
}

fn write_json(fact: &Fact<'_>, out: &mut String) {
    // Writing to a `String` does not fail.
    match fact {
        Fact::None | Fact::Float(None) => out.push_str("null"),
        Fact::Bool(value) => {
            let _ = write!(out, "{value}");
        }
        Fact::Number(value) => {
            let _ = write!(out, "{value}");
        }
        Fact::Float(Some(value)) => {
            let value = if value.is_finite() { *value } else { 0.0 };
            let _ = write!(out, "{value:.1}");
        }
        Fact::Json(json) => out.push_str(json),
        Fact::Text(text) => {
            out.push('"');
            escape_json(text, out);
            out.push('"');
        }
        Fact::List(items) => {
            out.push('[');
            for (index, item) in items.iter().enumerate() {
                if index > 0 {
                    out.push(',');
                }
                write_json(item, out);
            }
            out.push(']');
        }
        Fact::Object(fields) => {
            out.push('{');
            for (index, (name, value)) in fields.iter().enumerate() {
                if index > 0 {
                    out.push(',');
                }
                out.push('"');
                escape_json(name, out);
                out.push_str("\":");
                write_json(value, out);
            }
            out.push('}');
        }
    }
}

fn row_fact(row: &Row) -> Fact<'static> {
    let mut fields = vec![
        ("step", Fact::Number(row.step.into())),
        ("players", Fact::Number(row.asked.into())),
        ("joined", Fact::Number(row.joined.into())),
        ("stayed", Fact::Number(row.stayed.into())),
        ("server_players", Fact::Number(row.server_players)),
        ("good", Fact::Bool(row.good)),
        (
            "over",
            Fact::List(
                row.over
                    .iter()
                    .map(|budget| Fact::Text(budget.name().to_owned()))
                    .collect(),
            ),
        ),
    ];
    // Every column is in every row, `null` in one that was not measured.
    let it = row.figures.as_ref();
    let number = |of: fn(&Figures) -> u64| it.map_or(Fact::None, |it| Fact::Number(of(it)));
    let float = |of: fn(&Figures) -> Option<f64>| Fact::Float(it.and_then(of));
    let maybe = |of: fn(&Figures) -> Option<u64>| it.and_then(of).map_or(Fact::None, Fact::Number);
    fields.extend([
        ("measured_s", float(|it| Some(it.measured.as_secs_f64()))),
        ("ticks", number(|it| it.ticks)),
        ("tick_mean_us", float(|it| Some(it.tick_mean_us))),
        ("tick_p50_us", number(|it| it.tick_p50_us)),
        ("tick_p99_us", number(|it| it.tick_p99_us)),
        ("tick_max_us", number(|it| it.tick_max_us)),
        ("overruns", number(|it| it.overruns)),
        (
            "cpu_us_per_player_per_tick",
            float(|it| Some(it.cpu_us_per_player_per_tick)),
        ),
        ("script_mean_us", float(|it| Some(it.script_mean_us))),
        ("script_p99_us", number(|it| it.script_p99_us)),
        (
            "client_mean_bytes_per_s",
            float(|it| Some(it.client_mean_bytes_per_s)),
        ),
        (
            "client_p99_bytes_per_s",
            number(|it| it.client_p99_bytes_per_s),
        ),
        (
            "server_tx_bytes_per_s",
            float(|it| Some(it.server_tx_bytes_per_s)),
        ),
        (
            "bots_rx_bytes_per_s",
            float(|it| Some(it.bots_rx_bytes_per_s)),
        ),
        ("records_dropped", number(|it| it.records_dropped)),
        ("server_rss_mb", maybe(|it| it.server_rss_mb)),
        ("server_cpu_cores", float(|it| it.server_cpu_cores)),
        ("bots_rss_mb", maybe(|it| it.bots_rss_mb)),
        ("bots_cpu_cores", float(|it| it.bots_cpu_cores)),
        ("bots_ticks_per_s", float(|it| Some(it.bots_ticks_per_s))),
    ]);
    // By the means, which are exact: a percentile is the bound of a bucket.
    let of_tick = it.map(|it| {
        let steps: f64 = row.tick_steps.iter().map(|cost| cost.mean_us).sum();
        100.0 * steps / it.tick_mean_us
    });
    let tick_steps = it.map(|_| Fact::Json(steps::json_line(&row.tick_steps)));
    fields.extend([
        ("tick_steps_pct_of_tick", Fact::Float(of_tick)),
        ("tick_steps", tick_steps.unwrap_or(Fact::None)),
    ]);
    Fact::Object(fields)
}

fn cores(cores: Option<f64>) -> String {
    cores.map_or("-".to_owned(), |cores| format!("{cores:.2}"))
}

/// The steps of the ticks of a window, without those before it.
fn step_costs(window: &Window) -> Vec<StepCost> {
    let samples = |look: &Look| {
        let steps = steps::NAMES.into_iter().zip(look.server.steps);
        let sample = |(name, histogram)| Sample::Histogram { name, histogram };
        steps.map(sample).collect::<Vec<_>>()
    };
    steps::costs(&samples(&window.last), &samples(&window.first))
}

#[expect(
    clippy::cast_precision_loss,
    reason = "counts of a run are far below 2^52"
)]
fn figures(window: &Window, asked: u32) -> Figures {
    let (first, last) = (&window.first, &window.last);
    let measured = last.at.saturating_sub(first.at);
    let seconds = measured.as_secs_f64().max(f64::EPSILON);
    let ticks = last.server.tick_us.since(&first.server.tick_us);
    let script = last.server.script_us.since(&first.server.script_us);
    let client = last
        .server
        .client_bytes_per_s
        .since(&first.server.client_bytes_per_s);
    let mean = |it: &HistogramSnapshot| it.sum() as f64 / it.count().max(1) as f64;
    let cpu = |before: Option<Usage>, after: Option<Usage>| {
        let cpu = after?.cpu.saturating_sub(before?.cpu);
        Some(cpu.as_secs_f64() / seconds)
    };
    let per_bot = f64::from(asked.max(1));
    // A percentile is the upper bound of a bucket, which can be above all that was in it.
    let at = |it: &HistogramSnapshot, q| it.percentile(q).min(it.max());
    Figures {
        measured,
        ticks: ticks.count(),
        tick_mean_us: mean(&ticks),
        tick_p50_us: at(&ticks, 0.50),
        tick_p99_us: at(&ticks, 0.99),
        tick_max_us: ticks.max(),
        overruns: last.server.overruns.saturating_sub(first.server.overruns),
        cpu_us_per_player_per_tick: mean(&ticks) / per_bot,
        script_mean_us: mean(&script),
        script_p99_us: at(&script, 0.99),
        client_mean_bytes_per_s: mean(&client),
        client_p99_bytes_per_s: at(&client, 0.99),
        server_tx_bytes_per_s: window.tx_bytes_per_s as f64 / f64::from(window.looks.max(1)),
        bots_rx_bytes_per_s: last.bots.rx_bytes.saturating_sub(first.bots.rx_bytes) as f64
            / seconds
            / per_bot,
        records_dropped: last
            .server
            .records_dropped
            .saturating_sub(first.server.records_dropped),
        server_rss_mb: window.server_rss_mb,
        server_cpu_cores: cpu(first.server_os, last.server_os),
        bots_rss_mb: window.bots_rss_mb,
        bots_cpu_cores: cpu(first.bots.os, last.bots.os),
        bots_ticks_per_s: last.bots.ticks.saturating_sub(first.bots.ticks) as f64
            / seconds
            / per_bot,
    }
}

/// Reads what `ps -o rss=,time= -p <pid>` says: KiB, then the CPU time.
pub fn usage_of_ps(text: &str) -> Option<Usage> {
    let mut words = text.split_whitespace();
    let kib: u64 = words.next()?.parse().ok()?;
    Some(Usage {
        cpu: clock_time(words.next()?)?,
        rss_mb: kib / 1024,
    })
}

/// Reads what `tasklist /V /FI "PID eq <pid>" /FO CSV /NH` says on Windows.
pub fn usage_of_tasklist(text: &str) -> Option<Usage> {
    let columns: Vec<_> = text.trim().trim_matches('"').split("\",\"").collect();
    // Memory is `12,345 K`, with the separator of the language.
    let digits: String = columns
        .get(4)?
        .chars()
        .filter(char::is_ascii_digit)
        .collect();
    Some(Usage {
        cpu: clock_time(columns.get(7)?)?,
        rss_mb: digits.parse::<u64>().ok()? / 1024,
    })
}

/// `[[days-]hours:]minutes:seconds[.hundredths]`.
fn clock_time(text: &str) -> Option<Duration> {
    let (days, time) = text.split_once('-').unwrap_or(("0", text));
    let mut seconds = 0.0;
    for part in time.split(':') {
        seconds = seconds * 60.0 + part.parse::<f64>().ok()?;
    }
    let days: f64 = days.parse().ok()?;
    Duration::try_from_secs_f64(days * 86_400.0 + seconds).ok()
}

/// The name of the processor in `/proc/cpuinfo`.
pub fn cpu_of_cpuinfo(text: &str) -> Option<String> {
    let mut lines = text.lines();
    let line = lines.find(|line| line.starts_with("model name"))?;
    Some(line.split_once(':')?.1.trim().to_owned())
}

/// The memory of the machine in `/proc/meminfo`, in MiB.
pub fn ram_mb_of_meminfo(text: &str) -> Option<u64> {
    let mut lines = text.lines();
    let value = lines.find_map(|line| line.strip_prefix("MemTotal:"))?;
    let kib: u64 = value.trim().strip_suffix(" kB")?.parse().ok()?;
    Some(kib / 1024)
}

#[cfg(test)]
mod tests;
