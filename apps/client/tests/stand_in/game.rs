//! The stand-in game: a process with the shape `sixm_client.dll` looks for, and nothing of a real
//! game. Its module is named like a layer's copy of the image and is larger than 64 MiB, its natives
//! are found in `.pdata` by their code, its script program lies in memory as its build data says, and
//! a "script thread" calls the carrier in every frame. The natives answer from a small world.

use std::arch::{asm, global_asm};
use std::collections::BTreeMap;
use std::f32::consts::TAU;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use sixm_gta6::{BuildId, Image};
use toml::Table;
use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleW, LoadLibraryW};
use windows_sys::Win32::System::Memory::{PAGE_EXECUTE_READWRITE, VirtualProtect};

/// The build data of the one real build, whose natives, models and layouts the stand-in keeps: the
/// build file and, after its last table, the file of the models.
const COMMITTED: &str = concat!(
    include_str!("../../../../data/builds/1794606036-7e4cf638cd8febe3.toml"),
    include_str!("../../../../data/builds/1794606036-7e4cf638cd8febe3.models.toml"),
);
/// Where the player of the stand-in is at first: where the server puts whoever joins.
pub const SPAWN: [f32; 3] = [100.0, 200.0, 30.0];
/// Radius of the circle it walks, and how fast, in metres per second.
pub const RADIUS: f32 = 5.0;
const SPEED: f32 = 1.4;
const FRAME: Duration = Duration::from_millis(16);
/// Frames a task takes to create an entity.
const TASK_FRAMES: u32 = 3;
/// Set to ask for more natives than the stand-in has.
pub const MIN_NATIVES: &str = "SIXM_STAND_IN_MIN_NATIVES";

/// Makes the image larger than a game image has to be. Zeroes take no room in the file.
static mut BALLAST: [u8; 64 << 20] = [0; 64 << 20];

// 64 natives in the shape the scan looks for: `cmp dword [rcx+10h], 0`, a `js` into a cold block,
// and there `mov r64, imm64` with the id, which `patch_ids` fills in before the client is loaded.
global_asm!(
    ".altmacro",
    ".macro standin_native n",
    ".p2align 4",
    "standin_native_\\n:",
    ".seh_proc standin_native_\\n",
    ".seh_endprologue",
    "cmp dword ptr [rcx + 16], 0",
    "js 2f",
    "mov edx, \\n",
    "jmp {dispatch}",
    "2:",
    "standin_cold_\\n:",
    "movabs rax, 0x1111111111111111",
    "ret",
    ".zero 24, 0xcc",
    ".seh_endproc",
    ".endm",
    ".macro standin_entry n",
    ".quad standin_native_\\n",
    ".quad standin_cold_\\n",
    ".endm",
    ".text",
    ".set standin_i, 0",
    ".rept 64",
    "standin_native %standin_i",
    ".set standin_i, standin_i + 1",
    ".endr",
    ".section .rdata,\"dr\"",
    ".p2align 3",
    ".globl standin_natives",
    "standin_natives:",
    ".set standin_i, 0",
    ".rept 64",
    "standin_entry %standin_i",
    ".set standin_i, standin_i + 1",
    ".endr",
    ".text",
    ".noaltmacro",
    dispatch = sym dispatch,
);

unsafe extern "C" {
    /// Each native and its cold block.
    static standin_natives: [[usize; 2]; 64];
    static _tls_index: u32;
}

/// What a native is called with (game-adapter.md §9).
#[repr(C)]
struct Context {
    args: *mut u64,
    ret: *mut u64,
    argc: i32,
    retc: i32,
}

struct Entity {
    is_vehicle: bool,
    model: u64,
    position: [f32; 3],
    heading: f32,
    /// Every place it was put at.
    path: Vec<[f32; 3]>,
    /// The vehicle a ped sits in, and the number of the seat.
    seat: Option<(u64, i32)>,
    /// Every seat it was put in.
    sat: Vec<i32>,
    is_deleted: bool,
}

struct Task {
    at: usize,
    frames_left: u32,
    entity: Entity,
}

