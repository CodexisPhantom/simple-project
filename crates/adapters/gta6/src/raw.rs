//! What the adapter does to the process it runs in. Everything else goes through [`Process`], so
//! that a test can be the game.

#[cfg(all(windows, target_arch = "x86_64"))]
mod running;

#[cfg(all(windows, target_arch = "x86_64"))]
pub use running::Running;

use crate::invoker::NativeContext;

/// `MEM_COMMIT`.
const COMMITTED: u32 = 0x1000;
/// `PAGE_READONLY`, `PAGE_READWRITE`, `PAGE_WRITECOPY` and the same three with `PAGE_EXECUTE`.
const READABLE: u32 = 0x02 | 0x04 | 0x08 | 0x20 | 0x40 | 0x80;
/// `PAGE_GUARD`: the first read of such a page is a fault that belongs to someone else.
const GUARD: u32 = 0x100;

/// Pages in a row with the same state and protection.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Region {
    /// Its first address.
    pub start: usize,
    /// The address after it.
    pub end: usize,
    /// Whether it can be read.
    pub is_readable: bool,
}

impl Region {
    /// A region as Windows describes it.
    pub fn new(start: usize, len: usize, state: u32, protection: u32) -> Self {
        Self {
            start,
            end: start.saturating_add(len),
            is_readable: state == COMMITTED
                && protection & GUARD == 0
                && protection & READABLE != 0,
        }
    }
}

/// The process of the game, seen from the thread that asks.
pub trait Process: Send {
    /// The region `at` is in. `None` for an address no process has.
    fn region(&self, at: usize) -> Option<Region>;

    /// Copies the bytes at `at`.
    ///
    /// # Safety
    /// The whole range must be readable.
    unsafe fn copy(&self, at: usize, into: &mut [u8]);

    /// Address of the thread local storage slots of this thread.
    fn thread_slots(&self) -> usize;

    /// Calls a function of the game that takes two pointers.
    ///
    /// # Safety
    /// `function` must be code of the game with that signature, which may be called now and from
    /// this thread.
    unsafe fn call(&self, function: usize, first: usize, second: usize) -> usize;

    /// Number of this thread.
    fn thread(&self) -> u32;

    /// Calls the code of a native.
    ///
    /// # Safety
    /// `handler` must be the code of a native, this the script thread, and `context` what the native
    /// takes.
    unsafe fn call_native(&self, handler: usize, context: &mut NativeContext);
}
