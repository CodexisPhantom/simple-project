//! Attach plumbing: named mutex, worker bring-up, DLL path and version log
//! (Q15 in answers-A.md, observability.md §4, game-adapter.md §3).
//!
//! The first copy of the DLL acquires `Local\SixM.client` and starts the worker. A second copy
//! (for example a renamed file) finds the mutex owned, appends one line to the existing client
//! log file and returns without initialising logging or crash handling.

use std::ffi::c_void;
use std::io::Write;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicIsize, AtomicU8, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use sixm_common::{Config, Role, logging, paths};
use sixm_game_api::{Game, ModelKey, Player};
use sixm_gta6::raw::Running;
use sixm_gta6::{Gta6Game, Host, Invoker, SpawnMetrics, Spawner};
use sixm_telemetry::metrics::Registry;
use sixm_telemetry::{Clock, SystemClock};
use windows_sys::Win32::Foundation::{CloseHandle, ERROR_ALREADY_EXISTS, GetLastError, HANDLE};
use windows_sys::Win32::System::Environment::GetEnvironmentVariableW;
use windows_sys::Win32::System::Threading::CreateMutexW;

use crate::config::{self, HostConfig};
use crate::crash;
use crate::error::{Result, last_error};
use crate::ffi;
use crate::image;
use crate::input::HookedInput;
use crate::launch::{self, Launch, Pass, Report};
use crate::present;
use crate::profile;
use crate::sampler;
use crate::status::{ClientStatus, GameBuild, LoaderState, Phase};
use crate::tick::{
    self, Batch, ElectionConfig, FrameCost, Queue, TickReader, TickStats, Ticker, Watch, Work,
};
use crate::tour::{self, Tour};

/// The single-instance mutex name (answers-A Q15, Kerosene's lesson).
pub const INSTANCE_MUTEX: &str = "Local\\SixM.client";
/// Developer flag selecting a deliberate fault for spike 1.
pub const FAULT_ENV: &str = "SIXM_SPIKE_FAULT";

static INSTANCE: AtomicIsize = AtomicIsize::new(0);
static MUTEX_HANDLE: OnceLock<usize> = OnceLock::new();
static AFTER_LOAD_HOOK: OnceLock<fn(&dyn Fn())> = OnceLock::new();
static FRAME_HOOK: OnceLock<MakeFrameHook> = OnceLock::new();

/// What the app does in every frame of the game, on its script thread.
pub type FrameHook = Box<dyn FnMut() + Send>;

/// Makes the [`FrameHook`] for a game, in which scripts may ask for the models given and no other.
pub type MakeFrameHook = fn(&Registry, Arc<dyn Game>, Vec<ModelKey>) -> Option<FrameHook>;

const FAULT_MODE_UNSET: u8 = 0;
const FAULT_MODE_GAME: u8 = 1;
const FAULT_MODE_DLLMAIN: u8 = 2;
const FAULT_ENV_BUF_UNITS: usize = 32;
static CACHED_FAULT_MODE: AtomicU8 = AtomicU8::new(FAULT_MODE_UNSET);

/// How the spike raises a deliberate `EXCEPTION_ACCESS_VIOLATION`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FaultMode {
    /// No fault; the worker stays alive.
    None,
    /// Fault on the worker after the status reaches `in_game` (the on-demand flag).
    Game,
    /// Fault inside the `DllMain` loader-lock window.
    DllMain,
}

// "SIXM_SPIKE_FAULT" as UTF-16 with a trailing NUL, built without allocation in DllMain.
const fn ascii_wide<const N: usize>(text: &str) -> [u16; N] {
    let bytes = text.as_bytes();
    let mut out = [0u16; N];
    let mut index = 0;
    while index < bytes.len() {
        out[index] = bytes[index] as u16;
        index += 1;
    }
    out
}

const FAULT_ENV_WIDE: [u16; 17] = ascii_wide::<17>("SIXM_SPIKE_FAULT");

/// Store the DLL's `HINSTANCE` for the worker (DllMain calls this before `CreateThread`).
pub fn store_instance(module: windows_sys::Win32::Foundation::HMODULE) {
    INSTANCE.store(module, Ordering::Release);
}

/// Makes the [`FrameHook`] with `make`, once the game is ready. The app sets it before the worker
/// starts.
pub fn set_frame_hook(make: MakeFrameHook) {
    let _ = FRAME_HOOK.set(make);
}

