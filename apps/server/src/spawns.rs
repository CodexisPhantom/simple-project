//! The `[[spawn]]` entries of the server config: what is in the world before
//! anyone joins (networking.md §7.6).

use std::collections::BTreeMap;
use std::path::Path;

use serde::Deserialize;

use sixm_common::Result;
use sixm_common::config::load_section;
use sixm_proto::CreateDenyReason;
use sixm_proto::state::SEAT_COUNT;
use sixm_sync::{Creation, Creator};
use sixm_world::{EntityKind, World};

/// The vehicles and people of this build, which the server knows without a file of the operator.
const MODELS: &str = include_str!("../../../data/builds/1794606036-7e4cf638cd8febe3.models.toml");

/// The keys of the `[seats]` table of the build data.
const SEATS: [&str; SEAT_COUNT] = ["driver", "front_right", "rear_left", "rear_right"];

/// One `[[spawn]]` entry.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SpawnEntry {
    kind: SpawnKind,
    /// A name of the `[models]` table of the build data.
    model: String,
    /// Metres.
    position: [f32; 3],
    #[serde(default)]
    heading_deg: f32,
    #[serde(default)]
    bucket: u16,
}

/// There are no objects in the world yet (ADR-0031), so another kind is a mistake in the file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
enum SpawnKind {
    Ped,
    Vehicle,
}

/// The `[models]` table as a whole file.
#[derive(Default, Deserialize)]
struct Models {
    models: BTreeMap<String, String>,
}

/// The models the server may create: those of this build, and what `[models]` of the operator's build
/// data file adds or says otherwise. Without those that are not measured.
pub fn load_models(build_data: Option<&Path>) -> Result<Vec<(String, u64)>> {
    // A test reads it: what does not parse is not shipped.
    let mut models = toml::from_str::<Models>(MODELS).unwrap_or_default().models;
    if let Some(file) = build_data {
        models.extend(load_section::<BTreeMap<String, String>>(file, "models")?);
    }
    let measured = models.into_iter().filter_map(|(name, id)| {
        let id = parse_id(&id);
        if id.is_none() {
            tracing::debug!(model = name, "this model has no id in the build data");
        }
        Some((name, id?))
    });
    Ok(measured.collect())
}

/// Reads where the seats of a vehicle are, in the order they have on the wire: right, forward and up
/// in metres. `None` until all are measured.
pub fn load_seats(build_data: &Path) -> Result<Option<[[f32; 3]; SEAT_COUNT]>> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Offset {
        Measured([f32; 3]),
        ToMeasure(String),
    }
    let seats: BTreeMap<String, Offset> = load_section(build_data, "seats")?;
    let mut offsets = [[0.0; 3]; SEAT_COUNT];
    for (offset, name) in offsets.iter_mut().zip(SEATS) {
        match seats.get(name) {
            Some(Offset::Measured(measured)) => *offset = *measured,
            Some(Offset::ToMeasure(value)) => {
                tracing::debug!(seat = name, value, "no place in the build data");
                return Ok(None);
            }
            None => return Ok(None),
        }
    }
    Ok(Some(offsets))
}

/// Ids are written as the native ids are: 64 bits do not fit a TOML integer.
fn parse_id(id: &str) -> Option<u64> {
    u64::from_str_radix(id.strip_prefix("0x")?, 16).ok()
}

/// Puts the entries in the world. One that is refused is logged and left out:
/// it takes no place from the others.
pub fn seed(world: &mut World, creator: &mut Creator, entries: &[SpawnEntry]) {
    for entry in entries {
        if let Err(reason) = create(world, creator, entry) {
            tracing::error!(
                model = entry.model,
                position = ?entry.position,
                bucket = entry.bucket,
                ?reason,
                "[[spawn]] entry refused"
            );
        }
    }
    if !entries.is_empty() {
        let (created, entries) = (world.live_count(), entries.len());
        tracing::info!(created, entries, "[[spawn]] entries read");
    }
}

fn create(
    world: &mut World,
    creator: &mut Creator,
    entry: &SpawnEntry,
) -> std::result::Result<(), CreateDenyReason> {
    let creation = Creation {
        kind: match entry.kind {
            SpawnKind::Ped => EntityKind::Ped,
            SpawnKind::Vehicle => EntityKind::Vehicle,
        },
        model: creator.model_id(&entry.model)?,
        position: entry.position,
        heading: entry.heading_deg.to_radians(),
        bucket: entry.bucket,
    };
    creator.create(world, &creation).map(drop)
}

#[cfg(test)]
mod tests {
    use super::*;
    use sixm_sync::{CreateConfig, ModelList};
    use sixm_telemetry::metrics::Registry;

