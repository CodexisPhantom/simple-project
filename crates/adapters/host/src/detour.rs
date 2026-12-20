//! One `retour::RawDetour` on a harmless imported function plus a counter
//! (ADR-0023, R10, M1 spike 1).
//!
//! The probe hooks kernel32's `GetCurrentProcessId`, increments a counter and calls the
//! original through the `retour` trampoline. The `RawDetour` is leaked so the trampoline
//! and hook stay valid for the process lifetime, matching the `OnceLock` ownership rule
//! in ADR-0023 for the production detour module.

use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};

use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
use windows_sys::Win32::System::Threading::GetCurrentProcessId;

use crate::error::{Error, Result};
use crate::ffi;

static PROBE_CALLS: AtomicU64 = AtomicU64::new(0);
static PROBE_TRAMPOLINE: AtomicUsize = AtomicUsize::new(0);
static PROBE_INSTALLED: AtomicBool = AtomicBool::new(false);

/// One `retour::RawDetour` kept for the process lifetime (ADR-0023).
///
/// The owner stores [`Detour::trampoline`] before calling [`Detour::enable`], then leaks the
/// `Detour` so the trampoline and patch stay valid until the process exits.
pub struct Detour {
    raw: retour::RawDetour,
}

impl Detour {
    /// Create a disabled detour from `target` to `hook`.
    ///
    /// # Safety
    /// `target` must be the address of a function that can be patched and `hook` must use the
    /// exact same calling convention and signature as `target`.
    pub unsafe fn new(target: *const (), hook: *const ()) -> Result<Self> {
        // SAFETY: the caller guarantees the target is patchable and the signatures match.
        let raw = unsafe { retour::RawDetour::new(target, hook) }?;
        Ok(Self { raw })
    }

    /// The address of the trampoline that calls the original `target` function.
    pub fn trampoline(&self) -> *const () {
        self.raw.trampoline() as *const ()
    }

    /// Enable the detour.
    ///
    /// # Safety
    /// The `Detour` must stay alive, the target and hook signatures must match every live
    /// caller, and the trampoline must be published before this call.
    pub unsafe fn enable(&self) -> Result<()> {
        // SAFETY: the caller keeps this detour alive and vouches for the hooked signature.
        unsafe { self.raw.enable() }?;
        Ok(())
    }

    /// Disable the detour.
    ///
    /// # Safety
    /// No thread may be executing the hook or trampoline while the patch is removed.
    pub unsafe fn disable(&self) -> Result<()> {
        // SAFETY: the caller guarantees no thread is inside the hook or trampoline.
        unsafe { self.raw.disable() }?;
        Ok(())
    }
}

/// Number of times the probe hook has fired.
pub fn probe_calls() -> u64 {
    PROBE_CALLS.load(Ordering::Relaxed)
}

/// Call the hooked imported function directly.
pub fn call_target() -> u32 {
    // SAFETY: GetCurrentProcessId has no preconditions; the probe hook passes through to
    // the original function through the retour trampoline.
    unsafe { GetCurrentProcessId() }
}

unsafe extern "system" fn hook() -> u32 {
    PROBE_CALLS.fetch_add(1, Ordering::Relaxed);
    let trampoline = PROBE_TRAMPOLINE.load(Ordering::Acquire);
    if trampoline == 0 {
        return 0;
    }
    // SAFETY: the address is the trampoline returned by RawDetour for the
    // GetCurrentProcessId signature (no arguments, u32 return).
    let original: unsafe extern "system" fn() -> u32 =
        unsafe { std::mem::transmute::<usize, unsafe extern "system" fn() -> u32>(trampoline) };
    // SAFETY: the trampoline executes the original kernel32 function and returns its value.
    unsafe { original() }
}

fn target_address() -> Result<*const ()> {
    let module_name = ffi::wide("kernel32.dll");
    // SAFETY: module_name is a valid NUL-terminated UTF-16 string.
    let module = unsafe { GetModuleHandleW(module_name.as_ptr()) };
    if module == 0 {
        return Err(Error::Unavailable("kernel32.dll is not loaded"));
    }
    // SAFETY: module is a live module handle and the export name is NUL-terminated.
    let function = unsafe { GetProcAddress(module, c"GetCurrentProcessId".as_ptr() as *const u8) };
    let Some(function) = function else {
        return Err(Error::Unavailable("GetCurrentProcessId export not found"));
    };
    Ok(function as *const ())
}

