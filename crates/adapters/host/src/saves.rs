//! The detours of what the game saves with (`sixm_gta6::saves`). Each asks the hold, and calls on
//! unless the save is held.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, OnceLock};

use sixm_gta6::Natives;
use sixm_gta6::saves::{SaveHold, SaveWay};

use crate::detour;

/// The one of the game: a detour cannot be told which.
static HOLD: OnceLock<Arc<SaveHold>> = OnceLock::new();
static QUEUE: AtomicUsize = AtomicUsize::new(0);
static AUTOSAVE: AtomicUsize = AtomicUsize::new(0);
static PAUSE_MENU: AtomicUsize = AtomicUsize::new(0);

/// Detours every way the game saves that was found: the two natives of `natives`, and the function
/// behind the pause menu's Save at `pause_menu`. What is missing is left alone, with a line in the
/// log.
///
/// # Safety
/// The addresses must be of this code in the running game.
pub unsafe fn hold_saves(natives: &mut Natives, pause_menu: Option<usize>) -> Arc<SaveHold> {
    let hold = Arc::clone(HOLD.get_or_init(Arc::default));
    let [(_, queue), (_, autosave)] = natives.save_natives();
    let on_queue: unsafe extern "system" fn(*mut ()) = on_queue;
    let on_autosave: unsafe extern "system" fn(*mut ()) = on_autosave;
    let on_pause_menu: unsafe extern "system" fn(u32) -> u8 = on_pause_menu;
    for (way, address, hook, original) in [
        (SaveWay::Queue, queue, on_queue as *const (), &QUEUE),
        (
            SaveWay::Autosave,
            autosave,
            on_autosave as *const (),
            &AUTOSAVE,
        ),
        (
            SaveWay::PauseMenu,
            pause_menu,
            on_pause_menu as *const (),
            &PAUSE_MENU,
        ),
    ] {
        let Some(address) = address else {
            tracing::warn!(
                ?way,
                "a save of the game cannot be held: its code is not found"
            );
            continue;
        };
        // SAFETY: the caller vouches for the address, and each hook has the signature of its
        // function: a native takes its context, the pause menu's is bool(u32) (ViceHook).
        match unsafe { detour::install(address as *const (), hook, original) } {
            Ok(installed) => {
                // A held save that is asked for later goes past the detour.
                natives.reroute(address, installed.original());
                hold.detoured(way);
            }
            Err(error) => tracing::warn!(?way, %error, "a save of the game cannot be held"),
        }
    }
    hold
}

unsafe extern "system" fn on_queue(context: *mut ()) {
    // SAFETY: the call the game made of the native whose trampoline is `QUEUE`.
    unsafe { on_native(SaveWay::Queue, &QUEUE, context) }
}

unsafe extern "system" fn on_autosave(context: *mut ()) {
    // SAFETY: the call the game made of the native whose trampoline is `AUTOSAVE`.
    unsafe { on_native(SaveWay::Autosave, &AUTOSAVE, context) }
}

/// # Safety
/// `context` must be that of a call of the save native of `way`, and `original` its trampoline.
unsafe fn on_native(way: SaveWay, original: &AtomicUsize, context: *mut ()) {
    // SAFETY: the caller has the context from a call of this native.
    let is_held = |hold: &Arc<SaveHold>| unsafe { hold.script_save(way, context) };
    if HOLD.get().is_some_and(is_held) {
        return;
    }
    // SAFETY: `install` wrote the trampoline before the first call, and it has the signature of
    // every native: a pointer to its context.
    let original: unsafe extern "system" fn(*mut ()) =
        unsafe { std::mem::transmute(original.load(Ordering::Acquire)) };
    // SAFETY: the call the game made.
    unsafe { original(context) }
}

unsafe extern "system" fn on_pause_menu(kind: u32) -> u8 {
    if HOLD.get().is_some_and(|hold| hold.refuses_pause_save(kind)) {
        // What the game answers itself when a save is running: it leaves the save screen.
        return 0;
    }
    // SAFETY: `install` wrote the trampoline before the first call, with this signature.
    let original: unsafe extern "system" fn(u32) -> u8 =
        unsafe { std::mem::transmute(PAUSE_MENU.load(Ordering::Acquire)) };
    // SAFETY: the call the game made.
    unsafe { original(kind) }
}
