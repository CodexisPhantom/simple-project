//! What a visit of the carrier native needs to know before anything is elected: which frame it is and
//! which script runs (game-adapter.md §2). `sixm-host` gets these answers and no ids.

use crate::cell::{Cell, MAX_CELLS};
use crate::invoker::NativeContext;
use crate::natives::{Handler, Natives};
use crate::raw::Process;

/// Asks the game about a visit.
#[derive(Clone, Copy, Debug)]
pub struct Carrier<P> {
    process: P,
    frame_gate: Handler,
    thread_probe: Handler,
}

impl<P: Process> Carrier<P> {
    /// The probes of `natives`.
    pub fn new(process: P, natives: &Natives) -> Self {
        Self {
            process,
            frame_gate: natives.frame_gate,
            thread_probe: natives.thread_probe,
        }
    }

    /// Whether the game only asks the native for its id.
    ///
    /// # Safety
    /// `context` must be what a native was called with.
    pub unsafe fn is_id_probe(context: *mut ()) -> bool {
        // SAFETY: the caller has it from a call of the game.
        unsafe { (*context.cast::<NativeContext>()).argc < 0 }
    }

    /// Number of the frame of the game.
    ///
    /// # Safety
    /// Only on a script thread of the game.
    pub unsafe fn frame(&self) -> i64 {
        // SAFETY: the caller is on a script thread.
        unsafe { self.ask(self.frame_gate) }
    }

    /// Number of the script thread that runs.
    ///
    /// # Safety
    /// Only on a script thread of the game.
    pub unsafe fn thread(&self) -> i64 {
        // SAFETY: the caller is on a script thread.
        unsafe { self.ask(self.thread_probe) }
    }

    /// Calls a native that takes nothing and returns a number of 32 bits.
    ///
    /// # Safety
    /// Only on a script thread of the game.
    unsafe fn ask(&self, native: Handler) -> i64 {
        let mut ret: [Cell; MAX_CELLS] = [0; MAX_CELLS];
        let mut no_args: [Cell; 1] = [0];
        let mut context = NativeContext {
            args: no_args.as_mut_ptr(),
            ret: ret.as_mut_ptr(),
            argc: 0,
            retc: 1,
        };
        // SAFETY: the two natives take nothing, and there is more room than they return.
        unsafe { self.process.call_native(native.address, &mut context) };
        i64::from(ret[0] as u32 as i32)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{FakeProcess, game};

    #[test]
    fn the_frame_and_the_thread_are_signed_numbers_of_32_bits() {
        let (process, natives) = game(&[
            ("GET_FRAME_COUNT", |_, ret| ret[0] = 0xdead_0000_0000_0011),
            ("GET_ID_OF_THIS_THREAD", |_, ret| ret[0] = 0xffff_ffff),
        ])
        .into_parts();
        let carrier = Carrier::new(process, &natives);
        // SAFETY: natives of the test.
        assert_eq!(unsafe { (carrier.frame(), carrier.thread()) }, (0x11, -1));
    }

    #[test]
    fn a_negative_count_asks_for_the_id() {
        for (argc, is_probe) in [(-1, true), (0, false), (3, false)] {
            let mut context = NativeContext {
                args: std::ptr::null_mut(),
                ret: std::ptr::null_mut(),
                argc,
                retc: 0,
            };
            let context = (&raw mut context).cast();
            // SAFETY: a context.
            let found = unsafe { Carrier::<FakeProcess>::is_id_probe(context) };
            assert_eq!(found, is_probe);
        }
    }
}
