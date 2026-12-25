//! The game behind [`sixm_gta6::raw::Process`]: a Windows program in our own process, whose memory
//! PengVIn reads for us and whose functions we call with the Windows calling convention.

use std::arch::asm;

use sixm_gta6::invoker::NativeContext;
use sixm_gta6::raw::{Process, Region};

use super::abi::MemoryApi;

/// PengVIn says whether a range can be read, and not where it ends: a page at a time.
const PAGE: usize = 0x1000;

#[derive(Clone, Copy)]
pub(super) struct PengVin(pub MemoryApi);

impl Process for PengVin {
    fn region(&self, at: usize) -> Option<Region> {
        let start = at & !(PAGE - 1);
        Some(Region {
            start,
            end: start.saturating_add(PAGE),
            is_readable: (self.0.is_readable)(start, PAGE),
        })
    }

    unsafe fn copy(&self, at: usize, into: &mut [u8]) {
        // SAFETY: `into` is writable for its length, and the read is guarded by PengVIn.
        if !unsafe { (self.0.read)(at, into.as_mut_ptr(), into.len()) } {
            into.fill(0);
        }
    }

    fn thread_slots(&self) -> usize {
        // A thread that is none of the game's has no thread environment block: `gs` leads nowhere.
        if (self.0.title_tls_block)() == 0 {
            return 0;
        }
        let slots: usize;
        // SAFETY: on a thread of the game PengVIn has `gs` at its thread environment block, whose
        // field at 0x58 is the pointer to the thread local storage slots, as on Windows.
        unsafe {
            asm!("mov {}, gs:[0x58]", out(reg) slots, options(nostack, preserves_flags, readonly));
        }
        slots
    }

    unsafe fn call(&self, function: usize, first: usize, second: usize) -> usize {
        // SAFETY: the caller vouches for the address and the signature. Code of the game has the
        // Windows calling convention, which `system` does not mean here.
        let function: unsafe extern "win64" fn(usize, usize) -> usize =
            unsafe { std::mem::transmute(function) };
        // SAFETY: the caller vouches for the call.
        unsafe { function(first, second) }
    }

    fn thread(&self) -> u32 {
        (self.0.win32_tid)()
    }

    unsafe fn call_native(&self, handler: usize, context: &mut NativeContext) {
        // SAFETY: the caller vouches for the address, and every native has this signature.
        let handler: unsafe extern "win64" fn(*mut NativeContext) =
            unsafe { std::mem::transmute(handler) };
        // SAFETY: the caller vouches for the call.
        unsafe { handler(context) }
    }
}
