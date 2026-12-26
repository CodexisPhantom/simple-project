//! The schema and its rules, on the committed file.

use super::{BuildData, Slot, SlotArg, TO_MEASURE, TemplateCell};
use crate::config::Gta6Config;
use crate::error::Error;
use crate::identity::BuildId;

use crate::test_support::RAW;

#[test]
fn parses_1021_file() {
    let data = BuildData::parse(RAW).expect("1.0.2.1 build data parses");
    assert_eq!(data.identity.timestamp, 1_794_606_036);
    assert_eq!(data.identity.codeview_age, 1);
    assert_eq!(data.scan.min_bound_natives, 6_800);
    assert_eq!(data.scan.pdata_entries, Some(299_257));
    assert_eq!(data.scan.scan_time_ms, Some(15));
    assert_eq!(
        data.required_names(),
        ["PLAYER_PED_ID", "GET_FRAME_COUNT", "GET_ID_OF_THIS_THREAD"]
    );
    assert_eq!(data.native_id("PLAYER_PED_ID"), Some(0x6471_f11f_f69d_8a77));
    assert_eq!(data.natives.len(), 48);
    assert_eq!(
        data.unverified_natives(),
        48,
        "none was run in the game yet"
    );
    let player = &data.natives["PLAYER_PED_ID"];
    assert_eq!((player.args_cells, player.returns_cells), (0, 2));

    let ped = &data.spawn.ped;
    assert_eq!(ped.template[0], TemplateCell::Model);
    assert_eq!(ped.template[9], TemplateCell::Literal(0xff0f_0403));
    assert_eq!(ped.template[13], TemplateCell::TaskToken);
    assert_eq!(data.spawn.pin_rva, 0x381_a110);
    // The offsets as the source writes them.
    assert_eq!(data.program.context_offset, 0x1478);
    assert_eq!(data.program.strong_table_offset, 0x1470);
    assert_eq!(data.program.strong_slots_offset, 0x1610);
    assert_eq!(data.program.strong_stride_offset, 0x161c);
}

/// What nobody measured is absent, and only where the client can do without it.
#[test]
fn to_measure_is_allowed_in_limits_models_identity() {
    let data = BuildData::parse(RAW).expect("the committed file");
    assert_eq!(data.limits.max_remote_peds, None);
    assert!(
        !data.models.contains_key("police"),
        "no model has that name"
    );
    assert!(!data.slots.contains_key(&Slot::StoryTriggers));
    assert!(!data.slots.contains_key(&Slot::Autosave));

    let raw = RAW
        .replacen(
            "max_remote_peds = \"to measure\"",
            "max_remote_peds = 40",
            1,
        )
        .replacen(
            "brigade = \"0x813B4B530E463889\"",
            "brigade = \"to measure\"",
            1,
        )
        .replacen("0 = \"0x614A1F91\"", "0 = \"to measure\"", 1)
        .replacen(
            "autosave = \"to measure\"",
            "autosave = [{ native = \"DELETE_ENTITY\", args = [\"0x1F\"], every_frames = 2 }]",
            1,
        );
    let data = BuildData::parse(&raw).expect("measured");
    assert_eq!(data.limits.max_remote_peds, Some(40));
    assert_eq!(data.models["brigade"], None);
    assert_eq!(data.weather[&0], None);
    let autosave = &data.slots[&Slot::Autosave][0];
    assert_eq!(autosave.native, "DELETE_ENTITY");
    assert_eq!(autosave.args, [SlotArg::Literal(0x1f)]);
    assert_eq!(autosave.every_frames, 2);

    // A slot that has a native needs all of it.
    let raw = raw.replacen("id = \"0x42E65B68B32C7387\"", "id = \"to measure\"", 1);
    let error = BuildData::parse(&raw).expect_err("a native without an id");
    assert!(matches!(error, Error::ToMeasure { .. }), "{error}");
}

#[test]
fn rejects_to_measure_in_a_native_field() {
    let (head, natives) = RAW
        .split_once("[natives.PLAYER_PED_ID]")
        .expect("the first");
    for key in ["id", "args_cells", "returns_cells", "confidence", "source"] {
        let natives = replace_first(natives, key, "\"to measure\"");
        let error = BuildData::parse(&format!("{head}[natives.PLAYER_PED_ID]{natives}"));
        let error = error.expect_err("a call depends on it");
        assert!(
            matches!(&error, Error::ToMeasure { field } if field == &format!("natives.PLAYER_PED_ID.{key}")),
            "{key}: {error}"
        );
    }
}

