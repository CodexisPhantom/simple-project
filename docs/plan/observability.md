# Observability

Logs, crash artefacts, metrics, the D1 position log, and the netcode record/replay format.

This document owns: how `tracing` is set up for every binary, where each binary writes its logs,
how a client crash produces a minidump next to those logs, the client status file that detects a
stale DLL, the in-game and server counters that police [ADR-0015](decisions/0015-performance-budgets.md),
the position log the D1 exit test compares ([ADR-0001](decisions/0001-mvp-scope.md)), the
recording format `sixm-bot` replays, and the launcher's diagnostic export.

It does not own: what the numbers must be worth as product budgets (performance.md), the wire
format inside a datagram (networking.md), the per-resource profiler's internals (scripting.md),
the launcher UI (launcher.md), or the fault *policy* — that is
[ADR-0020](decisions/0020-fault-policy.md), which this document implements.

Terms follow the glossary in [00-context.md §6](../bootstrap/00-context.md): layer, host, adapter,
resource, owner, snapshot/delta, developer mode. Additions used here: **crash record** (a small
text file describing a fault, written before any dump), **position log** (the D1 sample file),
**recording** (a captured netcode session), **metrics line** (one structured log event carrying all
counters).

## 1. What has to be observable, and why

| Requirement | Source | What this document provides |
|---|---|---|
| The game thread never blocks on I/O | D15, D16 | §2.4: `tracing` over a bounded ring; log I/O on a writer thread |
| A client crash leaves evidence next to its logs | Q9 (answers-A), ADR-0020 | §3: crash record always, minidump when safe, both in `%LOCALAPPDATA%\SixM\` |
| SixM's per-frame cost is measurable against 1 ms | D15 | §5.2: `sixm_client_frame_cost_us` and its parts, sampled by the host that owns the carrier |
| Leaked spawn pins are visible | Q12 | §5.2: `sixm_client_spawn_pins_leaked_total`, asserted by the D1 test |
| A stale client DLL is detected, not silent | Q15 | §4: the status file, read by the launcher after start |
| Two clients can prove they see each other | D1 | §6: the position log and `cargo xtask exit-test` |
| A netcode bug can be reproduced offline | B §1, M3 | §7: record/replay replayed by `sixm-bot` |
| Users can report a problem with evidence | M5, launcher.md | §8: one zip, with secrets stripped (D7) |

Three boundaries keep this cheap:

1. **Nothing here fails the game or the server.** Every write path degrades to a counter and a
   single warning line (P4, flows 4 and 5).
2. **Nothing here runs on the game thread except encoding into a ring** (§2.4, §6.4, §7.4).
3. **Nothing here is a dependency of the simulation.** Telemetry is read through atomics; no
   observer holds a lock the observed path needs.

## 2. Logging

### 2.1 One setup, in `sixm-common`

`sixm-common` owns the `tracing` setup for all five binaries
([00-context.md §5.2](../bootstrap/00-context.md)). `logging::init(role, settings)` is the only
entry point; a binary never builds a subscriber itself. `Role` is what varies:

| Binary | `Role` | Layers |
|---|---|---|
| `sixm-server` | `Server` | file + console |
| `sixm-client` (DLL) | `Client` | file (+ console only if one exists, + `OutputDebugStringW` in dev builds) |
| `sixm-bot` | `Bot` | console; file only with `--log-file` (load tests start hundreds of bots) |
| `sixm-launcher` | `Launcher` | file + a log panel in the app |
| `sixm-services` | `Services` | file + console/`systemd` journal |

The client DLL initialises logging **on its worker thread, not in `DllMain`**: `DllMain` may only
spawn a thread (gotcha 1 in [third-party.md](research/third-party.md)), and `init` allocates, opens
files and spawns a writer thread.

### 2.2 Filter

One `EnvFilter` per process, evaluated once per event and shared by every layer (per-layer filters
would evaluate twice).

Resolution order: `SIXM_LOG` environment variable, then `[log] filter` in the TOML config, then the
role default. The variable name mirrors the layers we coexist with (`LARP_LOG`, the digest's
`docs/environment-variables.md:135`), so a developer sets one family of variables.

Default: `info,sixm_net=warn,quinn=warn,rustls=warn,hyper=warn`. `SIXM_LOG=debug` is the
documented first troubleshooting step; `SIXM_LOG=sixm_gta6=trace` is per-module.

### 2.3 Files, rotation, retention

Layout (all per user, never in a layer's folders):

```
%LOCALAPPDATA%\SixM\                 (Linux: $XDG_STATE_HOME/sixm, fallback ~/.local/state/sixm)
  logs\<role>\<role>-<pid>.<YYYY-MM-DD>.log
  dumps\<role>-<pid>-<start-unix>.txt          crash record (§3.4)
  dumps\<role>-<pid>-<start-unix>.dmp          client minidump (§3)
  status\sixm-client.json                      §4
  launch\pending.json                         [launcher.md §9.2](launcher.md)
  sessions\<session-id>\position-<role>.plog   §6
  sessions\<session-id>\<label>.sixmrec        §7
```

[ui.md](ui.md) § Install layout owns `config.toml`, `cache\` and `cef\` under the same root; this
tree owns the diagnostic entries, and the file names here are the ones
[launcher.md §10](launcher.md) copies into a report bundle.

- Rotation: daily (`Rotation::DAILY`), one file per process, the pid in the prefix so two servers
  or two bots on one machine never interleave.
- Retention sweep at startup and on demand: delete files in `logs/<role>` older than
  `retention_days` (default 7) and, if the directory still exceeds `max_dir_mb` (default 200),
  delete the oldest first. The same sweep deletes a `sessions/<id>` directory (position logs and
  recordings, §2.6) whose newest file is older than 30 days (initial, tune in M3); the current
  session is never swept. Derivation of the defaults: an info-level client session writes one
  metrics line every 5 s (~350 B) plus a handful of lifecycle events, about 0.3 MB/h; a day of
  play is ~7 MB, seven days ~50 MB, so 200 MB is a 4× margin and the cap never bites in normal
  use. A debug session (a developer) is ~3× that; still under the cap.
- `max_file_mb` (default 64) is a safety net only: a file that reaches it is split by the same
  writer into `.2`, `.3` (a `RollingWriter` wrapper, ~40 lines). Daily rotation makes this dead
  code in practice; it exists so one runaway `trace` filter cannot fill a disk.

`LoggingGuard` is returned by `init`, held for the process lifetime, flushed on drop, and can be
dropped explicitly before a deliberate exit.

### 2.4 The game thread never blocks (D15)

```mermaid
flowchart LR
  subgraph GameThread["game thread"]
    T["tick carrier"] -->|"event"| R["bounded ring 4096 lines"]
    T -->|"counter / histogram"| M["metrics registry (atomics)"]
    P["position sample"] -->|"32 B"| R2["position ring 1024 records"]
  end
  R --> W["log writer thread"]
  W --> F[("logs/&lt;role&gt;/&lt;role&gt;-&lt;pid&gt;.DATE.log")]
  R2 --> W2["position writer thread"]
  W2 --> F2[("sessions/&lt;id&gt;/position-&lt;role&gt;.plog")]
  M --> L["metrics line every 5 s"]
  L --> R
  M --> O["dev overlay (egui, off by default)"]
  M --> C["server console command / bot metrics.jsonl"]
  V["vectored exception handler"] --> CR[("crash record .txt")]
  V --> D["pre-created crash thread"]
  D --> MP[("minidump .dmp")]
