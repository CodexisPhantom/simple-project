//! D1 owner/observer comparison (observability.md §6.1, §6.3).
//!
//! Samples are paired by exact `(entity, tick)`: a tick present on only one
//! side is reported as a gap and is never interpolated. Error is horizontal
//! (`hypot(obs - own)` in x/y), with the vertical component reported
//! separately because ground snapping dominates it. Samples inside the grace
//! window after an owner `own_spawn_done` or `ownership_gained` event are
//! excluded from every metric and listed with their tick.

use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use crate::error::{Error, Result};

use super::{BuildId, EventKind, PositionLogReader, Sample, SampleFlags, SampleRole};

/// The D1 thresholds of ADR-0001 / observability.md §6.3.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Thresholds {
    /// Maximum horizontal error on foot, in metres.
    pub foot_m: f32,
    /// Maximum horizontal error in a vehicle, in metres.
    pub vehicle_m: f32,
    /// Maximum ticks between an owner spawn and the observer's join event.
    pub join_ticks: u32,
    /// Samples strictly inside this many ticks after a grace event are excluded.
    pub grace_ticks: u32,
}

impl Default for Thresholds {
    fn default() -> Self {
        Self {
            foot_m: 0.5,
            vehicle_m: 2.0,
            join_ticks: 60,
            grace_ticks: 60,
        }
    }
}

/// The entity kind a sample belongs to, split per §6.3.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum EntityKind {
    /// A pedestrian or other on-foot entity.
    Foot,
    /// A vehicle.
    Vehicle,
}

impl EntityKind {
    /// The lowercase name used in reports.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Foot => "foot",
            Self::Vehicle => "vehicle",
        }
    }
}

impl fmt::Display for EntityKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// One of the 20 worst matched samples of an entity kind.
#[derive(Clone, Debug, PartialEq)]
pub struct WorstSample {
    /// Server tick of the sample.
    pub tick: u32,
    /// Entity slot index.
    pub entity_index: u32,
    /// Entity generation.
    pub entity_generation: u32,
    /// Observer peer that supplied the displayed pose.
    pub observer_peer: u16,
    /// Horizontal error in metres.
    pub error_m: f64,
    /// Vertical error in metres.
    pub vertical_m: f64,
}

/// A tick present on only one side of the comparison.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Gap {
    /// Server tick that could not be matched.
    pub tick: u32,
    /// Entity slot index.
    pub entity_index: u32,
    /// Entity generation.
    pub entity_generation: u32,
    /// Observer peer the gap belongs to.
    pub observer_peer: u16,
    /// Which side lacked the sample.
    pub side: GapSide,
}

/// Which side of a comparison was missing a sample.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GapSide {
    /// The owner had no sample at this tick.
    OwnerMissing,
    /// The observer had no sample at this tick.
    ObserverMissing,
}

impl fmt::Display for GapSide {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::OwnerMissing => "owner_missing",
            Self::ObserverMissing => "observer_missing",
        })
    }
}

/// A sample excluded by the 2 s grace window after a spawn or ownership change.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Exclusion {
    /// Tick of the excluded sample.
    pub tick: u32,
    /// Entity slot index.
    pub entity_index: u32,
    /// Entity generation.
    pub entity_generation: u32,
    /// The event that opened the grace window.
    pub event: EventKind,
    /// Tick of that event.
    pub event_tick: u32,
}

impl fmt::Display for Exclusion {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "excluded tick={} entity={}:{} reason={} event_tick={}",
            self.tick,
            self.entity_index,
            self.entity_generation,
            self.event.as_str(),
            self.event_tick
        )
    }
}

/// Aggregated error statistics for one entity kind.
#[derive(Clone, Debug, PartialEq)]
pub struct EntityError {
    /// Entity kind these statistics cover.
    pub kind: EntityKind,
    /// Total tick positions considered: `matched + gaps`.
    pub count: u64,
    /// Matched `(entity, tick)` pairs.
    pub matched: u64,
    /// Ticks present on only one side (never interpolated).
    pub gaps: u64,
    /// Mean horizontal error in metres.
    pub mean: f64,
    /// 50th percentile horizontal error (nearest rank).
    pub p50: f64,
    /// 95th percentile horizontal error (nearest rank).
    pub p95: f64,
    /// 99th percentile horizontal error (nearest rank).
    pub p99: f64,
    /// Maximum horizontal error in metres.
    pub max: f64,
    /// Mean vertical error in metres.
    pub vertical_mean: f64,
    /// Maximum vertical error in metres.
    pub vertical_max: f64,
    /// The 20 worst matched samples, descending by horizontal error.
    pub worst: Vec<WorstSample>,
    /// The horizontal error of every matched sample, ascending.
    pub errors: Vec<f64>,
}

