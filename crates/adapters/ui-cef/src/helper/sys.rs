//! `libcef.dll`, loaded by its full path, and the few functions of it that are not reached through a
//! structure. Nothing is linked against CEF.

use std::ffi::{CStr, c_char, c_int, c_void};
use std::io;
use std::os::windows::ffi::OsStrExt as _;
use std::path::Path;

use cef_dll_sys::{
    CEF_API_VERSION_LAST, cef_app_t, cef_browser_settings_t, cef_client_t, cef_dictionary_value_t,
    cef_main_args_t, cef_process_message_t, cef_request_context_handler_t,
    cef_request_context_settings_t, cef_request_context_t, cef_settings_t, cef_string_t,
    cef_string_userfree_t, cef_task_t, cef_thread_id_t, cef_window_info_t,
};
use windows_sys::Win32::Foundation::HMODULE;
use windows_sys::Win32::System::LibraryLoader::{
    GetModuleHandleW, GetProcAddress, LOAD_WITH_ALTERED_SEARCH_PATH, LoadLibraryExW,
};

/// What `cef_api_hash` answers on Windows for the API version that the types are of
/// (`cef_api_versions.h` of CEF).
const API_HASH: &CStr = c"30117326d4dc19db39e31a890ef52c85b8680e76";

/// The exports of the library. It is never unloaded: CEF does not survive that.
#[derive(Clone, Copy)]
pub(crate) struct Api {
    pub execute_process:
        unsafe extern "C" fn(*const cef_main_args_t, *mut cef_app_t, *mut c_void) -> c_int,
    pub initialize: unsafe extern "C" fn(
        *const cef_main_args_t,
        *const cef_settings_t,
        *mut cef_app_t,
        *mut c_void,
    ) -> c_int,
    pub get_exit_code: unsafe extern "C" fn() -> c_int,
    pub create_browser: unsafe extern "C" fn(
        *const cef_window_info_t,
        *mut cef_client_t,
        *const cef_string_t,
        *const cef_browser_settings_t,
        *mut cef_dictionary_value_t,
        *mut cef_request_context_t,
    ) -> c_int,
    pub post_delayed_task: unsafe extern "C" fn(cef_thread_id_t, *mut cef_task_t, i64) -> c_int,
    pub free_string: unsafe extern "C" fn(cef_string_userfree_t),
    pub process_message: unsafe extern "C" fn(*const cef_string_t) -> *mut cef_process_message_t,
    pub create_context: unsafe extern "C" fn(
        *const cef_request_context_settings_t,
        *mut cef_request_context_handler_t,
    ) -> *mut cef_request_context_t,
}

impl Api {
    /// Loads the library at `path`, which has to be absolute, and checks that it has the API that
    /// this was built for. That call also tells the library which API its structures have to have.
    pub fn load(path: &Path) -> io::Result<Self> {
        if !path.is_absolute() {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let wide: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
        // SAFETY: `wide` ends in a zero and outlives the call. The path is absolute, so no other folder
        // is searched for the library, and with this flag its own folder is where its imports are.
        let module = unsafe { LoadLibraryExW(wide.as_ptr(), 0, LOAD_WITH_ALTERED_SEARCH_PATH) };
        if module == 0 {
            return Err(io::Error::last_os_error());
        }
        let missing = || io::Error::other("libcef.dll lacks a function");
        // SAFETY: CEF exports the name with this signature (`cef_api_hash.h`).
        let api_hash: unsafe extern "C" fn(c_int, c_int) -> *const c_char =
            unsafe { export(module, c"cef_api_hash") }.ok_or_else(missing)?;
        // SAFETY: the function takes two numbers. It answers a string of the library or null.
        let hash = unsafe { api_hash(CEF_API_VERSION_LAST, 0) };
        // SAFETY: what is not null is a string that ends in a zero and lives as long as the library.
        if hash.is_null() || unsafe { CStr::from_ptr(hash) } != API_HASH {
            return Err(io::Error::other("libcef.dll has another API"));
        }
        macro_rules! get {
            ($name:literal) => {
                // SAFETY: CEF exports the name with the signature of the field it goes to
                // (`cef_app_capi.h`, `cef_browser_capi.h`, `cef_task_capi.h`), and the hash was right.
                unsafe { export(module, $name) }.ok_or_else(missing)?
            };
        }
        Ok(Self {
            execute_process: get!(c"cef_execute_process"),
            initialize: get!(c"cef_initialize"),
            get_exit_code: get!(c"cef_get_exit_code"),
            create_browser: get!(c"cef_browser_host_create_browser"),
            post_delayed_task: get!(c"cef_post_delayed_task"),
            free_string: get!(c"cef_string_userfree_utf16_free"),
            create_context: get!(c"cef_request_context_create_context"),
            process_message: get!(c"cef_process_message_create"),
        })
    }
}

/// The export `name` of `module` as a function pointer.
///
/// # Safety
/// `F` is a function pointer with the signature of that export.
unsafe fn export<F: Copy>(module: HMODULE, name: &CStr) -> Option<F> {
    const { assert!(size_of::<F>() == size_of::<usize>()) };
    // SAFETY: the module is loaded and the name ends in a zero.
    let address = unsafe { GetProcAddress(module, name.as_ptr().cast()) }?;
    // SAFETY: both are pointers to code, and the caller says which signature is behind this one.
    Some(unsafe { std::mem::transmute_copy(&address) })
}

/// The arguments that CEF starts with: the program of this process.
pub(crate) fn main_args() -> cef_main_args_t {
    // SAFETY: null asks for the module of the program itself.
    let module = unsafe { GetModuleHandleW(std::ptr::null()) };
    cef_main_args_t {
        instance: cef_dll_sys::HINSTANCE(module as *mut _),
    }
}

/// A string for CEF to read. CEF copies what it keeps, so `text` only has to live for the call.
pub(crate) fn string(text: &mut [u16]) -> cef_string_t {
    cef_string_t {
        str_: text.as_mut_ptr(),
        length: text.len(),
        dtor: None,
    }
}
