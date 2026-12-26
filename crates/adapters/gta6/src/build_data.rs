//! Everything SixM knows about one build of the game: the files of `data/builds/`, their schema and
//! their rules (game-adapter.md §7). A build without a file is refused (D12, ADR-0022).
//!
//! A value nobody measured is written `to measure`. It is `None` here where the client can do
//! without it, and refuses the file where a native call would depend on it (§7.1).

use std::collections::BTreeMap;
use std::io::ErrorKind;
use std::sync::OnceLock;

use crate::cell::MAX_CELLS;
use crate::config::Gta6Config;
use crate::error::{Error, Result};
use crate::identity::BuildId;
use crate::scan::ScanParams;

/// The build-data schema version this crate understands.
pub const BUILD_SCHEMA: u64 = 1;
/// The marker for a field that no spike has measured yet.
pub const TO_MEASURE: &str = "to measure";
/// The keys of `[seats]`, in the order the seats have on the wire.
const SEAT_NAMES: [&str; 4] = ["driver", "front_right", "rear_left", "rear_right"];
/// Largest type record there is room for.
pub(crate) const MAX_TYPE_RECORD: usize = 256;
/// The build file and, after its last table, the `[models]` file.
pub(crate) const EMBEDDED_BUILD_RAW: &str = concat!(
    include_str!("../../../../data/builds/1794606036-7e4cf638cd8febe3.toml"),
    include_str!("../../../../data/builds/1794606036-7e4cf638cd8febe3.models.toml"),
);

/// `[identity]` values from the mapped image (currently provisional reference values pending
/// in-game verification).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IdentityData {
    /// PE `TimeDateStamp`.
    pub timestamp: u32,
    /// SHA-256 of the PE headers.
    pub headers_sha256: [u8; 32],
    /// CodeView GUID as stored.
    pub codeview_guid: [u8; 16],
    /// CodeView age.
    pub codeview_age: u32,
    /// PDB name suffix selector.
    pub pdb_name: String,
    /// Minimum accepted `SizeOfImage`.
    pub image_size_min: usize,
}

/// `[scan]` constants and scan metadata (currently provisional reference values pending in-game
/// verification).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScanData {
    /// Functions shorter than this are skipped.
    pub min_function_len: usize,
    /// The four bytes of the `argc` probe.
    pub argc_probe: [u8; 4],
    /// Probe search window in bytes.
    pub argc_probe_window: usize,
    /// Branch search window from the probe start.
    pub branch_window: usize,
    /// Cold-block id search window.
    pub id_window: usize,
    /// Required bytes remaining in `.text` for a cold block.
    pub cold_block_min: usize,
    /// Minimum bound ids before the client refuses to start.
    pub min_bound_natives: usize,
    /// Reference bound count for this build, log only.
    pub expected_natives: usize,
    /// `.pdata` entry count (provisional reference value pending in-game verification).
    pub pdata_entries: Option<u64>,
    /// Scan time in milliseconds (provisional reference value pending in-game verification).
    pub scan_time_ms: Option<u64>,
}

/// `[limits]`: how many remote entities the game shows before it degrades. `None` until measured.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LimitsData {
    /// Characters.
    pub max_remote_peds: Option<u64>,
    /// Vehicles.
    pub max_remote_vehicles: Option<u64>,
    /// Objects.
    pub max_remote_objects: Option<u64>,
}

/// `[invoker]`: how a native is called.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct InvokerData {
    /// Most cells an argument list has.
    pub max_arg_cells: usize,
    /// Cells of the return buffer.
    pub ret_cells: usize,
    /// The `retc` every call passes.
    pub retc: i32,
    /// What the batch of one frame may take, in microseconds.
    pub call_budget_us: u64,
}

/// `[tick]`: the natives and the numbers of the tick.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TickData {
    /// Carrier native name.
    pub carrier: String,
    /// Frame-gate native name.
    pub frame_gate: String,
    /// Thread-probe native name.
    pub thread_probe: String,
    /// Frames an election takes.
    pub elect_frames: u64,
    /// Frames without the elected thread until the next election.
    pub lost_frames: u64,
    /// Frames between two looks at the late spawns.
    pub late_poll_frames: u64,
}

