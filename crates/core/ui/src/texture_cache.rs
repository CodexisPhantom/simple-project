//! Which pictures of pages are open on the device that draws them (ui.md §4): two of a page, the
//! newest and the one before it, because their maker writes them in turn, and eight in all. What
//! leaves is dropped once the GPU is done with it. Nothing here waits for anything.

use std::ops::Range;

use crate::config::MAX_PAGES;
use crate::frame::TextureToken;
use crate::page::PageId;

/// Pictures of one page that are open at once.
pub const PICTURES_PER_PAGE: usize = 2;
/// Pictures of all pages that are open at once.
pub const MAX_PICTURES: usize = PICTURES_PER_PAGE * MAX_PAGES as usize;

/// What the cache did since it was made.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CacheCounts {
    /// Pictures opened.
    pub opens: u64,
    /// Pictures found open.
    pub hits: u64,
    /// Pictures that made room for others.
    pub evictions: u64,
    /// Pictures that could not be opened, or did not pass their checks.
    pub refusals: u64,
}

struct Held<T> {
    page: PageId,
    token: TextureToken,
    /// The last value that a list which drew it signals.
    fence: u64,
    /// When it was drawn last, in draws of the cache.
    used: u64,
    /// Its place in the descriptor heap and what is open. `None` was refused.
    opened: Option<(u32, T)>,
}

/// The open pictures, each a `T` with a view in one of the slots the cache was given.
pub struct TextureCache<T> {
    held: Vec<Held<T>>,
    /// Out of the cache, and maybe still read by the GPU.
    leaving: Vec<Held<T>>,
    free: Vec<u32>,
    draws: u64,
    counts: CacheCounts,
}

impl<T> TextureCache<T> {
    /// A cache that keeps its views in `slots`. It needs more of them than [`MAX_PICTURES`], or a
    /// new picture waits until the GPU has let go of an old one.
    pub fn new(slots: Range<u32>) -> Self {
        Self {
            held: Vec::with_capacity(MAX_PICTURES),
            leaving: Vec::new(),
            free: slots.rev().collect(),
            draws: 0,
            counts: CacheCounts::default(),
        }
    }

    /// The slot with the view of a picture, for a list that signals `fence` once it has run.
    ///
    /// A picture that is not open yet is opened by `open`, which writes its view into the slot it
    /// is given. One that `open` refuses is not asked for again while it is remembered. `None` is
    /// nothing to draw.
    pub fn slot(
        &mut self,
        page: PageId,
        token: TextureToken,
        fence: u64,
        open: impl FnOnce(u32) -> Option<T>,
    ) -> Option<u32> {
        self.draws += 1;
        let draws = self.draws;
        let found = self.held.iter_mut().find(|it| it.token == token);
        if let Some(held) = found {
            // A token names one texture of one page: another page that says it gets nothing.
            if held.page != page {
                return None;
            }
            held.used = draws;
            held.fence = fence;
            let slot = held.opened.as_ref().map(|(slot, _)| *slot);
            self.counts.hits += u64::from(slot.is_some());
            return slot;
        }
        self.make_room(page);
        let slot = *self.free.last()?;
        let opened = open(slot).map(|texture| (slot, texture));
        if opened.is_some() {
            self.free.pop();
            self.counts.opens += 1;
        } else {
            self.counts.refusals += 1;
        }
        let slot = opened.as_ref().map(|(slot, _)| *slot);
        self.held.push(Held {
            page,
            token,
            fence,
            used: draws,
            opened,
        });
        slot
    }

    /// Drops what has left and was last drawn by a list that has run.
    pub fn recycle(&mut self, completed: u64) {
        for held in self.leaving.extract_if(.., |it| it.fence <= completed) {
            self.free.extend(held.opened.map(|(slot, _)| slot));
        }
    }

    /// Lets every picture go: its page is gone, or the window has another size.
    pub fn clear(&mut self) {
        // What was refused has nothing to wait for.
        let open = self.held.drain(..).filter(|it| it.opened.is_some());
        self.leaving.extend(open);
    }

    /// How many are open, those that wait for the GPU among them.
    pub fn open_count(&self) -> usize {
        let all = self.held.iter().chain(&self.leaving);
        all.filter(|it| it.opened.is_some()).count()
    }

    /// What it did so far.
    pub fn counts(&self) -> CacheCounts {
        self.counts
    }

