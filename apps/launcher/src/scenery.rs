//! The pictures behind the window, one after the other.
//!
//! The renderer scales a picture anew for every frame that touches it, and not smoothly. So each one is
//! scaled once, on a thread of its own, and the window only copies the result.

use std::cell::Cell;
use std::rc::Rc;
use std::sync::mpsc::{self, Sender};
use std::thread;
use std::time::Duration;

use image::imageops::FilterType;
use image::{ImageFormat, ImageResult};
use slint::{ComponentHandle, Image, Rgb8Pixel, SharedPixelBuffer, Timer, TimerMode, Weak};

use crate::ui::App;

const PICTURES: [&[u8]; 3] = [
    include_bytes!("../ui/art/place-1.webp"),
    include_bytes!("../ui/art/place-2.webp"),
    include_bytes!("../ui/art/place-3.webp"),
];

/// How long one picture stays.
const STAY: Duration = Duration::from_secs(25);
/// Longer than one picture takes to fade into the next (ui/scene.slint).
const FADED: Duration = Duration::from_millis(1500);

type Pixels = SharedPixelBuffer<Rgb8Pixel>;

/// What to scale, in pixels of the display.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Order {
    picture: usize,
    width: u32,
    height: u32,
}

impl Order {
    /// Covers the window. What does not fit is cut off evenly on both sides.
    fn paint(self) -> ImageResult<Pixels> {
        let whole = image::load_from_memory_with_format(PICTURES[self.picture], ImageFormat::WebP)?;
        let part = whole.resize_to_fill(self.width, self.height, FilterType::CatmullRom);
        let part = part.into_rgb8();
        Ok(Pixels::clone_from_slice(
            part.as_raw(),
            self.width,
            self.height,
        ))
    }
}

/// Puts a picture up. Another one fades in over the old one; the same one in another size just
/// replaces it.
fn hang(app: &App, picture: usize, pixels: Pixels, hung: &Cell<Option<usize>>) {
    let is_same = hung.replace(Some(picture)) == Some(picture);
    let is_front = app.get_is_front() == is_same;
    if is_front {
        app.set_front(Image::from_rgb8(pixels));
    } else {
        app.set_back(Image::from_rgb8(pixels));
    }
    app.set_is_front(is_front);
    if !is_same {
        let app = app.as_weak();
        // The old one is as large as the window, and nobody sees it any more.
        Timer::single_shot(FADED, move || {
            let Some(app) = app.upgrade().filter(|it| it.get_is_front() == is_front) else {
                return;
            };
            if is_front {
                app.set_back(Image::default());
            } else {
                app.set_front(Image::default());
            }
        });
    }
}

struct Show {
    app: Weak<App>,
    orders: Sender<Order>,
    turn: Cell<usize>,
    /// Moves on to the next picture.
    timer: Timer,
}

impl Show {
    fn order(&self) {
        let Some(app) = self.app.upgrade() else {
            return;
        };
        let size = app.window().size();
        // A window that is folded away has no size.
        if size.width > 0 && size.height > 0 {
            // Without the painter there is no picture, and still a launcher.
            let _ = self.orders.send(Order {
                picture: self.turn.get() % PICTURES.len(),
                width: size.width,
                height: size.height,
            });
        }
    }
}

/// Shows the pictures from now on, and scales them again when the window has another size.
pub fn follow(app: &App) {
    let show = Rc::new(Show {
        app: app.as_weak(),
        orders: painter(app.as_weak()),
        turn: Cell::default(),
        timer: Timer::default(),
    });
    let next = Rc::downgrade(&show);
    show.timer.start(TimerMode::Repeated, STAY, move || {
        let Some(show) = next.upgrade() else {
            return;
        };
        let is_seen = show.app.upgrade().is_some_and(|app| {
            // A game that starts needs the processor more.
            !app.get_is_travelling() && !app.window().is_minimized() && app.window().is_visible()
        });
        if is_seen {
            show.turn.set(show.turn.get() + 1);
            show.order();
        }
    });
    app.on_look_changed(move || show.order());
}

fn painter(app: Weak<App>) -> Sender<Order> {
    let (send, orders) = mpsc::channel::<Order>();
    thread::spawn(move || {
        let mut last = None;
        while let Ok(order) = orders.recv() {
            // While the user pulls at the window, only the newest size matters.
            let order = orders.try_iter().last().unwrap_or(order);
            if last.replace(order) == Some(order) {
                continue;
            }
            let pixels = match order.paint() {
                Ok(pixels) => pixels,
                Err(error) => {
                    tracing::warn!(%error, order.picture, "a picture of the launcher cannot be shown");
                    continue;
                }
            };
            thread_local!(static HUNG: Cell<Option<usize>> = const { Cell::new(None) });
            let hung = app.upgrade_in_event_loop(move |app| {
                HUNG.with(|it| hang(&app, order.picture, pixels, it));
            });
            if hung.is_err() {
                return;
            }
        }
    });
    send
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::screens::tests::open;

    fn paint(picture: usize, width: u32, height: u32) -> Pixels {
        let order = Order {
            picture,
            width,
            height,
        };
        order.paint().expect("a picture")
    }

    #[test]
    fn every_picture_covers_the_window() {
        for picture in 0..PICTURES.len() {
            // A wide window and a high one.
            for (width, height) in [(160, 60), (60, 160)] {
                let pixels = paint(picture, width, height);
                assert_eq!((pixels.width(), pixels.height()), (width, height));
                let is_blank = |it: &Rgb8Pixel| *it == Rgb8Pixel::default();
                assert!(!pixels.as_slice().iter().all(is_blank), "{picture}");
            }
        }
    }

    #[test]
    fn another_picture_fades_in_and_the_same_one_is_replaced() {
        let (app, _window) = open();
        app.set_front(Image::default());
        let hung = Cell::new(None);
        hang(&app, 0, paint(0, 60, 40), &hung);
        let is_front = app.get_is_front();
        hang(&app, 0, paint(0, 90, 60), &hung);
        assert_eq!(app.get_is_front(), is_front, "only another size");
        let (first, empty) = if is_front {
            (app.get_front(), app.get_back())
        } else {
            (app.get_back(), app.get_front())
        };
        assert_eq!((first.size().width, empty.size().width), (90, 0));
        hang(&app, 1, paint(1, 90, 60), &hung);
        assert_ne!(app.get_is_front(), is_front);
        let both = [app.get_front(), app.get_back()];
        assert!(both.iter().all(|it| it.size().width == 90), "one fades");
    }
}