/// Register the spike hook the worker calls after the client reaches `in_game`.
///
/// The hook receives a callback that flushes the client log to disk, so it can flush its own
/// start line before a long blocking probe. The client app registers its throwaway M1 probe here
/// so `sixm-host` stays unaware of `sixm-net`; the hook runs synchronously on the worker thread
/// while logging and crash handling are alive.
pub fn set_after_load_hook(hook: fn(&dyn Fn())) {
    let _ = AFTER_LOAD_HOOK.set(hook);
}

/// Parse `SIXM_SPIKE_FAULT` UTF-16 units into a [`FaultMode`].
fn parse_fault_mode(units: &[u16]) -> FaultMode {
    if units.is_empty() || units.len() >= FAULT_ENV_BUF_UNITS {
        return FaultMode::None;
    }
    let mut ascii = [0u8; FAULT_ENV_BUF_UNITS];
    for (index, &unit) in units.iter().enumerate() {
        if unit > 0x7f {
            return FaultMode::None;
        }
        ascii[index] = unit as u8;
    }
    match &ascii[..units.len()] {
        b"dllmain" => FaultMode::DllMain,
        b"game" | b"1" | b"on_demand" => FaultMode::Game,
        _ => FaultMode::None,
    }
}

fn read_fault_mode_from_env() -> FaultMode {
    let mut buffer = [0u16; FAULT_ENV_BUF_UNITS];
    // SAFETY: the name and buffer are valid for their lengths; GetEnvironmentVariableW writes at
    // most buffer.len() UTF-16 units and returns the length without a NUL (0 on missing/empty).
    let len = unsafe {
        GetEnvironmentVariableW(
            FAULT_ENV_WIDE.as_ptr(),
            buffer.as_mut_ptr(),
            buffer.len() as u32,
        )
    };
    let len = len as usize;
    if len == 0 || len >= buffer.len() {
        return FaultMode::None;
    }
    parse_fault_mode(&buffer[..len])
}

fn cache_fault_mode() {
    let code = match read_fault_mode_from_env() {
        FaultMode::None => FAULT_MODE_UNSET,
        FaultMode::Game => FAULT_MODE_GAME,
        FaultMode::DllMain => FAULT_MODE_DLLMAIN,
    };
    CACHED_FAULT_MODE.store(code, Ordering::Release);
}

/// The cached `SIXM_SPIKE_FAULT` mode; unset counts as [`FaultMode::None`].
///
/// The worker caches the environment value before arming crash handling, so `DllMain` can read
/// it on every thread-attach notification without touching the environment or loader lock.
pub fn fault_mode() -> FaultMode {
    match CACHED_FAULT_MODE.load(Ordering::Acquire) {
        FAULT_MODE_GAME => FaultMode::Game,
        FAULT_MODE_DLLMAIN => FaultMode::DllMain,
        _ => FaultMode::None,
    }
}

/// Whether `DllMain` should trigger the loader-window fault.
pub fn fault_in_dllmain() -> bool {
    fault_mode() == FaultMode::DllMain
}

fn configured_log_dir(config: &Config) -> PathBuf {
    config
        .log
        .dir
        .clone()
        .unwrap_or_else(|| paths::log_dir(Role::Client))
}

fn effective_log_dir(config: &Config, log_file: Option<&Path>) -> PathBuf {
    log_file
        .and_then(Path::parent)
        .filter(|parent| !parent.as_os_str().is_empty())
        .map(Path::to_path_buf)
        .unwrap_or_else(|| configured_log_dir(config))
}

/// Thread entry passed to `CreateThread` by `DllMain`.
///
/// # Safety
/// `parameter` is the module handle passed by `DllMain`; it may be null if `store_instance`
/// already stored it.
pub unsafe extern "system" fn worker_thread(parameter: *mut c_void) -> u32 {
    let mut module = INSTANCE.load(Ordering::Acquire);
    if module == 0 {
        module = parameter as usize as windows_sys::Win32::Foundation::HMODULE;
    }
    match run_worker(module) {
        Ok(()) => 0,
        Err(error) => {
            let _ = writeln!(std::io::stderr(), "sixm: client worker failed: {error}");
            1
        }
    }
}

