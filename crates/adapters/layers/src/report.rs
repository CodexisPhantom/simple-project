//! The diagnostics report: one zip with what helps to find out what went wrong (observability.md §8).
//!
//! [`collect`] looks what there is, so that the launcher can show it before anything is written.
//! [`Report::write`] writes it. Every text goes through the [privacy pass](crate::privacy). What is
//! missing, left out or cut short is a line in `manifest.txt`: a report never fails for a file that
//! cannot be read. Nothing here sends anything anywhere.

use std::fmt::Write as _;
use std::fs::{self, File};
use std::io::{self, Read, Seek, SeekFrom, Write as _};
use std::path::{Path, PathBuf};
use std::thread;
use std::time::{Duration, SystemTime};

use serde_json::Value;
use time::OffsetDateTime;
use zip::ZipWriter;
use zip::write::SimpleFileOptions;

use crate::error::{Error, Result};
use crate::privacy::{scrub, scrub_values, ticket_of};

/// How much goes into a report.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Caps {
    /// All files together, before they are compressed.
    pub total_bytes: u64,
    /// One text. Of a longer one the end is taken, where the failure is.
    pub per_text_bytes: u64,
}

const MB: u64 = 1024 * 1024;
/// The caps of observability.md §8. A log of a day is about 7 MB.
pub const CAPS: Caps = Caps {
    total_bytes: 100 * MB,
    per_text_bytes: 16 * MB,
};
const CRASH_RECORDS: usize = 5;
const DUMPS: usize = 2;
/// A game that runs may hold a file for a moment.
const RETRY_AFTER: Duration = Duration::from_millis(250);

/// What the user wants to give away, and where it is.
#[derive(Clone, Debug, Default)]
pub struct ReportRequest {
    /// The folder of SixM: `%LOCALAPPDATA%\SixM`.
    pub data_dir: PathBuf,
    /// The folder of the launcher, which is another one where the client runs under Proton.
    pub launcher_dir: PathBuf,
    /// The launch file of the last start, if there was one.
    pub launch: Option<PathBuf>,
    /// The log of the layer, and folders with logs of it.
    pub layer_logs: Vec<PathBuf>,
    /// What the launcher knows about the machine, as text.
    pub machine: String,
    /// Dumps hold what was in the memory of the game, and nobody can take the secrets out.
    pub include_dumps: bool,
    /// A recording holds what other players did and said.
    pub include_recording: bool,
}

/// What a file is, in the order in which it is left out when there is too much.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Weight {
    Recording,
    OlderDump,
    YesterdaysLog,
    Other,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Form {
    Text,
    Json,
    /// Becomes JSON in the report, so that no secret hides in the way it is written.
    Toml,
    Binary,
}

/// A file for the report.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    /// Its name in the zip.
    pub name: String,
    /// How many bytes of it are taken.
    pub size: u64,
    source: PathBuf,
    form: Form,
    weight: Weight,
}

impl Entry {
    /// Whether it goes in as it is, with whatever it holds.
    pub fn is_binary(&self) -> bool {
        self.form == Form::Binary
    }
}

/// What a report will hold.
#[derive(Clone, Debug)]
pub struct Report {
    entries: Vec<Entry>,
    /// The lines of `manifest.txt` about what is not in it.
    notes: Vec<String>,
    launch: Option<PathBuf>,
    machine: String,
    made: OffsetDateTime,
}

/// Looks for everything that belongs into a report.
pub fn collect(request: &ReportRequest, now: SystemTime, caps: Caps) -> Report {
    let mut finder = Finder {
        caps,
        entries: Vec::new(),
        notes: Vec::new(),
    };
    let made = OffsetDateTime::from(now);
    finder.sixm_logs(&request.data_dir.join("logs"), made);
    if request.launcher_dir != request.data_dir {
        finder.sixm_logs(&request.launcher_dir.join("logs"), made);
    }
    let mut dumps = vec![request.data_dir.join("dumps")];
    if request.launcher_dir != request.data_dir {
        dumps.push(request.launcher_dir.join("dumps"));
    }
    finder.dumps(&dumps, request.include_dumps);
    finder.sessions(
        &request.data_dir.join("sessions"),
        request.include_recording,
    );
    let status = request.data_dir.join("status").join("sixm-client.json");
    finder.one("client status", Some(&status), "status.json", Form::Json);
    let config = request.data_dir.join("config.toml");
    finder.one("settings", Some(&config), "config.json", Form::Toml);
    finder.one(
        "launch file",
        request.launch.as_deref(),
        "launch.json",
        Form::Json,
    );
    finder.layer_logs(&request.layer_logs);
    finder.fit();
    Report {
        entries: finder.entries,
        notes: finder.notes,
        launch: request.launch.clone(),
        machine: request.machine.clone(),
        made,
    }
}

