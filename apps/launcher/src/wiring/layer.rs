//! Finding the layer, and remembering the one the user takes (launcher.md §4).

use std::env;
use std::path::{MAIN_SEPARATOR, Path, PathBuf};
use std::rc::Rc;

use sixm_layers::detect::{candidate_roots, digest, is_linux_release, revalidate};
use sixm_layers::profile::profile_for;
use sixm_layers::scan::scan;
use sixm_layers::{
    ClientFiles, Detection, Environment, LayerId, LayerProfile, LayerRecord, ModsFolders,
    Revalidation, ScanLimits, find_executable, resolve_folders,
};

use super::layer_log;
use super::{Shell, list};
use crate::config;
use crate::screens::setup;
use crate::ui::{App, Candidate, Layer, LayerState, Problem};

/// Folders below the one a user names: many pick the one above, or the unpacked release in it.
const NEAR: usize = 2;

/// What this process inherited, for the places a layer can be in.
pub(super) fn environment() -> Environment {
    let folder = |name| env::var_os(name).map(PathBuf::from);
    let mut environment =
        Environment::new(folder("LOCALAPPDATA").unwrap_or_default(), MAIN_SEPARATOR);
    let programs = ["ProgramFiles", "ProgramFiles(x86)", "ProgramW6432"];
    environment.program_files = programs.into_iter().filter_map(folder).collect();
    let texts = env::vars_os()
        .filter_map(|(name, value)| Some((name.into_string().ok()?, value.into_string().ok()?)));
    environment.variables = texts.collect();
    environment
}

impl Shell {
    pub(super) fn listen_to_setup(self: &Rc<Self>, app: &App) {
        let shell = Rc::clone(self);
        app.on_search_layers(move || shell.search());
        let shell = Rc::clone(self);
        app.on_choose_layer(move |row| shell.choose(&row));
        let shell = Rc::clone(self);
        app.on_forget_layer(move || {
            shell.change(|it| {
                it.layer = None;
                it.install = config::Install::default();
            });
            shell.app().set_layer(Layer::default());
            shell.show_versions(|it| it.layer = None);
            shell.search();
        });
    }

    /// At the start: is the layer still the one that was chosen? Without one, which are there?
    pub(super) fn find_layer(self: &Rc<Self>) {
        let record = self.state().settings.layer_record();
        let Some(record) = record else {
            return self.search();
        };
        self.show_layer(&record, LayerState::Searching);
        let environment = self.places.environment.clone();
        self.work(
            move || (revalidate(&record, &environment), record),
            |shell, (seen, record)| {
                let state = setup::state(&record, &seen);
                tracing::info!(id = %record.id, ?state, "layer looked at");
                shell.show_layer(&record, state);
                if let Revalidation::Changed { now, .. } = seen {
                    shell.show_found(vec![now]);
                }
                shell.look_at_copies();
            },
        );
    }

    /// Looks in the usual places, and in those of earlier.
    pub(super) fn search(self: &Rc<Self>) {
        let (roots, environment) = {
            let state = &mut *self.state();
            state.has_searched = true;
            let layer = state.settings.layer.as_ref();
            let remembered: Vec<_> = layer.map(|it| it.root.clone()).into_iter().collect();
            let environment = &self.places.environment;
            let roots = candidate_roots(environment, &remembered);
            (roots, environment.clone())
        };
        let app = self.app();
        app.set_is_searching(true);
        if app.get_layer().state == LayerState::None {
            app.set_layer(Layer {
                state: LayerState::Searching,
                ..Layer::default()
            });
        }
        self.work(
            move || scan(&roots, &environment, ScanLimits::default()),
            |shell, scan| {
                tracing::info!(
                    found = scan.layers.len(),
                    complete = scan.complete,
                    "searched"
                );
                let app = shell.app();
                app.set_is_searching(false);
                if app.get_layer().name.is_empty() {
                    app.set_layer(Layer::default());
                }
                shell.show_found(scan.layers);
            },
        );
    }

    /// Takes the layer in a folder that the user chose.
    pub(super) fn look_into(self: &Rc<Self>, folder: PathBuf) {
        let step = self.step();
        let environment = self.places.environment.clone();
        let limits = ScanLimits {
            depth: NEAR,
            ..ScanLimits::default()
        };
        let named = folder.clone();
        self.wait(|it| it.folder = true);
        self.work(
            move || scan(&[folder], &environment, limits).layers,
            move |shell, found| {
                shell.wait(|it| it.folder = false);
                if !shell.is_at_step(step) {
                    return;
                }
                if found.is_empty() {
                    let folder = named.display().to_string();
                    return shell.trouble(Problem::UnknownFolder, "", folder);
                }
                shell.stop_browsing();
                let rows = setup::candidates(&found);
                shell.show_found(found);
                match &rows[..] {
                    // The user named the folder, so there is nothing left to ask.
                    [row] if row.supported => shell.choose(row),
                    [row] => {
                        shell.trouble(Problem::UnsupportedLayer, &row.name, row.root.to_string())
                    }
                    _ => {}
                }
            },
        );
    }

