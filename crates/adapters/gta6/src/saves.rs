//! The game's saves, held while the client is connected (game-adapter.md §14.1).
//!
//! The game runs under the server's place, time and weather, and a save made then would keep them.
//! Its scripts ask for a save with a native, and the pause menu's Save is a function of the engine.
//! `sixm-host` detours all three and asks here. From ViceHook (MIT, f1c765b7, `src/trace.cpp`).

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

use crate::cell::Cell;
use crate::invoker::NativeContext;

/// One of the ways the game saves, each of which has to be detoured.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SaveWay {
    /// The scripts' queue of save operations.
    Queue,
    /// The autosave of free roam.
    Autosave,
    /// The Save of the pause menu.
    PauseMenu,
}

impl SaveWay {
    /// Every way there is.
    pub const ALL: [Self; 3] = [Self::Queue, Self::Autosave, Self::PauseMenu];
}

/// A save that a script asked for while saves were held. It is asked for again later.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScriptSave {
    /// An operation of the queue, 0 or 1.
    Operation(Cell),
    /// The autosave of free roam.
    Autosave,
}

impl ScriptSave {
    const ALL: [Self; 3] = [Self::Operation(0), Self::Operation(1), Self::Autosave];

    fn bit(self) -> u32 {
        match self {
            Self::Operation(operation) => 1 << operation,
            Self::Autosave => 1 << 2,
        }
    }
}

/// Whether the game may save, what it wanted to save meanwhile, and what is detoured. The detours
/// ask from threads of the game, so nothing here waits.
#[derive(Debug, Default)]
pub struct SaveHold {
    is_held: AtomicBool,
    asked: AtomicU32,
    detoured: AtomicU32,
}

impl SaveHold {
    /// From now on the game saves nothing.
    pub fn hold(&self) {
        self.is_held.store(true, Ordering::Release);
    }

    /// The game may save again.
    pub fn let_go(&self) {
        self.is_held.store(false, Ordering::Release);
    }

    /// Whether saves are held.
    pub fn is_held(&self) -> bool {
        self.is_held.load(Ordering::Acquire)
    }

    /// The calls of `way` come here from now on.
    pub fn detoured(&self, way: SaveWay) {
        self.detoured.fetch_or(1 << way as u32, Ordering::Relaxed);
    }

    /// Whether every way the game saves comes here.
    pub fn is_complete(&self) -> bool {
        let all = (1 << SaveWay::ALL.len()) - 1;
        self.detoured.load(Ordering::Relaxed) == all
    }

    /// For the detour of the save native of `way`. True when the native is not to run: the script
    /// has its answer.
    ///
    /// # Safety
    /// `context` must be what that native was called with.
    pub unsafe fn script_save(&self, way: SaveWay, context: *mut ()) -> bool {
        // SAFETY: the caller has it from a call of the game.
        let context = unsafe { &mut *context.cast::<NativeContext>() };
        // A negative count only asks the native for its id.
        if context.argc < 0 || !self.is_held() {
            return false;
        }
        let save = match way {
            // SAFETY: there is at least one argument.
            SaveWay::Queue if context.argc >= 1 => match unsafe { *context.args } {
                operation @ 0..=1 => ScriptSave::Operation(operation),
                // The game refuses the others itself.
                _ => return false,
            },
            SaveWay::Autosave => ScriptSave::Autosave,
            SaveWay::Queue | SaveWay::PauseMenu => return false,
        };
        // "Queued": the scripts drop the answer anyway (ViceHook).
        // SAFETY: the native returns a cell.
        unsafe { *context.ret = 1 };
        self.asked.fetch_or(save.bit(), Ordering::Relaxed);
        tracing::info!(?save, "a save of the game is held while connected");
        true
    }

    /// For the detour of the function behind the pause menu's Save (`kind` 0) and Load. True when
    /// it is a Save that is refused.
    pub fn refuses_pause_save(&self, kind: u32) -> bool {
        let is_refused = kind == 0 && self.is_held();
        if is_refused {
            tracing::info!("the pause menu's Save is refused while connected");
        }
        is_refused
    }

    /// The next save to ask the game for again.
    pub(crate) fn next_asked(&self) -> Option<ScriptSave> {
        let asked = self.asked.load(Ordering::Relaxed);
        ScriptSave::ALL
            .into_iter()
            .find(|save| asked & save.bit() != 0)
    }

    /// The game took `save`.
    pub(crate) fn made(&self, save: ScriptSave) {
        self.asked.fetch_and(!save.bit(), Ordering::Relaxed);
    }

    /// Nothing is asked for again.
    pub(crate) fn drop_asked(&self) {
        self.asked.store(0, Ordering::Relaxed);
    }
}