/// A join check comparing the observer's `join_visible` with the owner's
/// `own_spawn_done`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct JoinCheck {
    /// Observer that reported the join.
    pub observer_peer: u16,
    /// Owner whose spawn was observed.
    pub owner_peer: u16,
    /// Tick of the owner's `own_spawn_done`.
    pub owner_tick: u32,
    /// Tick of the observer's `join_visible`.
    pub observer_tick: u32,
    /// Signed ticks from the owner's spawn to the join, or from the observer's own start if that
    /// was later.
    pub delta_ticks: i64,
    /// Whether the join landed within `Thresholds::join_ticks`.
    pub within: bool,
}

/// A threshold or join violation found by [`compare`].
///
/// The clock-uncertainty refusal from observability.md §6.1 is enforced by the
/// `cargo xtask exit-test` CLI (M4); [`compare`] only reports
/// [`Comparison::clock_worst_us`] next to the error.
#[derive(Clone, Debug, PartialEq)]
pub enum Violation {
    /// A matched sample exceeded its entity kind's horizontal threshold.
    Position {
        /// Server tick of the sample.
        tick: u32,
        /// Entity slot index.
        entity_index: u32,
        /// Entity generation.
        entity_generation: u32,
        /// Observer peer that supplied the displayed pose.
        observer_peer: u16,
        /// Entity kind whose threshold was applied.
        kind: EntityKind,
        /// Measured horizontal error in metres.
        error_m: f64,
        /// Threshold that was exceeded, in metres.
        threshold_m: f64,
    },
    /// An observer reported a join later than `Thresholds::join_ticks`.
    Join {
        /// Observer that reported the join.
        observer_peer: u16,
        /// Owner whose spawn was observed.
        owner_peer: u16,
        /// Signed tick difference between join and spawn.
        delta_ticks: i64,
        /// Allowed tick difference.
        limit_ticks: u32,
    },
}

impl fmt::Display for Violation {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Position {
                tick,
                entity_index,
                entity_generation,
                observer_peer,
                kind,
                error_m,
                threshold_m,
            } => write!(
                f,
                "position tick={tick} entity={entity_index}:{entity_generation} \
                 observer_peer={observer_peer} kind={kind} error={error_m:.3}m \
                 threshold={threshold_m:.3}m"
            ),
            Self::Join {
                observer_peer,
                owner_peer,
                delta_ticks,
                limit_ticks,
            } => write!(
                f,
                "join observer_peer={observer_peer} owner_peer={owner_peer} \
                 delta_ticks={delta_ticks} limit_ticks={limit_ticks}"
            ),
        }
    }
}

/// The result of comparing one owner log against its paired observer logs.
#[derive(Clone, Debug, PartialEq)]
pub struct Comparison {
    /// One entry per entity kind present in the logs (`foot`, then `vehicle`).
    pub per_entity: Vec<EntityError>,
    /// Join checks computed from `own_spawn_done` and `join_visible` events.
    pub join: Vec<JoinCheck>,
    /// Worst `CLOCK` uncertainty across the paired observers, in microseconds.
    pub clock_worst_us: i64,
    /// Threshold and join violations.
    pub violations: Vec<Violation>,
    /// Total matched samples across all entity kinds.
    pub matched: u64,
    /// Total unmatched ticks across all entity kinds.
    pub gaps: u64,
    /// Every sample excluded by a grace window, with its tick.
    pub exclusions: Vec<Exclusion>,
    /// Every unmatched tick, reported as a gap and never interpolated.
    pub gap_details: Vec<Gap>,
    /// Protocol or game-build differences between paired logs; warnings, not refusals.
    pub warnings: Vec<String>,
}

