//! What a new build of the game changes for us (docs/plan/game-adapter.md §17): the build data files of
//! two builds against each other, and with `--dump` the natives the client found in both.
//!
//! `cargo xtask build-id <game_scarlett_master.exe>` prints the start of the file of a new build.
//!
//! The files are compared as TOML and not as `sixm_gta6::BuildData`, which refuses one that is not
//! filled in yet.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use anyhow::Context as _;
use sixm_gta6::BuildId;
use toml::{Table, Value};

const TO_MEASURE: &str = "to measure";
const NATIVES: &str = "natives";

/// `build-id <file>`.
pub fn build_id(args: &[String]) -> anyhow::Result<()> {
    let [path] = args else {
        anyhow::bail!("usage: cargo xtask build-id <game_scarlett_master.exe>");
    };
    let file = std::fs::read(path).with_context(|| format!("reading {path}"))?;
    print!("{}", identity(&BuildId::of_file(&file)?));
    Ok(())
}

/// The first lines of a build data file.
fn identity(id: &BuildId) -> String {
    format!(
        "schema = {}\nid = \"{}\"\nlabel = \"{TO_MEASURE}\"\n\n[identity]\ntimestamp = {}\n\
         headers_sha256 = \"{}\"\ncodeview_guid = \"{}\"\ncodeview_age = {}\n",
        sixm_gta6::build_data::BUILD_SCHEMA,
        id.stem(),
        id.timestamp,
        id.headers_hex(),
        id.guid_hex(),
        id.age
    )
}

/// `build-diff <old.toml> <new.toml> [--dump <dir>] [--allow-missing]`. An error when a native the
/// client calls is gone or has another id.
pub fn run(args: &[String]) -> anyhow::Result<()> {
    const USAGE: &str =
        "usage: cargo xtask build-diff <old.toml> <new.toml> [--dump <dir>] [--allow-missing]";
    let (mut files, mut dir, mut allow_missing) = (Vec::new(), None, false);
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--allow-missing" => allow_missing = true,
            "--dump" => dir = Some(PathBuf::from(args.next().context(USAGE)?)),
            flag if flag.starts_with('-') => anyhow::bail!("unknown option `{flag}`\n{USAGE}"),
            file => files.push(file),
        }
    }
    let [old, new] = files[..] else {
        anyhow::bail!(USAGE);
    };
    let [old, new] = [read(old)?, read(new)?];
    let dumps = dir
        .map(|dir| anyhow::Ok([read_dump(&dir, &old)?, read_dump(&dir, &new)?]))
        .transpose()?;
    let diff = Diff::of(&old, &new, dumps.as_ref());
    println!("{}", diff.report());
    println!("{}", toml::to_string(&skeleton(&old, &new))?);
    diff.verdict(allow_missing)
}

fn read(path: &str) -> anyhow::Result<Table> {
    let text = std::fs::read_to_string(path).with_context(|| format!("reading {path}"))?;
    text.parse().with_context(|| format!("parsing {path}"))
}

/// The natives the client found in one build: the RVA of each id.
type Dump = BTreeMap<u64, u64>;

fn read_dump(dir: &Path, build: &Table) -> anyhow::Result<Dump> {
    let id = build.get("id").and_then(Value::as_str);
    let id = id.context("the build data has no id")?;
    let path = dir.join(sixm_gta6::natives::dump_name(id));
    let text =
        std::fs::read_to_string(&path).with_context(|| format!("reading {}", path.display()))?;
    parse_dump(&text).with_context(|| format!("parsing {}", path.display()))
}

fn parse_dump(text: &str) -> anyhow::Result<Dump> {
    let line = |line: &str| {
        let mut words = line.split_whitespace().skip(1).map(hex);
        Some((words.next()??, words.next()??))
    };
    text.lines()
        .map(|it| line(it).with_context(|| format!("not a name, an id and an RVA: {it}")))
        .collect()
}

fn hex(text: &str) -> Option<u64> {
    u64::from_str_radix(text.strip_prefix("0x")?, 16).ok()
}

/// What became of a native the client calls.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Verdict {
    Same,
    IdChanged,
    /// Neither in the new file nor in the new game, as far as that is known.
    Missing,
    /// Not in the new file, but the new game has its old id.
    NewInDump,
}