struct World {
    /// The name of each native, by its number.
    names: Vec<String>,
    frame: u32,
    /// The player is entity 1.
    entities: BTreeMap<u64, Entity>,
    tasks: Vec<Task>,
    /// Address of the strong handle slots.
    slots: usize,
    next_slot: usize,
    walked: f32,
    /// Creations asked with a token that is not the one of their task type.
    refused_tasks: u32,
}

static WORLD: Mutex<Option<World>> = Mutex::new(None);

fn world() -> MutexGuard<'static, Option<World>> {
    WORLD.lock().unwrap_or_else(PoisonError::into_inner)
}

fn entity_cells(id: u64) -> [u64; 2] {
    [id, 0x5151]
}

fn number(value: f32) -> u64 {
    u64::from(value.to_bits())
}

fn vector([x, y, z]: [f32; 3]) -> [u64; 2] {
    [number(x) | number(y) << 32, number(z)]
}

fn floats(xy: u64, z: u64) -> [f32; 3] {
    let bits = |cell: u64| f32::from_bits(cell as u32);
    [bits(xy), bits(xy >> 32), bits(z)]
}

extern "system" fn dispatch(context: *mut Context, index: usize) {
    // SAFETY: what a caller of a native passes, with as many argument cells as it says and room for
    // 32 cells back.
    let (args, ret) = unsafe {
        let context = &*context;
        let count = usize::try_from(context.argc).unwrap_or(0);
        let args = std::slice::from_raw_parts(context.args, count);
        (args, std::slice::from_raw_parts_mut(context.ret, 32))
    };
    if let Some(world) = world().as_mut() {
        world.call(index, args, ret);
    }
}

impl World {
    /// Puts `id` somewhere, and whoever sits in it with it.
    fn put(&mut self, id: u64, position: [f32; 3]) {
        for (&other, entity) in &mut self.entities {
            if other == id || entity.seat.is_some_and(|(vehicle, _)| vehicle == id) {
                entity.position = position;
                entity.path.push(position);
            }
        }
    }

    fn occupant(&self, vehicle: u64, seat: i32) -> Option<u64> {
        let mut entities = self.entities.iter().filter(|(_, it)| !it.is_deleted);
        let found = entities.find(|(_, it)| it.seat == Some((vehicle, seat)));
        found.map(|(&id, _)| id)
    }

