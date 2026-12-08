# `sixm-ui` skeleton: config, page and frame types, `UiBackend` trait

- Milestone: M7 — UI v1
- Labels: owner/dev-a, area/sixm-ui, type/feature, status/provisional
- Size: S
- Depends on: M0-002
- Budget: none

## Context

Work order row 5 of [ui.md](../ui.md#5-work-order). The UI subsystem has three crates
([ui.md](../ui.md#1-crates-and-modules)) and everything else in M7 builds on `sixm-ui`, the core crate
that owns the UI page model, the backend trait and the composite frame handed to the present hook.
[ADR-0010](../decisions/0010-in-game-ui.md) fixes the backend shape; [ADR-0019](../decisions/0019-present-hook.md)
fixes that the frame crosses the crate boundary through a lock-free single slot, which is why the frame
types are `Copy`-friendly plain data with no device handle in them.

`sixm-ui` is a core crate: game-agnostic, `#![forbid(unsafe_code)]`, and it must not depend on
`sixm-host` or `sixm-ui-cef` ([architecture.md](../architecture.md#crates)).

## Scope

- `crates/core/ui/src/lib.rs`: crate doc block (Owns / Must not / Depends on / Entry points), mod lines,
  public re-exports; the only place the API is visible.
- `crates/core/ui/src/error.rs`: `Error` (thiserror) and `Result<T>`.
- `crates/core/ui/src/config.rs`: `UiConfig` with serde and the documented defaults of
  [ui.md](../ui.md#8-lifecycle-process-model-and-install-layout) (`max_fps` 60, `max_pages` 4,
  `cursor = "drawn"`, `idle_page_secs` 30, `idle_shutdown_secs` 30, `max_message_bytes` 65536,
  `max_send_per_sec` 60, `max_callback_per_sec` 30, `page_crash_window_secs` 60, `dev_tools` false),
  read through the `sixm-common` config loader from M0-002.
- `crates/core/ui/src/page.rs`: `UiPage`, `PageId`, `PageDescriptor` (resource, page, files, callbacks,
  dev), `Origin`, visibility and materialization state.
- `crates/core/ui/src/frame.rs`: `CompositeFrame`, `FrameQuad`, `AlphaMode`, `TextureToken`,
  `PixelRect`, `UvRect`, the `FrameSource` trait, and the `MAX_QUADS` constant.
- `crates/core/ui/src/backend.rs`: the `UiBackend` trait and the `UiEvent` enum exactly as in
  [ui.md](../ui.md#2-public-interfaces).
- A mock `UiBackend` used by later issues' tests.

## Out of scope

- `surface.rs` and the lifecycle machine: they are M7-007.
- Bridge envelope types and limits: M7-015.
- Loading CEF, any `windows` crate use, any device code.
- The page cap policy and eviction, which need the lifecycle machine.

## Acceptance criteria

- `cargo test -p sixm-ui` is green and `cargo clippy -p sixm-ui --all-targets -- -D warnings` is clean.
- A test asserts every `UiConfig` default equals the [ui.md](../ui.md#8-lifecycle-process-model-and-install-layout)
  value, field by field, so a silent default change fails.
- `cargo xtask layering` passes: `sixm-ui` depends on `sixm-common` only, and nothing in it depends on
  an adapter crate.
- `TextureToken` is `#[repr(transparent)]` over `NonZeroU64` and `CompositeFrame` is under 1 KiB
  (a `size_of` assertion test), as [ui.md](../ui.md#3-data) claims.
- A test drives the mock backend through `start`, `create_page`, `set_visible` and asserts the recorded
  call order and the `UiEvent` payloads a backend can raise.
- `PageDescriptor` round-trips through serde and rejects a resource name that is not a DNS host label
  (`[a-z0-9-]{1,63}`, no leading or trailing `-`, not `app`), reusing the rule M7-004 enforces at pack
  time.

## Notes / references

- Spikes that can change this issue: M1-007 (the present-hook shape decides what a composite frame must
  carry), M1-008 (if shared textures cannot be opened, the paint model changes and `frame.rs` with it).
- Open question: `MAX_QUADS` is a compile-time 8, derived in [ui.md](../ui.md#3-data) as
  `2 * max_pages`, but `max_pages` is runtime config. A config above 4 overflows the array. Either the
  frame gets a boxed slice or `max_pages` is capped at compile time; the crate cannot ship both.
- Open question: the plan lists no path for the mock backend. Candidate `crates/core/ui/src/backend/mock.rs`
  behind `cfg(test)` or a shared test-support module; the plan's tests (`tests/lifecycle.rs`) need it
  from another crate's test, which `cfg(test)` does not give.
- The frozen title's phrase "bridge message types" is implemented in M7-015; this issue keeps the page
  and frame types the trait needs.