    /// The D1 vehicles (networking.md §10.2), then a model nobody measured.
    const CONFIG: &str = r#"
        [[spawn]]
        kind = "vehicle"
        model = "sultan"
        position = [120.0, 44.0, 0.0]
        heading_deg = 90.0

        [[spawn]]
        kind = "vehicle"
        model = "police"
        position = [126.0, 44.0, 0.0]
        bucket = 2

        [[spawn]]
        kind = "ped"
        model = "player_ped"
        position = [0.0, 0.0, 0.0]
    "#;

    /// Made up: the real ids are not measured.
    const BUILD_DATA: &str = r#"
        [models]
        sultan = "0xF123456789ABCDEF"
        police = "0x1"
        player_ped = "to measure"
    "#;

    fn read<T>(name: &str, text: &str, load: impl Fn(&Path) -> Result<T>) -> Result<T> {
        let file = format!("sixm-spawns-{}-{name}.toml", std::process::id());
        let path = std::env::temp_dir().join(file);
        std::fs::write(&path, text).expect("a file");
        let loaded = load(&path);
        std::fs::remove_file(&path).ok();
        loaded
    }

    fn entries(name: &str, text: &str) -> Result<Vec<SpawnEntry>> {
        read(name, text, |path| load_section(path, "spawn"))
    }

    #[test]
    fn the_entries_are_in_the_world_before_anyone_joins() {
        let registry = Registry::new();
        let counter = |name| registry.counter(name).expect("new registry");
        let (denied, spawned) = (counter("denied"), counter("spawned"));
        let load = |path: &Path| load_models(Some(path));
        let models = read("models", BUILD_DATA, load).expect("models");
        let models = ModelList::new(models, None);
        let mut creator = Creator::new(CreateConfig::default(), models, denied, spawned);
        let mut world = World::new();
        seed(
            &mut world,
            &mut creator,
            &entries("seed", CONFIG).expect("entries"),
        );

        let cars: Vec<_> = world.entities().collect();
        assert_eq!((cars.len(), spawned.get(), denied.get()), (2, 2, 1));
        assert_eq!(world.model(cars[0]), Some(0xF123_4567_89AB_CDEF));
        assert_eq!(world.position(cars[0]), Some([120.0, 44.0, 0.0]));
        let quarter = std::f32::consts::FRAC_PI_2;
        assert_eq!(world.rotation(cars[0]), Some([quarter, 0.0, 0.0]));
        assert_eq!(world.bucket(cars[1]), Some(2));
    }

    #[test]
    fn a_mistake_in_an_entry_is_an_error() {
        for (name, wrong) in [
            ("object", CONFIG.replace("\"ped\"", "\"object\"")),
            ("typo", CONFIG.replace("heading_deg", "heading")),
        ] {
            assert!(entries(name, &wrong).is_err(), "{name}");
        }
        assert_eq!(entries("none", "").expect("no entry"), []);
    }

    #[test]
    fn the_models_of_the_build_are_there_without_a_file() {
        let models = load_models(None).expect("built in");
        for name in [crate::PLAYER_PED, "sultan", "brigade"] {
            assert!(models.iter().any(|(model, _)| model == name), "{name}");
        }
    }

    #[test]
    fn seats_are_used_once_all_are_measured() {
        let file = std::env::temp_dir().join(format!("sixm-build-{}.toml", std::process::id()));
        let load = |rear_right: &str| {
            let data = format!(
                "[seats]\ndriver = [-0.4, 0.2, 0.3]\nfront_right = [0.4, 0.2, 0.3]\n\
                 rear_left = [-0.4, -0.8, 0.3]\nrear_right = {rear_right}\n"
            );
            std::fs::write(&file, data).expect("a file");
            load_seats(&file)
        };
        let seats = load("[0.4, -0.8, 0.3]").expect("measured").expect("four");
        assert_eq!((seats[0], seats[3]), ([-0.4, 0.2, 0.3], [0.4, -0.8, 0.3]));
        assert_eq!(load("\"to measure\"").expect("a file"), None);
        assert!(load("[0.4]").is_err());
        std::fs::remove_file(&file).expect("the file");
    }

    /// The file this repository ships has things that nobody measured, which is not a reason to refuse
    /// it. Without the ped, players do not see each other.
    #[test]
    fn the_build_data_of_this_repository_loads() {
        let builds = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../data/builds");
        for file in std::fs::read_dir(builds).expect("build data") {
            let path = file.expect("a file").path();
            if path
                .extension()
                .is_some_and(|extension| extension == "toml")
            {
                let models = load_models(Some(&path)).expect("models");
                assert!(models.iter().any(|(name, _)| name == crate::PLAYER_PED));
                assert_eq!(load_seats(&path).expect("seats"), None, "to measure");
            }
        }
    }
}
