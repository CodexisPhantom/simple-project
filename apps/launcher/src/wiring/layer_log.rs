//! What the layer prints during a start, one file per start (#509). The layer writes into the file
//! itself, with nothing of the launcher between them, so it never waits for the launcher.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

/// The starts whose output stays.
const KEPT: usize = 3;
/// A file over this size is cut to its newest [`TAIL`] bytes.
pub(super) const MAX_BYTES: u64 = 8 * 1024 * 1024;
pub(super) const TAIL: u64 = 1024 * 1024;

/// Not under `logs`, which every report takes: these go in only when the player says so.
fn folder(data: &Path) -> PathBuf {
    data.join("layer-logs")
}

/// The files, the newest first.
pub(super) fn files(data: &Path) -> Vec<PathBuf> {
    let entries = fs::read_dir(folder(data)).into_iter().flatten().flatten();
    let mut files: Vec<_> = entries
        .map(|it| it.path())
        .filter(|it| it.extension().is_some_and(|it| it == "log"))
        .collect();
    files.sort_unstable_by(|a, b| b.cmp(a));
    files
}

/// The file for a new start. Of the older ones only the newest stay.
pub(super) fn create(data: &Path) -> io::Result<(File, PathBuf)> {
    fs::create_dir_all(folder(data))?;
    for old in files(data).into_iter().skip(KEPT - 1) {
        // One that cannot go now goes with a later start.
        let _ = fs::remove_file(old);
    }
    let now = SystemTime::now().duration_since(UNIX_EPOCH);
    let millis = now.unwrap_or_default().as_millis();
    let path = folder(data).join(format!("start-{millis:013}.log"));
    // Appending, so that the layer writes at the new end after a cut.
    let file = OpenOptions::new().append(true).create(true).open(&path)?;
    Ok((file, path))
}

/// Cuts a file that has grown past `max` bytes down to the full lines in its newest `tail`: the clean-up
/// of a report does not know half a secret.
// shortcut: only while the launcher watches the game; a layer that outlives the launcher writes on
// until the game ends, which needs a limit of the system if it ever matters.
pub(super) fn cut(path: &Path, max: u64, tail: u64) -> io::Result<()> {
    if fs::metadata(path)?.len() <= max {
        return Ok(());
    }
    let mut file = OpenOptions::new().read(true).write(true).open(path)?;
    let mut kept = Vec::new();
    file.seek(SeekFrom::End(-(tail as i64)))?;
    file.read_to_end(&mut kept)?;
    let start = kept.iter().position(|it| *it == b'\n');
    let start = start.map_or(kept.len(), |it| it + 1);
    file.set_len(0)?;
    let mut end = OpenOptions::new().append(true).open(path)?;
    end.write_all(&kept[start..])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_start_has_its_own_file_and_old_and_large_ones_give_way() {
        let data = std::env::temp_dir().join(format!("sixm-layer-log-{}", std::process::id()));
        let _ = fs::remove_dir_all(&data);
        fs::create_dir_all(folder(&data)).expect("a folder");
        for age in 1..=5 {
            fs::write(
                folder(&data).join(format!("start-000000000000{age}.log")),
                "old",
            )
            .expect("a file");
        }

        let (mut layer, path) = create(&data).expect("a file");
        let kept = files(&data);
        assert_eq!(kept.len(), KEPT);
        assert_eq!(kept[0], path);
        assert!(kept[1].ends_with("start-0000000000005.log"), "{kept:?}");

        layer
            .write_all(b"the first lines\nthe last\n")
            .expect("written");
        cut(&path, 100, 12).expect("small enough");
        assert_eq!(fs::metadata(&path).expect("a file").len(), 25);
        cut(&path, 20, 12).expect("cut");
        layer.write_all(b"and on\n").expect("written");
        let text = fs::read_to_string(&path).expect("a file");
        assert_eq!(text, "the last\nand on\n");
        fs::remove_dir_all(&data).expect("removed");
    }
}