fn run_worker(module: windows_sys::Win32::Foundation::HMODULE) -> Result<()> {
    cache_fault_mode();
    let pid = std::process::id();
    let config = match Config::load(Config::default_path(Role::Client)) {
        Ok(config) => config,
        Err(_) => Config::default().with_env_overrides(),
    };
    let host_config = HostConfig::from_env();
    let fallback_log_dir = configured_log_dir(&config);

    match acquire_instance()? {
        true => {}
        false => {
            append_inert_log_line(&fallback_log_dir, pid);
            return Ok(());
        }
    }

    let guard = Arc::new(logging::init(Role::Client, &config.log)?);
    let log_dir = effective_log_dir(&config, guard.log_file());
    let dll_path = ffi::module_path(module);
    let host_profile = profile::detect_current_process().unwrap_or_else(profile::larp);
    profile::set_active(host_profile);
    tracing::info!(
        dll_path = %dll_path,
        dll_version = env!("CARGO_PKG_VERSION"),
        host_profile = host_profile.name,
        "sixm client worker started"
    );
    guard.flush();
    // For as long as the process lives. Without it the game goes on, and only the numbers miss.
    let _sampler = sampler::start(&guard, config.metrics_interval_ms)
        .inspect_err(|error| tracing::warn!(%error, "no metrics line"));

    let dump_dir = host_config.dump_dir.clone();
    let log_file = guard
        .log_file()
        .and_then(|path| path.file_name())
        .map(|name| name.to_string_lossy().into_owned());
    let mut status = ClientStatus::new(
        dll_path,
        log_dir,
        dump_dir.clone(),
        log_file,
        host_profile.name,
    );
    status.set_loader_state(LoaderState::Initialising);
    status.set_phase(Phase::Loading);
    // Right away: the file is only good for a short time, and the image may take a while.
    let taken = launch::take(&launch::folder(), launch::now(), &mut status);
    status.write()?;

    // M2-015: arm the vectored handler before any detour is installed, so a fault
    // while installing or running a detour still produces the crash record. The
    // DllMain fault mode parks before the detour step (observability.md §3.5).
    let fault = fault_mode();
    let arm = match crash::arm_crash_handling_with_log(
        host_config.crash_policy(),
        Some(Arc::clone(&guard)),
    ) {
        Ok(arm) => Some(arm),
        Err(error) => {
            tracing::warn!(%error, "failed to arm client crash handling");
            None
        }
    };

    if fault == FaultMode::DllMain {
        // The crash thread's DllMain(DLL_THREAD_ATTACH) faults while the loader lock is held.
        // Stay in the loading phase so the crash record reports `phase=loading` deterministically
        // instead of racing the phase advances below.
        let _keep = (&guard, &arm);
        loop {
            std::thread::park();
        }
    }
    status.set_loader_state(LoaderState::Initialised);

    // SAFETY: these are the modules of this process, looked at right after they were listed.
    let discovered = match unsafe {
        image::discover(
            image::POLL_INTERVAL,
            image::MAX_ATTEMPTS,
            ffi::enumerate_modules,
        )
    } {
        Ok(discovered) => discovered,
        Err(error) => {
            tracing::error!(%error, "game image discovery failed");
            status.refuse(LoaderState::ImageNotFound, "image-not-found", &error);
            status.write()?;
            guard.flush();
            return Ok(());
        }
    };
    // SAFETY: `discover` selected a module mapped for the process lifetime with
    // `size == OptionalHeader.SizeOfImage`.
    let parsed_image = match unsafe {
        sixm_gta6::Image::from_mapped(discovered.base, discovered.size)
    } {
        Ok(image) => image,
        Err(error) => {
            tracing::error!(module = %discovered.module_name, %error, "selected game image failed to parse");
            status.refuse(LoaderState::ImageNotFound, "image-not-found", &error);
            status.write()?;
            guard.flush();
            return Ok(());
        }
    };
    let build_id = match sixm_gta6::BuildId::compute(&parsed_image) {
        Ok(build_id) => build_id,
        Err(error) => {
            tracing::error!(%error, "game build identity failed");
            status.refuse_build(&error);
            status.write()?;
            guard.flush();
            return Ok(());
        }
    };
    let build_id_stem = build_id.stem();
    tracing::info!(
        module = %discovered.module_name,
        size = discovered.size,
        build_id = %build_id_stem,
        timestamp = build_id.timestamp,
        headers_sha256 = %build_id.headers_hex(),
        codeview_guid = %build_id.guid_hex(),
        codeview_age = build_id.age,
        "game image found"
    );
    status.game_build = Some(GameBuild {
        pe_timestamp: u64::from(build_id.timestamp),
        image_hash: build_id.image_hash(),
    });
    status.set_phase(Phase::ImageFound);
    status.write()?;

    let adapter_config = sixm_gta6::Gta6Config {
        build_data_dir: host_config.build_data_dir.clone(),
    };
    let build_data = match sixm_gta6::BuildData::load(&build_id, &adapter_config) {
        Ok(build_data) => build_data,
        Err(error) => {
            tracing::error!(
                build_id = %build_id_stem,
                %error,
                "game build is not supported; refusing to start"
            );
            status.refuse_build(&error);
            status.write()?;
            guard.flush();
            return Ok(());
        }
    };

    tracing::info!(
        label = %build_data.label,
        natives = build_data.natives.len(),
        not_verified = build_data.unverified_natives(),
        "build data loaded"
    );

    let scan_started = SystemClock.monotonic_us();
    let bindings = match sixm_gta6::scan::scan(&parsed_image, &build_data.scan_params()) {
        Ok(bindings) => bindings,
        Err(error) => {
            tracing::error!(%error, "native scan failed; refusing to start");
            status.refuse_build(&error);
            status.write()?;
            guard.flush();
            return Ok(());
        }
    };
    let scan_elapsed_us = SystemClock
        .monotonic_us()
        .0
        .saturating_sub(scan_started.0)
        .max(0);
    tracing::info!(
        pdata_entries = parsed_image.pdata_entries(),
        bound = bindings.len(),
        expected = build_data.scan.expected_natives,
        scan_ms = scan_elapsed_us as f64 / 1000.0,
        "native scan complete"
    );
    // Whoever keeps build data is the one who compares builds.
    if let Some(dir) = &host_config.build_data_dir {
        let path = dir.join(sixm_gta6::natives::dump_name(&build_id_stem));
        let dump = sixm_gta6::natives::dump(&build_data, &bindings, discovered.base as usize);
        match std::fs::write(&path, dump) {
            Ok(()) => tracing::info!(path = %path.display(), "natives written"),
            Err(error) => tracing::warn!(path = %path.display(), %error, "natives not written"),
        }
    }
    let natives = match sixm_gta6::Natives::resolve(&build_data, &bindings) {
        Ok(natives) => {
            let missing: Vec<_> = natives.missing().collect();
            if !missing.is_empty() {
                tracing::warn!(?missing, "natives this build does not have");
            }
            natives
        }
        Err(error) => {
            tracing::error!(%error, "refusing to start");
            status.refuse_build(&error);
            status.write()?;
            guard.flush();
            return Ok(());
        }
    };
    guard.flush();

    // Every refusal above returns with no detour installed (game-adapter.md §6). The layers create
    // their D3D12 device 0.58 s or more after they load this DLL, so the swap-chain creation detour
    // still goes in while no device exists (ADR-0019).
    if present::is_switched_off() {
        tracing::info!("no present hook: SIXM_NO_PRESENT_HOOK");
    } else {
        match present::install_create_detour() {
            Ok(()) => tracing::info!(
                host_profile = host_profile.name,
                "present creation detour installed"
            ),
            Err(error) => tracing::warn!(%error, "present creation detour failed"),
        }
    }
    if let Err(error) = present::init_spike_overlay() {
        tracing::warn!(%error, "spike overlay init failed");
    }
    #[cfg(feature = "dev-tools")]
    if let Err(error) = present::dev_tools::start(guard.registry()) {
        tracing::warn!(%error, "no developer overlay");
    }
    guard.flush();

    if let Err(error) = crate::input::install() {
        tracing::warn!(%error, "input hooks failed to install");
    }

    let image = discovered.base as usize..discovered.base as usize + discovered.size;
    let ticks = start_tick(natives, &build_data, image, guard.registry())
        .inspect_err(|error| tracing::error!(%error, "no tick"))
        .ok();

    status.set_phase(Phase::GameApiReady);
    status.write()?;
    status.set_phase(Phase::InGame);
    status.write()?;
    tracing::info!(
        phase = crate::status::current_phase_str(),
        "client reached in_game phase"
    );
    if let Some((taken, connect)) = taken.zip(launch::connector()) {
        connect(Launch {
            host: taken.target.host(),
            port: taken.target.port(),
            pass: Pass::new(taken, launch::folder()),
            player: config::player_name(&Config::default_path(Role::Client)),
            build: build_id_stem,
            report: Report::new(status, paths::status_dir()),
        });
    }
    guard.flush();

    if fault_mode() == FaultMode::Game {
        let _keep = (&guard, &arm);
        crash::raise_access_violation();
    }

    if let Some(hook) = AFTER_LOAD_HOOK.get() {
        guard.flush();
        hook(&|| guard.flush());
        guard.flush();
    }

    // The logging guard, the arm guard and the mutex handle live as long as the process, so that the
    // crash path and the log do.
    let _keep = (&guard, &arm);
    if let Some(ticks) = ticks {
        watch_ticks(&ticks);
    }
    loop {
        std::thread::park();
    }
}