/// `[spawn]`: the task object an async create native returns.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SpawnData {
    /// RVA of the helper that takes a strong handle: `(holder, object)`.
    pub pin_rva: usize,
    /// RVA of the helper that gives it back: `(holder)`.
    pub unpin_rva: usize,
    /// Frames until a task counts as late.
    pub timeout_frames: u64,
    /// Offset of the status byte in the task.
    pub status_offset: usize,
    /// Offset of the error object in the task.
    pub error_offset: usize,
    /// Offset of the 16-byte entity in the task.
    pub entity_offset: usize,
    /// How a ped is created.
    pub ped: CreateData,
    /// How a vehicle is created.
    pub vehicle: CreateData,
}

/// One async create native.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CreateData {
    /// Name of the native.
    pub native: String,
    /// Record hash of its task type, the same in every script program.
    pub task_type: u64,
    /// Its argument cells, as many as the native takes.
    pub template: Vec<TemplateCell>,
}

/// One argument cell of a create native.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TemplateCell {
    /// `@model`: the 64-bit model key.
    Model,
    /// `@position`: x and y.
    PositionXy,
    /// `@position_z`: z.
    PositionZ,
    /// `@heading`: the heading.
    Heading,
    /// `@task_token`: the token of the task type in the calling program.
    TaskToken,
    /// Always the same bits.
    Literal(u64),
}

/// `[program]`: how the running script program and its task types are found, in bytes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ProgramData {
    /// Thread block to script context.
    pub context_offset: usize,
    /// Vtable of the script context to the function that returns the program.
    pub getter_offset: usize,
    /// Thread block to the context of the strong handles.
    pub strong_table_offset: usize,
    /// That context to its slots.
    pub strong_slots_offset: usize,
    /// That context to the size of a slot.
    pub strong_stride_offset: usize,
    /// Program to the number of its type ranges.
    pub type_count_offset: usize,
    /// Program to its type ranges.
    pub type_table_offset: usize,
    /// Size of a type range.
    pub type_entry_size: usize,
    /// Module to its type records.
    pub type_module_records: usize,
    /// Size of a type record.
    pub type_record_size: usize,
    /// Type record to its hash.
    pub type_hash_offset: usize,
    /// Slots of the thread block array that are tried.
    pub tls_slot_max: usize,
}

/// Something SixM has to control in the game, whose native has to be found by measuring
/// (game-adapter.md §14.1).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Slot {
    /// No ambient peds.
    AmbientPeds,
    /// No ambient traffic.
    AmbientTraffic,
    /// No wanted level.
    WantedLevel,
    /// No story mission starts.
    StoryTriggers,
    /// No single-player save is written.
    Autosave,
    /// Sets the time of day.
    SetTimeOfDay,
    /// Sets the weather.
    SetWeather,
}

impl Slot {
    /// What is suppressed while connected.
    pub const SUPPRESSION: [Self; 5] = [
        Self::AmbientPeds,
        Self::AmbientTraffic,
        Self::WantedLevel,
        Self::StoryTriggers,
        Self::Autosave,
    ];
    /// What the server sets.
    pub const ENVIRONMENT: [Self; 2] = [Self::SetTimeOfDay, Self::SetWeather];

    /// Its key in the file, which is also its name in an error.
    pub fn name(self) -> &'static str {
        match self {
            Self::AmbientPeds => "ambient_peds",
            Self::AmbientTraffic => "ambient_traffic",
            Self::WantedLevel => "wanted_level",
            Self::StoryTriggers => "story_triggers",
            Self::Autosave => "autosave",
            Self::SetTimeOfDay => "set_time_of_day",
            Self::SetWeather => "set_weather",
        }
    }
}

/// One native call of those that do what a slot is for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SlotCall {
    /// Name of the native.
    pub native: String,
    /// Its arguments.
    pub args: Vec<SlotArg>,
    /// While the world is held it is made every so many frames. 0: not for that.
    pub every_frames: u64,
    /// It is made once when the world is not held any more, and at no other time: it gives the game
    /// back what the other calls took.
    pub at_end: bool,
}

/// One argument of a slot's call: one cell, except where it says more.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SlotArg {
    /// Always the same bits.
    Literal(u64),
    /// `@hour`: the hour of the server's clock.
    Hour,
    /// `@minute`: its minute in that hour.
    Minute,
    /// `@weather`: what `[weather]` has for the server's index.
    Weather,
    /// `@player`: the local player's ped, two cells.
    Player,
    /// `@max_wanted`: the wanted cap the game had before it was held.
    MaxWanted,
}

impl SlotArg {
    fn cells(&self) -> usize {
        match self {
            Self::Player => 2,
            _ => 1,
        }
    }
}

/// How far a value can be trusted (game-adapter.md §7.1). `to measure` is not one of them: such a
/// value is absent.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Confidence {
    /// Confirmed in game.
    Verified,
    /// Copied from the source it names.
    Reference,
}