```

- `tracing_appender::non_blocking` with a bounded buffer of 4096 lines. Typical line ~160 B
  (654 kB), worst case ~1 KiB (4 MiB): at most 2.7% of the 150 MB client budget (D15), ~0.4%
  typical.
- On a full ring the writer **drops and counts** (`sixm_client_log_lines_dropped_total`); it never
  blocks, never grows. A non-zero counter is a bug in a log statement, not a runtime condition.
- Hot-path cost: a disabled callsite is a cached interest check (~1 ns); an enabled `info` event
  formats lazily on the writer thread; what the game thread pays is the interest check plus one
  uncontended push into the ring. Budget: **≤ 250 ns per event**, ≤ 4 events per frame, so ≤ 1 µs
  per frame in steady state (0.1% of the 1 ms D15 budget); the 5 µs logging row in the split below
  is the ceiling once throttle checks are counted. Benchmarked (`benches/log_hot_path.rs`, P6).
- Per-frame logging is forbidden; anything per-frame is a counter or a histogram (§5). Periodic
  statements are throttled by `logging::throttle::Throttle` (last-instant + minimum interval), which
  reads `Instant::now` (~20 ns) and sends nothing until the interval elapses.

Budget split of the 1 ms, for the parts this document spends (performance.md owns the total):

| Part | Budget | Derivation |
|---|---|---|
| carrier fast path | 1 µs | [ADR-0021](decisions/0021-tick-without-fibers.md) |
| tick work (natives, spawn state machines, interpolation) | 600 µs | initial, tune in M2/M9 |
| logging | 5 µs | ceiling: 4 events × 250 ns = 1 µs steady state + throttle checks (§2.4) |
| position samples | 2 µs | 10 samples × ~100 ns + record encoding (§6.2) |
| metrics updates | 1 µs | ~25 counter/histogram records × ~40 ns (§5.1) |
| **headroom** | **391 µs** | remainder |

The present composite (≤ 50 µs, answers-A Q2) is **not** in this split: it runs in the present
hook on the present thread and has its own budget B2 ([performance.md](performance.md#budgets)),
so counting it here would charge the same work to both B1 and B2.

### 2.5 What is never logged (D7)

Redaction happens at emit time, in the `tracing` layer, before a line reaches any ring, file,
crash record or export. The launcher's export pass (§8) is a second defence for third-party text,
not the primary one: a crash record's `log_tail` (§3.4) is copied from already-redacted lines,
because the fault path cannot afford a second filter.

- Session tokens, join tickets, license keys, passwords, argon2 hashes, private keys, cookies,
  `Authorization` values. The `sixm-security` types do not derive `Debug`; they implement it as
  `<redacted>`, so a log statement cannot leak them by accident. Any field whose name matches
  `token`, `password`, `secret`, `authorization`, `cookie`, `license_key`, `apikey`, `api_key` or
  `private_key` (case-insensitive) is replaced by `<redacted>` by the layer, whatever the value.
- Resource source code, chat text, and full event payloads (a payload may carry what the schema
  marks sensitive, and chat is other players' words); log the schema id and the length.
- Email addresses and account passwords never appear; identify an account by its account id.
- Full IP addresses at `info` level: a client address keeps its first octet (IPv4) or first
  16 bits (IPv6) in default logs and in every export (§8). A full address is allowed only in a
  local `debug` log on the operator's own machine, never in a bundle that leaves the machine.
- Whole filesystem paths of the user's home directory or game install in anything exported (§8
  strips them to a `<home>` placeholder); inside a local log the path is needed to debug, so it
  stays local and is removed on export.

### 2.6 Recordings, dumps and telemetry: consent and retention

Logs and crash records are the local user's own diagnostics. Two artefacts are not, and one
channel does not exist:

- **Recordings (§7) contain other players' data**: decrypted datagrams and stream messages carry
  positions, chat events, names and session bytes for everyone in the session, including a client
  capture of a server the recorder does not run. Recording is off by default (`SIXM_RECORD_DIR`
  unset, `--record` absent), writes only to the local session directory, and the server operator
  must tell connected players that the session is being recorded (a server console line at enable
  time is the minimum; a client capture likewise logs one line). A recording is shared only when
  the user explicitly adds it to a report bundle (§8 says so in the manifest), and it is deleted
  with its session directory after 30 days (initial, tune in M3) or when the bug it reproduced is
  closed, whichever comes first. `sixm-bot` load-test recordings are synthetic and exempt.
- **Minidumps contain process memory** (§3.3, §8): they can hold a live join ticket, chat buffers
  and resource payloads, and binary entries cannot be scrubbed. They stay local by default, are
  exported only on an explicit `--no-dumps`-opt-out basis (§8), and are never uploaded by SixM.
- **Telemetry upload: none.** Despite the crate name, `sixm-telemetry` sends nothing anywhere.
  Metrics, logs, crash records, position logs and recordings stay on the machine that produced
  them; the only way out is the user exporting a bundle (§8) or copying a crash record into a
  report by hand. Any future opt-in usage telemetry needs its own ADR, an off-by-default switch,
  and a published field list before it ships.

## 3. Client crash handling

### 3.1 Shape

Two artefacts, two mechanisms, because one of them must work when the other cannot:

- **Crash record** (always): a ≤ 16 KiB text file, written from a buffer prepared at startup with
  one `WriteFile` on a handle opened at startup. Safe to write from inside the faulting thread;
  no allocation, no lock, no loader.
- **Minidump** (when safe): `MiniDumpWriteDump` on a **pre-created crash thread**, not the faulting
  thread, outside the loader-lock window.

Order: record first (cheap, always succeeds), then signal the crash thread, wait a bounded time,
then let the process die.

### 3.2 The vectored handler

`sixm-host::crash::vectored` installs `AddVectoredExceptionHandler(1, handler)` from the worker
thread once the game image is found, and an unhandled-exception filter with it. The handler:

1. ignores exceptions ours is not about (`EXCEPTION_BREAKPOINT` from a debugger, C++ exceptions in
   the layer: `ExceptionCode` not in `{ACCESS_VIOLATION, ILLEGAL_INSTRUCTION, STACK_OVERFLOW,
   PRIV_INSTRUCTION, INT_DIVIDE_BY_ZERO, IN_PAGE_ERROR}`), and every fault whose address is
   outside SixM's own module. It returns `EXCEPTION_CONTINUE_SEARCH` for them without a log, an
   allocation, a lock or a mark: the layers recover some of their own faults (ADR-0020);
2. records the active faulting thread id and the crash thread id, and sets `CRASHED: AtomicBool`
   so a second fault cannot start a second dump; a second fault on another thread waits for the
   in-progress crash thread (bounded at **5 s**) and then terminates, while a re-entrant fault on
   the active faulting thread or the crash thread itself returns `EXCEPTION_CONTINUE_SEARCH` to
   avoid a self-deadlock;
3. fills the preallocated crash-record buffer from `EXCEPTION_POINTERS` (code, address, the
   containing module and RVA, registers, thread id) and `WriteFile`s it;
4. `SetEvent`s the crash event and `WaitForSingleObject`s the done event, bounded at **5 s**;
5. ends in `TerminateProcess(GetCurrentProcess(), ExceptionCode)` — always. Early returns of
   `EXCEPTION_CONTINUE_SEARCH` are only for exceptions ours is not about (step 1) and re-entrant
   faults on the active faulting thread or the crash thread itself (step 2). We never resume after
   a fault (ADR-0020).

The unhandled-exception filter takes the faults outside our module that nobody handled or caught.
It does steps 2 to 4 for them, then calls the filter that was set before it, if any, and returns
that one's answer, else `EXCEPTION_CONTINUE_SEARCH`. It never resumes by itself. Disarming puts
the old filter back only if ours is still the current one. Limits:

- A filter that the layer or the game sets after ours replaces ours: no record and no dump for a
  fault outside our module, unless theirs calls the one before. SixM does not hook
  `SetUnhandledExceptionFilter`.
- A call from SixM into the game that faults has its address in the game: it is a fault outside
  our module, and so is one in a detour trampoline.
- A filter before ours that recovers (`EXCEPTION_CONTINUE_EXECUTION`) leaves the record of a fault
  that the game survived, and a later fault gets none.
- None of this was tried in the game.

What is safe inside the handler, exhaustively: reads of `static` atomics and the preallocated
buffer, `WriteFile`, `FlushFileBuffers` on the pre-opened crash-record handle, `SetEvent`,
`WaitForSingleObject`, `GetCurrentThreadId`, `GetSystemTimeAsFileTime`, `GetCurrentProcess`,
`TerminateProcess`. Nothing else — no Rust
`format!`, no `String`, no `Mutex`, no `OnceLock::get_or_init`, no `LoadLibrary`, no `Vec`, no
panic, no tracing macro. The module is `#![allow(unsafe_code)]` with a `// SAFETY:` per block and
is reviewed as unsafe code, not skimmed as diagnostics.

#### Spike 1 result

Implemented in `sixm-host::crash::vectored` and exercised in a local Windows harness
(2026-12-16) by loading `sixm-client.dll` in a host process and raising
`EXCEPTION_ACCESS_VIOLATION` in our own `raise_access_violation` function. The handler wrote the
record with `exception=0xC0000005`, `module=sixm_client.dll+rva=0x3b77`, the register set and
`loader_lock_window=0`, then signalled the pre-created crash thread and waited for it. The handler
path uses only the whitelisted calls above; module and RVA come from the module range captured at
arm time. The on-demand developer flag is `SIXM_SPIKE_FAULT=game` (also `1`/`on_demand`); the
loader-window flag is `SIXM_SPIKE_FAULT=dllmain` in §3.5. The in-game larp run is pending (the
game and layer are not available in this environment), which is the missing measurement for the
acceptance criteria that name it.

### 3.3 The dump

| Item | Choice | Reason / derivation |
|---|---|---|
| Type | `MiniDumpNormal \| MiniDumpWithThreadInfo \| MiniDumpWithUnloadedModules` | Threads, stacks and the module list are enough to symbolicate a stack. `MiniDumpWithFullMemory` on a multi-GB game process is multiple GB per dump. |
| Size budget | ≤ 30 MB per dump; measured in M1 spike 1 | Dominated by committed stack pages: a thread with 64 KiB of used stack contributes 64 KiB; 40–80 threads ≈ 5 MB, plus module list (~150 entries) and referenced small regions. |
| Retention | 5 newest dumps (≤ 150 MB) | 5 × 30 MB, inside the 200 MB crash-directory cap |
| Where | `dumps\<role>-<pid>-<start-unix>.dmp` | Next to the logs, one export root (§8); the folder name matches [launcher.md §10](launcher.md) |
| Path at crash time | fixed before the crash | The file is created at arm time, its `HANDLE` kept, and that handle is passed to `MiniDumpWriteDump`. The "pre-allocated path" is a pre-opened file: no string building, no `CreateFileW` in the handler, and the directory's writability is proven at startup rather than during the crash. |
| Writability check | 4 KiB test write at arm time, then `SetEndOfFile(0)` | A dump that cannot be written must be known before the crash |
| Free-space guard | skip the dump and say so in the record if free space < 100 MB | 3 × the 30 MB budget |
| Function pointer | `MiniDumpWriteDump` resolved by `GetProcAddress(LoadLibraryW("dbghelp.dll"))` at arm time | Resolving during the crash would take the loader lock |
| Clean shutdown | the arm guard deletes the empty `.dmp` | No 0-byte dumps to explain |

The `dbghelp.dll` we bind is the system one; a matching `dbghelp` from the Debugging Tools
(WinDbgSrv) is what the developer uses to *read* the dump, not what we link.

#### Spike 1 result

`MiniDumpWriteDump` resolved at arm time from `LoadLibraryW("dbghelp.dll")` and
`GetProcAddress` completed from the non-faulting crash thread in the local Windows harness
(2026-12-16), answering open question 1 for the hosted process: the crash thread flushed the
pre-opened handle and updated the record to
`dump=written path=...\SixM\dumps\client-<pid>-<start>.dmp bytes=663924` before the 5 s wait
returned. The measured dump size for a process hosting `sixm-client.dll` with
`MiniDumpNormal | MiniDumpWithThreadInfo | MiniDumpWithUnloadedModules` was **663,924 bytes
(0.63 MiB)**, well under the 30 MB budget; the budget stays 30 MB. The WinDbg symbolication check
and the real game-process size are pending (no game or debugger in this environment); the local
dump contains our module list and frame, but only the in-game larp run can size the 40–80 game
threads the budget covers. The dump file carries `FILE_FLAG_DELETE_ON_CLOSE` until a successful
write clears the disposition, so a skipped or failed dump leaves no `.dmp`.

### 3.4 The crash record

Line-oriented, `key=value`, ASCII, ≤ 16 KiB, preallocated buffer:

```text
time_unix_ms=1767225600123
role=client pid=15152 dll_version=0.1.0 commit=7434e5c host_profile=larp
game_build=1794606036 image_hash=9f2c...  phase=in_game loader_lock_window=0
exception=0xC0000005 address=0x7FF6_1A2B_C4D0 module=larp-image-3f2c.dll+rva=0x1a2bc4d0 thread=8844
rax=... rbx=... rcx=... rdx=... rsi=... rdi=... rbp=... rsp=... r8=... r15=... rip=...
log_tail_begin
<last 32 log lines, from an 8 KiB preallocated text ring>
log_tail_end
metrics_tail=frame_cost_us_p99=780 tick_cost_us_p99=431 entities_remote=7 spawn_pins_in_flight=0
position_tail=tick=541234 entity=7:2 pos=1201.44,-903.21,32.10 heading=1.57 speed=0
dump=written path=dumps\client-15152-1767225600.dmp bytes=18573312
```

`dump=` takes `written`, `skipped_loader_lock`, `skipped_no_space`, `skipped_type_unsupported`,
`skipped_disabled` (`SIXM_DUMP=0`) or `failed:<win32 error>`. This is the file a user pastes into
a report when the dump is too large to send. The crash thread emits exactly one `ERROR` log line
naming the exception code and the dump path (or `skipped_disabled` when `SIXM_DUMP=0`), and
flushes the logging ring before signalling the handler.

### 3.5 Crash inside the loader-lock window

`sixm-client`'s `DllMain` runs inside a plain `LoadLibraryW` from the layer's mods loader, holding
the loader lock, **before the game image is mapped** (gotcha 1, `apps/larp/src/mods.rs:36`). Two
consequences:

- `MiniDumpWriteDump` may need the loader lock (it walks modules and may load symbols); calling it
  on a thread while another thread holds that lock and cannot proceed is a deadlock that hides the
  real crash.
- Nothing else of ours exists yet: no tick, no network, no metrics.