impl fmt::Display for Comparison {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        writeln!(
            f,
            "position comparison: matched={} gaps={} clock_worst_us={}",
            self.matched, self.gaps, self.clock_worst_us
        )?;
        for error in &self.per_entity {
            writeln!(
                f,
                "{}: count={} matched={} gaps={} mean={:.3} p50={:.3} p95={:.3} \
                 p99={:.3} max={:.3} vertical_mean={:.3} vertical_max={:.3}",
                error.kind,
                error.count,
                error.matched,
                error.gaps,
                error.mean,
                error.p50,
                error.p95,
                error.p99,
                error.max,
                error.vertical_mean,
                error.vertical_max
            )?;
        }
        for exclusion in &self.exclusions {
            writeln!(f, "{exclusion}")?;
        }
        for gap in &self.gap_details {
            writeln!(
                f,
                "gap tick={} entity={}:{} side={} observer_peer={}",
                gap.tick, gap.entity_index, gap.entity_generation, gap.side, gap.observer_peer
            )?;
        }
        for check in &self.join {
            writeln!(
                f,
                "join observer_peer={} owner_peer={} owner_tick={} observer_tick={} \
                 delta_ticks={} within={}",
                check.observer_peer,
                check.owner_peer,
                check.owner_tick,
                check.observer_tick,
                check.delta_ticks,
                check.within
            )?;
        }
        for warning in &self.warnings {
            writeln!(f, "warning: {warning}")?;
        }
        for violation in &self.violations {
            writeln!(f, "violation: {violation}")?;
        }
        Ok(())
    }
}

#[derive(Default)]
struct KindAccumulator {
    count: u64,
    matched: u64,
    gaps: u64,
    error_sum: f64,
    errors: Vec<f64>,
    vertical_sum: f64,
    vertical_max: f64,
    worst: Vec<WorstSample>,
}

impl KindAccumulator {
    fn add_matched(&mut self, sample: WorstSample) {
        self.count += 1;
        self.matched += 1;
        self.error_sum += sample.error_m;
        self.errors.push(sample.error_m);
        self.vertical_sum += sample.vertical_m;
        if sample.vertical_m.total_cmp(&self.vertical_max).is_gt() {
            self.vertical_max = sample.vertical_m;
        }
        self.worst.push(sample);
    }

    fn add_gap(&mut self) {
        self.count += 1;
        self.gaps += 1;
    }

    fn finish(mut self, kind: EntityKind) -> EntityError {
        self.errors.sort_by(f64::total_cmp);
        self.worst.sort_by(|left, right| {
            right
                .error_m
                .total_cmp(&left.error_m)
                .then(left.tick.cmp(&right.tick))
        });
        self.worst.truncate(20);
        let matched = self.matched;
        let mean = if matched == 0 {
            0.0
        } else {
            self.error_sum / matched as f64
        };
        let vertical_mean = if matched == 0 {
            0.0
        } else {
            self.vertical_sum / matched as f64
        };
        EntityError {
            kind,
            count: self.count,
            matched,
            gaps: self.gaps,
            mean,
            p50: quantile(&self.errors, 0.50),
            p95: quantile(&self.errors, 0.95),
            p99: quantile(&self.errors, 0.99),
            max: self.errors.last().copied().unwrap_or(0.0),
            vertical_mean,
            vertical_max: self.vertical_max,
            worst: self.worst,
            errors: self.errors,
        }
    }
}

