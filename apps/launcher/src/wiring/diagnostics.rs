//! Diagnostics: copies of the client, what it last said, and the report (launcher.md §6, §10).

use std::path::{Path, PathBuf};
use std::process::Command;
#[cfg(windows)]
use std::process::Stdio;
use std::rc::Rc;
use std::sync::PoisonError;
use std::time::SystemTime;
use std::{env, fs, io};

use sixm_layers::package;
use sixm_layers::process::require_closed;
use sixm_layers::report::{self, ReportRequest};
use sixm_layers::{ClientFiles, InstallPlan, ModsFolders, Shadowing, cef, install, shadow, status};
use sixm_security::services::ServicesError;
use zeroize::Zeroizing;

use super::{Shell, list};
use crate::config;
use crate::screens::{diagnostics, home};
use crate::ui::{App, Ask, ClientStatus, Notice, Problem, Question};

/// The lines of a log that fit the screen.
const LINES: usize = 20;

impl Shell {
    pub(super) fn listen_to_diagnostics(self: &Rc<Self>, app: &App) {
        let shell = Rc::clone(self);
        app.on_look_at_copies(move || shell.look_at_copies());
        let shell = Rc::clone(self);
        app.on_copy_paths(move || shell.copy_paths());
        let shell = Rc::clone(self);
        app.on_remove_copy(move |copy| {
            shell.app().set_ask(Ask {
                question: Question::RemoveCopy,
                subject: copy.path,
            });
        });
        let shell = Rc::clone(self);
        app.on_take_away(move || {
            shell.app().set_ask(Ask {
                question: Question::TakeAway,
                subject: "".into(),
            });
        });
        let shell = Rc::clone(self);
        app.on_prepare_report(move || shell.prepare_report());
        let shell = Rc::clone(self);
        app.on_write_report(move || shell.write_report());
        let shell = Rc::clone(self);
        app.on_drop_report(move || shell.drop_report());
        let shell = Rc::clone(self);
        app.on_send_report(move || {
            let app = shell.app();
            let question = if app.get_has_dumps() {
                Question::SendDump
            } else {
                Question::SendReport
            };
            app.set_ask(Ask {
                question,
                subject: app.get_report_written(),
            });
        });
    }

    /// Which copies of the client are in the mods folders, and what that means for the versions.
    pub(super) fn look_at_copies(self: &Rc<Self>) {
        let Some((_, _, folders)) = self.in_use() else {
            let app = self.app();
            app.set_mods_folders(list(Vec::new()));
            app.set_copies(list(Vec::new()));
            self.show_versions(|it| {
                it.client = None;
                it.has_looked = true;
            });
            return;
        };
        let names = folders
            .folders
            .iter()
            .map(|it| it.to_string_lossy().as_ref().into());
        self.app().set_mods_folders(list(names.collect()));
        self.wait(|it| it.copies = true);
        self.work(
            move || (shadow::scan(&folders, &[]), folders),
            |shell, (found, folders)| {
                shell.wait(|it| it.copies = false);
                shell.show_versions(|it| it.has_looked = true);
                match found {
                    Ok(found) => shell.show_copies(&found, &folders),
                    Err(error) => shell.failed(&error),
                }
            },
        );
    }

    fn show_copies(&self, found: &[Shadowing], folders: &ModsFolders) {
        let app = self.app();
        app.set_copies(list(diagnostics::copies(found, folders)));
        self.show_versions(|it| it.client = home::installed(found, folders));
    }

    fn copy_paths(&self) {
        let Some((_, _, folders)) = self.in_use() else {
            return;
        };
        let paths = folders.folders.iter().map(|it| it.display().to_string());
        self.app()
            .invoke_copy(paths.collect::<Vec<_>>().join("\n").into());
    }