/// A native that is named somewhere is in the list, with the cells it is called with.
#[test]
fn rejects_natives_that_do_not_fit() {
    for (from, to, field) in [
        (
            "native = \"VI_CREATE_PED_ASYNC\"",
            "native = \"CREATE_PED\"",
            "spawn.ped.native",
        ),
        ("\"0x10100\", 0,", "\"0x10100\",", "spawn.template"),
        (
            "autosave = \"to measure\"",
            "autosave = [{ native = \"SAVE\", args = [], every_frames = 1 }]",
            "autosave",
        ),
        (
            "autosave = \"to measure\"",
            "autosave = \"DELETE_ENTITY\"",
            "suppression.autosave",
        ),
        // A call of a suppression slot that nothing would ever make.
        (
            "autosave = \"to measure\"",
            "autosave = [{ native = \"DELETE_ENTITY\", args = [0] }]",
            "suppression.autosave",
        ),
        (
            "\"@max_wanted\"], at_end = true",
            "\"@max_wanted\"], at_end = true, every_frames = 1",
            "suppression.wanted_level",
        ),
        // A value the slot does not have, and a cell too few for the native.
        ("[\"@hour\"", "[\"@weather\"", "environment.set_time_of_day"),
        ("\"@minute\", 0, 0]", "\"@minute\", 0]", "set_time_of_day"),
        ("args = [\"@player\"]", "args = [0]", "wanted_level"),
        (
            "max_arg_cells = 32",
            "max_arg_cells = 13",
            "natives.VI_CREATE_PED_ASYNC",
        ),
        ("\"@heading\"", "\"@speed\"", "spawn.ped.template"),
        (
            "0 = \"0x614A1F91\"",
            "clear = \"0x614A1F91\"",
            "weather.clear",
        ),
    ] {
        assert!(RAW.contains(from), "{from}");
        let error = BuildData::parse(&RAW.replacen(from, to, 1)).expect_err(from);
        assert!(
            matches!(&error, Error::InvalidField { field: found, .. } if found == field),
            "{from}: {error}"
        );
    }
}

