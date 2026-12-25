//! What reaches the game past the polls, held back while a page has the input (game-adapter.md §15):
//! raw input. A release always gets through, or a key or button would stay down in the game.
//!
//! While nothing is captured each detour reads one atomic and calls the original. No detour takes a
//! lock, allocates or logs.

use std::ffi::c_void;
use std::ptr::{addr_of, addr_of_mut};
use std::sync::atomic::{AtomicUsize, Ordering};

use windows_sys::Win32::Foundation::HMODULE;
use windows_sys::Win32::UI::Input::{
    HRAWINPUT, RAW_INPUT_DATA_COMMAND_FLAGS, RAWINPUT, RAWINPUTHEADER, RID_INPUT, RIM_TYPEKEYBOARD,
    RIM_TYPEMOUSE,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    RI_KEY_BREAK, RI_MOUSE_BUTTON_1_UP, RI_MOUSE_BUTTON_2_UP, RI_MOUSE_BUTTON_3_UP,
    RI_MOUSE_BUTTON_4_UP, RI_MOUSE_BUTTON_5_UP, WM_NULL,
};

use super::{captured, diag, install_user32_export};

/// `MOUSE_MOVE_ABSOLUTE`: the two numbers of a movement are a place, not a distance.
const MOUSE_MOVE_ABSOLUTE: u16 = 1;
const BUTTONS_UP: u32 = RI_MOUSE_BUTTON_1_UP
    | RI_MOUSE_BUTTON_2_UP
    | RI_MOUSE_BUTTON_3_UP
    | RI_MOUSE_BUTTON_4_UP
    | RI_MOUSE_BUTTON_5_UP;
/// A virtual key that no keyboard has.
const NO_KEY: u16 = 0xFF;

static DATA_TRAMPOLINE: AtomicUsize = AtomicUsize::new(0);
static BUFFER_TRAMPOLINE: AtomicUsize = AtomicUsize::new(0);

/// Takes out of a raw input record what the game must not see: movement, wheel and presses. Records
/// of other devices stay as they are.
///
/// # Safety
/// `record` points to a whole record of the kind its header names. It need not be aligned.
unsafe fn hold_raw(record: *mut RAWINPUT) {
    // SAFETY: the header is at the front of every record.
    let kind = unsafe { addr_of!((*record).header.dwType).read_unaligned() };
    if kind == RIM_TYPEMOUSE {
        // SAFETY: a mouse record holds a whole RAWMOUSE, and no reference to it is made.
        unsafe {
            let at = addr_of_mut!((*record).data.mouse);
            let mut mouse = at.read_unaligned();
            // Zero as a distance moves nothing. Zero as a place would move to the corner.
            mouse.usFlags &= !MOUSE_MOVE_ABSOLUTE;
            (mouse.lLastX, mouse.lLastY, mouse.ulRawButtons) = (0, 0, 0);
            mouse.Anonymous.Anonymous.usButtonFlags &= BUTTONS_UP as u16;
            mouse.Anonymous.Anonymous.usButtonData = 0;
            at.write_unaligned(mouse);
        }
    } else if kind == RIM_TYPEKEYBOARD {
        // SAFETY: a keyboard record holds a whole RAWKEYBOARD, and no reference to it is made.
        unsafe {
            let at = addr_of_mut!((*record).data.keyboard);
            let mut key = at.read_unaligned();
            if u32::from(key.Flags) & RI_KEY_BREAK == 0 {
                (key.MakeCode, key.VKey, key.Message) = (0, NO_KEY, WM_NULL);
                at.write_unaligned(key);
            }
        }
    }
}

/// [`hold_raw`] on the records of a `GetRawInputBuffer` read, which follow each other on borders of
/// eight bytes.
///
/// # Safety
/// `first` points to `count` whole records, as `GetRawInputBuffer` writes them.
unsafe fn hold_raw_buffer(first: *mut RAWINPUT, count: u32) {
    let mut at = first.cast::<u8>();
    for _ in 0..count {
        let record = at.cast::<RAWINPUT>();
        // SAFETY: the caller promises a whole record here.
        let size = unsafe {
            hold_raw(record);
            addr_of!((*record).header.dwSize).read_unaligned()
        } as usize;
        let step = (at as usize + size).next_multiple_of(8) - at as usize;
        at = at.wrapping_add(step);
    }
}

