//! The report of an exit test: markdown for a person, JSON for the launcher's export and the
//! close-out of M4. A name or a type that changes in the JSON breaks both readers.

use std::collections::BTreeMap;
use std::fmt::Write as _;

use serde_json::{Value, json};
use sixm_telemetry::position_log::{
    Comparison, EntityError, EntityKind, EventKind, Thresholds, WorstSample,
};

use super::Mode;
use super::session::{Log, Pairing};
use super::verdict::{Verdict, threshold};

const WORST: usize = 20;
/// The upper ends of the bars of the histogram, in hundredths of the threshold.
const BARS: [u32; 12] = [10, 20, 30, 40, 50, 60, 70, 80, 90, 100, 200, 400];

pub struct Report<'a> {
    pub logs: &'a [Log],
    pub pairings: &'a [Pairing<'a>],
    pub verdict: &'a Verdict,
    pub mode: Mode,
    pub thresholds: Thresholds,
}

impl Report<'_> {
    fn verdict_name(&self) -> &'static str {
        if self.verdict.failures.is_empty() {
            "pass"
        } else {
            "fail"
        }
    }

    pub fn markdown(&self) -> String {
        let Thresholds {
            foot_m,
            vehicle_m,
            join_ticks,
            grace_ticks,
        } = self.thresholds;
        let mut out = format!(
            "# D1 exit test: {}\n\nReport `{}`; thresholds {foot_m} m on foot, {vehicle_m} m in a \
             vehicle, {join_ticks} ticks to join, {grace_ticks} ticks of grace.\n",
            self.verdict_name(),
            self.mode
        );
        self.errors(&mut out);
        self.joins(&mut out);
        self.clocks(&mut out);
        for kind in [EntityKind::Foot, EntityKind::Vehicle] {
            if self.mode == Mode::Histogram {
                self.histogram(&mut out, kind);
            }
            self.worst(&mut out, kind);
        }
        self.exclusions(&mut out);
        list(&mut out, "Remarks", &self.verdict.warnings);
        list(&mut out, "Failures", &self.verdict.failures);
        out
    }

    fn errors(&self, out: &mut String) {
        out.push_str(
            "\n## Position error, in metres\n\n\
             | observer | owner | kind | count | matched | gaps | mean | p50 | p95 | p99 | max \
             | vertical mean | vertical max |\n\
             |---|---|---|---|---|---|---|---|---|---|---|---|---|\n",
        );
        for pairing in self.pairings {
            let (observer, owner) = (pairing.observer.peer(), pairing.owner.peer());
            for e in &pairing.comparison.per_entity {
                let _ = writeln!(
                    out,
                    "| {observer} | {owner} | {} | {} | {} | {} | {:.3} | {:.3} | {:.3} | {:.3} \
                     | {:.3} | {:.3} | {:.3} |",
                    e.kind,
                    e.count,
                    e.matched,
                    e.gaps,
                    e.mean,
                    e.p50,
                    e.p95,
                    e.p99,
                    e.max,
                    e.vertical_mean,
                    e.vertical_max
                );
            }
        }
    }

    fn joins(&self, out: &mut String) {
        out.push_str(
            "\n## Joins\n\n| observer | owner | spawned at | seen at | ticks | in time |\n\
             |---|---|---|---|---|---|\n",
        );
        for join in self.pairings.iter().flat_map(|pair| &pair.comparison.join) {
            let _ = writeln!(
                out,
                "| {} | {} | {} | {} | {} | {} |",
                join.observer_peer,
                join.owner_peer,
                join.owner_tick,
                join.observer_tick,
                join.delta_ticks,
                if join.within { "yes" } else { "no" }
            );
        }
    }

    fn clocks(&self, out: &mut String) {
        out.push_str(
            "\n## Clocks\n\n| observer | worst uncertainty (us) | one tick (us) |\n|---|---|---|\n",
        );
        for clock in &self.verdict.clocks {
            let worst = clock
                .worst_us
                .map_or("none".to_owned(), |us| us.to_string());
            let _ = writeln!(out, "| {} | {worst} | {} |", clock.peer, clock.limit_us);
        }
    }

    /// The errors of one kind, over all pairings.
    fn of_kind(&self, kind: EntityKind) -> impl Iterator<Item = (&Pairing<'_>, &EntityError)> {
        self.pairings.iter().flat_map(move |pairing| {
            let errors = pairing.comparison.per_entity.iter();
            errors
                .filter(move |error| error.kind == kind)
                .map(move |error| (pairing, error))
        })
    }

    fn worst(&self, out: &mut String, kind: EntityKind) {
        let mut worst: Vec<(u16, &WorstSample)> = self
            .of_kind(kind)
            .flat_map(|(pairing, error)| {
                let owner = pairing.owner.peer();
                error.worst.iter().map(move |sample| (owner, sample))
            })
            .collect();
        if worst.is_empty() {
            return;
        }
        // Stable, so equal errors stay in the order of the table above.
        worst.sort_by(|(_, left), (_, right)| right.error_m.total_cmp(&left.error_m));
        worst.truncate(WORST);
        let _ = write!(
            out,
            "\n## The {} worst samples ({kind})\n\n\
             | tick | observer | owner | entity | error (m) | vertical (m) |\n\
             |---|---|---|---|---|---|\n",
            worst.len()
        );
        for (owner, sample) in worst {
            let _ = writeln!(
                out,
                "| {} | {} | {owner} | {}:{} | {:.3} | {:.3} |",
                sample.tick,
                sample.observer_peer,
                sample.entity_index,
                sample.entity_generation,
                sample.error_m,
                sample.vertical_m
            );
        }
    }

    fn histogram(&self, out: &mut String, kind: EntityKind) {
        let errors: Vec<f64> = self
            .of_kind(kind)
            .flat_map(|(_, error)| error.errors.iter().copied())
            .collect();
        if errors.is_empty() {
            return;
        }
        let _ = write!(
            out,
            "\n## Distribution of the error ({kind})\n\n\
             | error (m) | samples | share | up to here |\n|---|---|---|---|\n"
        );
        let limit = threshold(self.thresholds, kind);
        let share = |samples: usize| 100.0 * samples as f64 / errors.len() as f64;
        let mut below = 0;
        for bar in BARS {
            let end = limit * f64::from(bar) / 100.0;
            let up_to = errors.iter().filter(|&&error| error <= end).count();
            let samples = up_to - below;
            let _ = writeln!(
                out,
                "| up to {end:.3} | {samples} | {:.2} % | {:.2} % |",
                share(samples),
                share(up_to)
            );
            below = up_to;
        }
        let rest = errors.len() - below;
        let _ = writeln!(out, "| above | {rest} | {:.2} % | 100.00 % |", share(rest));
    }

    /// One line per entity and event: a spawn alone excludes 60 samples in a row.
    fn exclusions(&self, out: &mut String) {
        let mut lines = Vec::new();
        for pairing in self.pairings {
            for ((entity, event, event_tick), ticks) in excluded(&pairing.comparison) {
                lines.push(format!(
                    "peer {} on peer {}: entity {}:{}, {} samples in ticks {} to {}, after \
                     {event} at {event_tick}",
                    pairing.observer.peer(),
                    pairing.owner.peer(),
                    entity.0,
                    entity.1,
                    ticks.len(),
                    ticks[0],
                    ticks[ticks.len() - 1],
                ));
            }
        }
        list(out, "Samples that do not count", &lines);
    }

    pub fn json(&self) -> Value {
        let thresholds = self.thresholds;
        json!({
            "report": self.mode.to_string(),
            "verdict": self.verdict_name(),
            "failures": self.verdict.failures,
            "warnings": self.verdict.warnings,
            "thresholds": {
                "foot_m": thresholds.foot_m,
                "vehicle_m": thresholds.vehicle_m,
                "join_ticks": thresholds.join_ticks,
                "grace_ticks": thresholds.grace_ticks,
            },
            "logs": self.logs.iter().map(log_json).collect::<Vec<_>>(),
            "clocks": self.verdict.clocks.iter().map(|clock| json!({
                "session": clock.session,
                "observer_peer": clock.peer,
                "worst_us": clock.worst_us,
                "limit_us": clock.limit_us,
            })).collect::<Vec<_>>(),
            "pairings": self.pairings.iter().map(pairing_json).collect::<Vec<_>>(),
        })
    }
}