/// Detours the carrier. From now on there is a turn on the script thread of the game in every frame.
fn start_tick(
    mut natives: sixm_gta6::Natives,
    build: &sixm_gta6::BuildData,
    image: Range<usize>,
    registry: &Registry,
) -> Result<TickReader> {
    let data = &build.tick;
    let carrier = Carrier(sixm_gta6::Carrier::new(Running, &natives));
    // SAFETY: the scan found the code of this native in the image of the game.
    let trampoline = unsafe { tick::install(natives.carrier.address) }?;
    natives.skip_detour(trampoline);
    let metrics = SpawnMetrics::register(registry)?;
    let cost = Arc::new(FrameCost::register(registry, Arc::new(SystemClock))?);
    present::measure_presents(cost.clone());
    let ticks = TickReader::default();
    let host = Host {
        input: Arc::new(HookedInput::default()),
        tick: Arc::new(ticks.clone()),
        frame: cost.clone(),
    };
    let spawner = Spawner::new(build, image, metrics, Arc::new(SystemClock));
    let game = Arc::new(Gta6Game::new(
        Invoker::new(Running, natives, &build.invoker),
        spawner,
        host,
    ));
    let models = build.models.values().flatten().copied().map(ModelKey);
    let frame = FRAME_HOOK
        .get()
        .and_then(|make| make(registry, Arc::clone(&game) as _, models.collect()));
    let work = GameWork {
        game,
        tour: std::env::var(tour::ENV).ok().and_then(|value| {
            let models = tour::parse(&value);
            if models.is_none() {
                tracing::warn!(value, "{} is not two model keys", tour::ENV);
            }
            models.map(Tour::new)
        }),
        read_us: i64::MIN,
        is_read_due: false,
        frame,
    };
    let budget = Duration::from_micros(build.invoker.call_budget_us);
    let ticker = Ticker::new(
        Box::new(carrier),
        ElectionConfig {
            elect_frames: data.elect_frames,
            lost_frames: data.lost_frames,
        },
        Box::new(Batch::new(work, budget, Arc::new(SystemClock))),
        Arc::new(SystemClock),
    );
    tick::start(ticker.measured(cost).shown_by(&ticks))?;
    tracing::info!(carrier = data.carrier, "tick carrier detoured");
    Ok(ticks)
}

