//! The `[[spawn]]` entries of the server config: what is in the world before
//! anyone joins (networking.md §7.6).

use std::collections::BTreeMap;
use std::path::Path;

use serde::Deserialize;

use sixm_common::Result;
use sixm_common::config::load_section;
use sixm_proto::CreateDenyReason;
use sixm_sync::{Creation, Creator};
use sixm_world::{EntityKind, World};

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

/// Reads the models of a build data file, without those that are not measured yet.
pub fn load_models(build_data: &Path) -> Result<Vec<(String, u64)>> {
    let models: BTreeMap<String, String> = load_section(build_data, "models")?;
    let measured = models.into_iter().filter_map(|(name, id)| {
        let id = parse_id(&id);
        if id.is_none() {
            tracing::debug!(model = name, "this model has no id in the build data");
        }
        Some((name, id?))
    });
    Ok(measured.collect())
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
        let models = read("models", BUILD_DATA, load_models).expect("models");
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

    /// The file this repository ships has no measured model, which is not a reason to refuse it.
    #[test]
    fn the_build_data_of_this_repository_loads() {
        let builds = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../data/builds");
        for file in std::fs::read_dir(builds).expect("build data") {
            let path = file.expect("a file").path();
            if path
                .extension()
                .is_some_and(|extension| extension == "toml")
            {
                load_models(&path).expect("models");
            }
        }
    }
}