/// Compares an owner log with the observer logs of the same session.
///
/// Only observers whose header role is [`SampleRole::Observer`] and whose
/// session id equals the owner's are paired; other logs in `observers` are
/// ignored. Protocol and game-build differences between paired logs become
/// [`Comparison::warnings`] instead of refusals.
pub fn compare(
    owner: &PositionLogReader,
    observers: &[PositionLogReader],
    thresholds: Thresholds,
) -> Result<Comparison> {
    let owner_header = owner.header();
    if owner_header.role != SampleRole::Owner {
        return Err(Error::WrongRole {
            expected: "owner",
            found: owner_header.role.as_str(),
        });
    }
    let refuse_incomplete = |log: &PositionLogReader| match log.lost() {
        0 => Ok(()),
        lost => Err(Error::Incomplete {
            role: log.header().role.as_str(),
            peer: log.header().peer.0,
            lost,
        }),
    };
    refuse_incomplete(owner)?;
    let paired: Vec<&PositionLogReader> = observers
        .iter()
        .filter(|observer| {
            observer.header().role == SampleRole::Observer
                && observer.header().session == owner_header.session
        })
        .collect();
    for observer in &paired {
        refuse_incomplete(observer)?;
    }

    let mut warnings = Vec::new();
    for observer in &paired {
        let header = observer.header();
        if header.protocol_version != owner_header.protocol_version {
            warnings.push(format!(
                "protocol version differs: owner peer {} speaks {}, observer peer {} speaks {}",
                owner_header.peer.0,
                owner_header.protocol_version,
                header.peer.0,
                header.protocol_version
            ));
        }
        if header.game_build != owner_header.game_build {
            warnings.push(format!(
                "game build differs: owner peer {} is {}, observer peer {} is {}",
                owner_header.peer.0,
                describe_build(owner_header.game_build),
                header.peer.0,
                describe_build(header.game_build)
            ));
        }
    }

    let mut grace_events: BTreeMap<(u32, u32), Vec<(u32, EventKind)>> = BTreeMap::new();
    for event in owner.events() {
        if matches!(
            event.event,
            EventKind::OwnSpawnDone | EventKind::OwnershipGained
        ) {
            grace_events
                .entry((event.entity_index, event.entity_generation))
                .or_default()
                .push((event.tick, event.event));
        }
    }
    for events in grace_events.values_mut() {
        events.sort_by_key(|(tick, _)| *tick);
    }

    let mut owner_samples: BTreeMap<(u32, u32), BTreeMap<u32, &Sample>> = BTreeMap::new();
    for sample in owner.samples() {
        owner_samples
            .entry((sample.entity_index, sample.entity_generation))
            .or_default()
            .insert(sample.tick, sample);
    }

    let mut accumulators: BTreeMap<EntityKind, KindAccumulator> = BTreeMap::new();
    let mut exclusions = Vec::new();
    let mut gap_details = Vec::new();
    let mut violations = Vec::new();
    let mut seen_exclusions = BTreeSet::new();

    for observer in &paired {
        let observer_peer = observer.header().peer.0;
        let mut observer_samples: BTreeMap<(u32, u32), BTreeMap<u32, &Sample>> = BTreeMap::new();
        for sample in observer.samples() {
            observer_samples
                .entry((sample.entity_index, sample.entity_generation))
                .or_default()
                .insert(sample.tick, sample);
        }

        let mut ticks_by_entity: BTreeMap<(u32, u32), BTreeSet<u32>> = BTreeMap::new();
        for (entity, ticks) in &owner_samples {
            ticks_by_entity
                .entry(*entity)
                .or_default()
                .extend(ticks.keys().copied());
        }
        for (entity, ticks) in &observer_samples {
            ticks_by_entity
                .entry(*entity)
                .or_default()
                .extend(ticks.keys().copied());
        }

        for (entity, ticks) in ticks_by_entity {
            let events = grace_events.get(&entity);
            for tick in ticks {
                let owner_sample = owner_samples.get(&entity).and_then(|map| map.get(&tick));
                let observer_sample = observer_samples.get(&entity).and_then(|map| map.get(&tick));

                if let Some((event_tick, event)) =
                    events.and_then(|events| grace_event(events, tick, thresholds.grace_ticks))
                    && (owner_sample.is_some() || observer_sample.is_some())
                {
                    if seen_exclusions.insert((entity.0, entity.1, tick)) {
                        exclusions.push(Exclusion {
                            tick,
                            entity_index: entity.0,
                            entity_generation: entity.1,
                            event,
                            event_tick,
                        });
                    }
                    continue;
                }

                let kind = match owner_sample {
                    Some(sample) => kind_of(sample),
                    None => match observer_sample {
                        Some(sample) => kind_of(sample),
                        None => continue,
                    },
                };
                let accumulator = accumulators.entry(kind).or_default();
                match (owner_sample, observer_sample) {
                    (Some(own), Some(observed)) => {
                        let dx = f64::from(observed.position[0]) - f64::from(own.position[0]);
                        let dy = f64::from(observed.position[1]) - f64::from(own.position[1]);
                        let dz = f64::from(observed.position[2]) - f64::from(own.position[2]);
                        let error_m = dx.hypot(dy);
                        let vertical_m = dz.abs();
                        accumulator.add_matched(WorstSample {
                            tick,
                            entity_index: entity.0,
                            entity_generation: entity.1,
                            observer_peer,
                            error_m,
                            vertical_m,
                        });
                        let threshold_m = f64::from(match kind {
                            EntityKind::Foot => thresholds.foot_m,
                            EntityKind::Vehicle => thresholds.vehicle_m,
                        });
                        if error_m
                            .partial_cmp(&threshold_m)
                            .is_none_or(Ordering::is_gt)
                        {
                            violations.push(Violation::Position {
                                tick,
                                entity_index: entity.0,
                                entity_generation: entity.1,
                                observer_peer,
                                kind,
                                error_m,
                                threshold_m,
                            });
                        }
                    }
                    (Some(_), None) => {
                        accumulator.add_gap();
                        gap_details.push(Gap {
                            tick,
                            entity_index: entity.0,
                            entity_generation: entity.1,
                            observer_peer,
                            side: GapSide::ObserverMissing,
                        });
                    }
                    (None, Some(_)) => {
                        accumulator.add_gap();
                        gap_details.push(Gap {
                            tick,
                            entity_index: entity.0,
                            entity_generation: entity.1,
                            observer_peer,
                            side: GapSide::OwnerMissing,
                        });
                    }
                    (None, None) => {}
                }
            }
        }
    }

    let join = compute_join_checks(owner, &paired, thresholds.join_ticks, &mut violations);
    let clock_worst_us = paired
        .iter()
        .flat_map(|observer| observer.clocks())
        .map(|clock| i64::from(clock.uncertainty_us))
        .max()
        .unwrap_or(0);

    let per_entity: Vec<EntityError> = accumulators
        .into_iter()
        .map(|(kind, accumulator)| accumulator.finish(kind))
        .collect();
    let matched = per_entity.iter().map(|error| error.matched).sum();
    let gaps = per_entity.iter().map(|error| error.gaps).sum();

    Ok(Comparison {
        per_entity,
        join,
        clock_worst_us,
        violations,
        matched,
        gaps,
        exclusions,
        gap_details,
        warnings,
    })
}