impl Report {
    /// The files that go in, for the user to see before.
    pub fn entries(&self) -> &[Entry] {
        &self.entries
    }

    /// How large they are together. The zip is smaller.
    pub fn size(&self) -> u64 {
        self.entries.iter().map(|it| it.size).sum()
    }

    /// Writes the zip into the first of `folders` that takes it, and returns where it is.
    pub fn write(&self, folders: &[PathBuf]) -> Result<PathBuf> {
        let made = self.made;
        let (date, time) = (made.date(), made.time());
        let name = format!(
            "sixm-report-{date}T{:02}{:02}{:02}Z.zip",
            time.hour(),
            time.minute(),
            time.second()
        );
        let mut last = io::Error::from(io::ErrorKind::NotFound);
        for folder in folders {
            let path = folder.join(&name);
            // Not under its name before it is whole.
            let part = folder.join(format!("{name}.part"));
            let written = fs::create_dir_all(folder)
                .and_then(|()| File::create(&part))
                .and_then(|file| self.write_zip(file))
                .and_then(|()| fs::rename(&part, &path));
            match written {
                Ok(()) => return Ok(path),
                Err(error) => last = error,
            }
            // Of the two errors the first one says more.
            let _ = fs::remove_file(&part);
        }
        Err(Error::Report(last))
    }

    fn write_zip(&self, file: File) -> io::Result<()> {
        let mut zip = ZipWriter::new(file);
        let options = SimpleFileOptions::default().large_file(false);
        let launch = self.launch.as_ref().and_then(|it| fs::read(it).ok());
        let launch = launch.and_then(|it| serde_json::from_slice::<Value>(&it).ok());
        let secrets = launch.as_ref().map(ticket_of).unwrap_or_default();

        let mut lines = format!("SixM diagnostics report, {} UTC\n\n", self.made.date());
        let machine = scrub(&self.machine, &secrets);
        zip.start_file("machine.txt", options)?;
        zip.write_all(machine.text.as_bytes())?;
        for entry in &self.entries {
            let line = match entry.read(&secrets) {
                Ok((bytes, count)) => {
                    zip.start_file(&entry.name, options)?;
                    zip.write_all(&bytes)?;
                    entry.line(bytes.len(), count)
                }
                Err(error) => format!("skipped: {}, {error}", entry.name),
            };
            // A name can hold the name of the user.
            lines.push_str(&scrub(&line, &secrets).text);
            lines.push('\n');
        }
        for note in &self.notes {
            lines.push_str(&scrub(note, &secrets).text);
            lines.push('\n');
        }
        zip.start_file("manifest.txt", options)?;
        zip.write_all(lines.as_bytes())?;
        zip.finish()?.sync_all()
    }
}

impl Entry {
    /// What goes into the zip, and how much was taken out of it.
    fn read(&self, secrets: &[String]) -> io::Result<(Vec<u8>, usize)> {
        let bytes = self.bytes().or_else(|_| {
            thread::sleep(RETRY_AFTER);
            self.bytes()
        })?;
        let (text, count) = match self.form {
            Form::Binary => return Ok((bytes, 0)),
            Form::Text => (String::from_utf8_lossy(&bytes).into_owned(), 0),
            Form::Json => fields(serde_json::from_slice(&bytes)?)?,
            Form::Toml => {
                let text = String::from_utf8_lossy(&bytes);
                // The error would show the line, which may be the one with the secret.
                let settings = toml::from_str(&text);
                fields(settings.map_err(|_| io::Error::other("it is no TOML"))?)?
            }
        };
        let scrubbed = scrub(&text, secrets);
        Ok((scrubbed.text.into_bytes(), count + scrubbed.count))
    }

