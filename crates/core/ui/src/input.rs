//! What the player does with the keyboard and the mouse while a page has them (ui.md §7).

use serde::{Deserialize, Serialize};

use crate::backend::CssRect;

/// A place: in client pixels of the game window as the hook sees it, in CSS pixels of a page as the
/// backend gets it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Point {
    /// From the left edge.
    pub x: f32,
    /// From the top edge.
    pub y: f32,
}

impl Point {
    /// Creates a point.
    pub const fn new(x: f32, y: f32) -> Self {
        Self { x, y }
    }
}

/// A mouse button.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum MouseButton {
    /// The left button.
    Left,
    /// The right button.
    Right,
    /// The middle button.
    Middle,
    /// The back button.
    Back,
    /// The forward button.
    Forward,
}

/// One thing the player did.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum UiInput {
    /// A key went down or up.
    Key {
        /// The key code of the system.
        code: u16,
        /// Down, or up.
        down: bool,
    },
    /// A mouse button went down or up.
    Button {
        /// Which one.
        button: MouseButton,
        /// Down, or up.
        down: bool,
        /// Where the mouse is.
        at: Point,
    },
    /// The mouse moved.
    Move {
        /// Where it is now.
        at: Point,
    },
    /// The wheel turned.
    Wheel {
        /// By so many notches.
        delta: i32,
        /// Where the mouse is.
        at: Point,
    },
    /// Text that is being composed, as with an input method.
    Composition(String),
    /// Text that is complete.
    Commit(String),
}

impl UiInput {
    /// The same for the page at `page` on a screen with `scale` pixels per CSS pixel. `None` for what
    /// happened outside of it.
    pub(crate) fn on_page(mut self, scale: f32, page: CssRect) -> Option<Self> {
        if let Self::Button { at, .. } | Self::Move { at } | Self::Wheel { at, .. } = &mut self {
            *at = to_page(*at, scale, page)?;
        }
        Some(self)
    }
}

/// Client pixels of the window as CSS pixels of the page at `page`: divided by the scale, less where
/// the page is. `None` outside of the page.
fn to_page(at: Point, scale: f32, page: CssRect) -> Option<Point> {
    let (x, y) = (at.x / scale - page.x, at.y / scale - page.y);
    let inside = (0.0..page.width).contains(&x) && (0.0..page.height).contains(&y);
    inside.then_some(Point { x, y })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn window_pixels_become_css_pixels_of_the_page() {
        let full = CssRect::new(0.0, 0.0, 1920.0, 1080.0);
        let part = CssRect::new(100.0, 50.0, 400.0, 200.0);
        let cases = [
            (1.0, full, (10.0, 20.0), Some((10.0, 20.0))),
            (1.5, full, (300.0, 150.0), Some((200.0, 100.0))),
            (1.0, part, (110.0, 70.0), Some((10.0, 20.0))),
            (1.5, part, (300.0, 150.0), Some((100.0, 50.0))),
            (1.0, part, (99.0, 70.0), None),
            (1.0, part, (110.0, 250.0), None),
            (1.5, full, (2880.0, 0.0), None),
        ];
        for (scale, page, (x, y), expected) in cases {
            let at = Point::new(x, y);
            let expected = expected.map(|(x, y)| Point::new(x, y));
            let moved = UiInput::Move { at }.on_page(scale, page);
            assert_eq!(
                moved,
                expected.map(|at| UiInput::Move { at }),
                "{x} {y} at {scale}"
            );
        }
        let key = UiInput::Key {
            code: 65,
            down: true,
        };
        assert_eq!(key.clone().on_page(1.5, part), Some(key));
    }
}