/// One `[natives.<NAME>]` entry.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NativeData {
    /// 64-bit native id.
    pub id: u64,
    /// Argument cells: 1 for a scalar, 2 for an entity or a vector.
    pub args_cells: usize,
    /// Return cells, counted the same way.
    pub returns_cells: usize,
    /// How far this entry can be trusted.
    pub confidence: Confidence,
    /// Where it comes from.
    pub source: String,
}

/// One parsed build data file.
#[derive(Clone, Debug, PartialEq)]
pub struct BuildData {
    /// Schema version, currently [`BUILD_SCHEMA`].
    pub schema: u64,
    /// Build stem `<timestamp>-<hash16>`.
    pub id: String,
    /// Human build label.
    pub label: String,
    /// Identity block.
    pub identity: IdentityData,
    /// Entity limits.
    pub limits: LimitsData,
    /// Scan block.
    pub scan: ScanData,
    /// Calling convention.
    pub invoker: InvokerData,
    /// Tick natives and numbers.
    pub tick: TickData,
    /// Async creation.
    pub spawn: SpawnData,
    /// Script program layout.
    pub program: ProgramData,
    /// 64-bit model keys by name, `None` until measured.
    pub models: BTreeMap<String, Option<u64>>,
    /// The calls of each measured slot.
    pub slots: BTreeMap<Slot, Vec<SlotCall>>,
    /// What the weather native takes for each index of the wire, `None` until measured.
    pub weather: BTreeMap<u16, Option<u64>>,
    /// Every native the client may call.
    pub natives: BTreeMap<String, NativeData>,
    /// The first bytes of the function behind the pause menu's Save and Load, `None` for a byte
    /// that may be any. `None` as a whole until it is measured.
    pub pause_menu_save: Option<Vec<Option<u8>>>,
    /// Where the driver, the front right, the rear left and the rear right seat are from the origin
    /// of a vehicle: right, forward and up in metres. `None` until they are measured.
    pub seats: Option<[[f32; 3]; 4]>,
}

impl BuildData {
    /// Parse and validate one build-data file.
    pub fn parse(raw: &str) -> Result<Self> {
        let root: toml::Table = toml::from_str(raw).map_err(|source| Error::InvalidField {
            field: "toml".to_owned(),
            reason: source.to_string(),
        })?;

        let schema = required_u64(&root, "schema")?;
        if schema != BUILD_SCHEMA {
            return Err(Error::UnknownSchema {
                found: schema,
                expected: BUILD_SCHEMA,
            });
        }
        let id = required_string(&root, "id")?;
        let label = required_string(&root, "label")?;

        let identity_table = require_table(&root, "identity")?;
        let timestamp = u32_from_u64(
            required_u64(identity_table, "identity.timestamp")?,
            "identity.timestamp",
        )?;
        let headers_hex = required_string(identity_table, "identity.headers_sha256")?;
        let headers_sha256 = decode_hex::<32>(&headers_hex, "identity.headers_sha256")?;
        let guid_hex = required_string(identity_table, "identity.codeview_guid")?;
        let codeview_guid = decode_hex::<16>(&guid_hex, "identity.codeview_guid")?;
        let codeview_age = u32_from_u64(
            required_u64(identity_table, "identity.codeview_age")?,
            "identity.codeview_age",
        )?;
        let pdb_name = required_string(identity_table, "identity.pdb_name")?;
        let image_size_min = required_usize(identity_table, "identity.image_size_min")?;
        let identity = IdentityData {
            timestamp,
            headers_sha256,
            codeview_guid,
            codeview_age,
            pdb_name,
            image_size_min,
        };

        let stem = format!(
            "{}-{}",
            identity.timestamp,
            encode_hex(&identity.headers_sha256[..8])
        );
        if id != stem {
            return Err(Error::IdMismatch { id, stem });
        }

        let scan_table = require_table(&root, "scan")?;
        let argc_probe_hex = required_string(scan_table, "scan.argc_probe")?;
        let argc_probe = decode_hex::<4>(&argc_probe_hex, "scan.argc_probe")?;
        let scan = ScanData {
            min_function_len: required_usize(scan_table, "scan.min_function_len")?,
            argc_probe,
            argc_probe_window: required_usize(scan_table, "scan.argc_probe_window")?,
            branch_window: required_usize(scan_table, "scan.branch_window")?,
            id_window: required_usize(scan_table, "scan.id_window")?,
            cold_block_min: required_usize(scan_table, "scan.cold_block_min")?,
            min_bound_natives: required_usize(scan_table, "scan.min_bound_natives")?,
            expected_natives: required_usize(scan_table, "scan.expected_natives")?,
            pdata_entries: optional_u64(scan_table, "scan.pdata_entries")?,
            scan_time_ms: optional_u64(scan_table, "scan.scan_time_ms")?,
        };

        let tick_table = require_table(&root, "tick")?;
        let tick = TickData {
            carrier: required_nonempty_string(tick_table, "tick.carrier")?,
            frame_gate: required_nonempty_string(tick_table, "tick.frame_gate")?,
            thread_probe: required_nonempty_string(tick_table, "tick.thread_probe")?,
            elect_frames: required_u64(tick_table, "tick.elect_frames")?,
            lost_frames: required_u64(tick_table, "tick.lost_frames")?,
            late_poll_frames: required_u64(tick_table, "tick.late_poll_frames")?,
        };

        let limits_table = require_table(&root, "limits")?;
        let limit = |field| measured(required_u64(limits_table, field));
        let data = Self {
            schema,
            id,
            label,
            identity,
            limits: LimitsData {
                max_remote_peds: limit("limits.max_remote_peds")?,
                max_remote_vehicles: limit("limits.max_remote_vehicles")?,
                max_remote_objects: limit("limits.max_remote_objects")?,
            },
            scan,
            invoker: parse_invoker(require_table(&root, "invoker")?)?,
            tick,
            spawn: parse_spawn(require_table(&root, "spawn")?)?,
            program: parse_program(require_table(&root, "program")?)?,
            models: parse_models(require_table(&root, "models")?)?,
            slots: parse_slots(&root)?,
            weather: parse_weather(require_table(&root, "weather")?)?,
            natives: parse_natives(require_table(&root, "natives")?)?,
            pause_menu_save: parse_pattern(&root, "patterns.pause_menu_save")?,
            seats: parse_seats(&root)?,
        };
        data.check_natives()?;
        Ok(data)
    }