    /// The end of the file, as much as was announced. A log may have grown since.
    fn bytes(&self) -> io::Result<Vec<u8>> {
        let mut file = File::open(&self.source)?;
        let length = file.metadata()?.len();
        let start = match self.form {
            Form::Text => length.saturating_sub(self.size),
            _ => 0,
        };
        file.seek(SeekFrom::Start(start))?;
        let mut bytes = Vec::new();
        file.take(self.size).read_to_end(&mut bytes)?;
        if start > 0 {
            // Half a line could be the half without the name of the secret.
            let line = bytes.iter().position(|it| *it == b'\n');
            bytes.drain(..line.map_or(bytes.len(), |it| it + 1));
        }
        Ok(bytes)
    }

    fn line(&self, bytes: usize, count: usize) -> String {
        let mut line = format!("{}: {bytes} bytes", self.name);
        // Writing to a text cannot fail.
        let _ = match self.form {
            Form::Binary => write!(line, ", binary, may hold secrets"),
            _ => write!(line, ", {count} redacted"),
        };
        line
    }
}

/// The document without the values of its secret fields, a field per line.
fn fields(mut document: Value) -> io::Result<(String, usize)> {
    let count = scrub_values(&mut document);
    Ok((serde_json::to_string_pretty(&document)?, count))
}

struct Finder {
    caps: Caps,
    entries: Vec<Entry>,
    notes: Vec<String>,
}

impl Finder {
    fn add(&mut self, name: String, file: Found, form: Form, weight: Weight) {
        let mut size = file.size;
        if form == Form::Text && size > self.caps.per_text_bytes {
            size = self.caps.per_text_bytes;
            let note = format!("cut short: {name}, the last {size} of {} bytes", file.size);
            self.notes.push(note);
        }
        self.entries.push(Entry {
            name,
            size,
            source: file.path,
            form,
            weight,
        });
    }

    fn missing(&mut self, what: &str) {
        self.notes.push(format!("missing: {what}"));
    }

    fn one(&mut self, what: &str, path: Option<&Path>, name: &str, form: Form) {
        match path.and_then(Found::at) {
            Some(file) => self.add(name.to_owned(), file, form, Weight::Other),
            None => self.missing(what),
        }
    }

    /// The logs of today and yesterday, of every program of SixM. The day is in their name.
    fn sixm_logs(&mut self, folder: &Path, now: OffsetDateTime) {
        let today = now.date().to_string();
        let yesterday = now.date().previous_day().map(|it| it.to_string());
        let before = self.entries.len();
        for role in folders_in(folder) {
            let role_name = name_of(&role);
            for file in files_in(&role) {
                let file_name = name_of(&file.path);
                let is_of = |day: &str| file_name.contains(&format!(".{day}."));
                let weight = if is_of(&today) {
                    Weight::Other
                } else if yesterday.as_deref().is_some_and(is_of) {
                    Weight::YesterdaysLog
                } else {
                    continue;
                };
                let name = format!("logs/{role_name}/{file_name}");
                self.add(name, file, Form::Text, weight);
            }
        }
        if self.entries.len() == before {
            self.missing("logs of today and yesterday");
        }
    }

    fn dumps(&mut self, folders: &[PathBuf], include_dumps: bool) {
        let newest = |ending, count| {
            let files = folders.iter().flat_map(|it| files_in(it));
            let files = files.filter(|it| it.path.extension().is_some_and(|it| it == ending));
            newest_first(files.collect()).into_iter().take(count)
        };
        let before = self.entries.len();
        for file in newest("txt", CRASH_RECORDS) {
            let name = format!("dumps/{}", name_of(&file.path));
            self.add(name, file, Form::Text, Weight::Other);
        }
        if self.entries.len() == before {
            self.missing("crash records");
        }
        let dumps = newest("dmp", DUMPS);
        if !include_dumps {
            let count = dumps.len();
            self.notes
                .push(format!("left out by the user: {count} minidumps"));
            return;
        }
        if dumps.len() == 0 {
            self.missing("minidumps");
        }
        for (index, file) in dumps.enumerate() {
            let name = format!("dumps/{}", name_of(&file.path));
            let weight = match index {
                0 => Weight::Other,
                _ => Weight::OlderDump,
            };
            self.add(name, file, Form::Binary, weight);
        }
    }