    fn choose(self: &Rc<Self>, row: &Candidate) {
        let root = PathBuf::from(row.root.as_str());
        let chosen = setup::chosen(&self.state().found, row);
        let exe = chosen.and_then(|(id, _)| find_executable(self.profile_of(id), &root));
        let (Some((id, chosen)), Some(exe)) = (chosen, exe) else {
            // Gone since the search.
            return self.trouble(Problem::UnknownFolder, "", row.root.to_string());
        };
        let install = resolve_folders(self.profile_of(id), &root, &self.places.environment);
        let layer = config::Layer {
            id,
            chosen,
            fingerprint: digest(&root).to_string(),
            root,
            exe,
        };
        tracing::info!(id = %layer.id, root = %layer.root.display(), chosen, "layer chosen");
        self.change(|it| {
            it.layer = Some(layer);
            it.install.mods_folder = install.map(|it| it.install).unwrap_or_default();
            it.install.data_folder = PathBuf::new();
        });
        let record = self.state().settings.layer_record();
        if let Some(record) = record {
            let seen = Revalidation::Unchanged;
            self.show_layer(&record, setup::state(&record, &seen));
        }
        self.app().set_is_ambiguous(false);
        self.look_at_copies();
    }

    fn show_layer(&self, record: &LayerRecord, state: LayerState) {
        let profile = self.profile_of(record.id);
        let folders = resolve_folders(profile, &record.root, &self.places.environment);
        let layer = setup::layer(record, state, folders.as_ref().ok());
        let app = self.app();
        self.show_versions(|it| {
            it.layer = Some(layer.name.to_string());
            it.is_layer_changed = matches!(state, LayerState::Updated | LayerState::Changed);
        });
        app.set_layer(layer);
    }

    fn show_found(&self, found: Vec<Detection>) {
        let app = self.app();
        app.set_is_ambiguous(matches!(&found[..], [Detection::Ambiguous { .. }]));
        app.set_candidates(list(setup::candidates(&found)));
        self.state().found = found;
    }

    /// The layer in use, and where it looks for mods.
    pub(super) fn in_use(&self) -> Option<(&'static LayerProfile, PathBuf, ModsFolders)> {
        let state = self.state();
        let layer = state.settings.layer.as_ref()?;
        let profile = self.profile_of(layer.id);
        let folders = resolve_folders(profile, &layer.root, &self.places.environment).ok()?;
        Some((profile, layer.root.clone(), folders))
    }

    /// The profile of a layer for this system.
    pub(super) fn profile_of(&self, id: LayerId) -> &'static LayerProfile {
        profile_for(id, &self.places.environment)
    }

    /// The folder of SixM that the client reads and writes: the launcher's own, and for a layer under
    /// Proton the one in its prefix, as the last start has found it.
    pub(super) fn client_data(&self) -> PathBuf {
        let found = self.state().settings.install.data_folder.clone();
        match found.as_os_str().is_empty() {
            true => self.places.data.clone(),
            false => found,
        }
    }

    /// A layer on Linux runs under Proton. SixM goes there with the start script of the layer, whose
    /// prefix it then uses; without one nothing is installed or started. Says so, and where the
    /// layer is.
    pub(super) fn refuses_without_prefix(&self) -> bool {
        // Windows always has the folder.
        if !self.places.environment.local_appdata.as_os_str().is_empty() {
            return false;
        }
        let layer = self.state().settings.layer.clone();
        let Some(layer) = layer else {
            return false;
        };
        let profile = self.profile_of(layer.id);
        // A layer that takes the Linux client is a Linux program itself.
        if profile.client == ClientFiles::Pengvin {
            return false;
        }
        let problem = match (&profile.start.script, &profile.linux) {
            (Some(script), _) if layer.root.join(script).is_file() => return false,
            (Some(_), _) => Problem::NotLinuxRelease,
            (None, Some(_)) => Problem::NoLinuxVersion,
            (None, None) if is_linux_release(&layer.root) => Problem::NoProton,
            (None, None) => Problem::NotLinuxRelease,
        };
        let name = &profile.display_name;
        self.trouble(problem, name, layer.root.display().to_string());
        true
    }

    /// What a report takes of the layer: what the last starts printed, and the logs of its own.
    pub(super) fn layer_logs(&self) -> Vec<PathBuf> {
        let mut logs = layer_log::files(&self.places.data);
        logs.extend(self.own_logs());
        logs
    }

    /// The logs that the layer writes itself, as far as they are known.
    pub(super) fn own_logs(&self) -> Vec<PathBuf> {
        let Some((profile, root, _)) = self.in_use() else {
            return Vec::new();
        };
        let log = profile.mods.loader_log.as_deref();
        let is_known = |it: &&str| *it != sixm_layers::TO_MEASURE;
        let logs = [log.filter(is_known), Some("logs")].into_iter().flatten();
        let exists = |it: &PathBuf| Path::exists(it);
        let own = sixm_layers::own_log(profile.id, &self.places.environment);
        logs.map(|it| root.join(it))
            .chain(own)
            .filter(exists)
            .collect()
    }
}