    /// Everything that names a native names one of the file, and no native has more cells than the
    /// buffers of a call.
    fn check_natives(&self) -> Result<()> {
        let slots = self.slots.iter();
        let slots = slots.flat_map(|(slot, calls)| calls.iter().map(|call| (slot.name(), call)));
        let named = [
            ("tick.carrier", &self.tick.carrier),
            ("tick.frame_gate", &self.tick.frame_gate),
            ("tick.thread_probe", &self.tick.thread_probe),
            ("spawn.ped.native", &self.spawn.ped.native),
            ("spawn.vehicle.native", &self.spawn.vehicle.native),
        ];
        let called = slots.clone().map(|(field, call)| (field, &call.native));
        for (field, name) in named.into_iter().chain(called) {
            if !self.natives.contains_key(name) {
                return Err(invalid_field(
                    field,
                    format!("native `{name}` is missing from [natives]"),
                ));
            }
        }
        for (field, call) in slots {
            let takes = self.natives[&call.native].args_cells;
            let has: usize = call.args.iter().map(SlotArg::cells).sum();
            if has != takes {
                return Err(invalid_field(
                    field,
                    format!("{has} cells, but `{}` takes {takes}", call.native),
                ));
            }
        }
        for create in [&self.spawn.ped, &self.spawn.vehicle] {
            let takes = self.natives[&create.native].args_cells;
            if create.template.len() != takes {
                let has = create.template.len();
                return Err(invalid_field(
                    "spawn.template",
                    format!("{has} cells, but `{}` takes {takes}", create.native),
                ));
            }
        }
        for (name, native) in &self.natives {
            if native.args_cells > self.invoker.max_arg_cells
                || native.returns_cells > self.invoker.ret_cells
            {
                return Err(invalid_field(
                    format!("natives.{name}"),
                    "more cells than [invoker] allows",
                ));
            }
        }
        Ok(())
    }

    /// The data of build `id`: the file in the folder of `config` if a developer put one there, else
    /// the embedded one.
    pub fn load(id: &BuildId, config: &Gta6Config) -> Result<Self> {
        if let Some(dir) = &config.build_data_dir {
            let path = dir.join(format!("{}.toml", id.stem()));
            match std::fs::read_to_string(&path) {
                Ok(raw) => {
                    let data = Self::parse(&raw)?;
                    return data.matches(id).then_some(data).ok_or(Error::UnknownBuild {
                        build: id.stem(),
                        known: path.display().to_string(),
                    });
                }
                Err(error) if error.kind() == ErrorKind::NotFound => {}
                Err(source) => return Err(Error::BuildFile { path, source }),
            }
        }
        Self::load_embedded(id).cloned()
    }

