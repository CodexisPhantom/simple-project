//! Who has the keyboard and the mouse (ui.md §7): a lease that one page holds at a time, and that
//! has to be renewed. A page that hangs is not renewed, so it cannot keep the keyboard of the player.
//! A page that renews without end does not keep it either: the player holds Escape.

use sixm_telemetry::MonotonicUs;

use crate::error::Result;
use crate::page::PageId;

/// How often the lease of a page that answers is renewed.
pub const RENEWAL_US: i64 = 1_000_000;
/// After this long without a renewal, three of them missed, the lease is over.
pub const LEASE_US: i64 = 3 * RENEWAL_US;
/// A player who holds Escape this long has the keyboard and the mouse back. Nothing turns this off.
pub const ESCAPE_HOLD_US: i64 = 2_000_000;
/// No page gets the focus until Escape has not been held that long for this long.
pub const ESCAPE_BLOCK_US: i64 = 5_000_000;

/// What takes the keyboard and the mouse away from the game: the input hook.
pub trait InputRouter: Send {
    /// Takes them from the game, or gives them back.
    fn set_capture(&mut self, captured: bool) -> Result<()>;
    /// Whether the player holds Escape now: the state of the key itself, also while the input is
    /// taken. Queued events would not do, because the queue is gone with each release.
    fn escape_down(&mut self) -> bool;
    /// Whether the input is still held. The hook gives it back on its own when the player leaves
    /// the game's window.
    fn is_captured(&mut self) -> bool {
        true
    }
}

#[derive(Clone, Copy, Debug)]
struct Lease {
    page: PageId,
    cursor: bool,
    /// The last renewal. `None` while the page is not there yet, and the game keeps its input.
    renewed: Option<MonotonicUs>,
}

/// The lease, and the hook it is over.
#[derive(Default)]
pub(crate) struct Focus {
    router: Option<Box<dyn InputRouter>>,
    lease: Option<Lease>,
    escape_since: Option<MonotonicUs>,
    blocked_until: Option<MonotonicUs>,
}

impl Focus {
    pub fn set_router(&mut self, router: Box<dyn InputRouter>) {
        self.release();
        self.router = Some(router);
    }

    /// The page that has the lease, or waits to be there to get the input.
    pub fn holder(&self) -> Option<PageId> {
        self.lease.map(|lease| lease.page)
    }

    /// The page the input goes to now, and whether it asked for a cursor.
    pub fn captured(&self) -> Option<(PageId, bool)> {
        let lease = self.lease.filter(|lease| lease.renewed.is_some());
        lease.map(|lease| (lease.page, lease.cursor))
    }

    /// Gives the lease to `page`. Another page has to be released first.
    pub fn grant(&mut self, page: PageId, cursor: bool) {
        match &mut self.lease {
            Some(lease) if lease.page == page => lease.cursor = cursor,
            _ => {
                debug_assert!(self.lease.is_none(), "another page holds the focus");
                self.lease = Some(Lease {
                    page,
                    cursor,
                    renewed: None,
                });
            }
        }
    }

    /// Takes the input for a lease that waits for it. `true` when it did now. A hook that refuses
    /// ends the lease.
    pub fn capture(&mut self, now: MonotonicUs) -> Result<bool> {
        let Some(lease) = self.lease.as_mut().filter(|it| it.renewed.is_none()) else {
            return Ok(false);
        };
        if let Some(router) = &mut self.router
            && let Err(error) = router.set_capture(true)
        {
            self.lease = None;
            return Err(error);
        }
        lease.renewed = Some(now);
        Ok(true)
    }

    /// The page that holds the input answers.
    pub fn renew(&mut self, page: PageId, now: MonotonicUs) {
        let held = self.lease.as_mut().filter(|it| it.page == page);
        if let Some(renewed) = held.and_then(|it| it.renewed.as_mut()) {
            *renewed = now;
        }
    }

    /// Whether the lease holds an input that the hook has given back to the game.
    pub fn is_lost(&mut self) -> bool {
        self.captured().is_some() && self.router.as_mut().is_some_and(|it| !it.is_captured())
    }

    /// Whether three renewals were missed.
    pub fn is_expired(&self, now: MonotonicUs) -> bool {
        let renewed = self.lease.and_then(|lease| lease.renewed);
        renewed.is_some_and(|renewed| now.0.saturating_sub(renewed.0) >= LEASE_US)
    }

    /// Follows the Escape key, at every frame and whoever has the focus: a script that releases
    /// and asks again starts nothing over. `true` once the player has held it long enough.
    pub fn escape_held(&mut self, now: MonotonicUs) -> bool {
        let router = self.router.as_mut();
        if !router.is_some_and(|router| router.escape_down()) {
            self.escape_since = None;
            return false;
        }
        let since = *self.escape_since.get_or_insert(now);
        let is_long = now.0.saturating_sub(since.0) >= ESCAPE_HOLD_US;
        if is_long {
            self.blocked_until = Some(MonotonicUs(now.0.saturating_add(ESCAPE_BLOCK_US)));
        }
        is_long
    }

    /// Whether the player has just had the input back with Escape, and nobody may take it.
    pub fn is_blocked(&self, now: MonotonicUs) -> bool {
        self.blocked_until.is_some_and(|until| now.0 < until.0)
    }

    /// Ends the lease, and gives the input back to the game if it was taken. `true` then.
    pub fn release(&mut self) -> bool {
        let was_captured = self.captured().is_some();
        self.lease = None;
        if was_captured
            && let Some(router) = &mut self.router
            && let Err(error) = router.set_capture(false)
        {
            tracing::error!(%error, "the input was not given back to the game");
        }
        was_captured
    }
}

impl Drop for Focus {
    fn drop(&mut self) {
        self.release();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PAGE: PageId = PageId::new(1);

    fn held() -> Focus {
        let mut focus = Focus::default();
        focus.grant(PAGE, true);
        assert_eq!(focus.capture(MonotonicUs(0)).ok(), Some(true));
        focus
    }

    #[test]
    fn a_lease_ends_at_the_third_missed_renewal_and_not_before() {
        let mut focus = held();
        assert!(!focus.is_expired(MonotonicUs(LEASE_US - 1)));
        assert!(focus.is_expired(MonotonicUs(LEASE_US)));

        focus.renew(PAGE, MonotonicUs(RENEWAL_US));
        assert!(!focus.is_expired(MonotonicUs(RENEWAL_US + LEASE_US - 1)));
        assert!(focus.is_expired(MonotonicUs(RENEWAL_US + LEASE_US)));
    }

    #[test]
    fn only_the_holder_renews_and_a_lease_that_waits_does_not_expire() {
        let mut focus = held();
        focus.renew(PageId::new(2), MonotonicUs(RENEWAL_US));
        assert!(focus.is_expired(MonotonicUs(LEASE_US)));

        focus.release();
        focus.grant(PAGE, false);
        focus.renew(PAGE, MonotonicUs(0));
        assert_eq!(focus.captured(), None, "no renewal takes the input");
        assert!(!focus.is_expired(MonotonicUs(100 * LEASE_US)));
    }
}
