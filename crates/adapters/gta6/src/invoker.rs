//! The way into the code of the game: one call of one native (game-adapter.md §9).
//!
//! A wrong call is a crash of the game that nobody can catch (ADR-0020), so what can be known to be
//! wrong is refused before it.

mod calls;

pub use calls::{SlotValues, When};

use crate::build_data::InvokerData;
use crate::cell::{Cell, MAX_CELLS};
use crate::error::{Error, Result};
use crate::natives::{Handler, Native, Natives};
use crate::raw::Process;

/// What a native is called with.
#[repr(C)]
#[derive(Debug)]
pub struct NativeContext {
    /// Its argument cells.
    pub args: *mut Cell,
    /// Room for its return cells.
    pub ret: *mut Cell,
    /// Number of argument cells. A negative one asks the native for its id.
    pub argc: i32,
    /// Number of return cells, as far as anyone knows.
    pub retc: i32,
}

/// Calls the natives of the running game, on its script thread and nowhere else.
#[derive(Debug)]
pub struct Invoker<P> {
    process: P,
    natives: Natives,
    retc: i32,
    args: [Cell; MAX_CELLS],
    ret: [Cell; MAX_CELLS],
    /// The thread the tick runs on, while it runs.
    script_thread: Option<u32>,
}

impl<P: Process> Invoker<P> {
    /// An invoker that refuses every call until [`Self::enter`].
    pub fn new(process: P, natives: Natives, data: &InvokerData) -> Self {
        Self {
            process,
            natives,
            retc: data.retc,
            args: [0; MAX_CELLS],
            ret: [0; MAX_CELLS],
            script_thread: None,
        }
    }

    /// The tick begins on this thread. Calls are possible until [`Self::leave`].
    ///
    /// # Safety
    /// Only from the detour of the carrier, on the elected script thread.
    pub unsafe fn enter(&mut self) {
        self.script_thread = Some(self.process.thread());
    }

    /// The tick ends.
    pub fn leave(&mut self) {
        self.script_thread = None;
    }

    /// The process the game runs in.
    pub fn process(&self) -> &P {
        &self.process
    }

    /// The natives of this build.
    pub fn natives(&self) -> &Natives {
        &self.natives
    }

    #[cfg(test)]
    pub(crate) fn process_mut(&mut self) -> &mut P {
        &mut self.process
    }

    #[cfg(test)]
    pub(crate) fn into_parts(self) -> (P, Natives) {
        (self.process, self.natives)
    }

    /// Calls `native` and returns the cells it returns.
    ///
    /// # Safety
    /// The cells must be what the native takes. Their number is checked, their meaning cannot be.
    pub unsafe fn call(&mut self, native: Native, args: &[Cell]) -> Result<&[Cell]> {
        self.check_thread()?;
        let handler = self.natives.get(native)?;
        // SAFETY: the caller vouches for the arguments, and the handler is the one of this native.
        unsafe { self.call_handler(native.name(), handler, args) }
    }

    /// Calls the native behind `handler`, called `name` in the build data or by its purpose.
    ///
    /// # Safety
    /// As for [`Self::call`], and `handler` must come from [`Natives`].
    pub unsafe fn call_handler(
        &mut self,
        name: &'static str,
        handler: Handler,
        args: &[Cell],
    ) -> Result<&[Cell]> {
        self.check_thread()?;
        if args.len() != handler.args_cells || args.len() > MAX_CELLS {
            return Err(Error::ArgCells {
                native: name,
                expected: handler.args_cells,
                found: args.len(),
            });
        }
        // Copied, because a native may write to its arguments.
        self.args[..args.len()].copy_from_slice(args);
        self.ret.fill(0);
        let mut context = NativeContext {
            args: self.args.as_mut_ptr(),
            ret: self.ret.as_mut_ptr(),
            argc: args.len() as i32,
            retc: self.retc,
        };
        // SAFETY: the code of a native, on the script thread, with as many cells as it takes and more
        // room than it returns.
        unsafe { self.process.call_native(handler.address, &mut context) };
        Ok(&self.ret[..handler.returns_cells])
    }