    fn call(&mut self, index: usize, args: &[u64], ret: &mut [u64]) {
        let arg = |at: usize| args.get(at).copied().unwrap_or(0);
        let seat = self.entities.get(&arg(0)).and_then(|it| it.seat);
        let name = self.names.get(index).map_or("", String::as_str);
        let mut back = |cells: &[u64]| ret[..cells.len()].copy_from_slice(cells);
        let none = [0, 0];
        match name {
            "IS_PED_IN_ANY_VEHICLE" => return back(&[u64::from(seat.is_some())]),
            "GET_VEHICLE_PED_IS_USING" => {
                return back(&seat.map_or(none, |(vehicle, _)| entity_cells(vehicle)));
            }
            "GET_PED_IN_VEHICLE_SEAT" => {
                let found = self.occupant(arg(0), arg(2) as u32 as i32);
                return back(&found.map_or(none, entity_cells));
            }
            "SET_PED_INTO_VEHICLE" => {
                let vehicle = self.entities.get(&arg(2)).map(|it| it.position);
                if let (Some(at), Some(ped)) = (vehicle, self.entities.get_mut(&arg(0))) {
                    let number = arg(4) as u32 as i32;
                    ped.seat = Some((arg(2), number));
                    ped.sat.push(number);
                    ped.position = at;
                }
                return;
            }
            "SET_ENTITY_COORDS_NO_OFFSET" => {
                // Whoever is moved on its own is out of its vehicle.
                if let Some(entity) = self.entities.get_mut(&arg(0)) {
                    entity.seat = None;
                }
                return self.put(arg(0), floats(arg(2), arg(3)));
            }
            _ => {}
        }
        let entity = self.entities.get_mut(&arg(0)).filter(|it| !it.is_deleted);
        match name {
            "PLAYER_PED_ID" => back(&entity_cells(1)),
            "GET_FRAME_COUNT" => back(&[u64::from(self.frame)]),
            "GET_ID_OF_THIS_THREAD" => back(&[7]),
            "DOES_ENTITY_EXIST" => back(&[u64::from(entity.is_some())]),
            "GET_ENTITY_HEALTH" => back(&[200]),
            "GET_ENTITY_COORDS" => back(&vector(entity.map_or([0.0; 3], |it| it.position))),
            "GET_FINAL_RENDERED_CAM_COORD" => back(&vector(self.entities[&1].position)),
            "GET_ENTITY_HEADING" => back(&[number(entity.map_or(0.0, |it| it.heading))]),
            "GET_ENTITY_SPEED" => {
                let is_walking = arg(0) == 1 && self.walked > 0.0;
                back(&[number(if is_walking { SPEED } else { 0.0 })]);
            }
            "GET_ENTITY_FORWARD_VECTOR" => {
                let heading = entity.map_or(0.0, |it| it.heading).to_radians();
                back(&vector([-heading.sin(), heading.cos(), 0.0]));
            }
            "GET_PED_DESIRED_MOVE_BLEND_RATIO" => back(&[number(1.0)]),
            "GET_VEHICLE_MAX_NUMBER_OF_PASSENGERS" => back(&[3]),
            "HAS_MODEL_LOADED" | "HAS_COLLISION_LOADED_AROUND_ENTITY" => back(&[1]),
            "SET_ENTITY_HEADING" => {
                if let Some(entity) = entity {
                    entity.heading = f32::from_bits(arg(2) as u32);
                }
            }
            "DELETE_ENTITY" => {
                // One cell: the address of the entity, which becomes "no entity".
                let address = arg(0) as usize as *mut [u64; 2];
                // SAFETY: the caller passes the address of an entity of two cells.
                let [id, _] = unsafe { address.replace([0, 0]) };
                if let Some(entity) = self.entities.get_mut(&id) {
                    entity.is_deleted = true;
                }
            }
            "VI_CREATE_PED_ASYNC" => {
                let entity = created(false, arg(0), floats(arg(1), arg(2)), arg(3));
                back(&[self.task(entity, arg(13), 0)]);
            }
            "VI_CREATE_VEHICLE_ASYNC" => {
                let entity = created(true, arg(0), floats(arg(4), arg(5)), arg(6));
                back(&[self.task(entity, arg(13), 1)]);
            }
            // The rest holds the single-player world off, which this one does not have.
            _ => {}
        }
    }

    /// The address of a task that creates `entity`, or 0 when the token is not the one of its type.
    fn task(&mut self, entity: Entity, token: u64, expected: u64) -> u64 {
        if token != expected {
            self.refused_tasks += 1;
            return 0;
        }
        let at = leak(vec![0; 64]);
        self.tasks.push(Task {
            at,
            frames_left: TASK_FRAMES,
            entity,
        });
        at as u64
    }

    /// One frame of the game, which took `took`. The player walks once there is somebody to see it.
    fn advance(&mut self, took: Duration) {
        self.frame += 1;
        let others = self.entities.iter().skip(1);
        if others.map(|(_, it)| it).any(|it| !it.is_vehicle) {
            let step = SPEED * took.as_secs_f32();
            self.walked += step;
            let angle = self.walked / RADIUS;
            let player = self.entities.get_mut(&1).expect("the player");
            // On from where it is: the client may have put it elsewhere.
            player.position[0] -= step * angle.sin();
            player.position[1] += step * angle.cos();
            player.heading = (angle % TAU).to_degrees();
            player.path.push(player.position);
        }
        let mut at = 0;
        while at < self.tasks.len() {
            let task = &mut self.tasks[at];
            task.frames_left -= 1;
            if task.frames_left > 0 {
                at += 1;
                continue;
            }
            let task = self.tasks.swap_remove(at);
            let id = self.entities.keys().next_back().map_or(1, |last| last + 1);
            self.entities.insert(id, task.entity);
            // SAFETY: the object of the task, 64 bytes: the entity at 40, and at 18 that it is done.
            unsafe {
                ((task.at + 40) as *mut [u64; 2]).write_unaligned(entity_cells(id));
                ((task.at + 18) as *mut u8).write(5);
            }
        }
    }