    /// Look up the embedded build matching `id`; refuse any other build.
    pub fn load_embedded(id: &BuildId) -> Result<&'static BuildData> {
        static EMBEDDED: OnceLock<std::result::Result<BuildData, String>> = OnceLock::new();
        let parsed = EMBEDDED.get_or_init(|| {
            BuildData::parse(EMBEDDED_BUILD_RAW).map_err(|error| error.to_string())
        });
        let data = match parsed {
            Ok(data) => data,
            Err(message) => {
                return Err(invalid_field(
                    "embedded build data".to_owned(),
                    message.clone(),
                ));
            }
        };
        if data.matches(id) {
            Ok(data)
        } else {
            Err(Error::UnknownBuild {
                build: id.stem(),
                known: data.id.clone(),
            })
        }
    }

    /// Whether this file's identity equals `id`.
    pub fn matches(&self, id: &BuildId) -> bool {
        self.identity.timestamp == id.timestamp
            && self.identity.headers_sha256 == id.headers_sha256
            && self.identity.codeview_guid == id.guid
            && self.identity.codeview_age == id.age
    }

    /// The scan constants as [`ScanParams`].
    pub fn scan_params(&self) -> ScanParams {
        ScanParams {
            min_function_len: self.scan.min_function_len,
            argc_probe: self.scan.argc_probe,
            argc_probe_window: self.scan.argc_probe_window,
            branch_window: self.scan.branch_window,
            id_window: self.scan.id_window,
            cold_block_min: self.scan.cold_block_min,
        }
    }

    /// How many natives are only copied from a reference, for the log.
    pub fn unverified_natives(&self) -> usize {
        let natives = self.natives.values();
        natives
            .filter(|native| native.confidence == Confidence::Reference)
            .count()
    }

    /// Resolve a native name to its id.
    pub fn native_id(&self, name: &str) -> Option<u64> {
        self.natives.get(name).map(|native| native.id)
    }

    /// The carrier, frame-gate and thread-probe names in that order.
    pub fn required_names(&self) -> [&str; 3] {
        [
            self.tick.carrier.as_str(),
            self.tick.frame_gate.as_str(),
            self.tick.thread_probe.as_str(),
        ]
    }
}

fn invalid_field(field: impl Into<String>, reason: impl Into<String>) -> Error {
    Error::InvalidField {
        field: field.into(),
        reason: reason.into(),
    }
}

fn require_table<'a>(root: &'a toml::Table, name: &str) -> Result<&'a toml::Table> {
    match root.get(name) {
        Some(toml::Value::Table(table)) => Ok(table),
        Some(_) => Err(invalid_field(name, "expected a table")),
        None => Err(invalid_field(name, "missing")),
    }
}

fn parse_invoker(table: &toml::Table) -> Result<InvokerData> {
    let cells = |field| match required_usize(table, field)? {
        cells if cells > MAX_CELLS => Err(invalid_field(field, format!("more than {MAX_CELLS}"))),
        cells => Ok(cells),
    };
    let retc = required_u64(table, "invoker.retc")?;
    Ok(InvokerData {
        max_arg_cells: cells("invoker.max_arg_cells")?,
        ret_cells: cells("invoker.ret_cells")?,
        retc: i32::try_from(retc).map_err(|_| invalid_field("invoker.retc", "too large"))?,
        call_budget_us: required_u64(table, "invoker.call_budget_us")?,
    })
}

fn parse_spawn(table: &toml::Table) -> Result<SpawnData> {
    Ok(SpawnData {
        pin_rva: required_rva(table, "spawn.pin_rva")?,
        unpin_rva: required_rva(table, "spawn.unpin_rva")?,
        timeout_frames: required_u64(table, "spawn.timeout_frames")?,
        status_offset: required_usize(table, "spawn.status_offset")?,
        error_offset: required_usize(table, "spawn.error_offset")?,
        entity_offset: required_usize(table, "spawn.entity_offset")?,
        ped: parse_create(table, "ped")?,
        vehicle: parse_create(table, "vehicle")?,
    })
}

