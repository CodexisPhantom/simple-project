//! The logs of a session directory, and which of them belong together.

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, anyhow, bail, ensure};
use sixm_telemetry::Error;
use sixm_telemetry::position_log::{
    Comparison, PositionLogReader, Sample, SampleRole, Thresholds, compare, read_position_log,
};

/// Offset of the role in the header of a position log (observability.md §6.2).
const ROLE_OFFSET: u64 = 10;

/// One position log.
pub struct Log {
    /// The path below the session directory: the full one could name the user in the report.
    pub name: String,
    pub reader: PositionLogReader,
}

impl Log {
    pub fn peer(&self) -> u16 {
        self.reader.header().peer.0
    }

    pub fn session(&self) -> u64 {
        self.reader.header().session.0
    }

    pub fn role(&self) -> SampleRole {
        self.reader.header().role
    }
}

/// What one player saw of one other.
pub struct Pairing<'a> {
    pub owner: &'a Log,
    pub observer: &'a Log,
    pub comparison: Comparison,
}

/// Reads every position log under `dir`, in the order of their names.
pub fn load(dir: &Path) -> Result<Vec<Log>> {
    let mut paths = Vec::new();
    find(dir, &mut paths)?;
    paths.sort();
    ensure!(
        !paths.is_empty(),
        "{}: there is no position log (*.plog) here",
        dir.display()
    );
    paths
        .iter()
        .map(|path| {
            let reader = read_position_log(path).map_err(|error| refusal(path, error))?;
            let name = path.strip_prefix(dir).unwrap_or(path);
            Ok(Log {
                name: name.display().to_string().replace('\\', "/"),
                reader,
            })
        })
        .collect()
}

fn find(dir: &Path, paths: &mut Vec<PathBuf>) -> Result<()> {
    let context = || format!("cannot read the directory {}", dir.display());
    for entry in fs::read_dir(dir).with_context(context)? {
        let entry = entry.with_context(context)?;
        let path = entry.path();
        if entry.file_type().with_context(context)?.is_dir() {
            find(&path, paths)?;
        } else if path
            .extension()
            .is_some_and(|extension| extension == "plog")
        {
            paths.push(path);
        }
    }
    Ok(())
}

/// Names the file, and says the version as a refused recording does (observability.md §7.6).
fn refusal(path: &Path, error: Error) -> anyhow::Error {
    let path = path.display();
    match error {
        Error::UnsupportedFormatVersion {
            found,
            expected,
            offset,
        } => anyhow!(
            "{path}: record format {found}, this build reads {expected} (byte offset {offset})"
        ),
        error => anyhow!("{path}: {error}"),
    }
}

/// Compares each owner log with each observer log of another peer in the same session.
pub fn pair<'a>(dir: &Path, logs: &'a [Log], thresholds: Thresholds) -> Result<Vec<Pairing<'a>>> {
    for role in [SampleRole::Owner, SampleRole::Observer] {
        ensure!(
            logs.iter().any(|log| log.role() == role),
            "{}: no log has the {} role (byte offset {ROLE_OFFSET} of the header), found {}",
            dir.display(),
            role.as_str(),
            list(logs)
        );
    }
    let owners: Vec<(&Log, Logged)> = with_role(logs, SampleRole::Owner)
        .map(|log| (log, Logged::new(&log.reader)))
        .collect();
    let mut pairings = Vec::new();
    for observer in with_role(logs, SampleRole::Observer) {
        for (index, (owner, logged)) in owners.iter().enumerate() {
            if owner.session() != observer.session() || owner.peer() == observer.peer() {
                continue;
            }
            let mut seen = observer.reader.clone();
            seen.retain_samples(|sample| {
                let by_another = || {
                    owners.iter().enumerate().any(|(other, (log, logged))| {
                        other != index
                            && log.session() == observer.session()
                            && logged.has_tick(sample)
                    })
                };
                logged.has_tick(sample) || (logged.has_entity(sample) && !by_another())
            });
            pairings.push(Pairing {
                owner,
                observer,
                comparison: compare(&owner.reader, &[seen], thresholds)?,
            });
        }
    }
    if pairings.is_empty() {
        bail!(
            "{}: no owner and observer of two peers share a session, found {}",
            dir.display(),
            list(logs)
        );
    }
    Ok(pairings)
}

fn with_role(logs: &[Log], role: SampleRole) -> impl Iterator<Item = &Log> {
    logs.iter().filter(move |log| log.role() == role)
}

fn list(logs: &[Log]) -> String {
    let describe = |log: &Log| {
        format!(
            "{} ({}, session {}, peer {})",
            log.name,
            log.role().as_str(),
            log.session(),
            log.peer()
        )
    };
    logs.iter().map(describe).collect::<Vec<_>>().join(", ")
}

/// What the observers showed and no owner logged: per observer, the entities.
pub fn unowned(logs: &[Log]) -> BTreeMap<(u64, u16), BTreeSet<(u32, u32)>> {
    let mut owned: HashSet<(u64, u32, u32)> = HashSet::new();
    for log in with_role(logs, SampleRole::Owner) {
        let samples = log.reader.samples();
        owned.extend(samples.map(|s| (log.session(), s.entity_index, s.entity_generation)));
    }
    let mut unowned: BTreeMap<_, BTreeSet<_>> = BTreeMap::new();
    for log in with_role(logs, SampleRole::Observer) {
        for sample in log.reader.samples() {
            let entity = (sample.entity_index, sample.entity_generation);
            if !owned.contains(&(log.session(), entity.0, entity.1)) {
                unowned
                    .entry((log.session(), log.peer()))
                    .or_default()
                    .insert(entity);
            }
        }
    }
    unowned
}

/// What an owner wrote down, to tell its entities from those of the others.
struct Logged {
    entities: HashSet<(u32, u32)>,
    ticks: HashSet<(u32, u32, u32)>,
}

impl Logged {
    fn new(reader: &PositionLogReader) -> Self {
        let entity = |sample: &Sample| (sample.entity_index, sample.entity_generation);
        Self {
            entities: reader.samples().map(entity).collect(),
            ticks: reader
                .samples()
                .map(|s| (s.entity_index, s.entity_generation, s.tick))
                .collect(),
        }
    }

    fn has_entity(&self, sample: &Sample) -> bool {
        self.entities
            .contains(&(sample.entity_index, sample.entity_generation))
    }

    fn has_tick(&self, sample: &Sample) -> bool {
        self.ticks
            .contains(&(sample.entity_index, sample.entity_generation, sample.tick))
    }
}