So the window is explicit. `crash::loader_window::enter()` is called at the top of `DllMain` and
`exit()` at the end; `enter` sets an atomic the handler reads. Inside the window the handler writes
the crash record with `loader_lock_window=1`, skips the dump
(`dump=skipped_loader_lock`), and terminates the process with `TerminateProcess`. The launcher
reads the record and tells the user what it means ("SixM crashed while the layer loaded it; this
is not a game crash — re-run with `SIXM_LOG=debug`").

#### Spike 1 result

Detected in the local Windows harness (2026-12-16) with `SIXM_SPIKE_FAULT=dllmain`: crash handling
is armed before the crash thread is created, so the `DllMain(DLL_THREAD_ATTACH)` notification for
that thread raises `EXCEPTION_ACCESS_VIOLATION` while `loader_lock_window` is set. The record had
`phase=loading loader_lock_window=1` and `dump=skipped_loader_lock`, the handler did not signal
the crash thread, and no `.dmp` file remained (the pre-opened dump handle's delete-on-close
removed it). A fault on the initial `LoadLibraryW` `DLL_PROCESS_ATTACH` before the worker can arm
cannot be caught without loading `dbghelp.dll` under the loader lock, which is the reason the
developer flag exercises the first `DllMain` thread-attach call after arming. The record wording
matches the §3.5 contract; checking it against the launcher's actual message is pending M5-007
(there is no launcher yet). In-game larp verification is pending the same missing game/layer as
§3.3.

### 3.6 The other binaries

`sixm-server`, `sixm-bot`, `sixm-launcher` and `sixm-services` install a panic hook only
(`telemetry::crash::panic_hook::install(role)`): it writes the same crash-record format with the
panic message and location, and an aborted-vs-unwound marker. **Decided**
([ADR-0028](decisions/0028-server-crash-record.md)): no server minidump in v1. The crash record is
written always; on Linux the operator may enable core dumps (`ulimit -c`, `core_pattern`,
`coredumpctl`) and on Windows WER local dumps — both are the operator's choice and the operator's
artefact, documented in the server operator notes, not something SixM writes or collects. The
reason is in ADR-0028: a dumper inside the faulting process shares its allocator and locks. The
case that could reopen this is a native segfault inside `mlua` on the server (M6) that leaves the
record non-actionable repeatedly; that evidence, not a guess, would take it to a new ADR in M9.

Release profile: every program is built with `panic = "unwind"`. A panic that reaches the
`extern "system"` boundary of the client DLL aborts there by itself (Rust 1.81 and newer), after the
hook. One that stays in Rust is caught where it is today: by tokio at the edge of its task, by mlua
at the edge of a script callback. Whether `sixm-client` should abort on those too, with a profile of
its own (`panic` cannot be set for one package), is decided once the DLL runs in the game.

## 4. The client status file (Q15)

Path: `status\sixm-client.json`, one file, replaced atomically (write `…json.tmp`, then
rename it over the file). The launcher deletes it before it starts the game, so
the file it reads afterwards is necessarily from the process it started.

```json
{
  "schema": 1,
  "phase": "in_game",
  "pid": 15152,
  "started_unix_ms": 1767225598000,
  "written_unix_ms": 1767225610000,
  "dll_path": "C:\\Users\\u\\AppData\\Local\\larp\\mods\\sixm-client.dll",
  "dll_version": "0.1.0",
  "commit": "7434e5c",
  "host_profile": "larp",
  "game_build": { "pe_timestamp": 1794606036, "image_hash": "sha256:9f2c…" },
  "protocol_version": 1,
  "loader_state": "initialised",
  "log_dir": "C:\\Users\\u\\AppData\\Local\\SixM\\logs\\client",
  "dump_dir": "C:\\Users\\u\\AppData\\Local\\SixM\\dumps",
  "log_file": "sixm-client-15152.2026-01-01.log",
  "launch_nonce": "0b9f2f4e-5a53-4b1c-9d5e-0d8f3c1f6a11",
  "server_address": "play.example.net:30210",
  "server_state": "connected",
  "last_error": null
}
```

`phase` moves `loading` → `image_found` → `game_api_ready` → `in_game` → `shutting_down`.
`loader_state` is `initialising`, `initialised`, `inert_second_instance` (the per-process named
mutex, Kerosene's lesson `src/instance.cpp:10-14`), `unsupported_build` (D12: refuse, do not
guess) or `image_not_found`. The last two come with `last_error { code, message }`: `unknown-build`
with the identity found and the known ones, `unusable-build-data` or `image-not-found`. A phase never
goes back: `in_game` → `image_found` is refused with a warning. A second copy leaves the file of the
first one alone and only writes its line to the log. `commit` is left out unless `SIXM_COMMIT` was set
when the DLL was built.

The three `launch_nonce`, `server_address` and `server_state` are launcher.md §9.2; without a launch file
they are null, null and `none`. The codes of `last_error` for the connection are in the same place.

The launcher compares `dll_path` with the file it installed, and `dll_version`/`commit` with the
versions in the package it installed; it hashes the installed file itself rather than asking the
DLL to hash itself, so no extra I/O happens in the game process. Three outcomes:

| Outcome | Launcher |
|---|---|
| path and version match | proceed |
| `dll_path` is one of the three layer folders but not the one installed | stale copy shadowing ours (gotcha 3): show path + version, offer to remove, block Play |
| no file, or a file whose `pid` was never started | loading failed before initialisation: point at the log and the crash record |

#### Spike 1 result

In the local Windows harness (2026-12-16; in-game larp run pending because the game and layer are
not available in this environment), loading `sixm-client.dll` produced
`logs\client\client-<pid>.<date>.log` whose first line was
`INFO sixm_host::attach: sixm client worker started dll_path=<full path> dll_version="0.1.0"
host_profile="larp"`, and the atomically replaced `status\sixm-client.json` reached
`"phase": "in_game"` with `"loader_state": "initialised"`, the pid-specific `log_file`, `log_dir`
and `dump_dir`. Loading a renamed second copy in the same process added exactly one line,
`INFO sixm_host::attach: inert second instance pid=<pid> loader_state=inert_second_instance`, to
the same log file and left the first copy's status untouched: one log file, and one worker thread
(the second copy's worker returns before initialising logging, crash handling or status). The
phase writes were `loading` -> `image_found` -> `game_api_ready` -> `in_game`; image discovery
itself is M1-002, so the spike advances the phases as the write-half proof.

## 5. Metrics and counters

### 5.1 The registry

A hand-written registry in `sixm-telemetry`: `Counter(AtomicU64)`, `Gauge(AtomicI64)`,
`Histogram { buckets: [AtomicU64; 16], sum, count, max }`. Registration happens once at startup and
returns a `Copy` handle; recording is one relaxed atomic add plus a linear scan of 16 bucket bounds
(≤ 40 ns, benchmarked). No allocation, no locks, no dependency.

Bucket bounds in µs — per-frame cost `[50, 100, 250, 500, 750, 1000, 1500,
2000, 5000, +Inf]` (the D15 1000 µs threshold sits inside the set, so the tail is readable);
per-tick cost `[1000, 2000, 5000, 10000, 15000, 16600, 25000, 33333, +Inf]` (B5's 16 600 µs budget
sits inside the set too, and the 30 Hz period is 33 333 µs). The tick and the scripts of the server
have finer bounds, for the step-up test: `[100, 250, 500, 1000, 2000, 3000, 4000, 5000, 7500, 10000,
12500, 15000, 16600, 25000, 33333, +Inf]`. Bytes per second of one client: `[1000, 2000, 4000, 6000,
8000, 10000, 12000, 14000, 16000, 18000, 20000, 20480, 24000, 32000, 65536, +Inf]`.

Alternative rejected: the `metrics` crate family. It brings a macro layer and an exporter tree for
what is 16 atomics here, and it does not give fixed buckets shared by the overlay, the log line and
the console.

### 5.2 Client counters (sampled or recorded on the game thread)

| Name | Type | Unit | Written by | Budget / meaning |
|---|---|---|---|---|
| `sixm_client_frame_cost_us` | histogram | µs | `sixm-host` (carrier + present, summed per frame) | p99 ≤ 1000 (D15), fails review |
| `sixm_client_tick_cost_us` | histogram | µs | `sixm-host` (inside the carrier body) | p99 ≤ 600 (split in §2.4) |
| `sixm_client_carrier_cost_ns` | histogram | ns | `sixm-host` fast path | p99 ≤ 1000 (ADR-0021) |
| `sixm_client_present_cost_us` | histogram | µs | `sixm-host` present detour | p99 ≤ 50 (Q2) |
| `sixm_client_log_cost_ns` | histogram | ns | `sixm-common` logging | p99 ≤ 250 (§2.4) |
| `sixm_client_log_lines_dropped_total` | counter | lines | `sixm-common` logging | must stay 0 |
| `sixm_client_log_write_errors_total` | counter | writes | `sixm-common` logging writer thread | > 0 means the file is dead; the game continues (P4 flow 4) |
| `sixm_client_ram_private_mb` | gauge | MiB | `sixm-host`, every 5 s, off-thread | ≤ 150 without UI (D15) |
| `sixm_client_net_rx_bytes_per_s` / `…_tx_…` | gauge | B/s | `sixm-client-core`, over a second | the datagrams, without the control stream and the framing of QUIC; see networking.md |
| `sixm_client_snapshot_bytes` | histogram | B | `sixm-client-core` receive path | interest budget, networking.md; a snapshot in several datagrams counts as one, with one header |
| `sixm_client_entities_remote` | gauge | count | `sixm-client-core` | bounded by interest management (R4) |
| `sixm_client_entities_drawn` | gauge | count | `sixm-client-core` | same |
| `sixm_client_spawn_pins_in_flight` | gauge | count | `sixm-gta6` | rate-limited per tick (Q12) |
| `sixm_client_spawn_pins_leaked_total` | counter | count | `sixm-gta6` | **0** over the D1 test (Q12) |
| `sixm_client_spawn_latency_ms` | histogram | ms | `sixm-gta6` | p99 ≤ 2000 (D1 join budget) |
| `sixm_client_script_cpu_us` | histogram | µs | `sixm_scripting::profiler`, summed over resources | inside the 1 ms; per-resource detail is `resmon` in the client console ([scripting.md §7.5](scripting.md), same numbers, NDJSON) |
| `sixm_client_write_batch_us` | histogram | µs | `sixm-client-core`, the calls that show remote entities in one frame | together with the next one, what a call costs in the game |
| `sixm_client_write_calls_total` | counter | calls | `sixm-client-core`, one per lookup and one per position or heading written | an entity that stands costs one per frame, and three every 8th |
| `sixm_client_position_log_errors_total` | counter | writes | `sixm-telemetry` position writer | > 0 invalidates the D1 comparison, not the session |
| `sixm_client_record_dropped_total` | counter | records | `sixm-net` recorder | > 0 marks the file truncated (§7.4) |
| `sixm_client_record_ring_records` | gauge | records | same | ring size, 4 096; 0 or absent means not recording |
| `sixm_client_record_cap_bytes` | gauge | bytes | same | the `--record-max-mb` cap |
| `sixm_client_overlay_cost_us` | histogram | µs | `sixm-host` overlay pass | p99 ≤ 100, developer builds only |
| `sixm_client_ui_paints_total` | counter | pictures | `sixm-client-core`, from the UI core | the browser paints one picture for all pages, so this is not per page; at most `max_fps` a second |
| `sixm_client_ui_paints_dropped_total` | counter | pictures | same | painted on the CPU and not drawn (spike 8); must stay 0 |
| `sixm_client_ui_composites_total` | counter | command lists | `sixm-host` present detour | per present with something to draw: against `sixm_client_present_cost_us_count` |
| `sixm_client_ui_texture_opens_total` / `…_evictions_total` | counter | pictures | same | two pictures are open per page; opens that go on rising mean the cache does not hold |
| `sixm_client_ui_ram_working_set_mb` | gauge | MiB | `sixm-host`, every 5 s, off-thread | all processes of the browser; what they share counts once for each |
| `sixm_client_ui_ram_private_mb` | gauge | MiB | same | ≤ 250 (B4, as [performance.md](performance.md#how-each-budget-is-measured) measures it) |

Per-frame *cost of SixM work* is what D15 budgets, so it is measured as one number per frame at
the two entry points we own (the carrier body and the present detour), not reconstructed from
parts. `sixm-host::tick::FrameCost` does it: each visit of the carrier and each present adds what it
took, and the sum is recorded when the game is in another frame. `sixm_client_carrier_cost_ns` is a
visit without its tick, so tick, carrier and present add up to the frame. The present detour does not
call it before M7-005. RAM and bandwidth are sampled off the game thread because the sampling call is a syscall.

### 5.3 Server counters

| Name | Type | Unit | Written by | Budget / meaning |
|---|---|---|---|---|
| `sixm_server_tick_us` | histogram | µs | `sixm-server` simulation thread | p99 ≤ 16 600 (B5: 50% of the 33 333 µs period; kept in M9) |
| `sixm_server_step_receive_us` | histogram | µs | `sixm-server` simulation thread | reading and checking what the clients sent, and net events |
| `sixm_server_step_sessions_us` | histogram | µs | `sixm-server` simulation thread | players that leave and join |
| `sixm_server_step_scripts_us` | histogram | µs | `sixm-server` simulation thread | the scripts of all resources, and the bucket moves they ask for |
| `sixm_server_step_ownership_us` | histogram | µs | `sixm-server` simulation thread | who simulates what |
| `sixm_server_step_interest_us` | histogram | µs | `sixm-server` simulation thread | what each client is told about |
| `sixm_server_step_messages_us` | histogram | µs | `sixm-server` simulation thread | queueing the messages of the control streams |
| `sixm_server_step_snapshots_us` | histogram | µs | `sixm-server` simulation thread | echoes and snapshots: delta, encoding, budget |
| `sixm_server_step_rest_us` | histogram | µs | `sixm-server` simulation thread | time of day, weather, and the metrics themselves |
| `sixm_server_tick_overruns_total` | counter | ticks | same | 0 at the rated player count |
| `sixm_server_tick_rate_hz` | gauge | Hz | same | observed 30 against configured 30 |
| `sixm_server_players` | gauge | count | `sixm-world` | — |
| `sixm_server_entities` | gauge | count | `sixm-world` | — |
| `sixm_server_net_rx_bytes_per_s` / `…_tx_…` | gauge | B/s | `sixm-net` | [scaling.md](scaling.md) |
| `sixm_server_net_queue_depth` | gauge | msgs | SPSC queues (D16) | sustained 0 means the sim thread keeps up |
| `sixm_server_ram_rss_mb` | gauge | MiB | `sixm-server`, every 5 s | ceiling 8 GB; 210 MiB with 1 024 players ([scaling.md](scaling.md)) |
| `sixm_server_script_cpu_us_per_tick` | histogram | µs | `sixm_scripting::profiler`, summed per tick | inside the tick budget; per resource, `resmon` in the server console |
| `sixm_server_record_dropped_total` | counter | records | `sixm-net` recorder | > 0 marks a server capture inexact (§7.4) |
| `sixm_server_record_ring_records` | gauge | records | same | ring size, 4 096; 0 or absent means not recording |
| `sixm_server_record_cap_bytes` | gauge | bytes | same | the `--record-max-mb` cap |
| `sixm_server_validation_rejects_total` | counter | updates | `sixm-sync` | security.md |
| `sixm_server_event_rejects_total` | counter | events | `sixm-scripting` | [security.md](security.md) §5.1 |
| `sixm_server_commands_denied_total` | counter | commands | `sixm-scripting` | [scripting.md](scripting.md) §10.8 |
| `sixm_server_state_rejects_total` | counter | keys | `sixm-scripting` | state of an entity its writer does not simulate, or that breaks a rule ([scripting.md](scripting.md) §10.4) |
| `sixm_server_bucket_moves_total` | counter | moves | `sixm-server` | each one is a full resync of a client ([scripting.md](scripting.md) §10.5) |
| `sixm_server_entity_create_denied_total{reason}` | counter | denied creations | `sixm-sync` creation policy (M4-016) | `reason` = `Disabled` \| `CapReached` \| `ModelNotAllowed` \| `OutOfBounds` \| `RateLimited` ([networking.md §7.6](networking.md#76-entity-creation-server-authoritative-spawn)); a sustained rise is a misconfigured allowlist or cap, not noise |
| `sixm_server_entities_spawned_total` | counter | spawned entities | `sixm-world` creation dispatch (M4-016) | compare against the 2 048 world hard cap and per-bucket caps; sources 1–3 of networking.md §7.6 all count here |
| `sixm_server_client_tx_bytes_per_s` | histogram | B/s | `sixm-server` simulation thread, once per second | a value per client: the mean and p99 of B6 in the step-up test |
| `sixm_server_client_budget_bytes_per_s` | gauge | B/s | `sixm-sync::budget` | datagram bytes in the last second of the client that got most; stays at or below `budget_bytes_per_s` ([networking.md](networking.md) §10.4), except in the second after a pause |
| `sixm_server_snapshot_records_dropped_total` | counter | records | `sixm-sync::budget` | the most distant records of clients at their ceiling |
| `sixm_server_snapshots_skipped_total` | counter | snapshots | `sixm-sync::budget` | > 0 means the ceiling is too low for even one record |
| `sixm_server_datagrams_dropped_total` | counter | dropped datagrams | `sixm-net` / `sixm-sync` abuse buckets (M4-018) | datagram-flood bucket (§2.4: 150/s sustained, burst 300, initial) and bounded-queue drops; sustained excess feeds the §7.3 disconnect counter, a brief rise is jitter |

The steps follow each other without a gap, so they add up to the tick; `perf` on the server console
shows them, the most expensive first, with their share (`perf watch`, `perf json`). It counts from the
last look on. The steps are measured where the tick calls them, and not by `tracing` spans in the core
crates: spans there would leave out what is between them.

**The central services** have counters of their own, `sixm_services_*`, listed with their units in
`METRIC_TABLE` of `sixm-telemetry`; the alerts on them are in [services.md §13](services.md#13-operations).

### 5.4 Export

One snapshot type, five writers:

1. **Metrics line.** Every `SIXM_METRICS_INTERVAL_MS` (default 5000) each binary logs one event
   `event="metrics"` with every counter as a field: greppable, and the format the D1 analysis and
   the bot read. Off the game thread (the host's sampler thread). The window over which the
   histograms' p50/p99 are computed is the same interval, which is the mechanism
   [performance.md](performance.md) B1 calls "logged every 10 s": one knob, set it to 10 000 for
   that window. The server logs it at `debug`, so an operator does not see it unless asked; the soak
   test asks for it. The client does so with `metrics::Window`; the line of the server still has its
   histograms since the start, which the soak test reads.
2. **Dev overlay.** `SIXM_OVERLAY=1`, developer builds only. `egui` in `sixm-host`, drawn in our
   present-hook composite pass after frame generation
   ([ADR-0019](decisions/0019-present-hook.md)) so it never smears; its own budget ≤ 100 µs per
   present, measured as `sixm_client_overlay_cost_us`. It exists only from the point the composite
   pass exists (M1 spike 7); before that, the metrics line is the overlay.
3. **Server console.** `metrics` prints the snapshot as a table, `metrics watch [seconds]` repeats
   it until Enter, `metrics json` prints one line for a script, and `buckets` the same line with the
   bucket counts of each histogram, from which the load test takes the percentiles of one step. The
   console command surface is shared with scripting.md's server console (D17).
4. **`sixm-bot`.** `metrics.jsonl`, one object per interval, in the run directory, plus a final
   `summary.json` (counts, p50/p99 per histogram, peak RAM), whose schema is
   `sixm-telemetry::loadtest`'s (P1). Load tests parse it; no server needed. `--out <dir>` names the
   run directory; each bot of the run has a directory in it, also with its position logs and its
   recording. `summary.json` has for each session how long it took until another bot of the run
   heard of the join (from the first packet) and of the leave (from the goodbye), in ms. The memory
   is that of the process, with all its bots, and only Linux tells it.

   `sixm-bot --load-test <sixm-server>` is the step-up of [performance.md](performance.md) ("M9
   method"): it starts that server, adds bots in steps until a budget stays broken, and writes one
   `summary.json` for the run, with a row per step and who measured what, and a `metrics.jsonl` it
   is computed from. The server numbers come from `buckets` on its console; memory and CPU time of
   both processes come from the operating system. The movement is scripted: there are no recordings
   yet. `sixm-bot --help` says how to run it.

   Each step of `summary.json` also ranks the eight steps of the tick (`tick_steps`, what the `perf`
   command shows, taken from that step alone) and says how much of the tick they make up. The tick is
   not all of the server. For the rest, take a CPU profile of the whole process while a step is
   measured, with a release build: on macOS `xcrun xctrace record --template 'Time Profiler'
   --attach $(pgrep -n sixm-server) --time-limit 5s` (part of Xcode, counts running threads only),
   on Linux `perf record -F 999 -g -p $(pgrep -n sixm-server) -- sleep 5` and then
   `perf report --no-children`. `/usr/bin/sample` needs no Xcode, but it counts a thread blocked in
   a system call like a running one, so its shares are not shares of CPU time.
5. **`sixm-services`.** `GET /metrics` in the text format of Prometheus, on an address of its own.

## 6. The D1 position log

### 6.1 Timeline

The exit test compares "where the owner had the entity" with "where the observer showed it at the
same moment". Comparing wall clocks would measure clock drift, so **both logs use the server tick
as their only time axis**:

- The owner logs, each tick, the authoritative state it just simulated for its own entities, at
  the server tick the server assigned to that update.
- The observer logs, each rendered frame, the state it displays for each remote entity and the
  server tick that state represents (`sample_tick`) — which is the render tick minus the
  interpolation delay, `interp_delay` from [networking.md §9](networking.md) (100 ms initial = 3
  ticks at 30 Hz). Logging the render tick instead would charge that delay to the position error:
  a sprinting ped at 8 m/s over 100 ms is already 0.8 m, past the whole foot budget.
- The observer therefore needs its clock model (server tick ↔ local time, from `sixm-sync`, see
  [networking.md §4](networking.md): `TimeSync` at 1 Hz) to be honest about the tick it renders.
  It writes `CLOCK` records at the same 1 Hz (offset, RTT, uncertainty); the tool reports the worst
  uncertainty next to the error and refuses a run where it exceeds 1 tick (33 ms).
- Knowing both ends, a sample pair is matched on `(entity, tick)` exactly. A tick the owner did not
  log (a dropped server snapshot) is reported as a gap, not interpolated.

### 6.2 File format

128-byte header, then 32-byte records, little-endian, no compression (compression would cost more
than it saves: see the size estimate below).

| Off | Size | Header field |
|---|---|---|
| 0 | 8 | magic `SIXMPLOG` |
| 8 | 2 | format version = 1 |
| 10 | 1 | role (0 observer, 1 owner) |
| 11 | 1 | reserved |
| 12 | 4 | protocol version (`sixm-proto`) |
| 16 | 4 | tick rate Hz |
| 20 | 4 | game build PE timestamp (0 for a bot) |
| 24 | 12 | image hash, first 12 bytes of SHA-256 (0 for a bot) |
| 36 | 4 | first tick |
| 40 | 8 | session id |
| 48 | 2 | peer id |
| 50 | 2 | sample period in ticks (1) |
| 52 | 8 | start unix ms |
| 60 | 4 | records the writer lost, written when the file is closed; more than 0 and the comparison refuses the log |
| 64 | 64 | label, UTF-8, NUL-padded |

`SAMPLE`, kind 1:

| Off | Size | Field |
|---|---|---|
| 0 | 1 | kind = 1 |
| 1 | 1 | flags: bit0 vehicle, bit1 in_vehicle, bit2 owner_is_self, bit3 extrapolated |
| 2 | 1 | seat (0 driver, 255 not in a vehicle) |
| 3 | 1 | reserved |
| 4 | 4 | tick (server, wrapping u32: 4.5 years at 30 Hz) |
| 8 | 4 | entity index |
| 12 | 4 | entity generation |
| 16 | 4 | x, f32 metres |
| 20 | 4 | y, f32 metres |
| 24 | 4 | z, f32 metres |
| 28 | 2 | heading, radians × 65536/2π |
| 30 | 2 | speed, cm/s (max 655.35 m/s) |

`EVENT`, kind 2: kind, event (1 join_visible, 2 leave_visible, 3 own_spawn_done, 4 own_despawn,
5 ownership_gained, 6 ownership_lost, 7 disconnect, 8 reconnect), 2 reserved, tick u32, entity
index u32, generation u32, other peer id u64, 8 reserved. This is what makes the D1 "join or leave
visible within 2 s" check computable from the same two files: `observer.join_visible(peer).tick −
owner.own_spawn_done.tick ≤ 60` (2 s × 30 Hz). For an owner that was there first, the time counts from
the observer's own start, the first tick of its header. The other peer may be 0: the protocol does not
tell an observer whose ped it sees, and the entity id is enough.

`CLOCK`, kind 3: kind, 3 reserved, tick u32, offset µs i64, RTT µs u16, uncertainty µs u16,
4 reserved, local monotonic µs u64.

Every record is 32 bytes so the reader is a fixed stride over a memory map and the writer is one
`write_all` of a stack array.

Owner samples are written at the tick rate (30 Hz), independent of the 30 Hz `StateUpdate` and the
20 Hz snapshot rates: the log follows the simulation, not the wire.

Both roles are written by `crates/core/client/src/position_log.rs`, for the client and the bot alike:

- An owner learns the tick of its sample from the echo ([networking.md §7](networking.md)): the server
  names the update it had in that tick. Its own count of ticks is off by the way to the server, which
  at a sprint is more than the threshold. A tick without a new update is left out, and so is the one
  after a lost echo, since nothing says in which of the two the update came.
- An observer shows moments between two ticks. For each whole tick that went by between two frames it
  writes where the entity passed on the straight line between the two.

Size, 30-minute test: an owner writes its ped and, when driving, its vehicle: 2 records/tick →
30 × 2 × 32 B = 1.9 kB/s → **3.5 MB per 30 min**. An observer writes the 10 entities in its
interest set (7 peds + 3 vehicles, [networking.md §10.2](networking.md)): 30 × 10 × 32 B =
9.6 kB/s → **17 MB per 30 min**. One role per file keeps the header's `role` byte honest. In the D1
run a bot writes the owner role only: 3.5 MB. It can write what it saw as well (`--observer-log`), to
test the comparison without a game. Total for the D1 run ≈ 3.5 + 17 + 6 × 3.5 ≈ **42 MB**, written by a writer thread, never
compressed.

### 6.3 Comparison and the D1 thresholds

Error per matched sample, horizontal and vertical reported separately (vertical is dominated by
ground snapping and is not what the threshold is about): `d = hypot(obs.x − own.x, obs.y − own.y)`.
Per entity kind, the tool reports count, matched/gap counts, mean, p50, p95, p99, max, and the 20
worst samples with their ticks.

Verdict against [ADR-0001](decisions/0001-mvp-scope.md): every matched sample must satisfy
`d ≤ 0.5 m` on foot and `d ≤ 2 m` in a vehicle, for the vehicle and for who sits in it. The driver
logs both. A passenger logs neither: where it is, only the driver knows. Samples are excluded only
inside a grace window after a spawn or an ownership change — `own_spawn_done` or `ownership_gained`
plus 2 s, the same 2 s the join budget uses — and every exclusion is printed. Two aggregate modes exist for tuning
(`--report p99`, `--report histogram`); the exit test uses the strict one.

Also checked, same run: zero `sixm_client_spawn_pins_leaked_total` on every participant, zero
crash records, `sixm_client_frame_cost_us` p99 ≤ 1000 µs, `sixm_server_tick_us` p99 ≤ 16 600 µs.

### 6.4 The tool

`cargo xtask exit-test`, not a `sixm-bot` subcommand: it is repo tooling, it must run in CI over
artefacts, and it needs no game and no network. It reads the session directory, takes the role and
peer from each header, pairs owner/observer by session id, prints a markdown table and writes
`exit-test.json` (default: into the session directory, so the launcher's export picks it up, §8),
exit code 0 or 1.

```text
cargo xtask exit-test --session "%LOCALAPPDATA%\SixM\sessions\<id>" [--report p99] [--out exit-test.json]
```

It reads every `*.plog` under the directory, and compares each observer with each owner of another
peer in the same session: one row per pair and entity kind. An entity that no owner logged is a
remark, not a gap. Besides a sample over its threshold and a late join, a run fails if a clock is
uncertain by more than one tick, if an observer wrote no `CLOCK` record, and if nothing matched at
all. `--report p99` and `--report histogram` judge the 99th percentile instead of every sample.
`--help` lists the options that change a threshold; the report says when one was changed.

The comparison maths (`sixm_telemetry::position_log::compare`) lives in the crate, not in xtask, so
`sixm-bot` can assert the same criteria in its own tests.

## 7. Netcode record and replay

### 7.1 What is recorded

Transport-level, both directions, at the one place every byte passes: the `sixm-net` transport
seam. Recording inside the transport (not inside `sixm-sync`) means a replay feeds the real message
pipeline — version negotiation included — and stays valid when sync changes.

Four record kinds plus two markers: datagram received, datagram sent, reliable stream message
received, reliable stream message sent, session marker (connect, join, leave, ownership change,
tick boundary), clock sample. Capture roles:

- **Client capture** (the common case): what the client received and sent; replay drives the
  client-side pipeline offline.
- **Server capture**: what the server received and sent; replay drives the server's pipeline with
  recorded client input, which is how a desync is reproduced without eight clients.

### 7.2 File format

128-byte header, then framed records.

| Off | Size | Header field |
|---|---|---|
| 0 | 8 | magic `SIXMSREC` |
| 8 | 2 | format version = 1 (file layout) |
| 10 | 2 | flags: bit0 truncated by cap, bit1 had dropped records, bit2 recorder stopped on error |
| 12 | 4 | protocol version (`sixm-proto`, D16) |
| 16 | 4 | game build PE timestamp (0 for a bot) |
| 20 | 12 | image hash, first 12 bytes of SHA-256 (0 for a bot) |
| 32 | 8 | session id |
| 40 | 8 | created unix ms |
| 48 | 4 | tick rate Hz |
| 52 | 2+2+2 | SixM version major, minor, patch |
| 58 | 1 | capture role (0 client, 1 server) |
| 59 | 1 | reserved |
| 60 | 4 | first tick |
| 64 | 64 | label, UTF-8, NUL-padded |

Record frame, 16-byte header + payload:

| Off | Size | Field |
|---|---|---|
| 0 | 1 | kind (1 datagram_in, 2 datagram_out, 3 stream_in, 4 stream_out, 5 marker, 6 clock) |
| 1 | 1 | flags (bit0: this record was synthesised by the replayer, never written to a file) |
| 2 | 2 | payload length, u16 |
| 4 | 4 | tick the record belongs to |
| 8 | 8 | monotonic µs since capture start |
| 16 | n | payload (datagram bytes as received, after QUIC decryption; or stream message bytes) |

A frame does not say which connection it belongs to, and a server capture mixes every client. The
writer therefore emits a `marker` frame whenever the connection changes, starting with the first
frame: payload byte 0 is `1`, bytes 1–4 are the connection number, counted from 0 in order of
acceptance.

Payload cap 640 B (`TARGET_DATAGRAM_PAYLOAD`, [networking.md §10.3](networking.md) — a snapshot
larger than that is split into several datagrams, each its own record), so a record is ≤ 656 B and
a 4096-record ring is ≤ 2.7 MB. A larger payload, such as a control frame over 640 B, is not recorded:
it counts as a dropped record and sets bit1.

Two version numbers, deliberately separate: `format_version` is the layout (a reader change), and
`protocol_version` is what the bytes mean (a `sixm-proto` change). See §7.6.

### 7.3 Size estimate

`bytes/min = 60 × (datagrams_per_s × 16 + payload_bytes_per_s)`; the 16 B is a record header, paid
per datagram. Rates and message sizes are [networking.md §4 and §10.1](networking.md); the
arithmetic here only adds framing.

Client capture, D1 case (8 participants, 7 peds + 3 vehicles in range):

- received: 20 snapshots/s (132 B) + 30 echoes/s (37 B) + `TimeSync`/control ≈ 200 B/s. Bytes
  2 640 + 1 110 + 200 = 3 950 B/s; datagrams 50/s → framing 800 B/s. Total **4 750 B/s**.
- sent: 30 `StateUpdate`/s (47 B) = 1 410 B/s + framing 480 B/s + acks/control 24 B/s. Total
  **1 914 B/s**.
- per client ≈ **6.7 kB/s = 400 kB/min** → a 30-minute session ≈ **12 MB**.

Server capture of the same session, 8 clients:

- egress 8 × 4 750 B/s ≈ 38 kB/s; ingress 8 × 1 914 B/s ≈ 15 kB/s → **53 kB/s = 3.2 MB/min** →
  30 minutes ≈ **95 MB**.

Cap `--record-max-mb` default 256: a client capture lasts 256 / 0.40 ≈ 640 min ≈ 10 h; a server
capture 256 / 3.2 ≈ 80 min. Initial, measured in M3; the server-capture default is the one to
lower for long scale runs.

No compression: snapshots are already bit-packed, and a compressor on the writer path costs
attention for a ~30% win on a diagnostic file. Exports are zipped when the user sends one (§8).

### 7.4 Recording path

```mermaid
flowchart LR
  Q["quinn transport (net thread)"] -->|"recv / send"| RING["record ring 4096, drop and count"]
  RING --> WT["record writer thread"]
  WT --> F[("sessions/&lt;id&gt;/&lt;label&gt;.sixmrec")]
  F --> RD["record reader"]
  RD --> RT["ReplayTransport"]
  CLK["VirtualClock"] --> CORE["sixm-client-core / sixm-server sim"]
  RT --> CORE
  CORE --> H["state hash every 30 ticks"]
```

- The network thread only encodes a 16-byte header plus the payload into a ring and returns; it
  never touches a file (D15: no I/O on a hot thread).
- Ring full → drop, count (`sixm_{client,server}_record_dropped_total`), set header bit1. Dropping a
  record
  makes a replay inexact, so the reader refuses such a file for regression tests and allows it for
  load tests with a warning.
- Ring depth 4096 records against ~50 datagrams/s is 82 s of buffer: a stalled disk never presses
  on the network thread.
- Writer thread: `BufWriter` 1 MiB, flush every 500 ms (≈ 3.3 kB at 400 kB/min), no `fsync` per
  record. A hard kill loses ≤ 500 ms, acceptable for a diagnostic file; the crash record is what
  survives a crash (§3).
- Cap reached → stop, set bit0, keep the file (it is still a valid prefix).
- Enabling: `--record <path>` on client, server and bot; `SIXM_RECORD_DIR` for the DLL (the game
  cannot pass arguments), default off.

### 7.5 Replay and determinism

`ReplayTransport` implements the same `Transport` trait as the quinn transport: it delivers the
recorded inbound records in file order, stamps each with the record's tick and monotonic time, and
consumes outbound records by comparing them with what the pipeline produced (a mismatch is a
divergence report, not a failure of the replay).

Determinism needs three prohibitions, all checkable:

1. **No wall clock** below the app: every time read goes through `sixm_telemetry::clock::Clock`.
   Production injects `SystemClock`; a replay injects `VirtualClock`, advanced only by the driver.
   `cargo xtask lints` greps `crates/` for `Instant::now`, `SystemTime::now` and `SystemTime::elapsed`
   outside `sixm-telemetry` and fails CI. The few other files that may, such as the log rotation, are
   in a list in `xtask/src/lints.rs`, each with the reason why a replay does not depend on it.
   The bot reads the clock once per tick, control message and datagram, and records each reading as a
   `clock` frame (`RecordHandle::sample_clock`): the replay gives the same readings back, in the same
   order between the inbound records, so a tick falls where it fell.
2. **No unordered iteration** in state that a hash or a snapshot depends on: `sixm-world` is
   structure-of-arrays and `sixm-sync` indexes arrays (D15); a `HashMap` whose iteration order
   reaches the snapshot is a bug wherever it appears.
3. **No RNG** on the replay path; a seeded generator may exist, but its seed must be in the header
   (a `probe` record kind) and the replayer must use the recorded seed.

The determinism check: the driver hashes the world state every 30 ticks (FNV-1a over entity
index, generation, position, heading, velocity, in sorted index order) and writes a digest file:
one line per digest with the tick, the hash, and `index:hash` for each entity
(`sixm_world::digest`). `sixm-bot --replay` hashes the world as the client shows it, so with the
entities of the others where the interpolation puts them, and writes the digest next to the
recording, with `.digest` added to its name.
Two replays of the same file must produce the same digest; CI stores one golden digest per
recording. Any divergence names the first differing tick and entity. The recording is
`apps/bot/tests/golden/walk.sixmrec`, and `apps/bot/tests/golden.rs` replays it twice and says how
to make a new one.

Load tests reuse the same machinery inverted: `sixm-bot replay --connections 100 --stagger-ms 37`
opens 100 real QUIC connections and feeds each one the recorded client-to-server stream shifted by
a different offset, so the server sees realistic rather than synthetic load. `--stagger-ms` is
`1000 / rate_hz / connections`-ish by default; the value is a knob, not a fact.

### 7.6 Version policy and failure cases

| Situation | Behaviour |
|---|---|
| `format_version` differs | refuse: `record format 2, this build reads 1`. Exit code 3. |
| `protocol_version` differs | refuse before reading a single record: `recording speaks protocol 7, this build speaks 9; re-record with a build at protocol 7 or migrate the file`. Exit code 4. No best-effort decode — a wrong bit-packed layout is silent corruption (§7.2). |
| game build differs | warn only: a client replay renders recorded positions, so physics differences change the rendering, not the data. A *server* capture replay across builds is refused, because the sim is build-sensitive. |
| truncated file (bit0) | regression replay: refuse. Load replay (`--allow-inexact`): accept with a warning, up to where it is cut. |
| dropped records (bit1) | as above |
| file shorter than the header, or a frame length overrun | refuse, name the byte offset |

## 8. Launcher export

[launcher.md §10](launcher.md) owns the report bundle: one zip, `exports\sixm-report-<UTC>.zip`,
deflate, 100 MB cap, config redacted field by field, sources skipped with a line in `manifest.txt`.
This document supplies the sources and the rules the launcher cannot know:

| Source | Path | Selection |
|---|---|---|
| logs | `logs\<role>\` | today's and yesterday's files, every role on the machine |
| crash records | `dumps\` | the 5 newest `.txt` |
| minidumps | `dumps\` | the 2 newest `.dmp`, `--no-dumps` to exclude |
| client status | `status\sixm-client.json` | §4 |
| recordings | `sessions\<id>\*.sixmrec` | the newest recording of the last session, only when the user adds it (§2.6) |
| exit test | `sessions\<id>\exit-test.json` | if one exists |
| layer | `layer-logs\start-<ms>.log` of the launcher, and the logs the layer writes itself | the last 3 starts; only with the setting on |

- The layer prints into `layer-logs\` directly: the file is its stdout and stderr, so it never waits for the launcher.
  One past 8 MB is cut to its newest 1 MB while the launcher watches the game. Its own logs are those of the
  profile's `loader_log` and `logs\` under its root, and Kelvaroq's `engine.log`.
- What fits the 100 MB cap: 2 dumps (60 MB) + 2 days of client logs (14 MB) + one client recording
  (12 MB) + status and records ≈ 87 MB. Over cap, drop in this order: recordings, then the older
  dump, then yesterday's logs; `manifest.txt` lists every drop and every truncation.
- Still over it: whatever is largest. Of a text over 16 MB only the end goes in, from the start of a
  line. Links are not followed. The zip is `sixm_layers::report`; the launcher shows its entries and
  their size before it writes.
- **Privacy pass** (D7, `sixm_layers::privacy`), applied by the launcher to every text entry before the zip is closed: any
  line whose key matches `token`, `session_token`, `authorization`, `password`, `secret`,
  `license_key`, `apikey`, `api_key`, `private_key`, `cookie` or `email` (case-insensitive) has
  its value replaced by `<redacted>`, with a per-file count in `manifest.txt`. Value patterns are
  scrubbed too: a full IPv4/IPv6 address keeps only its §2.5 prefix, an email-shaped string is
  replaced, and the user's home path (`C:\Users\<name>\`, `/home/<name>/`) becomes `<home>`. The
  join ticket the client holds never appears in a log in the first place (§2.5), and it expires
  in 60 s; the pass exists for third-party text (a layer's own log) and for a field added by
  mistake.
- A key matches when it ends with one of these names, so `refresh_token` does too. A value in quotes
  ends with them, any other one with its line. The settings and the JSON files are read as documents
  first, and a secret field goes whatever its form; the settings become `config.json`, without their
  comments, and are left out when they are no valid TOML. The join ticket of the launch file is looked
  for in every text.
- Binary entries cannot be scrubbed: a minidump contains process memory, including the join ticket
  the client holds, and a recording contains other players' session data (§2.6, §7). The UI states
  that before the zip is created, `--no-dumps` is offered for dumps, and a recording is included
  only when the user explicitly keeps it in the bundle; the manifest lists every binary entry by
  name so the sender sees exactly what leaves the machine.
- Nothing is uploaded in v1. If services.md adds a report endpoint (M8), uploading is a separate,
  explicit action on the same zip.

## Implementation plan

Crates touched: `sixm-telemetry` (**new**, lowest core crate), `sixm-common` (logging), `sixm-host`
(crash, status, timing), `sixm-net` (record/replay), `sixm-bot`, `sixm-launcher`, `sixm-server`,
`xtask`. One crate-map change is requested rather than assumed: `sixm-telemetry` sits below
`sixm-common`, because `sixm-common`'s charter is "logging setup, config loading, shared ids;
nothing else" ([00-context.md §5.2](../bootstrap/00-context.md)) and metric registries, the clock
abstraction and the position-log format are three more responsibilities. Alternative rejected:
growing `sixm-common` (violates that charter, SRP); putting the registry in `sixm-sync` (a client
cannot use it without the netcode, wrong direction).

### P1. Crates and modules

`crates/core/telemetry/` — package `sixm-telemetry`, `#![forbid(unsafe_code)]`:

```
src/lib.rs                    crate doc, mod lines, pub use
src/error.rs                  Error + Result
src/metrics.rs                Counter, Gauge, Histogram, Registry, snapshot types
src/metrics/registry.rs       registration, snapshot iteration, name table
src/metrics/export.rs         log line, console table, JSON line
src/metrics/steps.rs          what each step of the tick costs, and which part of it that is
src/metrics/sampler.rs        when the memory is read and a line written
src/console.rs                the operator's console: commands by name, `metrics` and `perf`
src/clock.rs                  Clock, SystemClock, VirtualClock, MonotonicUs
src/paths.rs                  data_dir(role), log_dir, dump_dir, status_dir, session_dir
src/crash.rs                  crash-record buffer, write_now, panic hook
src/crash/record.rs           fixed record layout, pre-opened handle
src/crash/panic_hook.rs       install(role): message + location + phase
src/position_log.rs           header, record types
src/position_log/format.rs    byte layouts, magic, versions
src/position_log/writer.rs    ring + writer thread
src/position_log/reader.rs    fixed-stride reader, validation
src/position_log/compare.rs   owner/observer pairing, D1 error metrics
src/loadtest.rs               step-up rule, next step, last good step, summary.json schema
```

`crates/core/common/src/` — logging only:

```
src/lib.rs                    updated crate doc (Owns now names the file/console/ring contract)
src/config.rs                 TOML load, documented defaults, env override (M0-002)
src/logging.rs                init(role, settings) -> LoggingGuard, Role
src/logging/filter.rs         SIXM_LOG -> EnvFilter, defaults per role
src/logging/layer.rs          file, console, OutputDebugString layers; single global filter
src/logging/rotation.rs       daily naming, retention sweep, size safety net
src/logging/guard.rs          LoggingGuard: flush, dropped counter
src/logging/throttle.rs       Throttle: at most one event per interval
src/paths.rs                  re-export of telemetry::paths for binary authors
```

`crates/adapters/host/src/` — crash and status (Windows body, Linux stub):

```
src/crash.rs                  arm(policy) -> ArmGuard; crash thread wiring; policy
src/crash/vectored.rs         extern "system" handler, the only unsafe-critical file
src/crash/dump.rs             MiniDumpWriteDump binding, dump type, free-space guard
src/crash/loader_window.rs    enter()/exit() around DllMain; the atomic the handler reads
src/status.rs                 ClientStatus, atomic write, phase transitions
src/metrics.rs                FrameCost: QPC brackets for the carrier body and the present detour
src/sampler.rs                the thread that reads the memory and logs the metrics line
```

`crates/core/net/src/` — recording:

```
src/record.rs                 RecordHeader, RecordKind, RecordConfig, error type
src/record/format.rs          header + frame layouts, magic, version constants
src/record/writer.rs          ring, writer thread, cap, flags
src/record/reader.rs          header validation, frame iteration
src/record/replay.rs          ReplayTransport, divergence report
```

`apps/bot/src/`:

```
src/main.rs                   dispatch
src/args.rs                   the command line
src/run.rs                    session bring-up, what a session does with each event, outcome
src/play.rs                   one bot or several against a server, and the files of each
src/live.rs                   what comes next in real time: the network, the next tick
src/bot.rs                    one player without a socket
src/scenario.rs               named scenarios: idle, walk, vehicle_roundtrip, join_leave, d1, cheats, load_step, load_spot
src/scenario/ride.rs          two bots that share a car
src/replay.rs                 --replay driver: VirtualClock, ReplayTransport, digest, exit codes
src/capture.rs                --record wiring
src/report.rs                 metrics.jsonl, summary.json, position-log teardown
src/loadtest.rs               step-up wiring only: connections into sixm-telemetry::loadtest (M9)
```

Rule 6 (apps hold no logic) governs the load test: the step-up decision (a budget broken for 30
consecutive seconds, the next step, the last good step) and the `summary.json` schema belong to
`sixm-telemetry::loadtest` (P1); `apps/bot/src/loadtest.rs` only opens the connections and feeds it.

`xtask/src/`: `exit_test.rs` (the D1 comparison CLI, uses `sixm-telemetry`), `lints.rs` (the
no-wall-clock grep of the §7.5 rules). With `exit_test.rs`, `xtask` gains a path dependency on `sixm-telemetry`.

### P2. Public interfaces

```rust
// sixm-telemetry
pub enum Role { Client, Server, Bot, Launcher, Services }

pub struct Registry { /* atomics, fixed at startup */ }
impl Registry {
    pub fn counter(&self, name: &'static str) -> Counter;
    pub fn gauge(&self, name: &'static str) -> Gauge;
    pub fn histogram(&self, name: &'static str, buckets: &'static [u64]) -> Histogram;
    pub fn snapshot(&self, out: &mut Vec<Sample>);
}
impl Counter { pub fn add(&self, n: u64); pub fn get(&self) -> u64; }
impl Histogram { pub fn record(&self, value: u64); pub fn percentile(&self, q: f64) -> u64; }

pub trait Clock: Send + Sync {
    fn monotonic_us(&self) -> i64;
    fn unix_ms(&self) -> i64;
}
pub struct SystemClock;
pub struct VirtualClock { /* advance(us) */ }
impl VirtualClock { pub fn advance(&self, us: i64); pub fn set_offset(&self, us: i64); }

pub struct PositionLogHeader {
    pub role: SampleRole, pub protocol_version: u32, pub tick_rate_hz: u32,
    pub game_build: Option<BuildId>, pub first_tick: u32, pub session: SessionId,
    pub peer: PeerId, pub start_unix_ms: i64, pub label: String,
}
pub struct PositionLogWriter { /* ring */ }
impl PositionLogWriter {
    pub fn create(path: &Path, header: PositionLogHeader) -> Result<Self, Error>;
    pub fn sample(&self, s: &Sample);
    pub fn event(&self, e: &EventSample);
    pub fn clock(&self, c: &ClockSample);
    pub fn finish(self) -> Result<PositionLogStats, Error>;
}
pub struct Sample { pub tick: u32, pub entity: EntityId, pub flags: SampleFlags,
                    pub seat: u8, pub position: [f32; 3], pub heading_rad: f32, pub speed_mps: f32 }
pub fn read_position_log(path: &Path) -> Result<PositionLogReader, Error>;
pub struct Thresholds { pub foot_m: f32, pub vehicle_m: f32, pub join_ticks: u32, pub grace_ticks: u32 }
pub fn compare(owner: &PositionLogReader, observers: &[PositionLogReader], t: Thresholds)
    -> Result<Comparison, Error>;
pub struct Comparison { pub per_entity: Vec<EntityError>, pub join: Vec<JoinCheck>, pub clock_worst_us: i64,
                        pub violations: Vec<Violation>, pub matched: u64, pub gaps: u64 }

pub mod crash { pub fn install_panic_hook(role: Role); pub struct CrashRecord; }

// sixm-common
pub struct LogSettings { pub filter: Option<String>, pub dir: Option<PathBuf>, pub file: bool,
                         pub console: bool, pub max_file_mb: u32, pub max_dir_mb: u32,
                         pub retention_days: u32, pub queue_lines: usize }
impl Default for LogSettings { /* role-independent defaults from §2.2-§2.3 */ }
pub struct LoggingGuard;
impl LoggingGuard { pub fn flush(&self); pub fn dropped_lines(&self) -> u64; }
pub fn init(role: Role, settings: &LogSettings) -> Result<LoggingGuard, Error>;

// sixm-host
pub struct CrashPolicy { pub dump_dir: PathBuf, pub max_dump_bytes: u64, pub wait_ms: u32,
                         pub free_space_floor_mb: u64 }
pub fn arm_crash_handling(p: CrashPolicy) -> Result<ArmGuard, Error>;
pub mod loader_window { pub fn enter(); pub fn exit(); pub fn is_inside() -> bool; }
pub struct ClientStatus { /* §4 fields */ }
impl ClientStatus { pub fn write(&self) -> Result<(), Error>; pub fn set_phase(&mut self, p: Phase); }
pub struct FrameCost;
impl FrameCost { pub fn begin() -> FrameCost; pub fn end(frame: &Registry); }

// sixm-net
pub struct RecordHeader { pub protocol_version: u32, pub game_build: Option<BuildId>,
                          pub session: SessionId, pub tick_rate_hz: u32,
                          pub capture: CaptureRole, pub label: String }
pub struct RecordConfig { pub max_bytes: u64, pub ring_records: usize, pub flush_ms: u32 }
pub fn start_recorder(path: &Path, h: RecordHeader, c: RecordConfig) -> Result<Recorder, RecordError>;
impl Recorder { pub fn record_in(&self, kind: WireKind, tick: u32, at_us: i64, bytes: &[u8]);
                pub fn finish(self) -> RecordStats; }
pub struct ReplayTransport { /* file + clock */ }
impl Transport for ReplayTransport { /* the same trait quinn's implementation provides */ }
pub enum RecordError { FormatVersion { found: u16, expected: u16 },
                       ProtocolVersion { found: u32, expected: u32 }, Truncated { at: u64 }, Io(..) }
```

### P3. Data

Config additions, in the existing TOML files (`config.rs` is `sixm-common`'s):

```toml
[log]
filter = "info,sixm_net=warn,quinn=warn"
dir = ""              # empty = the default for the role (§2.3)
file = true
console = true
retention_days = 7
max_dir_mb = 200

[metrics]
interval_ms = 5000
overlay = false       # developer builds only

[record]
enabled = false
dir = ""
max_mb = 256
```

Environment: `SIXM_LOG`, `SIXM_LOG_DIR`, `SIXM_LOG_CONSOLE=0`, `SIXM_METRICS_INTERVAL_MS`,
`SIXM_OVERLAY=1`, `SIXM_RECORD_DIR`, `SIXM_DUMP=0` (disable minidumps for a bisect).

Byte layouts: position log 128 B header + 32 B records (§6.2); recording 128 B header + 16 B frame
header + payload (§7.2); crash record ≤ 16 KiB text (§3.4); status file JSON ≤ 2 KiB (§4).

### P4. Flows

**1. Client startup (normal).**

1. `DllMain`: `loader_window::enter()`, spawn the worker thread, `loader_window::exit()`, return.
2. Worker: `logging::init(Client, …)`, `telemetry::paths` resolved, `crash::install_panic_hook`,
   `arm_crash_handling` (pre-creates the `.dmp`, resolves `MiniDumpWriteDump`, 4 KiB test write),
   status `phase=loading`.
3. Worker polls for the game image (`EnumProcessModules`, [ADR-0022](decisions/0022-build-identity.md)).
4. On the image: `phase=image_found`; arm the vectored handler.
5. Game API ready: `phase=game_api_ready`; session start writes `sessions/<id>/` if recording or
   position logging is on.
6. `phase=in_game`; metrics line starts; each frame brackets the carrier and the present detour
   with `FrameCost`.
7. Clean shutdown: `phase=shutting_down`, flush the rings, `ArmGuard` deletes the empty `.dmp`,
   status file stays (the launcher reads it after exit too).

**2. Crash in the game thread** (an access violation in game code called from our tick).

1. The CPU faults on the game thread → the OS walks the handler chain → our VEH runs first.
2. VEH writes the crash record: `C0000005`, the faulting address, the module + RVA, registers, the
   last 32 log lines, the last metrics snapshot, the last position sample, `loader_lock_window=0`.
3. VEH sets the crash event and waits (≤ 5 s) for the crash thread.
4. Crash thread logs one `ERROR` line with the exception code and dump path (or
   `skipped_disabled` when `SIXM_DUMP=0`), flushes the logging ring, checks free space
   (≥ 100 MB), calls `MiniDumpWriteDump` with the pre-opened handle and the dump type,
   `FlushFileBuffers`, updates the record and sets the event.
5. VEH ends in `TerminateProcess(GetCurrentProcess(), ExceptionCode)`; the log writer thread
   dies with the process (the record has the tail).
6. The launcher sees the exit code, reads the crash record, offers Export diagnostics (§8).

**3. Crash inside the loader-lock window.**

1. The fault happens inside `DllMain` (before the image exists, no logging yet).
2. VEH reads `loader_lock_window=1`; writes the record with `dump=skipped_loader_lock` and
   `phase=loading`; terminates the process with `TerminateProcess` without signalling the crash
   thread.
3. The launcher reports "crashed while the layer loaded SixM", points at the record, and suggests
   `SIXM_LOG=debug` and the stale-DLL check (§4).

**4. Disk full.**

1. The log writer's `write_all` fails: it stops, sets `sixm_*_log_write_errors_total`, and logs one
   line to the console layer (if any); the game is unaffected.
2. The position writer fails likewise; the session records `position_log_error=ENOSPC` in the
   metrics line and stops that file. The D1 comparison then reports "owner log incomplete" rather
   than a wrong number.
3. The recorder hits `max_mb` or a write error: stop, set header bit0/bit2, keep the prefix.
4. A crash on a full disk: the free-space guard skips the dump (`dump=skipped_no_space`); the crash
   record is small and goes to the pre-opened handle (which may also fail — then
   `dump=failed:112` and nothing else is left, which is why §3.1 orders record before dump).

**5. Log directory not writable** (a locked-down machine): `init` falls back to console-only,
sets `log_file: null` in the status file, logs one warning with the OS error, and continues. The
launcher's export then shows "no log file" instead of silently missing data.

**6. Replay with a mismatched protocol version.** Reader validates the header before any record,
compares `format_version` then `protocol_version`, prints both numbers and the remedy, exits 3 or
4 (§7.6). A `sixm-bot` load test run with a truncated file keeps going and marks the run
`inexact=true` in `summary.json`.

### P5. Work order

Each step is one or two issues of size S or M.

| # | Step | Milestone | Size |
|---|---|---|---|
| 1 | `sixm-telemetry` skeleton: `Role`, `paths`, `Clock`/`SystemClock`, error type | M0 | S |
| 2 | Metrics registry, histograms, snapshot, `export::log_line`; bench | M0 | M |
| 3 | `sixm-common::logging`: filter precedence, file + console layers, ring, guard | M0 | M |
| 4 | Daily rotation + retention sweep + size safety net | M0 | S |
| 5 | Crash record + panic hook in `sixm-telemetry`; wired into server, bot, launcher, services | M0 | S |
| 6 | `sixm-host` crash: VEH, crash thread, `MiniDumpWriteDump`, free-space guard, `loader_window` | M1 spike 1 | M |
| 7 | Crash in the DLL under larp: end-to-end from spike 1's throwaway build; record the real dump size | M1 spike 1 | S |
| 8 | Status file write + phases; launcher-side comparison and the stale-DLL dialog | M2 (write), M5 (read) | M |
| 9 | Client timing brackets (`FrameCost`) for carrier and present; frame/tick/present histograms | M1 spike 3, completed M2 | S |
| 10 | Server tick histogram and overrun counter | M3 | S |
| 11 | `metrics` / `metrics watch` / `metrics json` console commands | M3 | S |
| 12 | Position-log format, writer ring, reader, `compare`; wire owner and observer in client and bot | M3 (format), M4 (wire) | M |
| 13 | `cargo xtask exit-test`: CLI, markdown table, JSON, exit codes, thresholds from ADR-0001 | M4 | M |
| 14 | Run the D1 exit test on the recorded session; publish the numbers | M4 | S |
| 15 | Record format, writer ring, reader, header validation; enable on client, server, bot | M3 | M |
| 16 | `ReplayTransport` + `VirtualClock` plumbing through client-core; divergence report | M3 | M |
| 17 | Determinism digest + `cargo xtask lints` (no wall clock below the apps) + golden digest in CI | M3 | S |
| 18 | Bot `--replay` and `--record` drivers; `join_leave` and `load_step` scenarios | M3 | M |
| 19 | `sixm-telemetry::loadtest`: the step-up rule and the `summary.json` schema; the `apps/bot/src/loadtest.rs` wiring that opens N connections from recordings; curve output | M9 | M |
| 20 | Launcher export: file selection, manifest with hashes, privacy pass, size cap | M5 | M |
| 21 | Dev overlay (`egui` in the present composite); only after spike 7 | M7 ([ui.md](ui.md) row 16) | M |

### P6. Tests and benches

Every step in P5 appears at least once. "Unit" is a `#[cfg(test)]` test next to the code,
"integration" goes through the public API in `tests/`, "in game" needs a real client.

| Steps | Area | Test |
|---|---|---|
| 1 | Skeleton | `cargo test -p sixm-telemetry` with a compile-time assertion that the crate builds on Linux (no Windows API) |
| 2 | Metrics | unit: histogram percentile from known buckets; snapshot names stable (a name is an API — a rename breaks dashboards) |
| 3 | Logging | unit: filter precedence (`SIXM_LOG` beats config beats default); ring overflow increments the counter and never blocks; a `Throttle` emits once per interval |
| 3 | Logging | integration: `SIXM_LOG=trace` with 10 000 events from a thread and a stalled writer leaves `dropped > 0` and the caller responsive |
| 4 | Rotation | unit: names are `<role>-<pid>.<date>.log`; retention deletes by age, then by size, oldest first; a file at `max_file_mb` is split |
| 5 | Crash record | unit: the record for a synthetic `EXCEPTION_POINTERS` parses to the documented keys; the panic hook's record carries the message and location |
| 6 | Minidump | M1 spike 1, in game: a deliberate fault in our own code produces a `.dmp` that loads in WinDbg with our symbols |
| 7 | Loader window | M1 spike 1, in game: a fault inside `DllMain` produces `skipped_loader_lock` and no `.dmp`; the launcher's wording matches |
| 8 | Status file | unit: round trip; the atomic replace leaves no partial file; `loader_state` for a second instance; integration: a moved DLL makes the launcher report a shadow |
| 9 | Client timing | in game: the carrier and present brackets produce a frame histogram; the sum of the parts is within 5% of the bracket total |
| 10 | Server tick | unit: a tick body that sleeps past the budget increments `tick_overruns_total`; integration: 30 Hz observed over 10 s |
| 11 | Console | integration: `metrics`, `metrics watch 1`, `metrics json` against a running dev server |
| 12 | Position log | unit: byte round trip; reader rejects a bad magic and a short file; `compare` on a synthetic pair yields the expected p50/max; a gap is reported, not interpolated; the grace window excludes exactly the samples after a spawn event |
| 12-14 | Position log | `sixm-bot`: a 60 s `walk` scenario writes both roles; the tool reports `matched > 0` and a join within 60 ticks |
| 13 | Exit test tool | unit: exit code 1 on a single sample over the threshold; `--report p99` exits 0; `exit-test.json` schema is stable |
| 14 | D1 run | the recorded M4 session; the four side conditions of §6.3 are asserted by the same invocation |
| 15 | Record format | unit: header validation matrix (`format_version`, `protocol_version`, truncated); frame length overrun; ring overflow sets bit1; a 641 B payload is refused by the writer |
| 16-18 | Replay | `sixm-bot`: record a 60 s two-bot session against a local server, replay twice → identical digests; replay with a mutated protocol version → exit 4 |
| 17 | Determinism | `cargo xtask lints` fails on an `Instant::now` added to `crates/core/net`; two replays on two machines produce the same digest |
| 19 | Load step-up | `sixm-bot replay --connections 8` against a dev server: every connection authenticates, `summary.json` reports `inexact` only when the recording was truncated |
| 19 | Step-up rule | unit in `sixm-telemetry`: 30 consecutive broken seconds advance the step and 29 do not; the last good step is the one reported, and the `summary.json` fields match the schema |
| 20 | Export | unit: the redaction pass masks every key in the list and counts per file; the cap drops recordings before dumps; a locked log is skipped and listed |
| 21 | Overlay | in game: `SIXM_OVERLAY=1` shows the counters, `sixm_client_overlay_cost_us` p99 ≤ 100 µs, off by default in release |

#### M2 results

| Issue | Test | Result |
|---|---|---|
| M2-015 | Local Windows harness (2026-12-20) running `sixm-host` tests | `dump_is_skipped_below_the_free_space_floor` and `dump_switch_off_writes_only_the_record` (`SIXM_DUMP=0`) pass over a fake dump writer; a deliberate `EXCEPTION_ACCESS_VIOLATION` child run writes the `.dmp` plus exactly one `ERROR` log line naming `0xC0000005` and the dump path, and exits with the exception code via `TerminateProcess`; a second thread faulting during the dump waits for the dump before termination; a `SIXM_DUMP=0` crash logs `skipped_disabled` and leaves no `.dmp`; a fault inside `loader_lock_window` writes `dump=skipped_loader_lock` and leaves no `.dmp`. In-game WinDbg symbolication and the game-process dump size are pending: there is no game or debugger in this environment. |

Benches, all in CI on the Windows runner for the graph and on Linux for the numbers; a D15
regression fails review:

The limits themselves are in [benches/budgets.toml](../../benches/budgets.toml), which the CI gate reads.

| Bench | Measured | Derivation |
|---|---|---|
| `sixm-common/benches/log_hot_path.rs` | disabled callsite; enabled `info` event: the mean, and in the bench itself p50 and p99 (≤ 250 ns) | §2.4: 4 events/frame × 250 ns ≤ 1 µs |
| `sixm-telemetry/benches/metrics_record.rs` | counter `add`, histogram `record` | §2.4: 25 records/frame ≤ 1 µs |
| `sixm-telemetry/benches/position_log_write.rs` | sample encode, and 10 per tick | §2.4: 2 µs for position samples |
| `sixm-net/benches/record_write.rs` | record into the ring on the caller; ring → file, which the gate does not check: ≥ 50 MB/s | 50 MB/s is ~125× the 400 kB/min a client capture needs; the network thread is not budgeted by D15 but must not stall the socket |

### P7. Spike dependencies

| Depends on | If the result is X | Change |
|---|---|---|
| M1 spike 1 (a Rust DLL under larp with logging and a minidump) | the dump is much larger than 30 MB | raise the budget and the retention cap, or drop `WithThreadInfo`; both are constants in `CrashPolicy` |
| M1 spike 1 | `MiniDumpWriteDump` deadlocks even from a non-faulting thread (the faulting thread holds the heap lock) | a separate `sixm-crash-writer` process, or Windows Error Reporting `LocalDumps` as the source of dumps; §3.2's wait becomes a spawn |
| M1 spike 1 | the loader-lock window cannot be detected reliably (a layer loads us differently) | the window flag is set from the thread that called `DllMain` instead of from `DllMain` itself; the record gains a `loader_lock_guess=1` |
| M1 spike 7 (present hook, quad) | the composite pass cannot host an `egui` renderer inside a day | the overlay ships as a text quad only; `sixm_client_overlay_cost_us` budget still applies |
| M1 spike 12 (Proton) | `%LOCALAPPDATA%` does not resolve inside the prefix as expected | the DLL takes the log root from an environment variable the Linux launcher sets; §2.3 becomes platform-conditional |
| M1 spike 3 | the carrier fires more than once per frame or not in menus | `frame_cost_us` is per *carrier invocation*, not per frame; the budget is restated as a per-second sum (still ≤ 1 ms per game frame) |
| M3 measurement | the real per-client rates differ from networking.md §10.2 (132 B snapshots at 20 Hz) | §7.3's arithmetic is restated; the cap and ring depth follow |
| M3 first replay | the pipeline still reads time outside `Clock` | `cargo xtask lints` already fails; the fix is in the offending crate, not here |
| M6 (`mlua` on the server) | a native fault outside Rust leaves the crash record non-actionable repeatedly | evidence for a new ADR on a server dumper (M9); until then [ADR-0028](decisions/0028-server-crash-record.md) stands: record always, operator core dump optional |

## Open questions

1. Is `MiniDumpWriteDump` from a non-faulting thread of the same process alive enough (heap or
   heap-lock held by the faulting thread)? M1 spike 1; if not, a separate crash-writer process.
   Tied to P7 row 2.
2. What is the real dump size for the game process with
   `Normal | WithThreadInfo | WithUnloadedModules`? M1 spike 1; §3.3's 30 MB is an estimate from
   committed stack pages, not a measurement.
3. `sixm-telemetry` as a new crate: resolved, [ADR-0025](decisions/0025-telemetry-crate.md).
4. egui dev overlay: resolved. Not before M7; until then the metrics log line and the `metrics` console
   command are the surface. In M7 it reuses the UI compositor, developer mode only (D10 allows egui for
   developer tools).
5. Are the rates in §7.3 (networking.md §10.2's 132 B snapshots at 20 Hz, 47 B updates at 30 Hz)
   what the wire actually carries once measured? M3 fixes ring depth, cap and the estimate.
6. Does `%LOCALAPPDATA%` resolve inside the Proton prefix for a DLL loaded by larp, and can the
   Linux launcher read that path? M1 spike 12; changes §2.3 and the export walk.
7. Is one `Clock` injection enough for bit-exact replay, or does float interpolation in `sixm-sync`
   need an explicitly ordered evaluation to be reproducible across machines (FMA contraction,
   `-C target-cpu`)? M3, first cross-machine digest comparison.
8. Script CPU per resource: resolved. `sixm_server_script_cpu_us_per_tick` is one record per tick, the sum
   over all resources, so its cost does not grow with them. Per resource there is an average, not a
   histogram, in `resmon` ([scripting.md](scripting.md) §7.5).
9. Server minidump: resolved, [ADR-0028](decisions/0028-server-crash-record.md). Crash record
   always, no SixM-written server dump in v1; Linux core dumps are the operator's choice (§3.6).
   Revisit in M9 only on repeated non-actionable native faults.
10. Console ownership: resolved, the server console registers both `metrics` and `resmon` ([ADR-0025](decisions/0025-telemetry-crate.md)).