fn parse_create(spawn: &toml::Table, kind: &str) -> Result<CreateData> {
    let table = require_table(spawn, kind)?;
    let field = |name| format!("spawn.{kind}.{name}");
    let task_type = field("task_type");
    let template = field("template");
    let Some(toml::Value::Array(cells)) = table.get("template") else {
        return Err(invalid_field(template, "expected a list of cells"));
    };
    let cells = cells.iter().map(|cell| parse_cell(cell, &template));
    Ok(CreateData {
        native: required_nonempty_string(table, &field("native"))?,
        task_type: parse_hex_u64(&required_string(table, &task_type)?, &task_type)?,
        template: cells.collect::<Result<_>>()?,
    })
}

/// A number, `0x` and hexadecimal digits for the bits a TOML integer cannot hold, or a name.
fn parse_cell(cell: &toml::Value, field: &str) -> Result<TemplateCell> {
    let text = match cell {
        toml::Value::Integer(value) if *value >= 0 => {
            return Ok(TemplateCell::Literal(*value as u64));
        }
        toml::Value::String(text) => text.as_str(),
        _ => return Err(invalid_field(field, "a cell is a number or a string")),
    };
    Ok(match text {
        "@model" => TemplateCell::Model,
        "@position" => TemplateCell::PositionXy,
        "@position_z" => TemplateCell::PositionZ,
        "@heading" => TemplateCell::Heading,
        "@task_token" => TemplateCell::TaskToken,
        _ => TemplateCell::Literal(parse_hex_u64(text, field)?),
    })
}

fn parse_program(table: &toml::Table) -> Result<ProgramData> {
    let offset = |field| required_usize(table, field);
    let type_record_size = offset("program.type_record_size")?;
    let type_hash_offset = offset("program.type_hash_offset")?;
    if type_record_size > MAX_TYPE_RECORD || type_hash_offset.saturating_add(8) > type_record_size {
        let size = format!("{type_record_size} bytes, with the hash at {type_hash_offset}");
        return Err(invalid_field("program.type_record_size", size));
    }
    Ok(ProgramData {
        context_offset: offset("program.context_offset")?,
        getter_offset: offset("program.getter_offset")?,
        strong_table_offset: offset("program.strong_table_offset")?,
        strong_slots_offset: offset("program.strong_slots_offset")?,
        strong_stride_offset: offset("program.strong_stride_offset")?,
        type_count_offset: offset("program.type_count_offset")?,
        type_table_offset: offset("program.type_table_offset")?,
        type_entry_size: offset("program.type_entry_size")?,
        type_module_records: offset("program.type_module_records")?,
        type_record_size,
        type_hash_offset,
        tls_slot_max: offset("program.tls_slot_max")?,
    })
}

fn parse_models(table: &toml::Table) -> Result<BTreeMap<String, Option<u64>>> {
    let model = |name: &String| {
        let field = format!("models.{name}");
        let key = required_string(table, &field).and_then(|key| parse_hex_u64(&key, &field));
        Ok((name.clone(), measured(key)?))
    };
    table.keys().map(model).collect()
}

fn parse_slots(root: &toml::Table) -> Result<BTreeMap<Slot, Vec<SlotCall>>> {
    let mut slots = BTreeMap::new();
    let suppression = Slot::SUPPRESSION.map(|slot| ("suppression", slot));
    let environment = Slot::ENVIRONMENT.map(|slot| ("environment", slot));
    for (section, slot) in suppression.into_iter().chain(environment) {
        let table = require_table(root, section)?;
        let field = format!("{section}.{}", slot.name());
        match table.get(slot.name()) {
            Some(toml::Value::String(text)) if text.trim() == TO_MEASURE => {}
            Some(toml::Value::Array(calls)) if !calls.is_empty() => {
                let calls = calls.iter().map(|call| parse_slot_call(call, slot, &field));
                slots.insert(slot, calls.collect::<Result<_>>()?);
            }
            Some(_) => return Err(invalid_field(field, "`to measure` or a list of calls")),
            None => return Err(invalid_field(field, "missing")),
        }
    }
    Ok(slots)
}

