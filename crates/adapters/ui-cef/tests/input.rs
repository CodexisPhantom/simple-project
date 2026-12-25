//! What the player did, as a browser wants it.

use sixm_ui::{MouseButton, Point, UiInput};
use sixm_ui_cef::input::{ALT, CAPS_LOCK, CONTROL, Event, LEFT, SHIFT, Translator};

const ORIGIN: Point = Point { x: 100.0, y: 50.0 };

fn key(translator: &mut Translator, code: u16, down: bool) -> u32 {
    let event = translator.take(&UiInput::Key { code, down }, ORIGIN, 0);
    let Some(Event::Key { modifiers, .. }) = event else {
        panic!("{event:?}");
    };
    modifiers
}

fn click(translator: &mut Translator, x: f32, down: bool, now: i64) -> (i32, i32, i32, u32) {
    let input = UiInput::Button {
        button: MouseButton::Left,
        down,
        at: Point::new(x, 20.0),
    };
    let event = translator.take(&input, ORIGIN, now);
    let Some(Event::Click {
        x,
        y,
        count,
        modifiers,
        ..
    }) = event
    else {
        panic!("{event:?}");
    };
    (x, y, count, modifiers)
}

#[test]
fn what_is_held_goes_with_each_event() {
    let mut it = Translator::default();
    assert_eq!(key(&mut it, 0xA0, true), SHIFT);
    assert_eq!(key(&mut it, 0xA3, true), SHIFT | CONTROL);
    assert_eq!(key(&mut it, 0x12, true), SHIFT | CONTROL | ALT);
    assert_eq!(key(&mut it, 0xA0, false), CONTROL | ALT);
    // Held down, it repeats and stays on once.
    assert_eq!(key(&mut it, 0x14, true), CONTROL | ALT | CAPS_LOCK);
    assert_eq!(key(&mut it, 0x14, true), CONTROL | ALT | CAPS_LOCK);
    assert_eq!(key(&mut it, 0x14, false), CONTROL | ALT | CAPS_LOCK);
    it.reset();
    assert_eq!(it.modifiers(), CAPS_LOCK);
    assert_eq!(key(&mut it, 0x14, true), 0);
}

#[test]
fn places_are_of_the_view_and_clicks_are_counted() {
    let mut it = Translator::default();
    assert_eq!(click(&mut it, 10.0, true, 1_000), (110, 70, 1, LEFT));
    assert_eq!(click(&mut it, 10.0, false, 1_100), (110, 70, 1, 0));
    assert_eq!(click(&mut it, 12.0, true, 1_400).2, 2);
    assert_eq!(click(&mut it, 12.0, false, 1_450).2, 2);
    assert_eq!(click(&mut it, 12.0, true, 1_500).2, 3);
    assert_eq!(click(&mut it, 12.0, true, 1_600).2, 3);
    // Too late, and too far.
    assert_eq!(click(&mut it, 12.0, true, 2_200).2, 1);
    assert_eq!(click(&mut it, 30.0, true, 2_300).2, 1);
    let back = UiInput::Button {
        button: MouseButton::Back,
        down: true,
        at: Point::new(0.0, 0.0),
    };
    assert_eq!(it.take(&back, ORIGIN, 0), None);
    assert_eq!(it.take(&UiInput::Composition("a".into()), ORIGIN, 0), None);
}