/// The probes of the adapter, as the tick wants them.
struct Carrier(sixm_gta6::Carrier<Running>);

impl tick::Carrier for Carrier {
    unsafe fn is_id_probe(&self, context: *mut ()) -> bool {
        // SAFETY: the caller has the context from the game.
        unsafe { sixm_gta6::Carrier::<Running>::is_id_probe(context) }
    }

    unsafe fn frame(&self) -> i64 {
        // SAFETY: the caller is in a call of the carrier, which only scripts call.
        unsafe { self.0.frame() }
    }

    unsafe fn thread(&self) -> i64 {
        // SAFETY: as above.
        unsafe { self.0.thread() }
    }
}

/// What the client does in a tick: the frame of the app, and the state of the player in the log, as
/// often as the server wants it.
struct GameWork {
    game: Arc<Gta6Game<Running>>,
    /// The round through the world a developer asked for.
    tour: Option<Tour>,
    /// When the state was read last.
    read_us: i64,
    is_read_due: bool,
    frame: Option<FrameHook>,
}

impl Work for GameWork {
    unsafe fn begin(&mut self, _: TickStats) {
        /// 30 Hz.
        const READ_EVERY_US: i64 = 33_333;
        // SAFETY: the caller is in the detour of the carrier, on the elected thread.
        unsafe { self.game.enter() };
        // Outside the budget of the queues: it is the client, and what it asks for waits in them.
        if let Some(frame) = &mut self.frame {
            frame();
        }
        let now = SystemClock.monotonic_us().0;
        self.is_read_due |= now.saturating_sub(self.read_us) >= READ_EVERY_US;
    }

