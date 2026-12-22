//! What a comparison means for the exit test: the reasons to fail, and the remarks.

use std::collections::BTreeMap;

use sixm_telemetry::position_log::{
    EntityError, EntityKind, SampleRole, Thresholds, Violation, WorstSample,
};

use super::Mode;
use super::session::{Log, Pairing, unowned};

/// How well an observer knew which tick it was showing.
pub struct ObserverClock {
    pub session: u64,
    pub peer: u16,
    /// The largest uncertainty it wrote down, or `None` if it wrote none.
    pub worst_us: Option<u16>,
    /// One tick, which is the limit.
    pub limit_us: u32,
}

pub struct Verdict {
    pub clocks: Vec<ObserverClock>,
    pub failures: Vec<String>,
    pub warnings: Vec<String>,
}

pub fn judge(logs: &[Log], pairings: &[Pairing], mode: Mode, thresholds: Thresholds) -> Verdict {
    let mut verdict = Verdict {
        clocks: clocks(pairings),
        failures: Vec::new(),
        warnings: Vec::new(),
    };
    verdict.judge_clocks();
    for pairing in pairings {
        for error in &pairing.comparison.per_entity {
            verdict.judge_error(pairing, error, mode, thresholds);
        }
        verdict.judge_joins(pairing);
        if pairing.comparison.matched == 0 {
            verdict.warnings.push(format!(
                "peer {} never showed peer {} on a tick that both logged",
                pairing.observer.peer(),
                pairing.owner.peer()
            ));
        }
        let warnings = pairing.comparison.warnings.iter().cloned();
        verdict.warnings.extend(warnings);
    }
    if pairings.iter().all(|pair| pair.comparison.matched == 0) {
        verdict.failures.push(
            "no sample of an observer matches one of an owner, so nothing was measured".to_owned(),
        );
    }
    if thresholds != Thresholds::default() {
        verdict
            .warnings
            .push("the thresholds are not those of ADR-0001".to_owned());
    }
    for ((_, peer), entities) in unowned(logs) {
        let entities: Vec<_> = entities.iter().map(|(i, g)| format!("{i}:{g}")).collect();
        verdict.warnings.push(format!(
            "peer {peer} showed entities that no owner logged: {}",
            entities.join(", ")
        ));
    }
    verdict
}

fn clocks(pairings: &[Pairing]) -> Vec<ObserverClock> {
    let mut clocks = BTreeMap::new();
    for Pairing { observer, .. } in pairings {
        debug_assert_eq!(observer.role(), SampleRole::Observer);
        let worst = observer.reader.clocks().map(|clock| clock.uncertainty_us);
        clocks.insert(
            observer.name.as_str(),
            ObserverClock {
                session: observer.session(),
                peer: observer.peer(),
                worst_us: worst.max(),
                limit_us: 1_000_000 / observer.reader.header().tick_rate_hz.max(1),
            },
        );
    }
    clocks.into_values().collect()
}

impl Verdict {
    fn judge_clocks(&mut self) {
        for clock in &self.clocks {
            let peer = clock.peer;
            match clock.worst_us {
                None => self.failures.push(format!(
                    "clock: peer {peer} logged no clock sample, so its ticks prove nothing"
                )),
                Some(worst) if u32::from(worst) > clock.limit_us => self.failures.push(format!(
                    "clock: the ticks of peer {peer} are uncertain by up to {worst} us, above one \
                     tick ({} us), so they prove nothing",
                    clock.limit_us
                )),
                Some(_) => {}
            }
        }
    }

    fn judge_error(
        &mut self,
        pairing: &Pairing,
        error: &EntityError,
        mode: Mode,
        thresholds: Thresholds,
    ) {
        let kind = error.kind;
        let limit = threshold(thresholds, kind);
        let over: Vec<f64> = pairing
            .comparison
            .violations
            .iter()
            .filter_map(|violation| match violation {
                Violation::Position {
                    kind: of, error_m, ..
                } if *of == kind => Some(*error_m),
                _ => None,
            })
            .collect();
        let Some(worst) = worst(error) else { return };
        let who = format!(
            "position: peer {} showed peer {} ({kind})",
            pairing.observer.peer(),
            pairing.owner.peer()
        );
        // A NaN sorts at either end of the errors, so no percentile is sure to show it.
        if over.iter().any(|error_m| !error_m.is_finite()) {
            self.failures
                .push(format!("{who} at a position that is not a number"));
            return;
        }
        let tail = format!(
            "{} of {} samples over {limit} m, the worst {:.3} m at tick {}",
            over.len(),
            error.matched,
            worst.error_m,
            worst.tick
        );
        if mode == Mode::Strict {
            if !over.is_empty() {
                self.failures.push(format!("{who} with {tail}"));
            }
        } else if error.p99 > limit {
            self.failures.push(format!(
                "{who} with a p99 of {:.3} m, above {limit} m",
                error.p99
            ));
        } else if !over.is_empty() {
            self.warnings
                .push(format!("{who} with {tail}, which the strict mode refuses"));
        }
    }

    fn judge_joins(&mut self, pairing: &Pairing) {
        for violation in &pairing.comparison.violations {
            if let Violation::Join {
                observer_peer,
                owner_peer,
                delta_ticks,
                limit_ticks,
            } = violation
            {
                self.failures.push(format!(
                    "join: peer {observer_peer} saw peer {owner_peer} {delta_ticks} ticks after \
                     its spawn, not within 0 to {limit_ticks}"
                ));
            }
        }
    }
}

pub fn threshold(thresholds: Thresholds, kind: EntityKind) -> f64 {
    f64::from(match kind {
        EntityKind::Foot => thresholds.foot_m,
        EntityKind::Vehicle => thresholds.vehicle_m,
    })
}

fn worst(error: &EntityError) -> Option<&WorstSample> {
    error.worst.first()
}
