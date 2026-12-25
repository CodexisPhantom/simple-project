//! `sixm://` links on a Linux desktop: a desktop entry of this user, which `xdg-mime` makes the
//! one that opens them (M10-006).

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;

use super::base_folder;

const ENTRY: &str = "sixm-launcher.desktop";

/// The folders of this user that the desktop reads.
struct Desktop<'a> {
    /// `$XDG_DATA_HOME`.
    data: PathBuf,
    /// `$XDG_CONFIG_HOME`.
    config: PathBuf,
    /// Runs `xdg-mime` with these arguments, and returns what it prints.
    xdg_mime: &'a dyn Fn(&[&str]) -> io::Result<String>,
}

/// Makes `program` open the `scheme` links of this user.
pub(crate) fn register_links(scheme: &str, program: &Path) -> io::Result<()> {
    Desktop::of_this_user()?.register(scheme, program)
}

/// Removes the entry if it still starts `program`, and with it what says that it opens the links.
pub(crate) fn unregister_links(scheme: &str, program: &Path) -> io::Result<()> {
    Desktop::of_this_user()?.unregister(scheme, program)
}

fn xdg_mime(args: &[&str]) -> io::Result<String> {
    let out = Command::new("xdg-mime").args(args).output()?;
    if !out.status.success() {
        let why = String::from_utf8_lossy(&out.stderr);
        return Err(io::Error::other(format!("xdg-mime: {}", why.trim())));
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_owned())
}

impl Desktop<'static> {
    fn of_this_user() -> io::Result<Self> {
        let folder = |variable, fallback| {
            let home = std::env::var_os("HOME");
            base_folder(std::env::var_os(variable), home, fallback)
                .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "there is no home folder"))
        };
        Ok(Self {
            data: folder("XDG_DATA_HOME", ".local/share")?,
            config: folder("XDG_CONFIG_HOME", ".config")?,
            xdg_mime: &xdg_mime,
        })
    }
}