fn kind_of(sample: &Sample) -> EntityKind {
    // Who sits in a vehicle is as fast as it.
    let is_ridden = sample.flags.contains(SampleFlags::IN_VEHICLE);
    if is_ridden || sample.flags.contains(SampleFlags::VEHICLE) {
        EntityKind::Vehicle
    } else {
        EntityKind::Foot
    }
}

fn grace_event(
    events: &[(u32, EventKind)],
    tick: u32,
    grace_ticks: u32,
) -> Option<(u32, EventKind)> {
    if grace_ticks == 0 {
        return None;
    }
    events
        .iter()
        .copied()
        .find(|(event_tick, _)| tick.wrapping_sub(*event_tick) < grace_ticks)
}

fn quantile(sorted: &[f64], q: f64) -> f64 {
    if sorted.is_empty() {
        return 0.0;
    }
    let rank = ((q * sorted.len() as f64).ceil() as usize)
        .max(1)
        .min(sorted.len());
    sorted[rank - 1]
}

fn compute_join_checks(
    owner: &PositionLogReader,
    observers: &[&PositionLogReader],
    limit_ticks: u32,
    violations: &mut Vec<Violation>,
) -> Vec<JoinCheck> {
    let owner_peer = owner.header().peer.0;
    let spawns: Vec<_> = owner
        .events()
        .filter(|event| event.event == EventKind::OwnSpawnDone)
        .collect();
    let mut checks = Vec::new();
    for observer in observers {
        let observer_peer = observer.header().peer.0;
        let joins: Vec<_> = observer
            .events()
            .filter(|event| {
                // An observer hears of a ped, and not whose it is. The entity below says that.
                event.event == EventKind::JoinVisible
                    && [0, u64::from(owner_peer)].contains(&event.other_peer)
            })
            .collect();
        let mut used = vec![false; joins.len()];
        for spawn in &spawns {
            let Some(index) = joins.iter().enumerate().position(|(index, join)| {
                !used[index]
                    && join.entity_index == spawn.entity_index
                    && join.entity_generation == spawn.entity_generation
            }) else {
                continue;
            };
            used[index] = true;
            let join = joins[index];
            // It cannot see anybody before it is there itself.
            let own_start = observer.header().first_tick;
            let is_late = own_start.wrapping_sub(spawn.tick).cast_signed() > 0;
            let from = if is_late { own_start } else { spawn.tick };
            let delta_ticks = i64::from(join.tick.wrapping_sub(from).cast_signed());
            let within = delta_ticks >= 0 && delta_ticks <= i64::from(limit_ticks);
            checks.push(JoinCheck {
                observer_peer,
                owner_peer,
                owner_tick: spawn.tick,
                observer_tick: join.tick,
                delta_ticks,
                within,
            });
            if !within {
                violations.push(Violation::Join {
                    observer_peer,
                    owner_peer,
                    delta_ticks,
                    limit_ticks,
                });
            }
        }
    }
    checks
}

fn describe_build(build: Option<BuildId>) -> String {
    use std::fmt::Write as _;
    match build {
        None => "a bot (no game build)".to_owned(),
        Some(build) => {
            let mut hash = String::with_capacity(24);
            for byte in build.image_hash {
                let _ = write!(hash, "{byte:02x}");
            }
            format!(
                "PE timestamp {:#010x}, image hash {hash}",
                build.pe_timestamp
            )
        }
    }
}