    /// Makes room for one more picture of `page`: the one of the page that was drawn longest ago
    /// goes if it has two, and else the one of all if the cache is full.
    fn make_room(&mut self, page: PageId) {
        let of_page = self.held.iter().filter(|it| it.page == page).count();
        let is_page_full = of_page >= PICTURES_PER_PAGE;
        if !is_page_full && self.held.len() < MAX_PICTURES {
            return;
        }
        let oldest = self
            .held
            .iter()
            .enumerate()
            .filter(|(_, it)| !is_page_full || it.page == page)
            .min_by_key(|(_, it)| it.used)
            .map(|(index, _)| index);
        if let Some(index) = oldest {
            let held = self.held.swap_remove(index);
            if held.opened.is_some() {
                self.counts.evictions += 1;
                self.leaving.push(held);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::rc::Rc;

    use super::*;

    /// What was closed, in order.
    type Closed = Rc<RefCell<Vec<u64>>>;

    struct Texture(u64, Closed);

    impl Drop for Texture {
        fn drop(&mut self) {
            self.1.borrow_mut().push(self.0);
        }
    }

    struct Device {
        cache: TextureCache<Texture>,
        opens: Vec<u64>,
        closed: Closed,
        /// The value that the list being recorded signals.
        fence: u64,
    }

    impl Device {
        fn new(slots: Range<u32>) -> Self {
            Self {
                cache: TextureCache::new(slots),
                opens: Vec::new(),
                closed: Closed::default(),
                fence: 1,
            }
        }

        fn draw(&mut self, page: u32, token: u64) -> Option<u32> {
            let (opens, closed) = (&mut self.opens, self.closed.clone());
            let name = TextureToken::from_u64(token).expect("not zero");
            self.cache.slot(PageId::new(page), name, self.fence, |_| {
                opens.push(token);
                Some(Texture(token, closed))
            })
        }

        fn closed(&mut self, completed: u64) -> Vec<u64> {
            self.cache.recycle(completed);
            std::mem::take(&mut *self.closed.borrow_mut())
        }
    }

    #[test]
    fn a_picture_is_opened_once_however_often_it_is_drawn() {
        let mut device = Device::new(2..64);
        let slot = device.draw(1, 10);
        assert!(slot.is_some());
        for _ in 0..100 {
            assert_eq!(device.draw(1, 10), slot);
        }
        assert_eq!(device.opens, [10]);
        assert_eq!(device.cache.counts().hits, 100);
    }

    #[test]
    fn a_page_keeps_its_two_pictures_and_a_third_takes_the_place_of_the_older() {
        let mut device = Device::new(2..64);
        let slots = [10, 11, 10, 11, 10, 11].map(|token| device.draw(1, token));
        assert_ne!(slots[0], slots[1]);
        assert_eq!(device.opens, [10, 11]);
        device.draw(1, 12);
        assert_eq!(device.closed(u64::MAX), [10]);
        assert_eq!(device.cache.open_count(), 2);
    }

    #[test]
    fn eight_are_open_at_most_and_the_ninth_closes_the_oldest() {
        let mut device = Device::new(2..64);
        for page in 1..=4 {
            device.draw(page, u64::from(page) * 10);
            device.draw(page, u64::from(page) * 10 + 1);
        }
        assert_eq!(device.cache.open_count(), MAX_PICTURES);
        // Drawn again, so it is not the oldest any more.
        device.draw(1, 10);
        device.draw(5, 50);
        assert_eq!(device.closed(u64::MAX), [11]);
        assert_eq!(device.cache.open_count(), MAX_PICTURES);
        assert_eq!(device.cache.counts().evictions, 1);
    }

    #[test]
    fn a_picture_stays_open_until_the_list_that_drew_it_has_run() {
        let mut device = Device::new(2..64);
        for (token, fence) in [(10, 5), (11, 3)] {
            device.fence = fence;
            device.draw(1, token);
        }
        device.cache.clear();
        assert_eq!(device.closed(2), [] as [u64; 0]);
        // The one that left first is the one that waits longer.
        assert_eq!(device.closed(4), [11]);
        assert_eq!(device.cache.open_count(), 1);
        assert_eq!(device.closed(5), [10]);
        assert_eq!(device.cache.open_count(), 0);
    }

    #[test]
    fn a_picture_that_is_refused_is_counted_and_not_asked_for_again() {
        let mut cache = TextureCache::<()>::new(2..64);
        let token = TextureToken::from_u64(7).expect("not zero");
        let mut asked = 0;
        for fence in 1..10 {
            let slot = cache.slot(PageId::new(1), token, fence, |_| {
                asked += 1;
                None
            });
            assert_eq!(slot, None);
        }
        assert_eq!(
            (asked, cache.counts().refusals, cache.open_count()),
            (1, 1, 0)
        );
        // A new one of the same page is asked for, and gets the slot the refused one did not take.
        let next = TextureToken::from_u64(8).expect("not zero");
        assert_eq!(cache.slot(PageId::new(1), next, 10, |_| Some(())), Some(2));
    }

    #[test]
    fn another_page_that_says_the_token_of_a_picture_gets_nothing() {
        let mut device = Device::new(2..64);
        device.draw(1, 10);
        assert_eq!(device.draw(2, 10), None);
        assert_eq!(device.opens, [10]);
    }

    #[test]
    fn without_a_free_slot_a_picture_waits_for_the_gpu() {
        let mut device = Device::new(2..4);
        device.draw(1, 10);
        device.draw(1, 11);
        assert_eq!(device.draw(1, 12), None, "both slots are read by the GPU");
        assert_eq!(device.closed(1), [10]);
        assert!(device.draw(1, 12).is_some());
    }

    #[test]
    fn when_every_page_is_gone_nothing_is_open_and_every_slot_is_free() {
        let mut device = Device::new(2..10);
        for round in 0..3 {
            for page in 1..=4 {
                for picture in 0..2 {
                    let token = round * 100 + u64::from(page) * 10 + picture + 1;
                    assert!(device.draw(page, token).is_some(), "{token}");
                }
            }
            device.cache.clear();
            assert_eq!(device.closed(u64::MAX).len(), MAX_PICTURES);
            assert_eq!(device.cache.open_count(), 0);
        }
    }
}