impl Desktop<'_> {
    fn entry(&self) -> PathBuf {
        self.data.join("applications").join(ENTRY)
    }

    /// Changes nothing when it is all there already.
    fn register(&self, scheme: &str, program: &Path) -> io::Result<()> {
        let kind = format!("x-scheme-handler/{scheme}");
        let text = format!(
            "[Desktop Entry]\nType=Application\nName=SixM\nExec={}\nTerminal=false\n\
             Categories=Game;\nMimeType={kind};\n",
            exec(program)?
        );
        let entry = self.entry();
        if fs::read_to_string(&entry).ok().as_deref() != Some(&text) {
            fs::create_dir_all(self.data.join("applications"))?;
            replace_text(&entry, &text)?;
        }
        // The answer alone is not enough: with no list naming one, `xdg-mime` gives any entry that
        // claims the links, and GLib (GNOME) then finds none. Not asked for every time, because
        // `default` writes the user's list anew.
        if (self.xdg_mime)(&["query", "default", &kind])? != ENTRY || !self.listed(&kind)? {
            (self.xdg_mime)(&["default", ENTRY, &kind])?;
        }
        Ok(())
    }

    /// The lists of this user that say which entry opens what.
    fn lists(&self) -> [PathBuf; 2] {
        [
            self.config.join("mimeapps.list"),
            self.data.join("applications").join("mimeapps.list"),
        ]
    }

    /// Whether a list names our entry as the default of `kind`.
    fn listed(&self, kind: &str) -> io::Result<bool> {
        let prefix = format!("{kind}=");
        for list in self.lists() {
            let text = match fs::read_to_string(list) {
                Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
                text => text?,
            };
            let ours = text
                .lines()
                .skip_while(|line| line.trim_end() != "[Default Applications]")
                .skip(1)
                .take_while(|line| !line.starts_with('['))
                .filter_map(|line| line.strip_prefix(&prefix))
                .any(|ids| ids.trim_end().split(';').next() == Some(ENTRY));
            if ours {
                return Ok(true);
            }
        }
        Ok(false)
    }

    fn unregister(&self, scheme: &str, program: &Path) -> io::Result<()> {
        let entry = self.entry();
        match fs::read_to_string(&entry) {
            Ok(text) => {
                let ours = format!("Exec={}", exec(program)?);
                if !text.lines().any(|line| line == ours) {
                    tracing::info!(path = %entry.display(), "the entry of another launcher stays");
                    return Ok(());
                }
                fs::remove_file(&entry)?;
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
        // `xdg-mime` has no way back, so its line is taken out of where it and the desktops write.
        let kind = format!("x-scheme-handler/{scheme}");
        for list in self.lists() {
            forget(&list, &kind)?;
        }
        Ok(())
    }
}

/// The `Exec` value that starts `program` with a link, quoted as the Desktop Entry Specification
/// wants it. Quotes only where they are needed: the plain `xdg-open` of desktops without their own
/// does not know them.
///
/// shortcut: two tools fall short of the specification, and nothing written here helps. That
/// `xdg-open` starts no quoted program, and GLib (GNOME) looks for the program before it takes `%%`
/// as `%`. An install in `~/.local/bin` needs neither; revisit if somebody's home folder does.
fn exec(program: &Path) -> io::Result<String> {
    const RESERVED: &str = " \t\n\r\"'\\><~|&;$*?#()`";
    let path = program.to_str().filter(|it| !it.contains('='));
    let path = path.ok_or_else(|| {
        let why = "a desktop entry cannot start a program in a folder with such a name";
        io::Error::new(io::ErrorKind::InvalidInput, why)
    })?;
    // `%` starts a field code.
    let path = path.replace('%', "%%");
    let argument = if path.contains(|it| RESERVED.contains(it)) {
        let mut quoted = String::from("\"");
        for character in path.chars() {
            if "\"`$\\".contains(character) {
                quoted.push('\\');
            }
            quoted.push(character);
        }
        quoted.push('"');
        quoted
    } else {
        path
    };
    // The whole value is a string of the file, which reads its own backslashes first.
    let value = argument
        .replace('\\', r"\\")
        .replace('\n', r"\n")
        .replace('\t', r"\t")
        .replace('\r', r"\r");
    Ok(format!("{value} %u"))
}

/// Takes our entry out of the lines of `kind` in a `mimeapps.list`, and leaves the rest as it is.
fn forget(list: &Path, kind: &str) -> io::Result<()> {
    let text = match fs::read_to_string(list) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        text => text?,
    };
    let prefix = format!("{kind}=");
    let kept: String = text
        .split_inclusive('\n')
        .filter_map(|line| {
            let ids = line.trim_end().strip_prefix(&prefix);
            let Some(ids) = ids.filter(|ids| ids.split(';').any(|id| id == ENTRY)) else {
                return Some(line.to_owned());
            };
            let others: String = ids
                .split(';')
                .filter(|id| !id.is_empty() && *id != ENTRY)
                .map(|id| format!("{id};"))
                .collect();
            (!others.is_empty()).then(|| format!("{prefix}{others}\n"))
        })
        .collect();
    if kept == text {
        return Ok(());
    }
    // A link to where somebody keeps their settings stays one.
    replace_text(&fs::canonicalize(list)?, &kept)
}

/// Writes `text` beside `file` and puts it in its place in one step, with the permissions that the
/// file had.
fn replace_text(file: &Path, text: &str) -> io::Result<()> {
    let mut staged = file.as_os_str().to_owned();
    staged.push(".sixm-new");
    let staged = PathBuf::from(staged);
    fs::write(&staged, text)?;
    if let Ok(found) = fs::metadata(file) {
        fs::set_permissions(&staged, found.permissions())?;
    }
    fs::rename(&staged, file)
}

#[cfg(test)]
mod tests;