    /// Deletes one copy of the client, after another look: only a file of SixM may go, and none that
    /// a game has loaded.
    pub(super) fn remove_copy(self: &Rc<Self>, path: PathBuf) {
        let Some((profile, root, folders)) = self.in_use() else {
            return;
        };
        let gone = path.to_string_lossy().as_ref().into();
        let probe = self.places.probe.clone();
        let job = move || {
            require_closed(&*probe, profile, &root)?;
            let found = shadow::scan(&folders, &[])?;
            let is_it = |copy: &Shadowing| copy.path == path && copy.is_ours;
            if !found.iter().any(is_it) {
                return Ok(());
            }
            let failed = |source| sixm_layers::Error::File {
                path: path.clone(),
                source,
            };
            fs::remove_file(&path).map_err(failed)?;
            tracing::info!(path = %path.display(), "copy removed");
            Ok(())
        };
        self.wait(|it| it.removing = gone);
        self.work(job, |shell, done| {
            shell.wait(|it| it.removing = "".into());
            match done {
                Ok(()) => shell.app().set_notice(Notice::CopyRemoved),
                Err(error) => shell.failed(&error),
            }
            shell.look_at_copies();
        });
    }

    /// Takes SixM out of the layer, and off this computer's links and sign-in. Without a layer whose
    /// folders are known, as on Linux so far, there is only the rest.
    pub(super) fn take_away(self: &Rc<Self>) {
        let layer = self.in_use();
        let probe = self.places.probe.clone();
        let bundles = self.places.data.join("cef");
        let job = move || {
            let mut files = install::Removed::default();
            if let Some((profile, root, folders)) = layer {
                require_closed(&*probe, profile, &root)?;
                files = match folders.client {
                    ClientFiles::Dll => install::uninstall(&InstallPlan::new(&folders), &[])?,
                    ClientFiles::Pengvin => package::uninstall(&folders)?,
                };
            }
            cef::remove_others(&bundles, None);
            Ok(files)
        };
        self.wait(|it| it.taking_away = true);
        self.work(job, |shell, done| {
            shell.wait(|it| it.taking_away = false);
            match done {
                Ok(files) => {
                    shell.app().set_notice(Notice::TakenAway);
                    tracing::info!(removed = ?files.removed, skipped = ?files.skipped, "SixM removed");
                    shell.change(|it| {
                        it.install = config::Install {
                            mods_folder: std::mem::take(&mut it.install.mods_folder),
                            ..config::Install::default()
                        };
                        it.cef = config::Cef::default();
                    });
                }
                Err(error) => shell.failed(&error),
            }
            shell.look_at_copies();
        });
        self.forget_links();
        self.sign_out();
    }

    /// What the client and the logs say right now.
    pub(super) fn look_at_status(self: &Rc<Self>) {
        let (own, folder) = (self.places.data.clone(), self.client_data());
        let job = move || {
            let status = status::read(&status_file(&folder));
            (status, newest_log(&folder, &own).unwrap_or_default())
        };
        self.work(job, |shell, (status, log)| {
            let app = shell.app();
            app.set_status(match status {
                Ok(status) => {
                    let shown = status.as_ref().map(diagnostics::status);
                    shell.show_versions(|it| it.status = status);
                    shown.unwrap_or_default()
                }
                Err(error) => ClientStatus {
                    is_there: true,
                    error: error.to_string().into(),
                    ..ClientStatus::default()
                },
            });
            app.set_log(log.into());
        });
    }

    fn prepare_report(self: &Rc<Self>) {
        let mut request = self.report_request();
        self.app().set_report_written("".into());
        self.app().set_report_sent("".into());
        let job = move || {
            request.machine += &graphics();
            report::collect(&request, SystemTime::now(), report::CAPS)
        };
        self.wait(|it| it.report = true);
        self.work(job, |shell, report| {
            shell.wait(|it| it.report = false);
            let app = shell.app();
            app.set_has_dumps(report.entries().iter().any(report::Entry::is_binary));
            app.set_report_size(diagnostics::size(report.size()).into());
            app.set_report(list(diagnostics::report(&report)));
            shell.state().report = Some(report);
        });
    }