/// The file of a developer goes first, but only for the build that runs.
#[test]
fn a_developer_folder_goes_before_the_embedded_file() {
    let dir = std::env::temp_dir().join(format!("sixm-build-data-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("a folder");
    let config = Gta6Config {
        build_data_dir: Some(dir.clone()),
    };
    let id = committed_id();
    let load = || BuildData::load(&id, &config);
    assert_eq!(load().expect("nothing in the folder").label, "1.0.2.1");

    let file = dir.join(format!("{}.toml", id.stem()));
    let mine = RAW.replacen("label = \"1.0.2.1\"", "label = \"mine\"", 1);
    std::fs::write(&file, &mine).expect("a file");
    assert_eq!(load().expect("the file").label, "mine");
    let players = BuildData::load(&id, &Gta6Config::default());
    assert_eq!(players.expect("the embedded one").label, "1.0.2.1");

    let other = mine.replacen("codeview_age = 1", "codeview_age = 2", 1);
    std::fs::write(&file, other).expect("a file");
    let error = load().expect_err("of another build");
    assert!(matches!(error, Error::UnknownBuild { .. }), "{error}");
    std::fs::remove_dir_all(&dir).expect("the folder");
}

#[test]
fn seats_are_there_once_all_are_measured() {
    let data = BuildData::parse(RAW).expect("the committed file");
    assert_eq!(data.seats, None, "to measure");

    let (before, rest) = RAW.split_once("[seats]").expect("the block");
    let (_, natives) = rest.split_once("\n\n").expect("the natives");
    let with = |seats: &str| BuildData::parse(&format!("{before}{seats}\n{natives}"));
    assert_eq!(with("").expect("no block").seats, None);
    let measured = "[seats]\ndriver = [-0.4, 0.2, 0.3]\nfront_right = [0.4, 0.2, 0.3]\n\
                    rear_left = [-0.4, -0.8, 0.3]\nrear_right = [0.4, -0.8, 0.3]\n";
    let seats = with(measured).expect("measured").seats.expect("four");
    assert_eq!(seats[0], [-0.4, 0.2, 0.3]);
    assert_eq!(seats[3], [0.4, -0.8, 0.3]);
    for (from, to) in [("front_right", "front"), (", 0.3]", "]"), ("0.3]", "nan]")] {
        let error = with(&measured.replacen(from, to, 1)).expect_err("broken");
        assert!(matches!(error, Error::InvalidField { .. }), "{error}");
    }
}

#[test]
fn rejects_unknown_schema() {
    let marker = "headers_sha256 = \"";
    let start = RAW.find(marker).expect("header hash line") + marker.len();
    let end = RAW[start..].find('"').expect("closing quote") + start;
    let to_measure = format!("{}{}{}", &RAW[..start], TO_MEASURE, &RAW[end..]);
    let error = BuildData::parse(&to_measure).expect_err("to measure must reject");
    assert!(matches!(error, Error::ToMeasure { .. }), "{error}");

    let unknown = RAW.replacen("schema = 1", "schema = 2", 1);
    let error = BuildData::parse(&unknown).expect_err("schema 2 must reject");
    assert!(
        matches!(
            error,
            Error::UnknownSchema {
                found: 2,
                expected: 1
            }
        ),
        "{error}"
    );
}

fn committed_id() -> BuildId {
    let identity = BuildData::parse(RAW).expect("the committed file").identity;
    BuildId {
        timestamp: identity.timestamp,
        headers_sha256: identity.headers_sha256,
        guid: identity.codeview_guid,
        age: identity.codeview_age,
    }
}

/// `raw` with another value in the first line that sets `key`.
fn replace_first(raw: &str, key: &str, value: &str) -> String {
    let start = raw.find(&format!("\n{key} = ")).expect(key) + 1;
    let end = raw[start..].find('\n').expect("a line") + start;
    format!("{}{key} = {value}{}", &raw[..start], &raw[end..])
}

fn replace_field(raw: &str, key: &str, value: &str) -> String {
    let prefix = format!("{key} =");
    let mut found = false;
    let out = raw
        .lines()
        .map(|line| {
            if line.trim_start().starts_with(&prefix) {
                found = true;
                format!("{key} = {value}")
            } else {
                line.to_owned()
            }
        })
        .collect::<Vec<_>>()
        .join("\n");
    assert!(found, "field {key} not found");
    out
}

#[test]
fn rejects_id_stem_mismatch() {
    let wrong = RAW.replacen(
        "id = \"1794606036-7e4cf638cd8febe3\"",
        "id = \"1794606037-7e4cf638cd8febe3\"",
        1,
    );
    let error = BuildData::parse(&wrong).expect_err("mismatched id must reject");
    assert!(
        matches!(
            &error,
            Error::IdMismatch { id, stem }
                if id == "1794606037-7e4cf638cd8febe3"
                    && stem == "1794606036-7e4cf638cd8febe3"
        ),
        "{error}"
    );
}

#[test]
fn rejects_missing_carrier() {
    let wrong = replace_field(RAW, "carrier", "\"MISSING_CARRIER\"");
    let error = BuildData::parse(&wrong).expect_err("missing native must reject");
    assert!(
        matches!(
            &error,
            Error::InvalidField { field, reason }
                if field == "tick.carrier" && reason.contains("MISSING_CARRIER")
        ),
        "{error}"
    );
}

#[test]
fn rejects_to_measure_in_scan_fields() {
    for field in [
        "min_function_len",
        "argc_probe",
        "argc_probe_window",
        "branch_window",
        "id_window",
        "cold_block_min",
        "min_bound_natives",
        "expected_natives",
        "pdata_entries",
        "scan_time_ms",
    ] {
        let wrong = replace_field(RAW, field, &format!("\"{TO_MEASURE}\""));
        let error = BuildData::parse(&wrong).expect_err("to measure must reject");
        assert!(
            matches!(
                &error,
                Error::ToMeasure { field: found } if found == &format!("scan.{field}")
            ),
            "{field}: {error}"
        );
    }
}

#[test]
fn rejects_a_signed_hex_id() {
    for signed in [
        "+6471F11FF69D8A77",
        "-6471F11FF69D8A77",
        "0x+6471F11FF69D8A77",
    ] {
        let wrong = RAW.replacen(
            "id = \"0x6471F11FF69D8A77\"",
            &format!("id = \"{signed}\""),
            1,
        );
        let error = BuildData::parse(&wrong).expect_err("signed hex id must reject");
        assert!(
            matches!(
                &error,
                Error::InvalidField { field, .. } if field == "natives.PLAYER_PED_ID.id"
            ),
            "{signed}: {error}"
        );
    }
}

#[test]
fn rejects_mismatched_identity() {
    let matching = committed_id();
    let data = BuildData::load_embedded(&matching).expect("known build");
    assert_eq!(data.id, matching.stem());
    let later = BuildId {
        timestamp: matching.timestamp.wrapping_add(1),
        ..matching
    };
    // The same date, but another image.
    let mut patched = matching;
    patched.headers_sha256[31] ^= 1;
    for unknown in [later, patched] {
        let error = BuildData::load_embedded(&unknown).expect_err("unknown build");
        assert!(matches!(error, Error::UnknownBuild { .. }), "{error}");
        assert!(error.to_string().contains("known builds"), "{error}");
    }
}

#[test]
fn rejects_type_records_that_cannot_be_read() {
    for (size, hash) in [(0, 16), (23, 16), (257, 16), (136, usize::MAX)] {
        let raw = replace_field(RAW, "type_record_size", &size.to_string());
        let raw = replace_field(&raw, "type_hash_offset", &(hash as i64).to_string());
        let error = BuildData::parse(&raw).expect_err("no such record");
        assert!(error.to_string().contains("program.type_"), "{error}");
    }
}

/// The low half of MurmurHash3 x64_128, seed 0: how the game names a model (ViceHook f1c765b7,
/// docs/SPAWNING.md).
fn model_key(name: &str) -> u64 {
    const C1: u64 = 0x87c3_7b91_1142_53d5;
    const C2: u64 = 0x4cf5_ad43_2745_937f;
    let mix1 = |k: u64| k.wrapping_mul(C1).rotate_left(31).wrapping_mul(C2);
    let mix2 = |k: u64| k.wrapping_mul(C2).rotate_left(33).wrapping_mul(C1);
    let avalanche = |mut k: u64| {
        k = (k ^ (k >> 33)).wrapping_mul(0xff51_afd7_ed55_8ccd);
        k = (k ^ (k >> 33)).wrapping_mul(0xc4ce_b9fe_1a85_ec53);
        k ^ (k >> 33)
    };
    // Little-endian, the missing bytes of the end as zero.
    let word = |bytes: &[u8]| {
        bytes
            .iter()
            .rev()
            .fold(0, |word, &byte| word << 8 | u64::from(byte))
    };

    let (mut h1, mut h2) = (0_u64, 0_u64);
    let (blocks, tail) = name.as_bytes().as_chunks::<16>();
    for block in blocks {
        h1 ^= mix1(word(&block[..8]));
        h1 = h1.rotate_left(27).wrapping_add(h2);
        h1 = h1.wrapping_mul(5).wrapping_add(0x52dc_e729);
        h2 ^= mix2(word(&block[8..]));
        h2 = h2.rotate_left(31).wrapping_add(h1);
        h2 = h2.wrapping_mul(5).wrapping_add(0x3849_5ab5);
    }
    let (low, high) = tail.split_at(tail.len().min(8));
    h1 ^= mix1(word(low)) ^ name.len() as u64;
    h2 ^= mix2(word(high)) ^ name.len() as u64;
    h1 = h1.wrapping_add(h2);
    h2 = h2.wrapping_add(h1);
    avalanche(h1).wrapping_add(avalanche(h2))
}

#[test]
fn every_model_key_is_the_one_of_its_name() {
    let data = BuildData::parse(RAW).expect("the committed file");
    assert_eq!(data.models.len(), 2_548);
    for (name, key) in &data.models {
        // The one name of SixM's own.
        let of_the_game = match name.as_str() {
            "player_ped" => "player_story000_00",
            name => name,
        };
        assert_eq!(*key, Some(model_key(of_the_game)), "{name}");
    }
}

#[test]
fn the_pause_menu_is_found_by_a_pattern() {
    let data = BuildData::parse(RAW).expect("the committed file");
    let pattern = data.pause_menu_save.expect("measured");
    // The look at Save's job is 0x31 bytes in.
    assert_eq!(
        (pattern.len(), pattern[0], pattern[10], pattern[49]),
        (56, Some(0x48), None, Some(0x83))
    );

    let error = BuildData::parse(&RAW.replace("bytes = \"48 83", "bytes = \"48 8X"));
    let error = error.expect_err("no byte").to_string();
    assert!(error.contains("`8X` is no byte"), "{error}");
    let error = BuildData::parse(&RAW.replace("bytes = \"48 83", "bytes = \"? 83"));
    let error = error.expect_err("nothing to look for").to_string();
    assert!(error.contains("begin with a byte"), "{error}");

    let from = RAW.find("bytes = \"48 83").expect("there");
    let line = RAW[from..].lines().next().expect("its line");
    let data = BuildData::parse(&RAW.replace(line, "bytes = \"to measure\""));
    assert_eq!(data.expect("allowed").pause_menu_save, None);
}
