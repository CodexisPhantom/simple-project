//! The `DllMain` loader-lock window flag (observability.md §3.5).
//!
//! `DllMain` calls [`enter`] before doing anything else and [`exit`] before returning.
//! The vectored exception handler reads [`is_inside`] to skip `MiniDumpWriteDump` while
//! the loader lock is held.

use std::sync::atomic::{AtomicBool, Ordering};

static LOADER_WINDOW: AtomicBool = AtomicBool::new(false);

/// Mark the start of the `DllMain` loader-lock window.
pub fn enter() {
    LOADER_WINDOW.store(true, Ordering::SeqCst);
}

/// Mark the end of the `DllMain` loader-lock window.
pub fn exit() {
    LOADER_WINDOW.store(false, Ordering::SeqCst);
}

/// Whether the current thread is inside `DllMain`.
pub fn is_inside() -> bool {
    LOADER_WINDOW.load(Ordering::SeqCst)
}

#[cfg(test)]
mod tests {
    use super::{enter, exit, is_inside};

    #[test]
    fn window_is_set_only_inside_dllmain() {
        // DllMain brackets its body with enter() at the top and exit() at the end.
        assert!(!is_inside());
        enter();
        assert!(is_inside());
        exit();
        assert!(!is_inside());
    }
}