    fn report_request(&self) -> ReportRequest {
        let wants = self.state().settings.report.clone();
        let data = self.client_data();
        let launch = data.join("launch");
        let files = [
            sixm_layers::handoff::USED_FILE,
            sixm_layers::handoff::PENDING_FILE,
        ];
        let mut files = files.into_iter().map(|it| launch.join(it));
        ReportRequest {
            launch: files.find(|it| it.exists()),
            layer_logs: match wants.include_layer_log {
                true => self.layer_logs(),
                false => Vec::new(),
            },
            machine: self.machine(),
            include_dumps: wants.include_dumps,
            // There is no recording that a player could want to give away yet.
            include_recording: false,
            launcher_dir: self.places.data.clone(),
            data_dir: data,
        }
    }

    /// What the launcher knows and no file says.
    fn machine(&self) -> String {
        let versions = self.app().get_versions();
        let mut lines = vec![
            format!("launcher: {}", env!("CARGO_PKG_VERSION")),
            format!("system: {} {}", env::consts::OS, env::consts::ARCH),
            format!("client: {}", versions.client.value),
        ];
        if let Some((profile, root, folders)) = self.in_use() {
            lines.push(format!("layer: {} in {}", profile.id, root.display()));
            for folder in &folders.folders {
                lines.push(format!("mods folder: {}", folder.display()));
            }
            for copy in shadow::scan(&folders, &[]).unwrap_or_default() {
                let wins = if copy.wins { ", loaded" } else { "" };
                let version = diagnostics::version(&copy);
                lines.push(format!("copy: {} {version}{wins}", copy.path.display()));
            }
            if let Some(switch) = &profile.mods.disable_env
                && let Ok(value) = env::var(&switch.name)
            {
                lines.push(format!("{}: {value}", switch.name));
            }
        }
        lines.join("\n") + "\n"
    }

    fn write_report(self: &Rc<Self>) {
        let Some(report) = self.state().report.take() else {
            return;
        };
        let folders = self.places.exports.clone();
        self.wait(|it| it.writing = true);
        self.work(
            move || report.write(&folders),
            |shell, written| {
                shell.wait(|it| it.writing = false);
                shell.drop_report();
                match written {
                    Ok(path) => {
                        tracing::info!(path = %path.display(), "report written");
                        reveal(&path);
                        shell
                            .app()
                            .set_report_written(path.to_string_lossy().as_ref().into());
                    }
                    Err(error) => shell.failed(&error),
                }
            },
        );
    }

    /// Sends the zip that was written last, after the user has said yes.
    pub(super) fn send_report(self: &Rc<Self>) {
        let session = self.state().session.clone();
        let (Some(Ok(services)), Some(session)) = (self.services.clone(), session) else {
            return;
        };
        let path = PathBuf::from(self.app().get_report_written().as_str());
        let job = move || -> Result<String, (String, bool)> {
            let refused = |error: ServicesError| (error.to_string(), error.is_session_over());
            let file = fs::File::open(path).map_err(|error| (error.to_string(), false))?;
            // Not for the whole upload: the way to a server needs the session too.
            let token = {
                let mut session = session.lock().unwrap_or_else(PoisonError::into_inner);
                Zeroizing::new(session.access_token().map_err(refused)?.to_owned())
            };
            let sent = services.client.upload_diagnostics(&token, &file);
            sent.map_err(refused)
        };
        self.wait(|it| it.sending = true);
        self.work(job, |shell, sent| {
            shell.wait(|it| it.sending = false);
            match sent {
                Ok(number) => {
                    tracing::info!(number, "report sent");
                    shell.app().set_report_sent(number.into());
                }
                Err((why, is_over)) => {
                    tracing::warn!(why, "report not sent");
                    if is_over {
                        shell.session_is_over();
                    }
                    shell.trouble(Problem::ReportNotSent, "", why);
                }
            }
        });
    }

    fn drop_report(&self) {
        self.state().report = None;
        self.app().set_report(list(Vec::new()));
    }

