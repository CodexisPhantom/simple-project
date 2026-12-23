//! The one way SixM hooks a function (ADR-0023). One detour per function: a second one on the same
//! function would call the first as its original, and taking the first away would break both.
//!
//! A detour is never freed, not even after [`remove`]. Another thread may still be in its trampoline,
//! or may have kept the address.

use std::collections::BTreeMap;
use std::collections::btree_map::Entry;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, PoisonError};

use crate::error::{Error, Result};

/// The installed ones, by the address of their function.
static INSTALLED: Mutex<BTreeMap<usize, &'static Detour>> = Mutex::new(BTreeMap::new());

/// A function whose calls go somewhere else.
pub struct Detour {
    target: usize,
    raw: retour::RawDetour,
}

impl Detour {
    /// Address that behaves as the function did before.
    pub fn original(&self) -> usize {
        self.raw.trampoline() as *const () as usize
    }
}

/// Sends the calls of `target` to `hook`. `original` has [`Detour::original`] before the first of
/// them arrives there, and zero when this fails.
///
/// # Safety
/// `target` must be the code of a function, and `hook` must have its signature and calling
/// convention.
pub unsafe fn install(
    target: *const (),
    hook: *const (),
    original: &AtomicUsize,
) -> Result<&'static Detour> {
    let mut installed = INSTALLED.lock().unwrap_or_else(PoisonError::into_inner);
    let Entry::Vacant(place) = installed.entry(target as usize) else {
        return Err(Error::AlreadyDetoured);
    };
    // SAFETY: the caller vouches for both functions.
    let raw = unsafe { retour::RawDetour::new(target, hook) }?;
    let target = target as usize;
    let detour: &'static Detour = Box::leak(Box::new(Detour { target, raw }));
    original.store(detour.original(), Ordering::Release);
    // SAFETY: the caller vouches for both functions, and the trampoline stays forever.
    if let Err(error) = unsafe { detour.raw.enable() } {
        original.store(0, Ordering::Release);
        return Err(error.into());
    }
    place.insert(detour);
    Ok(detour)
}

/// Lets `target` be itself again. The trampoline still works.
///
/// # Safety
/// No thread may be about to execute the first bytes of the function while they change.
pub unsafe fn remove(detour: &'static Detour) -> Result<()> {
    let mut installed = INSTALLED.lock().unwrap_or_else(PoisonError::into_inner);
    let is_installed = installed.get(&detour.target);
    if !is_installed.is_some_and(|it| std::ptr::eq(*it, detour)) {
        return Err(Error::NotDetoured);
    }
    // SAFETY: the caller vouches for the threads.
    unsafe { detour.raw.disable() }?;
    installed.remove(&detour.target);
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::hint::black_box;
    use std::mem::transmute;

    use super::*;

    type Function = extern "C" fn(i32, i64) -> i64;

    /// A function, its hook that adds 1,000, and where the hook finds the original. Every test needs
    /// its own: they run side by side.
    macro_rules! hooked {
        ($target:ident, $factor:literal) => {
            static ORIGINAL: AtomicUsize = AtomicUsize::new(0);

            #[inline(never)]
            extern "C" fn $target(a: i32, b: i64) -> i64 {
                black_box(i64::from(a)) * $factor - black_box(b)
            }

            extern "C" fn hook(a: i32, b: i64) -> i64 {
                call(ORIGINAL.load(Ordering::Acquire), a, b) + 1_000
            }

            fn install_it() -> Result<&'static Detour> {
                // SAFETY: two functions of this test with the same signature.
                unsafe { install($target as *const (), hook as *const (), &ORIGINAL) }
            }
        };
    }

    fn call(address: usize, a: i32, b: i64) -> i64 {
        // SAFETY: the tests only pass trampolines of functions with this signature.
        let function: Function = unsafe { transmute(address) };
        function(a, b)
    }

    /// The compiler may not see that the function is the one it knows.
    fn through(target: Function, a: i32, b: i64) -> i64 {
        black_box(target)(a, b)
    }

    #[test]
    fn install_and_remove_roundtrip() {
        hooked!(target, 3);
        assert_eq!(through(target, 5, 1), 14);
        let detour = install_it().expect("a function");
        assert_eq!(through(target, 5, 1), 1_014);
        // SAFETY: only this thread calls it.
        unsafe { remove(detour) }.expect("installed");
        assert_eq!(through(target, 5, 1), 14);
    }

    #[test]
    fn original_passes_through_unchanged() {
        hooked!(target, 5);
        let detour = install_it().expect("a function");
        for (a, b, result) in [
            (0, 0, 0),
            (-1, i64::MAX - 5, -i64::MAX),
            (i32::MIN, 7, -10_737_418_247),
        ] {
            assert_eq!(call(detour.original(), a, b), result);
        }
    }

    #[test]
    fn second_install_of_the_same_target_is_an_error() {
        hooked!(target, 7);
        let detour = install_it().expect("a function");
        let error = install_it().err().expect("it has one");
        assert!(matches!(error, Error::AlreadyDetoured), "{error}");
        assert_eq!(through(target, 1, 0), 1_007, "the first still works");
        // SAFETY: only this thread calls it.
        unsafe { remove(detour) }.expect("installed");
        install_it().expect("free again");
        assert_eq!(through(target, 1, 0), 1_007);
    }

    #[test]
    fn remove_of_an_uninstalled_detour_is_an_error() {
        hooked!(target, 11);
        let detour = install_it().expect("a function");
        // SAFETY: only this thread calls it.
        unsafe { remove(detour) }.expect("installed");
        let _second = install_it().expect("free again");
        // SAFETY: only this thread calls it.
        let error = unsafe { remove(detour) }.expect_err("another is there now");
        assert!(matches!(error, Error::NotDetoured), "{error}");
        assert_eq!(through(target, 1, 0), 1_011);
    }

    #[test]
    fn trampoline_outlives_the_hook() {
        hooked!(target, 13);
        let detour = install_it().expect("a function");
        let original = detour.original();
        // SAFETY: only this thread calls it.
        unsafe { remove(detour) }.expect("installed");
        assert_eq!(call(original, 2, 1), 25);
    }
}