impl Verdict {
    fn label(self) -> &'static str {
        match self {
            Self::Same => "same",
            Self::IdChanged => "id changed",
            Self::Missing => "missing",
            Self::NewInDump => "new in dump",
        }
    }
}

/// The differences between two builds.
struct Diff {
    natives: Vec<(String, Verdict)>,
    /// The places of these natives in both games, if those were dumped.
    places: Vec<(String, [Option<u64>; 2])>,
    /// The path of each other value that is not the same, with both.
    values: Vec<(String, [String; 2])>,
}

impl Diff {
    fn of(old: &Table, new: &Table, dumps: Option<&[Dump; 2]>) -> Self {
        let empty = Table::new();
        let natives_of = |build: &'_ Table| -> Table {
            let table = build.get(NATIVES).and_then(Value::as_table);
            table.unwrap_or(&empty).clone()
        };
        let [old_natives, new_natives] = [natives_of(old), natives_of(new)];
        let id = |natives: &Table, name: &str| natives.get(name)?.get("id")?.as_str().and_then(hex);
        let (mut natives, mut places) = (Vec::new(), Vec::new());
        for name in old_natives.keys() {
            let [before, now] = [&old_natives, &new_natives].map(|it| id(it, name));
            let is_found = dumps
                .zip(before)
                .is_some_and(|([_, new], id)| new.contains_key(&id));
            let verdict = match now {
                Some(_) if now == before => Verdict::Same,
                Some(_) => Verdict::IdChanged,
                None if is_found => Verdict::NewInDump,
                None => Verdict::Missing,
            };
            natives.push((name.clone(), verdict));
            if let Some([old, new]) = dumps {
                let place = |dump: &Dump, id: Option<u64>| dump.get(&id?).copied();
                places.push((
                    name.clone(),
                    [place(old, before), place(new, now.or(before))],
                ));
            }
        }

        let [before, now] = [leaves(old), leaves(new)];
        let paths: BTreeSet<_> = before.keys().chain(now.keys()).collect();
        let is_told = |path: &str| path.starts_with("natives.") && path.ends_with(".id");
        let shown = |values: &BTreeMap<String, Value>, path: &str| {
            values
                .get(path)
                .map_or("absent".to_owned(), Value::to_string)
        };
        let values = paths
            .into_iter()
            .filter(|path| before.get(*path) != now.get(*path) && !is_told(path))
            .map(|path| (path.clone(), [shown(&before, path), shown(&now, path)]))
            .collect();
        Self {
            natives,
            places,
            values,
        }
    }

    fn report(&self) -> String {
        let mut out = String::new();
        for (name, verdict) in &self.natives {
            let _ = writeln!(out, "{:<12} {name}", verdict.label());
        }
        if !self.places.is_empty() {
            let rva = |rva: Option<u64>| rva.map_or("absent".to_owned(), |it| format!("{it:#x}"));
            out.push_str("\nwhere the natives are:\n");
            for (name, [old, new]) in &self.places {
                let _ = writeln!(out, "{name}: {} -> {}", rva(*old), rva(*new));
            }
        }
        out.push_str("\nother values that changed:\n");
        for (path, [old, new]) in &self.values {
            let _ = writeln!(out, "{path}: {old} -> {new}");
        }
        out
    }

    fn verdict(&self, allow_missing: bool) -> anyhow::Result<()> {
        let lost = [Verdict::Missing, Verdict::IdChanged];
        let lost = self.natives.iter().filter(|(_, it)| lost.contains(it));
        let lost: Vec<_> = lost.map(|(name, _)| name.as_str()).collect();
        anyhow::ensure!(
            lost.is_empty() || allow_missing,
            "natives the client calls are gone or have another id: {}",
            lost.join(", ")
        );
        Ok(())
    }
}

/// Every value that is no table, by the path to it.
fn leaves(table: &Table) -> BTreeMap<String, Value> {
    fn walk(table: &Table, prefix: &str, out: &mut BTreeMap<String, Value>) {
        for (key, value) in table {
            let path = format!("{prefix}{key}");
            match value {
                Value::Table(inner) => walk(inner, &format!("{path}."), out),
                _ => _ = out.insert(path, value.clone()),
            }
        }
    }
    let mut out = BTreeMap::new();
    walk(table, "", &mut out);
    out
}

