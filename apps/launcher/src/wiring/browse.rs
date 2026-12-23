//! The way to a folder, inside the window (launcher.md §11).

use std::fs::{self, DirEntry};
use std::path::{Path, PathBuf};
use std::rc::Rc;

use sixm_layers::Environment;
use sixm_layers::detect::detect;

use super::{Shell, list};
use crate::screens::setup;
use crate::ui::{App, Browsing, Notice, Spot, SpotKind, Wanted};

/// The program that a layer starts.
pub(super) const GAME: &str = "game_scarlett_master.exe";

/// Where the user is on the way.
#[derive(Default)]
pub(super) struct Way {
    folder: PathBuf,
    /// Goes up with every step, so that a slow folder does not come up after the user went on.
    step: u32,
}

struct Listing {
    folder: PathBuf,
    /// `None` when it cannot be opened.
    folders: Option<Vec<String>>,
    /// The layer or the game in it, or nothing.
    found: String,
}

/// Lists the first of `ways` that is there, or else the last one.
fn look(wanted: Wanted, ways: Vec<PathBuf>, environment: &Environment) -> Listing {
    // Explorer copies the path of a file as easily as the one of a folder.
    let mut ways = ways.into_iter().map(|it| match it.parent() {
        Some(above) if it.is_file() => above.to_owned(),
        _ => it,
    });
    let mut folder = ways.next().unwrap_or_default();
    while !folder.is_dir() {
        let Some(next) = ways.next() else { break };
        folder = next;
    }
    let found = match wanted {
        Wanted::Game if folder.join(GAME).is_file() => GAME.to_owned(),
        Wanted::Layer => setup::candidates(&[detect(&folder, environment)])
            .iter()
            .map(|it| it.name.as_str())
            .collect::<Vec<_>>()
            .join(", "),
        _ => String::new(),
    };
    Listing {
        folders: folders_in(&folder),
        folder,
        found,
    }
}

fn folders_in(folder: &Path) -> Option<Vec<String>> {
    let is_folder = |it: &DirEntry| {
        it.file_type()
            .is_ok_and(|kind| kind.is_dir() || (kind.is_symlink() && it.path().is_dir()))
    };
    let entries = fs::read_dir(folder).ok()?.flatten();
    let mut names: Vec<_> = entries
        .filter(|it| is_folder(it) && !is_hidden(it))
        .filter_map(|it| it.file_name().into_string().ok())
        .collect();
    names.sort_by_cached_key(|it| (it.starts_with('.'), it.to_lowercase()));
    Some(names)
}

/// What Explorer does not show either.
#[cfg(windows)]
fn is_hidden(entry: &DirEntry) -> bool {
    use std::os::windows::fs::MetadataExt;
    const HIDDEN_OR_SYSTEM: u32 = 0x2 | 0x4;
    entry
        .metadata()
        .is_ok_and(|it| it.file_attributes() & HIDDEN_OR_SYSTEM != 0)
}

/// The games of a Linux user are below a folder with a dot, so those are only the last ones.
#[cfg(not(windows))]
fn is_hidden(_: &DirEntry) -> bool {
    false
}

fn home(environment: &Environment) -> Option<PathBuf> {
    let variables = &environment.variables;
    let home = variables.get("USERPROFILE").or(variables.get("HOME"))?;
    Some(PathBuf::from(home))
}

/// Where a way can begin.
fn spots(environment: &Environment) -> Vec<(SpotKind, PathBuf)> {
    let mut spots = Vec::new();
    if let Some(home) = home(environment) {
        spots.push((SpotKind::Downloads, home.join("Downloads")));
        spots.push((SpotKind::Desktop, home.join("Desktop")));
        spots.push((SpotKind::Home, home));
    }
    if cfg!(windows) {
        let disks = ('C'..='Z').map(|it| PathBuf::from(format!("{it}:\\")));
        spots.extend(disks.map(|it| (SpotKind::Disk, it)));
    } else {
        spots.push((SpotKind::Disk, PathBuf::from("/")));
    }
    spots.retain(|(_, path)| path.is_dir());
    spots
}

fn text(path: &Path) -> slint::SharedString {
    path.to_string_lossy().as_ref().into()
}

