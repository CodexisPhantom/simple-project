//! What the player did, as the events of a browser, without CEF's types. The game says which key or
//! button went down or up; a browser also wants to know what is held and how often it was clicked.

use std::collections::BTreeSet;

use sixm_ui::{MouseButton, Point, UiInput};

/// CEF's `cef_event_flags_t`.
pub const CAPS_LOCK: u32 = 1;
/// Shift is held.
pub const SHIFT: u32 = 2;
/// Control is held.
pub const CONTROL: u32 = 4;
/// Alt is held.
pub const ALT: u32 = 8;
/// The left button of the mouse is held.
pub const LEFT: u32 = 16;
/// The middle button of the mouse is held.
pub const MIDDLE: u32 = 32;
/// The right button of the mouse is held.
pub const RIGHT: u32 = 64;

/// The most time and way between two clicks of a double click, as Windows has them by default.
const DOUBLE_MS: i64 = 500;
const DOUBLE_PX: f32 = 4.0;
/// Caps Lock of the system's key codes.
const CAPS: u16 = 0x14;

/// An event of a browser. Places are in CSS pixels of the whole view.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Event {
    /// A key went down or up.
    Key {
        /// The key code of the system.
        code: u16,
        /// Down, or up.
        down: bool,
        /// What is held.
        modifiers: u32,
    },
    /// A button of the mouse went down or up.
    Click {
        /// From the left edge.
        x: i32,
        /// From the top edge.
        y: i32,
        /// Left, middle or right.
        button: MouseButton,
        /// Down, or up.
        down: bool,
        /// 1 for a click, 2 for a double click, 3 for more.
        count: i32,
        /// What is held.
        modifiers: u32,
    },
    /// The mouse moved.
    Move {
        /// From the left edge.
        x: i32,
        /// From the top edge.
        y: i32,
        /// What is held.
        modifiers: u32,
    },
    /// The wheel turned.
    Wheel {
        /// From the left edge.
        x: i32,
        /// From the top edge.
        y: i32,
        /// Notches, as the game counts them.
        delta: i32,
        /// What is held.
        modifiers: u32,
    },
}

/// What is held, and when which button was last clicked.
#[derive(Debug, Default)]
pub struct Translator {
    keys: BTreeSet<u16>,
    buttons: u32,
    // shortcut: a Caps Lock that was on before the page had the focus is not known.
    caps: bool,
    click: Option<(MouseButton, Point, i64, i32)>,
}

impl Translator {
    /// Nothing is held any more: the input goes somewhere else.
    pub fn reset(&mut self) {
        self.keys.clear();
        self.buttons = 0;
        self.click = None;
    }

    /// What is held.
    pub fn modifiers(&self) -> u32 {
        let held = |codes: [u16; 3]| codes.iter().any(|it| self.keys.contains(it));
        let mut modifiers = self.buttons;
        for (is, flag) in [
            (self.caps, CAPS_LOCK),
            (held([0x10, 0xA0, 0xA1]), SHIFT),
            (held([0x11, 0xA2, 0xA3]), CONTROL),
            (held([0x12, 0xA4, 0xA5]), ALT),
        ] {
            if is {
                modifiers |= flag;
            }
        }
        modifiers
    }

    /// The event for `input`, which is in CSS pixels of the page whose left top corner is at
    /// `origin`, at the time `now_ms`. `None` for what a browser has nothing for.
    pub fn take(&mut self, input: &UiInput, origin: Point, now_ms: i64) -> Option<Event> {
        let place = |at: Point| {
            let round = |it: f32| it.round() as i32;
            (round(origin.x + at.x), round(origin.y + at.y))
        };
        Some(match *input {
            UiInput::Key { code, down } => {
                if down {
                    if code == CAPS && !self.keys.contains(&code) {
                        self.caps = !self.caps;
                    }
                    self.keys.insert(code);
                } else {
                    self.keys.remove(&code);
                }
                let modifiers = self.modifiers();
                Event::Key {
                    code,
                    down,
                    modifiers,
                }
            }
            UiInput::Button { button, down, at } => {
                let flag = match button {
                    MouseButton::Left => LEFT,
                    MouseButton::Middle => MIDDLE,
                    MouseButton::Right => RIGHT,
                    // A browser takes them for its history, which a page has none of.
                    MouseButton::Back | MouseButton::Forward => return None,
                };
                let count = if down {
                    self.buttons |= flag;
                    self.count(button, at, now_ms)
                } else {
                    self.buttons &= !flag;
                    self.click.map_or(1, |(.., count)| count)
                };
                let (x, y) = place(at);
                let modifiers = self.modifiers();
                Event::Click {
                    x,
                    y,
                    button,
                    down,
                    count,
                    modifiers,
                }
            }
            UiInput::Move { at } => {
                let (x, y) = place(at);
                let modifiers = self.modifiers();
                Event::Move { x, y, modifiers }
            }
            UiInput::Wheel { delta, at } => {
                let (x, y) = place(at);
                let modifiers = self.modifiers();
                Event::Wheel {
                    x,
                    y,
                    delta,
                    modifiers,
                }
            }
            // Nothing of the game composes text yet.
            UiInput::Composition(_) | UiInput::Commit(_) => return None,
        })
    }

    fn count(&mut self, button: MouseButton, at: Point, now_ms: i64) -> i32 {
        let again = self.click.filter(|(last, place, when, _)| {
            *last == button
                && now_ms - when <= DOUBLE_MS
                && (at.x - place.x).abs() <= DOUBLE_PX
                && (at.y - place.y).abs() <= DOUBLE_PX
        });
        let count = again.map_or(1, |(.., count)| (count + 1).min(3));
        self.click = Some((button, at, now_ms, count));
        count
    }
}