unsafe extern "system" fn hook_get_raw_input_data(
    input: HRAWINPUT,
    command: RAW_INPUT_DATA_COMMAND_FLAGS,
    data: *mut c_void,
    size: *mut u32,
    header_size: u32,
) -> u32 {
    diag::touch(diag::InputApi::GetRawInputData);
    let address = DATA_TRAMPOLINE.load(Ordering::Acquire);
    if address == 0 {
        return u32::MAX;
    }
    // SAFETY: the address is the trampoline for GetRawInputData's signature.
    let original: unsafe extern "system" fn(
        HRAWINPUT,
        RAW_INPUT_DATA_COMMAND_FLAGS,
        *mut c_void,
        *mut u32,
        u32,
    ) -> u32 = unsafe { std::mem::transmute(address) };
    // SAFETY: forwards the caller's arguments unchanged to the original function.
    let read = unsafe { original(input, command, data, size, header_size) };
    // Only a record that was read: size queries, the header alone and errors stay.
    if captured()
        && command == RID_INPUT
        && !data.is_null()
        && read != u32::MAX
        && read as usize >= size_of::<RAWINPUTHEADER>()
    {
        // SAFETY: the original wrote the whole record into `data`.
        unsafe { hold_raw(data.cast()) };
    }
    read
}

unsafe extern "system" fn hook_get_raw_input_buffer(
    data: *mut RAWINPUT,
    size: *mut u32,
    header_size: u32,
) -> u32 {
    diag::touch(diag::InputApi::GetRawInputBuffer);
    let address = BUFFER_TRAMPOLINE.load(Ordering::Acquire);
    if address == 0 {
        return u32::MAX;
    }
    // SAFETY: the address is the trampoline for GetRawInputBuffer's signature.
    let original: unsafe extern "system" fn(*mut RAWINPUT, *mut u32, u32) -> u32 =
        unsafe { std::mem::transmute(address) };
    // SAFETY: forwards the caller's arguments unchanged to the original function.
    let count = unsafe { original(data, size, header_size) };
    if captured() && !data.is_null() && count != u32::MAX {
        // SAFETY: the original wrote `count` records into `data`.
        unsafe { hold_raw_buffer(data, count) };
    }
    count
}

/// Puts the detours in. Whether all of them are.
pub(super) fn install(user32: HMODULE) -> bool {
    let data = install_user32_export(
        "GetRawInputData",
        user32,
        c"GetRawInputData",
        hook_get_raw_input_data as *const (),
        &DATA_TRAMPOLINE,
    );
    let buffer = install_user32_export(
        "GetRawInputBuffer",
        user32,
        c"GetRawInputBuffer",
        hook_get_raw_input_buffer as *const (),
        &BUFFER_TRAMPOLINE,
    );
    data && buffer
}

#[cfg(test)]
mod tests {
    use windows_sys::Win32::UI::Input::{
        GetRawInputBuffer, GetRawInputData, RAWKEYBOARD, RAWMOUSE, RIM_TYPEHID,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        RI_MOUSE_BUTTON_1_DOWN, RI_MOUSE_HWHEEL, RI_MOUSE_WHEEL,
    };

    use super::*;

    /// A record with room to spare, so that its kind decides what is read.
    fn record(kind: u32) -> RAWINPUT {
        // SAFETY: a RAWINPUT of zeros is a valid one.
        let mut record: RAWINPUT = unsafe { std::mem::zeroed() };
        record.header.dwType = kind;
        record.header.dwSize = size_of::<RAWINPUT>() as u32;
        record
    }

    fn mouse(flags: u16, buttons: u32, at: (i32, i32)) -> RAWINPUT {
        let mut record = record(RIM_TYPEMOUSE);
        // SAFETY: the mouse is the variant of this record.
        unsafe {
            record.data.mouse.usFlags = flags;
            record.data.mouse.ulRawButtons = 1;
            record.data.mouse.Anonymous.Anonymous.usButtonFlags = buttons as u16;
            record.data.mouse.Anonymous.Anonymous.usButtonData = 120;
            (record.data.mouse.lLastX, record.data.mouse.lLastY) = at;
        }
        record
    }

    fn mouse_of(record: &RAWINPUT) -> RAWMOUSE {
        // SAFETY: the mouse is the variant of this record.
        unsafe { record.data.mouse }
    }

    fn key(flags: u32) -> RAWINPUT {
        let mut record = record(RIM_TYPEKEYBOARD);
        // SAFETY: the keyboard is the variant of this record.
        unsafe {
            record.data.keyboard.Flags = flags as u16;
            record.data.keyboard.MakeCode = 30;
            record.data.keyboard.VKey = 0x41;
        }
        record
    }