    /// An error of the layer crate as the window explains it.
    pub(super) fn failed(&self, error: &sixm_layers::Error) {
        use sixm_layers::Error;
        use sixm_layers::manifest::ManifestError;
        tracing::warn!(%error, "failed");
        if let Error::Manifest(ManifestError::LauncherTooOld(_)) = error {
            return self.ask_for_launcher("");
        }
        let (problem, subject) = match error {
            // A name with a first argument, as Linux tells the game from the window: the program.
            Error::LayerRuns { exe, .. } => {
                (Problem::LayerRuns, exe.split(' ').next().unwrap_or(exe))
            }
            Error::ModFile { .. } => (Problem::ModFile, ""),
            Error::WrongProcessor(_) | Error::NoClientInChannel => (Problem::NoClientOffered, ""),
            Error::Processes(_) => (Problem::Blind, ""),
            Error::NoUmu => (Problem::NoUmu, ""),
            Error::LayerNotSetUp(_) => (Problem::LayerNotSetUp, ""),
            Error::Report(_) => (Problem::ReportFailed, ""),
            Error::Source { .. } => (Problem::Offline, ""),
            Error::Length { .. }
            | Error::DigestMismatch { .. }
            | Error::Manifest(_)
            | Error::Archive { .. }
            | Error::ArchiveEntry { .. } => (Problem::UpdateRefused, ""),
            _ => (Problem::FolderRefused, ""),
        };
        self.trouble(problem, subject, error.to_string());
    }
}

/// Shows a file in Explorer. The window says where it is as well.
fn reveal(file: &Path) {
    if cfg!(windows)
        && let Err(error) = Command::new("explorer.exe")
            .arg("/select,")
            .arg(file)
            .spawn()
    {
        tracing::warn!(%error, "Explorer does not open");
    }
}

pub(super) fn status_file(folder: &Path) -> PathBuf {
    folder.join("status").join("sixm-client.json")
}

/// The end of the newest log: the one of the client, and before its first run the own one, in the
/// folder of the launcher.
fn newest_log(client: &Path, own: &Path) -> io::Result<String> {
    let newest = |folder: &Path, role: &str| {
        let files = fs::read_dir(folder.join("logs").join(role)).ok()?.flatten();
        files.max_by_key(|it| it.metadata().and_then(|it| it.modified()).ok())
    };
    let Some(file) = newest(client, "client").or_else(|| newest(own, "launcher")) else {
        return Ok(String::new());
    };
    let text = fs::read(file.path())?;
    // The last lines are in the last few kilobytes, whatever the size of the file.
    let end = &text[text.len().saturating_sub(16 * 1024)..];
    Ok(diagnostics::tail(&String::from_utf8_lossy(end), LINES))
}

/// The version of Windows, the graphics cards with their drivers, and when a driver last stopped
/// responding: a game that loses the card this way leaves no crash of its own.
#[cfg(windows)]
fn graphics() -> String {
    const ASK: &str = "\
        Get-CimInstance Win32_OperatingSystem -OperationTimeoutSec 5 | \
            ForEach-Object { \"windows: $($_.Version)\" }; \
        Get-CimInstance Win32_VideoController -OperationTimeoutSec 5 | \
            ForEach-Object { \"graphics: $($_.Name), driver $($_.DriverVersion)\" }; \
        Get-WinEvent -MaxEvents 5 -FilterHashtable @{ LogName = 'System'; ProviderName = 'Display'; \
            Id = 4101; StartTime = (Get-Date).AddDays(-7) } | \
            ForEach-Object { \"driver stopped responding: $($_.TimeCreated.ToUniversalTime().ToString('u'))\" }";
    // By its full path, as every program that the launcher starts (launcher.md §5).
    let root = env::var_os("SystemRoot").unwrap_or_else(|| r"C:\Windows".into());
    let shell = Path::new(&root).join(r"System32\WindowsPowerShell\v1.0\powershell.exe");
    let mut command = Command::new(shell);
    command.args(["-NoProfile", "-NonInteractive", "-Command", ASK]);
    command.stdin(Stdio::null());
    super::trip::hide_console(&mut command);
    match command.output() {
        // What it could not find out is not in there; the rest is worth having.
        Ok(said) => String::from_utf8_lossy(&said.stdout).into_owned(),
        Err(error) => format!("graphics: unknown, {error}\n"),
    }
}

#[cfg(not(windows))]
fn graphics() -> String {
    String::new()
}