    fn pinned(&self) -> usize {
        // SAFETY: the 256 slots of `memory`, which live as long as the process.
        let slots = unsafe { std::slice::from_raw_parts(self.slots as *const u64, 256) };
        slots.iter().filter(|slot| **slot != 0).count()
    }
}

fn created(is_vehicle: bool, model: u64, position: [f32; 3], heading: u64) -> Entity {
    Entity {
        is_vehicle,
        model,
        position,
        heading: f32::from_bits(heading as u32),
        path: vec![position],
        seat: None,
        sat: Vec::new(),
        is_deleted: false,
    }
}

/// The helper of the game that takes a strong handle of a task.
extern "system" fn pin(holder: *mut u64, task: usize) -> usize {
    if let Some(world) = world().as_mut() {
        world.next_slot = world.next_slot % 255 + 1;
        let slot = world.next_slot;
        // SAFETY: a slot of the 256, and the room of the caller for the handle.
        unsafe {
            (world.slots as *mut u64).add(slot).write(task as u64);
            holder.write((slot as u64) << 4 | 1);
        }
    }
    0
}

/// The helper that releases it.
extern "system" fn unpin(holder: *mut u64, _: usize) -> usize {
    if let Some(world) = world().as_mut() {
        // SAFETY: what `pin` wrote, and its slot.
        unsafe {
            let slot = (holder.read() >> 4 & 0x00ff_ffff) as usize % 256;
            (world.slots as *mut u64).add(slot).write(0);
        }
    }
    0
}

type Getter = extern "system" fn(usize, usize) -> usize;

/// The program of the script thread, once `memory` has made it.
static PROGRAM: Mutex<usize> = Mutex::new(0);

extern "system" fn program(_: usize, _: usize) -> usize {
    *PROGRAM.lock().unwrap_or_else(PoisonError::into_inner)
}

extern "system" fn nothing(_: usize, _: usize) -> usize {
    0
}

/// The virtual table of the script context, whose fifth function gives the program.
static VTABLE: [Getter; 5] = [nothing, nothing, nothing, nothing, program];

/// The part of the thread block of the game that the client reads.
#[repr(C)]
struct ScriptBlock {
    context: std::cell::Cell<usize>,
    strong_table: std::cell::Cell<usize>,
}

thread_local! {
    static SCRIPT: ScriptBlock = const {
        ScriptBlock {
            context: std::cell::Cell::new(0),
            strong_table: std::cell::Cell::new(0),
        }
    };
}

/// Where `SCRIPT` is in the thread local storage of this image: the same in every thread.
fn script_offset() -> usize {
    let slots: *const usize;
    // SAFETY: on x86_64 Windows `gs:[0x58]` is the array of the thread local storage blocks.
    unsafe { asm!("mov {}, gs:[0x58]", out(reg) slots, options(nostack, readonly)) };
    // SAFETY: the block of this image, whose number the linker keeps in `_tls_index`.
    let block = unsafe { *slots.add(_tls_index as usize) };
    SCRIPT.with(|script| std::ptr::from_ref(script) as usize - block)
}

/// Bytes that stay for as long as the process does, as the objects of a game.
fn leak(bytes: Vec<u8>) -> usize {
    Box::leak(bytes.into_boxed_slice()).as_mut_ptr() as usize
}

fn put(bytes: &mut [u8], at: usize, value: &[u8]) {
    bytes[at..at + value.len()].copy_from_slice(value);
}