/// Install the probe detour. A second call returns [`Error::Unavailable`] rather than
/// watching the first detour's state.
pub fn install_probe() -> Result<()> {
    if PROBE_INSTALLED.swap(true, Ordering::SeqCst) {
        return Err(Error::Unavailable("detour probe already installed"));
    }
    let result = (|| -> Result<()> {
        let target = target_address()?;
        // SAFETY: target is the address of kernel32!GetCurrentProcessId and the hook has the
        // same calling convention and signature; RawDetour validates the prologue and allocates
        // a trampoline before patching.
        let detour = unsafe { retour::RawDetour::new(target, hook as *const ()) }?;
        // Publish the trampoline before enabling the hook so no caller can observe a null one.
        PROBE_TRAMPOLINE.store(detour.trampoline() as *const () as usize, Ordering::Release);
        // SAFETY: the detour was constructed for this target and is enabled once here.
        unsafe { detour.enable() }?;
        // The spike keeps the detour for the process lifetime; leaking it mirrors the
        // OnceLock trampoline storage the production module will use.
        Box::leak(Box::new(detour));
        Ok(())
    })();
    if result.is_err() {
        PROBE_TRAMPOLINE.store(0, Ordering::Release);
        PROBE_INSTALLED.store(false, Ordering::SeqCst);
    }
    result
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};

    use super::Detour;

    static TEST_CALLS: AtomicU64 = AtomicU64::new(0);
    static TEST_TRAMPOLINE: AtomicUsize = AtomicUsize::new(0);

    #[inline(never)]
    extern "C" fn stub(value: i32) -> i32 {
        let value = std::hint::black_box(value);
        value.wrapping_mul(3).wrapping_add(1)
    }

    unsafe extern "C" fn hook(value: i32) -> i32 {
        TEST_CALLS.fetch_add(1, Ordering::Relaxed);
        let trampoline = TEST_TRAMPOLINE.load(Ordering::Acquire);
        // SAFETY: TEST_TRAMPOLINE holds the RawDetour trampoline for `stub`, stored before enable.
        let original: unsafe extern "C" fn(i32) -> i32 =
            unsafe { std::mem::transmute::<usize, unsafe extern "C" fn(i32) -> i32>(trampoline) };
        // SAFETY: the trampoline invokes the original stub with the same signature.
        unsafe { original(value) }
    }

    #[test]
    fn raw_detour_calls_through_trampoline() {
        // SAFETY: `stub` is a real function with the matching hook signature; RawDetour
        // validates the prologue and allocates its trampoline.
        let detour = unsafe { retour::RawDetour::new(stub as *const (), hook as *const ()) }
            .expect("RawDetour::new");
        TEST_TRAMPOLINE.store(detour.trampoline() as *const () as usize, Ordering::Release);
        // SAFETY: the detour was constructed for `stub` and is enabled once for this test.
        unsafe { detour.enable() }.expect("enable RawDetour");

        let before = TEST_CALLS.load(Ordering::Relaxed);
        assert_eq!(
            stub(5),
            16,
            "the detour hook should forward to the original"
        );
        assert!(
            TEST_CALLS.load(Ordering::Relaxed) > before,
            "hook did not fire"
        );

        let trampoline = TEST_TRAMPOLINE.load(Ordering::Acquire);
        // SAFETY: trampoline is the address returned by RawDetour for `stub`'s signature.
        let original: unsafe extern "C" fn(i32) -> i32 =
            unsafe { std::mem::transmute::<usize, unsafe extern "C" fn(i32) -> i32>(trampoline) };
        // SAFETY: the trampoline executes the original stub and returns its value.
        assert_eq!(unsafe { original(5) }, 16);

        // SAFETY: the detour is enabled and owned by this test.
        unsafe { detour.disable() }.expect("disable RawDetour");
    }

    static WRAPPER_CALLS: AtomicU64 = AtomicU64::new(0);
    static WRAPPER_TRAMPOLINE: AtomicUsize = AtomicUsize::new(0);

    #[inline(never)]
    extern "C" fn wrapper_stub(value: i32) -> i32 {
        let value = std::hint::black_box(value);
        value.wrapping_mul(5).wrapping_sub(2)
    }

    unsafe extern "C" fn wrapper_hook(value: i32) -> i32 {
        WRAPPER_CALLS.fetch_add(1, Ordering::Relaxed);
        let trampoline = WRAPPER_TRAMPOLINE.load(Ordering::Acquire);
        // SAFETY: WRAPPER_TRAMPOLINE holds the Detour trampoline for `wrapper_stub`, stored
        // before enable.
        let original: unsafe extern "C" fn(i32) -> i32 =
            unsafe { std::mem::transmute::<usize, unsafe extern "C" fn(i32) -> i32>(trampoline) };
        // SAFETY: the trampoline invokes the original stub with the same signature.
        unsafe { original(value) }
    }

    #[test]
    fn detour_wrapper_calls_through_trampoline_and_disables() {
        // SAFETY: `wrapper_stub` is a real function with the matching hook signature; Detour
        // validates the prologue and allocates its trampoline.
        let detour = unsafe { Detour::new(wrapper_stub as *const (), wrapper_hook as *const ()) }
            .expect("Detour::new");
        WRAPPER_TRAMPOLINE.store(detour.trampoline() as usize, Ordering::Release);
        // SAFETY: the detour was constructed for `wrapper_stub` and is enabled once for this test.
        unsafe { detour.enable() }.expect("enable Detour");

        let before = WRAPPER_CALLS.load(Ordering::Relaxed);
        assert_eq!(wrapper_stub(4), 18);
        assert!(
            WRAPPER_CALLS.load(Ordering::Relaxed) > before,
            "hook did not fire"
        );

        let trampoline = detour.trampoline() as usize;
        // SAFETY: trampoline is the address returned by Detour for `wrapper_stub`'s signature.
        let original: unsafe extern "C" fn(i32) -> i32 =
            unsafe { std::mem::transmute::<usize, unsafe extern "C" fn(i32) -> i32>(trampoline) };
        // SAFETY: the trampoline executes the original stub and returns its value.
        assert_eq!(unsafe { original(4) }, 18);

        // SAFETY: the detour is enabled and owned by this test.
        unsafe { detour.disable() }.expect("disable Detour");
        let after_disable = WRAPPER_CALLS.load(Ordering::Relaxed);
        assert_eq!(wrapper_stub(4), 18);
        assert_eq!(
            WRAPPER_CALLS.load(Ordering::Relaxed),
            after_disable,
            "disabled detour must bypass the hook"
        );
    }
}
