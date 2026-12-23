//! The process this code runs in.

use std::arch::asm;
use std::mem;

use windows_sys::Win32::System::Memory::{MEMORY_BASIC_INFORMATION, VirtualQuery};
use windows_sys::Win32::System::Threading::GetCurrentThreadId;

use super::{Process, Region};
use crate::invoker::NativeContext;

/// The real one.
#[derive(Clone, Copy, Debug, Default)]
pub struct Running;

impl Process for Running {
    fn region(&self, at: usize) -> Option<Region> {
        // SAFETY: a plain C struct, for which all zeroes is a value.
        let mut found: MEMORY_BASIC_INFORMATION = unsafe { mem::zeroed() };
        let size = mem::size_of_val(&found);
        // SAFETY: `found` is writable for `size` bytes. The address is only looked up.
        let written = unsafe { VirtualQuery(at as *const _, &mut found, size) };
        (written != 0).then(|| {
            let start = found.BaseAddress as usize;
            Region::new(start, found.RegionSize, found.State, found.Protect)
        })
    }

    unsafe fn copy(&self, at: usize, into: &mut [u8]) {
        // SAFETY: the caller vouches for the source, and a slice cannot overlap memory of the game.
        unsafe { std::ptr::copy_nonoverlapping(at as *const u8, into.as_mut_ptr(), into.len()) };
    }

    fn thread_slots(&self) -> usize {
        let slots: usize;
        // SAFETY: on x86_64 Windows `gs` is the thread environment block, whose field at 0x58 is
        // the pointer to the thread local storage slots.
        unsafe {
            asm!("mov {}, gs:[0x58]", out(reg) slots, options(nostack, preserves_flags, readonly));
        }
        slots
    }

    unsafe fn call(&self, function: usize, first: usize, second: usize) -> usize {
        // SAFETY: the caller vouches for the address and the signature.
        let function: unsafe extern "system" fn(usize, usize) -> usize =
            unsafe { mem::transmute(function) };
        // SAFETY: the caller vouches for the call.
        unsafe { function(first, second) }
    }

    fn thread(&self) -> u32 {
        // SAFETY: it takes nothing and always works.
        unsafe { GetCurrentThreadId() }
    }

    unsafe fn call_native(&self, handler: usize, context: &mut NativeContext) {
        // SAFETY: the caller vouches for the address, and every native has this signature.
        let handler: unsafe extern "system" fn(*mut NativeContext) =
            unsafe { mem::transmute(handler) };
        // SAFETY: the caller vouches for the call.
        unsafe { handler(context) }
    }
}