/// Lays out the program and the strong handles of the script thread, on that thread. Gives the
/// address of the slots.
fn memory(build: &Table) -> usize {
    let hash = |kind: &str| {
        let text = build["spawn"][kind]["task_type"].as_str().expect("a hash");
        u64::from_str_radix(text.trim_start_matches("0x"), 16).expect("hexadecimal")
    };
    let mut records = vec![0; 2 * 136];
    put(&mut records, 16, &hash("ped").to_le_bytes());
    put(&mut records, 136 + 16, &hash("vehicle").to_le_bytes());
    let mut module = vec![0; 64];
    put(&mut module, 48, &leak(records).to_le_bytes());
    let mut range = vec![0; 24];
    put(&mut range, 0, &leak(module).to_le_bytes());
    put(&mut range, 20, &2_u32.to_le_bytes());
    let mut object = vec![0; 512];
    put(&mut object, 324, &1_u32.to_le_bytes());
    put(&mut object, 328, &leak(range).to_le_bytes());
    *PROGRAM.lock().unwrap_or_else(PoisonError::into_inner) = leak(object);

    let slots = leak(vec![0; 256 * 8]);
    let mut table = vec![0; 5664];
    put(&mut table, 5648, &slots.to_le_bytes());
    put(&mut table, 5660, &8_u32.to_le_bytes());
    let context = Box::leak(Box::new(VTABLE.as_ptr() as usize));
    SCRIPT.with(|script| {
        script.context.set(std::ptr::from_mut(context) as usize);
        script.strong_table.set(leak(table));
    });
    slots
}

/// The mapped image of this process.
fn own_image() -> (usize, Image) {
    // SAFETY: null asks for the program of this process.
    let base = unsafe { GetModuleHandleW(std::ptr::null()) } as usize;
    // SAFETY: the headers of a mapped program: `e_lfanew`, and `SizeOfImage` 80 bytes behind it.
    let size = unsafe {
        let e_lfanew = *((base + 0x3c) as *const u32) as usize;
        *((base + e_lfanew + 24 + 56) as *const u32) as usize
    };
    // SAFETY: the whole program is mapped for as long as the process.
    let image = unsafe { Image::from_mapped(base as *const u8, size) }.expect("an image");
    (base, image)
}

/// Build data for this program, as `<folder>/<build>.toml`. Returns the names of its natives.
fn write_build_data(folder: &Path, base: usize, image: &Image) -> (Table, Vec<String>) {
    let id = BuildId::compute(image).expect("an identity");
    let mut build: Table = COMMITTED.parse().expect("the committed build data");
    let names: Vec<String> = build["natives"]
        .as_table()
        .expect("natives")
        .keys()
        .cloned()
        .collect();
    assert!(names.len() <= 64, "{} natives, and 64 stubs", names.len());
    let mut set = |table: &str, key: &str, value: toml::Value| {
        let table = build[table].as_table_mut().expect("a table");
        table.insert(key.to_owned(), value);
    };
    let text = |it: String| toml::Value::String(it);
    let whole = |it: usize| toml::Value::Integer(it as i64);
    set("identity", "timestamp", whole(id.timestamp as usize));
    set("identity", "headers_sha256", text(id.headers_hex()));
    set("identity", "codeview_guid", text(id.guid_hex()));
    set("identity", "codeview_age", whole(id.age as usize));
    let least = std::env::var(MIN_NATIVES).ok();
    let least = least.map_or(names.len(), |it| it.parse().expect("a number"));
    set("scan", "min_bound_natives", whole(least));
    set("scan", "expected_natives", whole(names.len()));
    let rva = |it: usize| text(format!("{:#x}", it - base));
    set("spawn", "pin_rva", rva(pin as *const () as usize));
    set("spawn", "unpin_rva", rva(unpin as *const () as usize));
    let script = script_offset();
    set("program", "context_offset", whole(script));
    set("program", "strong_table_offset", whole(script + 8));
    build.insert("id".to_owned(), text(id.stem()));
    build.insert("label".to_owned(), text("stand-in".to_owned()));
    fs::create_dir_all(folder).expect("a folder");
    let file = folder.join(format!("{}.toml", id.stem()));
    fs::write(file, toml::to_string(&build).expect("toml")).expect("written");
    (build, names)
}