/// `{ native = "<NAME>", args = [...], every_frames = 1 }`, or `at_end = true`. An argument is a
/// cell as in a spawn template, `@player`, or a name of a value that this slot has. A suppression call
/// says when it is made, because nothing else asks for it.
fn parse_slot_call(call: &toml::Value, slot: Slot, field: &str) -> Result<SlotCall> {
    let toml::Value::Table(call) = call else {
        return Err(invalid_field(field, "a call is a table"));
    };
    let Some(toml::Value::Array(args)) = call.get("args") else {
        return Err(invalid_field(field, "a call has a list of `args`"));
    };
    let arg = |arg: &toml::Value| {
        Ok(match (arg.as_str(), slot) {
            (Some("@player"), _) => SlotArg::Player,
            (Some("@hour"), Slot::SetTimeOfDay) => SlotArg::Hour,
            (Some("@minute"), Slot::SetTimeOfDay) => SlotArg::Minute,
            (Some("@weather"), Slot::SetWeather) => SlotArg::Weather,
            (Some("@max_wanted"), Slot::WantedLevel) => SlotArg::MaxWanted,
            _ => match parse_cell(arg, field)? {
                TemplateCell::Literal(bits) => SlotArg::Literal(bits),
                _ => return Err(invalid_field(field, "a value of a spawn template")),
            },
        })
    };
    let every_frames = match call.get("every_frames") {
        None => 0,
        Some(_) => required_u64(call, &format!("{field}.every_frames"))?,
    };
    let at_end = match call.get("at_end") {
        None => false,
        Some(toml::Value::Boolean(at_end)) => *at_end,
        Some(_) => return Err(invalid_field(field, "`at_end` is true or false")),
    };
    if at_end && every_frames > 0 {
        return Err(invalid_field(field, "a call at the end is made once"));
    }
    if !at_end && every_frames == 0 && Slot::SUPPRESSION.contains(&slot) {
        return Err(invalid_field(field, "a call that is never made"));
    }
    Ok(SlotCall {
        every_frames,
        at_end,
        native: required_nonempty_string(call, &format!("{field}.native"))?,
        args: args.iter().map(arg).collect::<Result<_>>()?,
    })
}

fn parse_weather(table: &toml::Table) -> Result<BTreeMap<u16, Option<u64>>> {
    let weather = |index: &String| {
        let field = format!("weather.{index}");
        let value = required_string(table, &field).and_then(|value| parse_hex_u64(&value, &field));
        let index = index.parse();
        let index = index.map_err(|_| invalid_field(&field, "the key is an index of the wire"))?;
        Ok((index, measured(value)?))
    };
    table.keys().map(weather).collect()
}

/// The bytes of `[patterns.<name>]`, two hex digits each, or `?` for one that may be any.
fn parse_pattern(root: &toml::Table, field: &str) -> Result<Option<Vec<Option<u8>>>> {
    let (section, name) = field.split_once('.').unwrap_or_default();
    let entry = require_table(require_table(root, section)?, name)?;
    let text = required_string(entry, &format!("{field}.bytes"));
    let Some(text) = measured(text)? else {
        return Ok(None);
    };
    required_string(entry, &format!("{field}.source"))?;
    let byte = |word: &str| match word {
        "?" => Ok(None),
        _ => u8::from_str_radix(word, 16)
            .map(Some)
            .map_err(|_| invalid_field(field, format!("`{word}` is no byte"))),
    };
    let bytes = text.split_whitespace().map(byte);
    let bytes = bytes.collect::<Result<Vec<_>>>()?;
    if !matches!(bytes.first(), Some(Some(_))) {
        return Err(invalid_field(field, "it has to begin with a byte"));
    }
    Ok(Some(bytes))
}

fn parse_natives(table: &toml::Table) -> Result<BTreeMap<String, NativeData>> {
    let native = |name: &String| {
        let entry = require_table(table, name)?;
        let field = |key| format!("natives.{name}.{key}");
        let id = field("id");
        let confidence = field("confidence");
        let native = NativeData {
            id: parse_hex_u64(&required_string(entry, &id)?, &id)?,
            args_cells: required_usize(entry, &field("args_cells"))?,
            returns_cells: required_usize(entry, &field("returns_cells"))?,
            confidence: match required_string(entry, &confidence)?.as_str() {
                "verified" => Confidence::Verified,
                "reference" => Confidence::Reference,
                _ => return Err(invalid_field(confidence, "`verified` or `reference`")),
            },
            source: required_nonempty_string(entry, &field("source"))?,
        };
        Ok((name.clone(), native))
    };
    table.keys().map(native).collect()
}

/// `None` for a value that is still `to measure`, where the client can do without it.
fn measured<T>(value: Result<T>) -> Result<Option<T>> {
    match value {
        Err(Error::ToMeasure { .. }) => Ok(None),
        value => value.map(Some),
    }
}