    fn waiting(&self, queue: Queue) -> usize {
        match queue {
            Queue::StateReads => usize::from(self.is_read_due),
            Queue::Polls => self.game.waiting_spawns(),
            Queue::Deletes => self.game.waiting_deletes(),
        }
    }

    fn run_next(&mut self, queue: Queue) {
        match queue {
            Queue::StateReads => {}
            Queue::Polls => return self.game.step_spawn(),
            Queue::Deletes => return self.game.step_delete(),
        }
        self.is_read_due = false;
        self.read_us = SystemClock.monotonic_us().0;
        match Player::state(&*self.game) {
            Ok(state) => tracing::debug!(?state, "local player"),
            Err(error) => tracing::debug!(%error, "no local player"),
        }
        if let Some(tour) = &mut self.tour {
            tour.step(&*self.game, &*self.game, self.read_us);
        }
    }

    fn end(&mut self) {
        self.game.leave();
    }
}

/// Tells in the log when the ticks stop, and for the first minute how many there are. Never returns.
fn watch_ticks(ticks: &TickReader) {
    const LOOK: Duration = Duration::from_millis(500);
    const LOOKS_PER_REPORT: u64 = 20;
    const REPORTS: u64 = 6;
    let mut watch = Watch::new(ticks, SystemClock.monotonic_us());
    let (mut look, mut last) = (0_u64, 0);
    loop {
        std::thread::sleep(LOOK);
        look += 1;
        // It has its line in the log already, and there is nobody else to tell.
        let _ = watch.check(SystemClock.monotonic_us());
        if look % LOOKS_PER_REPORT == 0 && look <= LOOKS_PER_REPORT * REPORTS {
            let TickStats {
                ticks,
                thread,
                elected,
                ..
            } = ticks.stats();
            let per_second = (ticks - last) as f64 / 10.0;
            tracing::info!(per_second, thread, elected, "ticks of the last ten seconds");
            last = ticks;
        }
    }
}

fn acquire_instance() -> Result<bool> {
    let name = ffi::wide(INSTANCE_MUTEX);
    let handle = create_mutex(&name)?;
    // SAFETY: GetLastError has no preconditions.
    let already_exists = unsafe { GetLastError() } == ERROR_ALREADY_EXISTS;
    if already_exists {
        close_handle(handle);
        return Ok(false);
    }
    let _ = MUTEX_HANDLE.set(handle as usize);
    Ok(true)
}

fn create_mutex(name_wide: &[u16]) -> Result<HANDLE> {
    // SAFETY: name_wide is NUL-terminated, the attributes pointer is null and bInitialOwner is 1.
    let handle = unsafe { CreateMutexW(std::ptr::null(), 1, name_wide.as_ptr()) };
    if handle == 0 {
        return Err(last_error("CreateMutexW(Local\\SixM.client)"));
    }
    Ok(handle)
}

fn close_handle(handle: HANDLE) {
    if ffi::is_valid_handle(handle) {
        // SAFETY: the handle was created by CreateMutexW in this module.
        unsafe {
            CloseHandle(handle);
        }
    }
}

/// Write one line to the existing client log file for `pid` (same file name as `sixm-common`).
fn append_inert_log_line(log_dir: &Path, pid: u32) {
    let path = client_log_path(log_dir, pid, unix_seconds_now());
    if std::fs::create_dir_all(log_dir).is_err() {
        return;
    }
    let Ok(mut file) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
    else {
        return;
    };
    let line = format!(
        "INFO sixm_host::attach: {} pid={pid} loader_state=inert_second_instance\n",
        "inert second instance"
    );
    let _ = file.write_all(line.as_bytes());
    let _ = file.flush();
}

fn client_log_path(log_dir: &Path, pid: u32, unix_secs: u64) -> PathBuf {
    let date = utc_date_from_unix_seconds(unix_secs);
    log_dir.join(format!("client-{pid}.{date}.log"))
}

fn utc_date_from_unix_seconds(unix_secs: u64) -> String {
    let days = (unix_secs / 86_400) as i64;
    let (year, month, day) = civil_from_days(days);
    format!("{year:04}-{month:02}-{day:02}")
}