/// Writes the id of each native of the build data into the cold block of its stub.
fn patch_ids(build: &Table, names: &[String]) {
    for (index, name) in names.iter().enumerate() {
        let id = build["natives"][name]["id"].as_str().expect("an id");
        let id = u64::from_str_radix(id.trim_start_matches("0x"), 16).expect("hexadecimal");
        // SAFETY: the table that the assembler made, and behind the two bytes of the `mov` its
        // eight bytes of the number, which are made writable for the write.
        unsafe {
            let immediate = (standin_natives[index][1] + 2) as *mut u64;
            let mut before = 0;
            let made = VirtualProtect(immediate.cast(), 8, PAGE_EXECUTE_READWRITE, &mut before);
            assert_ne!(made, 0, "the code cannot be written");
            immediate.write_unaligned(id);
            VirtualProtect(immediate.cast(), 8, before, &mut before);
        }
    }
}

/// Calls the carrier as a script of the game does, through whatever detour is on it.
fn call_carrier(stub: usize) {
    let mut ret = [0_u64; 32];
    let mut args = [0_u64; 1];
    let mut context = Context {
        args: args.as_mut_ptr(),
        ret: ret.as_mut_ptr(),
        argc: 0,
        retc: 2,
    };
    // SAFETY: the address of a stub of this program, which takes a context.
    let native: extern "system" fn(*mut Context) = unsafe { std::mem::transmute(stub) };
    native(&mut context);
}

fn report(world: &World) -> Value {
    let remote: Vec<Value> = (world.entities.iter().filter(|(id, _)| **id != 1))
        .map(|(_, it)| {
            json!({
                "vehicle": it.is_vehicle,
                "model": format!("{:#018x}", it.model),
                "path": it.path,
                "sat": it.sat,
                "deleted": it.is_deleted,
            })
        })
        .collect();
    json!({
        "own": world.entities[&1].path,
        "remote": remote,
        "pinned": world.pinned(),
        "tasks": world.tasks.len(),
        "refused_tasks": world.refused_tasks,
    })
}

/// Runs the game in `folder` until a file `stop` is there, with the client loaded from `client`.
/// Writes `report.json`. The thread that calls this is the script thread.
pub fn run(folder: &Path, client: &Path) {
    // Or the linker leaves it out.
    std::hint::black_box(&raw const BALLAST);
    let (base, image) = own_image();
    let (build, names) = write_build_data(&folder.join("builds"), base, &image);
    patch_ids(&build, &names);
    let carrier = names.iter().position(|name| name == "PLAYER_PED_ID");
    let carrier = carrier.expect("the carrier");
    // SAFETY: the table that the assembler made.
    let carrier = unsafe { standin_natives[carrier][0] };
    let player = created(false, 0, SPAWN, 0);
    *world() = Some(World {
        names,
        frame: 0,
        entities: BTreeMap::from([(1, player)]),
        tasks: Vec::new(),
        slots: memory(&build),
        next_slot: 0,
        walked: 0.0,
        refused_tasks: 0,
    });

    let code = || {
        // SAFETY: the first bytes of a stub of this program.
        unsafe { std::ptr::read_volatile(carrier as *const [u8; 16]) }
    };
    let untouched = code();

    let wide: Vec<u16> = {
        use std::os::windows::ffi::OsStrExt;
        client.as_os_str().encode_wide().chain([0]).collect()
    };
    // SAFETY: the client of this build, which a layer loads the same way.
    let loaded = unsafe { LoadLibraryW(wide.as_ptr()) };
    assert_ne!(loaded, 0, "{client:?} does not load");

    let stop: PathBuf = folder.join("stop");
    let started = Instant::now();
    let mut last = started;
    while !stop.exists() && started.elapsed() < Duration::from_secs(120) {
        let now = Instant::now();
        if let Some(world) = world().as_mut() {
            world.advance(now - last);
        }
        last = now;
        call_carrier(carrier);
        thread::sleep(FRAME);
    }
    let mut said = report(world().as_ref().expect("the world"));
    // Whether there is a detour on the carrier.
    said["carrier_patched"] = json!(code() != untouched);
    fs::write(folder.join("report.json"), said.to_string()).expect("a report");
}