impl Shell {
    pub(super) fn listen_to_browser(self: &Rc<Self>, app: &App) {
        let shell = Rc::clone(self);
        app.on_browse(move |wanted| shell.browse(wanted));
        let shell = Rc::clone(self);
        app.on_browse_to(move |path| {
            let way = shell.state().way.folder.join(path.trim().trim_matches('"'));
            shell.open_folder(vec![way]);
        });
        let shell = Rc::clone(self);
        app.on_browse_up(move || {
            let above = shell.state().way.folder.parent().map(Path::to_owned);
            if let Some(above) = above {
                shell.open_folder(vec![above]);
            }
        });
        let shell = Rc::clone(self);
        app.on_use_folder(move || {
            let folder = shell.state().way.folder.clone();
            match shell.app().get_browsing().wanted {
                Wanted::None => {}
                Wanted::Layer => shell.look_into(folder),
                Wanted::Game => shell.use_game(folder.join(GAME)),
            }
        });
        let shell = Rc::clone(self);
        app.on_stop_browsing(move || shell.stop_browsing());
    }

    /// Begins where the user was before, or where most of what they look for is.
    fn browse(self: &Rc<Self>, wanted: Wanted) {
        let environment = self.places.environment.clone();
        let ways = {
            let state = self.state();
            let now = match wanted {
                Wanted::Game => state.settings.game.exe.parent(),
                _ => state.settings.layer.as_ref().map(|it| &*it.root),
            };
            let now = now.unwrap_or(Path::new("")).to_owned();
            let home = home(&environment).unwrap_or_else(|| PathBuf::from("/"));
            vec![now, state.way.folder.clone(), home.join("Downloads"), home]
        };
        self.app().set_browsing(Browsing {
            wanted,
            ..Browsing::default()
        });
        self.open_folder(ways);
        // One disk that sleeps must not hold up the first folder.
        self.work(
            move || spots(&environment),
            |shell, spots| {
                let spots = spots.iter().map(|(kind, path)| Spot {
                    kind: *kind,
                    path: text(path),
                });
                shell.app().set_spots(list(spots.collect()));
            },
        );
    }

    /// Opens the first of these folders that is there.
    fn open_folder(self: &Rc<Self>, ways: Vec<PathBuf>) {
        let step = self.next_step();
        self.app().set_is_listing(true);
        let wanted = self.app().get_browsing().wanted;
        let environment = self.places.environment.clone();
        self.work(
            move || look(wanted, ways, &environment),
            move |shell, listing| {
                if shell.is_at_step(step) {
                    shell.show_folder(wanted, listing);
                }
            },
        );
    }

    fn show_folder(&self, wanted: Wanted, listing: Listing) {
        let is_refused = listing.folders.is_none();
        let folders = listing.folders.unwrap_or_default();
        let before = std::mem::replace(&mut self.state().way.folder, listing.folder.clone());
        // On the way up the folder that the user comes from is the one in hand.
        let from = before.strip_prefix(&listing.folder).ok();
        let from = from.and_then(|it| it.iter().next()?.to_str());
        let at = folders.iter().position(|it| Some(it.as_str()) == from);
        let app = self.app();
        app.set_is_listing(false);
        app.set_browsing(Browsing {
            wanted,
            folder: text(&listing.folder),
            at: at.and_then(|it| i32::try_from(it).ok()).unwrap_or(0),
            folders: list(folders.into_iter().map(Into::into).collect()),
            found: listing.found.into(),
            is_refused,
            has_parent: listing.folder.parent().is_some(),
        });
    }

    fn use_game(self: &Rc<Self>, exe: PathBuf) {
        if !exe.is_file() {
            // Gone since the look at it, which the next one says.
            let folder = self.state().way.folder.clone();
            return self.open_folder(vec![folder]);
        }
        self.stop_browsing();
        self.change(|it| it.game.exe = exe);
        // The settings screen says it when nothing can be saved.
        if !self.app().get_is_read_only() {
            self.app().set_notice(Notice::GameSaved);
        }
    }

    pub(super) fn stop_browsing(&self) {
        self.next_step();
        self.app().set_is_listing(false);
        self.app().set_browsing(Browsing::default());
    }

    fn next_step(&self) -> u32 {
        let way = &mut self.state().way;
        way.step = way.step.wrapping_add(1);
        way.step
    }

    pub(super) fn step(&self) -> u32 {
        self.state().way.step
    }

    /// Nobody went on or away meanwhile.
    pub(super) fn is_at_step(&self, step: u32) -> bool {
        self.step() == step
    }
}