    fn key_of(record: &RAWINPUT) -> RAWKEYBOARD {
        // SAFETY: the keyboard is the variant of this record.
        unsafe { record.data.keyboard }
    }

    fn held(mut record: RAWINPUT) -> RAWINPUT {
        // SAFETY: a whole record.
        unsafe { hold_raw(&mut record) };
        record
    }

    #[test]
    fn a_mouse_record_keeps_only_what_was_let_go() {
        let buttons =
            RI_MOUSE_BUTTON_1_DOWN | RI_MOUSE_BUTTON_2_UP | RI_MOUSE_WHEEL | RI_MOUSE_HWHEEL;
        for flags in [0, MOUSE_MOVE_ABSOLUTE] {
            let mouse = mouse_of(&held(mouse(flags, buttons, (-7, 9))));
            assert_eq!((mouse.lLastX, mouse.lLastY, mouse.ulRawButtons), (0, 0, 0));
            assert_eq!(mouse.usFlags, 0, "zero must not be read as a place");
            // SAFETY: the two words of the buttons.
            let buttons = unsafe { mouse.Anonymous.Anonymous };
            assert_eq!(u32::from(buttons.usButtonFlags), RI_MOUSE_BUTTON_2_UP);
            assert_eq!(buttons.usButtonData, 0);
        }
    }

    #[test]
    fn a_key_press_becomes_no_key_and_a_release_stays() {
        let pressed = key_of(&held(key(0)));
        assert_eq!((pressed.VKey, pressed.MakeCode), (NO_KEY, 0));
        let let_go = key_of(&held(key(RI_KEY_BREAK)));
        assert_eq!((let_go.VKey, let_go.MakeCode), (0x41, 30));
    }

    #[test]
    fn a_record_of_another_device_stays() {
        let mut other = mouse(0, RI_MOUSE_WHEEL, (3, 4));
        other.header.dwType = RIM_TYPEHID;
        let after = mouse_of(&held(other));
        assert_eq!((after.lLastX, after.lLastY), (3, 4));
    }

    #[test]
    fn every_record_of_a_buffer_is_held_on_its_border() {
        // The first record says it is shorter than the next border, so the second starts there.
        let mut space = [0u64; 32];
        let first = space.as_mut_ptr().cast::<RAWINPUT>();
        let mut short = mouse(0, 0, (1, 2));
        short.header.dwSize = size_of::<RAWINPUT>() as u32 - 3;
        let second_at = size_of::<RAWINPUT>().next_multiple_of(8);
        // SAFETY: the space holds both records.
        unsafe {
            first.write(short);
            let second = space
                .as_mut_ptr()
                .cast::<u8>()
                .add(second_at)
                .cast::<RAWINPUT>();
            second.write(mouse(0, 0, (5, 6)));
            hold_raw_buffer(first, 2);
            for record in [first.read(), second.read()] {
                let mouse = mouse_of(&record);
                assert_eq!((mouse.lLastX, mouse.lLastY), (0, 0));
            }
        }
    }

    #[test]
    fn a_read_that_fails_or_asks_for_a_size_stays_as_it_is() {
        use crate::input::{ReleaseTrigger, TEST_LOCK, capture, release, subscribe, user32_module};

        let _guard = TEST_LOCK
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let _ = release(ReleaseTrigger::UiClose);
        let _subscription = subscribe().expect("subscribe");
        assert!(install(user32_module()), "the detours");
        capture().expect("capture");

        let header = size_of::<RAWINPUTHEADER>() as u32;
        let mut record = mouse(0, 0, (3, 4));
        let mut size = size_of::<RAWINPUT>() as u32;
        // SAFETY: the buffer is as large as it is said to be; no raw input was ever registered, so
        // the handle is none and the queue is empty.
        unsafe {
            let data = std::ptr::from_mut(&mut record).cast();
            assert_eq!(
                GetRawInputData(0, RID_INPUT, data, &mut size, header),
                u32::MAX
            );
            let mut needed = 0;
            assert_eq!(
                GetRawInputBuffer(std::ptr::null_mut(), &mut needed, header),
                0
            );
        }
        assert_eq!(mouse_of(&record).lLastX, 3);
        release(ReleaseTrigger::UiClose).expect("release");
    }
}