    fn check_thread(&self) -> Result<()> {
        if self.script_thread != Some(self.process.thread()) {
            return Err(Error::NotOnScriptThread);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::mem::{offset_of, size_of};
    use std::sync::Arc;
    use std::sync::atomic::{AtomicU32, Ordering};

    use super::*;
    use crate::test_support::{game, native_address};

    #[test]
    fn the_context_is_the_one_the_game_reads() {
        assert_eq!(size_of::<NativeContext>(), 24);
        assert_eq!(offset_of!(NativeContext, ret), 8);
        assert_eq!(offset_of!(NativeContext, argc), 16);
        assert_eq!(offset_of!(NativeContext, retc), 20);
    }

    #[test]
    fn arg_cells_mismatch_returns_arg_cells() {
        let mut invoker = game(&[("GET_ENTITY_HEADING", |_, _| panic!("never entered"))]);
        for args in [&[][..], &[1], &[1, 2, 3]] {
            // SAFETY: a native of the test.
            let error = unsafe { invoker.call(Native::GetEntityHeading, args) };
            assert!(
                matches!(
                    error,
                    Err(Error::ArgCells { native: "GET_ENTITY_HEADING", expected: 2, found })
                        if found == args.len()
                ),
                "{error:?}"
            );
        }
    }

    #[test]
    fn call_outside_elected_tick_returns_not_on_script_thread() {
        let mut invoker = game(&[("PLAYER_PED_ID", |_, ret| ret[0] = 7)]);
        assert!(invoker.player_ped().expect("in the tick").is_some());
        invoker.process.thread = 2;
        let error = invoker.player_ped().expect_err("another thread");
        assert!(matches!(error, Error::NotOnScriptThread), "{error}");
        invoker.process.thread = 1;
        invoker.leave();
        let error = invoker.player_ped().expect_err("after the tick");
        assert!(matches!(error, Error::NotOnScriptThread), "{error}");
    }

    #[test]
    fn missing_native_returns_not_in_build_without_id() {
        let mut invoker = game(&[("PLAYER_PED_ID", |_, _| {})]);
        let ped = sixm_game_api::EntityHandle { a: 1, b: 2 };
        let error = invoker.speed(ped).expect_err("not in this image");
        assert_eq!(error.to_string(), "not in this build: GET_ENTITY_SPEED");
    }

    #[test]
    fn return_buffer_is_zeroed_per_call() {
        let calls = Arc::new(AtomicU32::new(0));
        let mut invoker = game(&[("GET_ENTITY_COORDS", |_, _| {})]);
        let seen = Arc::clone(&calls);
        let coords = native_address("GET_ENTITY_COORDS");
        invoker.process.natives.insert(
            coords,
            Box::new(move |context, _, ret| {
                assert_eq!((context.retc, &ret[..]), (4, &[0; MAX_CELLS][..]));
                seen.fetch_add(1, Ordering::Relaxed);
                ret.fill(u64::MAX);
            }),
        );
        for _ in 0..2 {
            // SAFETY: a native of the test.
            let ret = unsafe { invoker.call(Native::GetEntityCoords, &[1, 2, 0]) };
            assert_eq!(ret.expect("it runs"), [u64::MAX; 2]);
        }
        assert_eq!(calls.load(Ordering::Relaxed), 2);
    }

    #[test]
    fn retc_variants_0_1_and_2_cells() {
        let mut invoker = game(&[
            ("SET_ENTITY_HEADING", |_, ret| ret.fill(9)),
            ("DOES_ENTITY_EXIST", |_, ret| ret.fill(9)),
            ("PLAYER_PED_ID", |_, ret| ret.fill(9)),
        ]);
        for (native, args, cells) in [
            (Native::SetEntityHeading, &[1, 2, 3][..], 0),
            (Native::DoesEntityExist, &[1, 2], 1),
            (Native::PlayerPedId, &[], 2),
        ] {
            // SAFETY: natives of the test.
            let ret = unsafe { invoker.call(native, args) }.expect("it runs");
            assert_eq!(ret, vec![9; cells], "{}", native.name());
        }
    }

    #[test]
    fn arg_cell_cap_is_32_and_exceeding_it_is_an_error() {
        let mut invoker = game(&[]);
        let address = 0x10;
        let native = |_: &NativeContext, args: &mut [Cell], _: &mut [Cell]| {
            assert_eq!(args.len(), MAX_CELLS);
        };
        invoker.process.natives.insert(address, Box::new(native));
        for cells in [MAX_CELLS, MAX_CELLS + 1] {
            let handler = Handler {
                address,
                args_cells: cells,
                returns_cells: 0,
            };
            // SAFETY: a native of the test.
            let result = unsafe { invoker.call_handler("LONG", handler, &vec![0; cells]) };
            assert_eq!(result.is_ok(), cells == MAX_CELLS, "{result:?}");
        }
    }

    /// SixM calls the native that carries its own tick. That call may not start another tick.
    #[test]
    fn a_call_of_the_carrier_does_not_enter_its_detour() {
        let mut invoker = game(&[("PLAYER_PED_ID", |_, _| panic!("the detour"))]);
        let trampoline = 0x20;
        let native = |_: &NativeContext, _: &mut [Cell], ret: &mut [Cell]| ret[0] = 5;
        invoker.process.natives.insert(trampoline, Box::new(native));
        invoker.natives.skip_detour(trampoline);
        let ped = invoker.player_ped().expect("it runs").expect("a ped");
        assert_eq!(ped.a, 5);
        assert_eq!(invoker.natives.carrier.address, trampoline);
    }
}