    /// The newest recording, and the result of the exit test next to it.
    fn sessions(&mut self, folder: &Path, include_recording: bool) {
        let is_recording = |it: &Found| it.path.extension().is_some_and(|it| it == "sixmrec");
        let sessions = folders_in(folder).into_iter();
        let recordings = sessions.flat_map(|it| files_in(&it)).filter(is_recording);
        let newest = newest_first(recordings.collect()).into_iter().next();
        let result = newest.as_ref().and_then(|it| it.path.parent());
        let result = result.map(|it| it.join("exit-test.json"));
        self.one("exit test", result.as_deref(), "exit-test.json", Form::Json);
        match newest {
            None => self.missing("recordings"),
            Some(_) if !include_recording => {
                let note =
                    "left out by the user: a recording, which holds the data of other players";
                self.notes.push(note.to_owned());
            }
            Some(file) => {
                let name = format!("recording/{}", name_of(&file.path));
                self.add(name, file, Form::Binary, Weight::Recording);
            }
        }
    }

    fn layer_logs(&mut self, paths: &[PathBuf]) {
        let files = paths.iter().flat_map(|path| match path.is_dir() {
            true => files_in(path),
            false => Found::at(path).into_iter().collect(),
        });
        let files: Vec<_> = files.collect();
        if files.is_empty() {
            self.missing("log of the layer");
        }
        for file in files {
            let name = format!("layer/{}", name_of(&file.path));
            self.add(name, file, Form::Text, Weight::Other);
        }
    }

    /// Leaves out what matters least until the rest is small enough. Of the same kind the largest
    /// goes first.
    fn fit(&mut self) {
        loop {
            let total: u64 = self.entries.iter().map(|it| it.size).sum();
            if total <= self.caps.total_bytes {
                return;
            }
            let order = |it: &(usize, &Entry)| (it.1.weight, u64::MAX - it.1.size);
            let Some((index, _)) = self.entries.iter().enumerate().min_by_key(order) else {
                return;
            };
            let entry = self.entries.remove(index);
            let note = format!("dropped for its size: {}, {} bytes", entry.name, entry.size);
            self.notes.push(note);
        }
    }
}

/// A file on the disk.
struct Found {
    path: PathBuf,
    size: u64,
    changed: SystemTime,
}

impl Found {
    /// `None` for a folder, and for a link: it could lead to a file that is not for a report.
    fn at(path: &Path) -> Option<Self> {
        let facts = fs::symlink_metadata(path).ok().filter(|it| it.is_file())?;
        Some(Self {
            path: path.to_owned(),
            size: facts.len(),
            changed: facts.modified().unwrap_or(SystemTime::UNIX_EPOCH),
        })
    }
}

/// The paths in a folder, by name. None when it cannot be read.
fn paths_in(folder: &Path) -> Vec<PathBuf> {
    let entries = fs::read_dir(folder).into_iter().flatten().flatten();
    let mut paths: Vec<_> = entries.map(|it| it.path()).collect();
    paths.sort();
    paths
}

fn files_in(folder: &Path) -> Vec<Found> {
    let paths = paths_in(folder);
    paths.iter().filter_map(|it| Found::at(it)).collect()
}

fn folders_in(folder: &Path) -> Vec<PathBuf> {
    let is_folder = |it: &PathBuf| fs::symlink_metadata(it).is_ok_and(|it| it.is_dir());
    paths_in(folder).into_iter().filter(is_folder).collect()
}

fn newest_first(mut files: Vec<Found>) -> Vec<Found> {
    files.sort_by_key(|it| std::cmp::Reverse(it.changed));
    files
}

fn name_of(path: &Path) -> String {
    let name = path.file_name().unwrap_or_default();
    name.to_string_lossy().into_owned()
}