type Grace = ((u32, u32), &'static str, u32);

fn excluded(comparison: &Comparison) -> BTreeMap<Grace, Vec<u32>> {
    let mut groups: BTreeMap<Grace, Vec<u32>> = BTreeMap::new();
    for exclusion in &comparison.exclusions {
        let entity = (exclusion.entity_index, exclusion.entity_generation);
        let event = EventKind::as_str(exclusion.event);
        groups
            .entry((entity, event, exclusion.event_tick))
            .or_default()
            .push(exclusion.tick);
    }
    groups
}

fn list(out: &mut String, title: &str, lines: &[String]) {
    if lines.is_empty() {
        return;
    }
    let _ = write!(out, "\n## {title}\n\n");
    for line in lines {
        let _ = writeln!(out, "- {line}");
    }
}

fn log_json(log: &Log) -> Value {
    let header = log.reader.header();
    json!({
        "file": log.name,
        "role": header.role.as_str(),
        "session": header.session.0,
        "peer": header.peer.0,
        "label": header.label,
        "protocol_version": header.protocol_version,
        "tick_rate_hz": header.tick_rate_hz,
        "first_tick": header.first_tick,
        "start_unix_ms": header.start_unix_ms,
        "records": log.reader.len(),
    })
}

fn pairing_json(pairing: &Pairing) -> Value {
    let comparison = &pairing.comparison;
    json!({
        "session": pairing.owner.session(),
        "owner_peer": pairing.owner.peer(),
        "observer_peer": pairing.observer.peer(),
        "excluded": comparison.exclusions.len(),
        "kinds": comparison.per_entity.iter().map(kind_json).collect::<Vec<_>>(),
        "joins": comparison.join.iter().map(|join| json!({
            "owner_tick": join.owner_tick,
            "observer_tick": join.observer_tick,
            "delta_ticks": join.delta_ticks,
            "within": join.within,
        })).collect::<Vec<_>>(),
    })
}

fn kind_json(error: &EntityError) -> Value {
    json!({
        "kind": error.kind.as_str(),
        "count": error.count,
        "matched": error.matched,
        "gaps": error.gaps,
        "mean_m": error.mean,
        "p50_m": error.p50,
        "p95_m": error.p95,
        "p99_m": error.p99,
        "max_m": error.max,
        "vertical_mean_m": error.vertical_mean,
        "vertical_max_m": error.vertical_max,
        "worst": error.worst.iter().map(|sample| json!({
            "tick": sample.tick,
            "entity_index": sample.entity_index,
            "entity_generation": sample.entity_generation,
            "error_m": sample.error_m,
            "vertical_m": sample.vertical_m,
        })).collect::<Vec<_>>(),
    })
}