/// Howard Hinnant's `civil_from_days`, matching `sixm-common`'s log file name.
fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let year = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let month = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if month <= 2 { year + 1 } else { year }, month, day)
}

fn unix_seconds_now() -> u64 {
    u64::try_from(SystemClock.unix_ms() / 1_000).unwrap_or(0)
}

/// Test seam for the named mutex, parameterised so tests do not touch the process mutex.
#[cfg(test)]
fn create_instance_mutex_for_test(name: &str) -> Result<(HANDLE, bool)> {
    let wide = ffi::wide(name);
    let handle = create_mutex(&wide)?;
    // SAFETY: GetLastError has no preconditions.
    let already_exists = unsafe { GetLastError() } == ERROR_ALREADY_EXISTS;
    Ok((handle, !already_exists))
}

#[cfg(test)]
mod tests {
    use super::{
        FaultMode, append_inert_log_line, client_log_path, create_instance_mutex_for_test,
        parse_fault_mode, utc_date_from_unix_seconds,
    };
    use sixm_common::Config;
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicU64, Ordering};

    fn utf16(text: &str) -> Vec<u16> {
        text.encode_utf16().collect()
    }

    static NEXT_ID: AtomicU64 = AtomicU64::new(0);

    #[test]
    fn second_mutex_holder_detects_the_named_instance() {
        let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
        let name = format!("Local\\SixM.test-{}-{id}", std::process::id());
        let (first, new_first) = create_instance_mutex_for_test(&name).expect("first mutex");
        assert!(new_first);
        let (second, new_second) = create_instance_mutex_for_test(&name).expect("second mutex");
        assert!(!new_second);
        // SAFETY: both handles were created by this test.
        unsafe {
            windows_sys::Win32::Foundation::CloseHandle(first);
            windows_sys::Win32::Foundation::CloseHandle(second);
        }
    }

    #[test]
    fn second_instance_writes_inert_second_instance() {
        let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "sixm-host-attach-inert-{}-{id}",
            std::process::id()
        ));
        let pid = 4242;
        append_inert_log_line(&dir, pid);
        let path = client_log_path(&dir, pid, super::unix_seconds_now());
        let text = std::fs::read_to_string(&path).expect("read inert log");
        assert_eq!(text.lines().count(), 1);
        assert!(text.contains("inert second instance"));
        assert!(text.contains("loader_state=inert_second_instance"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn date_format_matches_the_shared_log_name() {
        assert_eq!(utc_date_from_unix_seconds(1_797_249_600), "2026-12-14");
        assert_eq!(utc_date_from_unix_seconds(1_709_164_800), "2024-02-29");
    }

    #[test]
    fn fault_mode_parser_accepts_the_documented_values() {
        assert_eq!(parse_fault_mode(&utf16("dllmain")), FaultMode::DllMain);
        assert_eq!(parse_fault_mode(&utf16("game")), FaultMode::Game);
        assert_eq!(parse_fault_mode(&utf16("1")), FaultMode::Game);
        assert_eq!(parse_fault_mode(&utf16("on_demand")), FaultMode::Game);
    }

    #[test]
    fn fault_mode_parser_rejects_invalid_values() {
        assert_eq!(parse_fault_mode(&utf16("")), FaultMode::None);
        assert_eq!(parse_fault_mode(&utf16("none")), FaultMode::None);
        assert_eq!(parse_fault_mode(&utf16("GAME")), FaultMode::None);
        assert_eq!(parse_fault_mode(&utf16("dllmain ")), FaultMode::None);
        assert_eq!(parse_fault_mode(&[b'1' as u16; 32]), FaultMode::None);
        assert_eq!(parse_fault_mode(&utf16("dllm\u{03b1}in")), FaultMode::None);
        assert_eq!(parse_fault_mode(&utf16("dllm\u{00e9}in")), FaultMode::None);
    }

    #[test]
    fn log_dir_prefers_the_actual_log_file_then_the_config_override() {
        let mut config = Config::default();
        config.log.dir = Some(PathBuf::from("configured-logs"));
        assert_eq!(
            super::configured_log_dir(&config),
            PathBuf::from("configured-logs")
        );
        let actual = Path::new("actual-logs").join("client-1.2026-12-16.log");
        assert_eq!(
            super::effective_log_dir(&config, Some(&actual)),
            PathBuf::from("actual-logs")
        );
        assert_eq!(
            super::effective_log_dir(&config, None),
            PathBuf::from("configured-logs")
        );
    }
}