/// Reads `[seats]`. All four are measured together: one alone would put a passenger in the driver.
fn parse_seats(root: &toml::Table) -> Result<Option<[[f32; 3]; 4]>> {
    if !root.contains_key("seats") {
        return Ok(None);
    }
    let table = require_table(root, "seats")?;
    let mut seats = [[0.0; 3]; 4];
    for (seat, name) in seats.iter_mut().zip(SEAT_NAMES) {
        let field = format!("seats.{name}");
        match table.get(name) {
            Some(toml::Value::String(text)) if text.trim() == TO_MEASURE => return Ok(None),
            Some(toml::Value::Array(axes)) if axes.len() == seat.len() => {
                for (out, axis) in seat.iter_mut().zip(axes) {
                    let metres = axis.as_float().filter(|metres| metres.is_finite());
                    let metres = metres
                        .ok_or_else(|| invalid_field(field.as_str(), "expected three floats"))?;
                    *out = metres as f32;
                }
            }
            Some(_) => return Err(invalid_field(field, "expected three floats")),
            None => return Err(invalid_field(field, "missing")),
        }
    }
    Ok(Some(seats))
}

fn required_string(table: &toml::Table, field: &str) -> Result<String> {
    match table.get(field.rsplit('.').next().unwrap_or(field)) {
        Some(toml::Value::String(text)) => {
            if text.trim() == TO_MEASURE {
                Err(Error::ToMeasure {
                    field: field.to_owned(),
                })
            } else {
                Ok(text.clone())
            }
        }
        Some(_) => Err(invalid_field(field, "expected a string")),
        None => Err(invalid_field(field, "missing")),
    }
}

fn required_nonempty_string(table: &toml::Table, field: &str) -> Result<String> {
    let text = required_string(table, field)?;
    if text.is_empty() {
        return Err(invalid_field(field, "must not be empty"));
    }
    Ok(text)
}

fn required_u64(table: &toml::Table, field: &str) -> Result<u64> {
    match table.get(field.rsplit('.').next().unwrap_or(field)) {
        Some(toml::Value::Integer(value)) if *value >= 0 => Ok(*value as u64),
        Some(toml::Value::String(text)) if text.trim() == TO_MEASURE => Err(Error::ToMeasure {
            field: field.to_owned(),
        }),
        Some(_) => Err(invalid_field(field, "expected a non-negative integer")),
        None => Err(invalid_field(field, "missing")),
    }
}

fn optional_u64(table: &toml::Table, field: &str) -> Result<Option<u64>> {
    match table.get(field.rsplit('.').next().unwrap_or(field)) {
        None => Ok(None),
        Some(toml::Value::Integer(value)) if *value >= 0 => Ok(Some(*value as u64)),
        Some(toml::Value::String(text)) if text.trim() == TO_MEASURE => Err(Error::ToMeasure {
            field: field.to_owned(),
        }),
        Some(_) => Err(invalid_field(field, "expected a non-negative integer")),
    }
}

fn required_usize(table: &toml::Table, field: &str) -> Result<usize> {
    let value = required_u64(table, field)?;
    usize::try_from(value).map_err(|_| invalid_field(field, "value does not fit in usize"))
}

fn required_rva(table: &toml::Table, field: &str) -> Result<usize> {
    let rva = parse_hex_u64(&required_string(table, field)?, field)?;
    usize::try_from(rva).map_err(|_| invalid_field(field, "value does not fit in usize"))
}

fn u32_from_u64(value: u64, field: &str) -> Result<u32> {
    u32::try_from(value).map_err(|_| invalid_field(field, "value does not fit in u32"))
}

fn decode_hex<const N: usize>(text: &str, field: &str) -> Result<[u8; N]> {
    if text.len() != N * 2 {
        return Err(invalid_field(
            field,
            format!("expected {} hex characters", N * 2),
        ));
    }
    let mut out = [0u8; N];
    for (index, byte) in out.iter_mut().enumerate() {
        let pair = &text[index * 2..index * 2 + 2];
        *byte = u8::from_str_radix(pair, 16)
            .map_err(|_| invalid_field(field, "expected hexadecimal digits"))?;
    }
    Ok(out)
}

fn parse_hex_u64(text: &str, field: &str) -> Result<u64> {
    let trimmed = text
        .strip_prefix("0x")
        .or_else(|| text.strip_prefix("0X"))
        .unwrap_or(text);
    if trimmed.is_empty() || !trimmed.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err(invalid_field(field, "expected a hexadecimal id"));
    }
    u64::from_str_radix(trimmed, 16).map_err(|_| invalid_field(field, "expected a hexadecimal id"))
}

fn encode_hex(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &byte in bytes {
        out.push(HEX[(byte >> 4) as usize] as char);
        out.push(HEX[(byte & 0x0f) as usize] as char);
    }
    out
}

#[cfg(test)]
mod tests;