/// The new file with everything the old one has: what it does not say is still to be measured.
fn skeleton(old: &Table, new: &Table) -> Table {
    let mut out = new.clone();
    for (key, value) in old {
        let new = new.get(key);
        let value = match value {
            Value::Table(old) => {
                let empty = Table::new();
                skeleton(old, new.and_then(Value::as_table).unwrap_or(&empty)).into()
            }
            _ => new.cloned().unwrap_or_else(|| TO_MEASURE.into()),
        };
        out.insert(key.clone(), value);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const OLD: &str = r#"
        id = "1-a"
        [scan]
        min_bound_natives = 6800
        id_window = 14
        [spawn]
        pin_rva = "0x10"
        status_offset = 18
        [spawn.ped]
        task_type = "0x50"
        [natives.STAYS]
        id = "0x1"
        args_cells = 2
        [natives.MOVES]
        id = "0x2"
        [natives.GOES]
        id = "0x3"
        [natives.FORGOTTEN]
        id = "0x4"
    "#;
    const NEW: &str = r#"
        id = "2-b"
        [scan]
        min_bound_natives = 6900
        id_window = 14
        [spawn]
        pin_rva = "0x20"
        [spawn.ped]
        task_type = "0x51"
        [natives.STAYS]
        id = "0x01"
        args_cells = 3
        [natives.MOVES]
        id = "0x22"
        [natives.COMES]
        id = "0x5"
    "#;

    fn table(text: &str) -> Table {
        text.parse().expect("TOML")
    }

    fn verdicts(dumps: Option<&[Dump; 2]>) -> Vec<(String, Verdict)> {
        Diff::of(&table(OLD), &table(NEW), dumps).natives
    }

    #[test]
    fn diff_reports_same_changed_missing_and_new() {
        let expected = |forgotten| {
            [
                ("STAYS", Verdict::Same),
                ("MOVES", Verdict::IdChanged),
                ("GOES", Verdict::Missing),
                ("FORGOTTEN", forgotten),
            ]
            .map(|(name, verdict)| (name.to_owned(), verdict))
        };
        assert_eq!(verdicts(None), expected(Verdict::Missing));
        let old = "STAYS 0x1 0x100\nMOVES 0x2 0x200\n- 0x9 0x900\nFORGOTTEN 0x4 0x400";
        let new = "- 0x1 0x110\n- 0x22 0x220\n- 0x4 0x440\n";
        let dumps = [old, new].map(|text| parse_dump(text).expect("a dump"));
        assert_eq!(verdicts(Some(&dumps)), expected(Verdict::NewInDump));
        let report = Diff::of(&table(OLD), &table(NEW), Some(&dumps)).report();
        for line in [
            "new in dump  FORGOTTEN\n",
            "FORGOTTEN: 0x400 -> 0x440\n",
            "GOES: absent -> absent\n",
            "MOVES: 0x200 -> 0x220\n",
            "STAYS: 0x100 -> 0x110\n",
        ] {
            assert!(report.contains(line), "{line} in\n{report}");
        }
        assert!(parse_dump("STAYS 1 0x100").is_err());
    }

    #[test]
    fn exit_code_is_one_when_a_called_native_disappears() {
        let with = |natives: &str| table(&format!("id = \"1-a\"\n{natives}"));
        let [one, other] = ["[natives.A]\nid = \"0x1\"", "[natives.A]\nid = \"0x2\""].map(with);
        assert!(Diff::of(&one, &one, None).verdict(false).is_ok());
        // One more is no loss.
        assert!(Diff::of(&with(""), &one, None).verdict(false).is_ok());
        for new in [&with(""), &other] {
            let error = Diff::of(&one, new, None).verdict(false).expect_err("lost");
            assert!(error.to_string().ends_with(": A"), "{error}");
        }
    }

    #[test]
    fn allow_missing_makes_it_zero() {
        let diff = Diff::of(&table(OLD), &table(NEW), None);
        assert!(diff.verdict(false).is_err());
        assert!(diff.verdict(true).is_ok());
    }

    #[test]
    fn skeleton_is_all_to_measure() {
        let old = table(OLD);
        let empty = leaves(&skeleton(&old, &Table::new()));
        assert_eq!(empty.len(), leaves(&old).len());
        assert!(empty.values().all(|it| it.as_str() == Some(TO_MEASURE)));

        // What somebody filled in already stays.
        let filled = leaves(&skeleton(&old, &table(NEW)));
        assert_eq!(filled["natives.MOVES.id"].as_str(), Some("0x22"));
        assert_eq!(filled["natives.COMES.id"].as_str(), Some("0x5"));
        assert_eq!(filled["natives.GOES.id"].as_str(), Some(TO_MEASURE));
        assert_eq!(filled["spawn.status_offset"].as_str(), Some(TO_MEASURE));
    }

    #[test]
    fn scan_and_offset_changes_are_listed() {
        let report = Diff::of(&table(OLD), &table(NEW), None).report();
        for line in [
            "scan.min_bound_natives: 6800 -> 6900\n",
            "spawn.pin_rva: \"0x10\" -> \"0x20\"\n",
            "spawn.status_offset: 18 -> absent\n",
            "spawn.ped.task_type: \"0x50\" -> \"0x51\"\n",
            "natives.STAYS.args_cells: 2 -> 3\n",
        ] {
            assert!(report.contains(line), "{line} in\n{report}");
        }
        assert!(!report.contains("id_window"));
    }

    #[test]
    fn the_committed_file_does_not_differ_from_itself() {
        let raw = include_str!("../../data/builds/1794606036-7e4cf638cd8febe3.toml");
        let build = table(raw);
        let diff = Diff::of(&build, &build, None);
        assert!(diff.natives.len() >= 30);
        assert!(diff.values.is_empty());
        assert!(diff.verdict(false).is_ok());
        assert_eq!(skeleton(&build, &build), build);
    }

    /// A PE file with its CodeView record in a section, which has another place in the file than in
    /// memory. `at` is where the section is.
    fn pe(len: usize, at: usize) -> Vec<u8> {
        const NT: usize = 0x80;
        const OPTIONAL: usize = NT + 24;
        const SECTION: usize = OPTIONAL + 240;
        let mut bytes = vec![0; len];
        let mut put = |at: usize, value: &[u8]| bytes[at..at + value.len()].copy_from_slice(value);
        put(0, b"MZ");
        put(0x3c, &(NT as u32).to_le_bytes());
        put(NT, b"PE\0\0");
        put(NT + 6, &1_u16.to_le_bytes());
        put(NT + 8, &1_794_606_036_u32.to_le_bytes());
        put(NT + 20, &240_u16.to_le_bytes());
        put(OPTIONAL, &0x20b_u16.to_le_bytes());
        put(OPTIONAL + 56, &0x3000_u32.to_le_bytes());
        put(OPTIONAL + 60, &0x400_u32.to_le_bytes());
        put(OPTIONAL + 108, &16_u32.to_le_bytes());
        put(OPTIONAL + 112 + 6 * 8, &0x2000_u32.to_le_bytes());
        put(OPTIONAL + 112 + 6 * 8 + 4, &28_u32.to_le_bytes());
        put(SECTION, b".rdata");
        for (field, value) in [(8, 0x200_u32), (12, 0x2000), (16, 0x200), (20, 0x400)] {
            put(SECTION + field, &value.to_le_bytes());
        }
        let name = b"game_scarlett_master.pdb\0";
        put(at + 12, &2_u32.to_le_bytes());
        put(at + 16, &(24 + name.len() as u32).to_le_bytes());
        put(at + 20, &0x2040_u32.to_le_bytes());
        put(at + 0x40, b"RSDS");
        put(at + 0x44, &[7; 16]);
        put(at + 0x54, &3_u32.to_le_bytes());
        put(at + 0x58, name);
        bytes
    }

    #[test]
    fn build_id_matches_the_loader() {
        let mapped = pe(0x3000, 0x2000);
        // SAFETY: `mapped` holds exactly `len` readable bytes and outlives the image.
        let image = unsafe { sixm_gta6::Image::from_mapped(mapped.as_ptr(), mapped.len()) };
        let loaded = BuildId::compute(&image.expect("an image")).expect("an identity");
        let file = pe(0x600, 0x400);
        let offline = BuildId::of_file(&file).expect("an identity");
        assert_eq!(offline, loaded);
        assert_eq!((offline.guid, offline.age), ([7; 16], 3));

        let start = table(&identity(&offline));
        assert_eq!(start["id"].as_str(), Some(&*offline.stem()));
        for len in [0, 0x40, 0x90, 0x300, 0x500] {
            assert!(BuildId::of_file(&file[..len]).is_err(), "{len}");
        }
    }
}
