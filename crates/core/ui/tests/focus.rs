//! Which page has the keyboard: the lease over the service, with a hook that counts.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use sixm_telemetry::MonotonicUs;
use sixm_ui::{
    CssRect, FocusLoss, InputRouter, LEASE_US, MockBackend, PageDescriptor, PageId, Result,
    UiConfig, UiNotice, UiService,
};

/// What the hook was told, in order, whether the player holds Escape, and whether the hook gave the
/// input back on its own.
#[derive(Clone, Default)]
struct Hook(Arc<Mutex<Vec<bool>>>, Arc<AtomicBool>, Arc<AtomicBool>);

impl InputRouter for Hook {
    fn set_capture(&mut self, captured: bool) -> Result<()> {
        self.0.lock().expect("the hook").push(captured);
        Ok(())
    }

    fn escape_down(&mut self) -> bool {
        self.1.load(Ordering::Relaxed)
    }

    fn is_captured(&mut self) -> bool {
        !self.2.load(Ordering::Relaxed)
    }
}

impl Hook {
    fn hold_escape(&self, is_held: bool) {
        self.1.store(is_held, Ordering::Relaxed);
    }

    fn taken(&self) -> Vec<bool> {
        std::mem::take(&mut *self.0.lock().expect("the hook"))
    }
}

struct Client {
    service: UiService,
    hook: Hook,
    now: MonotonicUs,
    notices: Vec<UiNotice>,
}

impl Client {
    fn new() -> Self {
        let area = CssRect::new(0.0, 0.0, 1920.0, 1080.0);
        let backend = Box::new(MockBackend::new());
        let mut service = UiService::new(backend, UiConfig::default(), None, area);
        let hook = Hook::default();
        service.set_input_router(Box::new(hook.clone()));
        Self {
            service,
            hook,
            now: MonotonicUs(0),
            notices: Vec::new(),
        }
    }

    /// The page of a resource that is shown and loaded.
    fn shown(&mut self, resource: &str) -> PageId {
        let descriptor = PageDescriptor::new(resource, "index.html", Vec::new(), Vec::new(), false);
        let started = self
            .service
            .resource_started(descriptor.expect("a page"), self.now);
        let page = started.expect("started");
        self.service.set_visible(page, true, self.now);
        self.tick(16_000);
        page
    }

    fn focus(&mut self, page: PageId, has_focus: bool) {
        self.service.set_focus(page, has_focus, true, self.now);
    }

    fn tick(&mut self, us: i64) {
        self.now = MonotonicUs(self.now.0 + us);
        self.service.tick(self.now, &mut self.notices);
    }

    /// The pages that were told they lost the focus.
    fn lost(&mut self) -> Vec<PageId> {
        let lost = self.notices.drain(..).filter_map(|it| match it {
            UiNotice::FocusLost(page, _) => Some(page),
            _ => None,
        });
        lost.collect()
    }
}

#[test]
fn the_input_is_taken_once_for_each_grant_and_given_back_once_for_each_release() {
    let mut client = Client::new();
    let first = client.shown("first");
    let second = client.shown("second");

    client.focus(first, true);
    client.focus(first, true);
    client.tick(16_000);
    assert_eq!(client.hook.taken(), [true]);

    // Another page releases the first, and only its own script is not asked.
    client.focus(second, false);
    assert_eq!(client.hook.taken(), []);
    client.focus(second, true);
    client.tick(16_000);
    assert_eq!(client.hook.taken(), [false, true]);
    assert_eq!(client.lost(), [first]);

    client.focus(second, false);
    client.focus(second, false);
    client.tick(16_000);
    assert_eq!(client.hook.taken(), [false]);
    assert_eq!(client.lost(), []);
}

#[test]
fn every_path_gives_the_input_back() {
    let mut client = Client::new();
    let page = client.shown("panel");
    let holds = |client: &mut Client, page| {
        client.focus(page, true);
        assert_eq!(client.hook.taken(), [true]);
    };

    holds(&mut client, page);
    client.service.set_visible(page, false, client.now);
    assert_eq!(client.hook.taken(), [false], "a hidden page");
    client.service.set_visible(page, true, client.now);

    holds(&mut client, page);
    client.service.revoke_focus();
    assert_eq!(client.hook.taken(), [false], "a console above all pages");

    holds(&mut client, page);
    client.service.resource_stopped(page);
    assert_eq!(client.hook.taken(), [false], "a resource that stops");

    let page = client.shown("panel");
    holds(&mut client, page);
    client.service.disconnected();
    assert_eq!(client.hook.taken(), [false], "a disconnect");

    let page = client.shown("panel");
    client.tick(16_000);
    holds(&mut client, page);
    drop(client.service);
    assert_eq!(client.hook.taken(), [false], "a client that stops");
}

#[test]
fn the_game_keeps_its_input_until_the_page_is_there() {
    let mut client = Client::new();
    let descriptor = PageDescriptor::new("panel", "index.html", Vec::new(), Vec::new(), false);
    let started = client
        .service
        .resource_started(descriptor.expect("a page"), client.now);
    let page = started.expect("started");
    client.focus(page, true);
    client.tick(16_000);
    assert_eq!(client.hook.taken(), []);
    client.service.set_visible(page, true, client.now);
    client.tick(16_000);
    client.tick(16_000);
    assert_eq!(client.hook.taken(), [true]);
}

#[test]
fn a_page_that_is_not_renewed_loses_the_input() {
    let mut client = Client::new();
    let page = client.shown("panel");
    client.focus(page, true);
    client.tick(LEASE_US - 1);
    assert_eq!(client.hook.taken(), [true]);
    client.tick(1);
    assert_eq!(client.hook.taken(), [false]);
    assert_eq!(client.lost(), [page]);
    assert_eq!(client.service.focus(), None);
}

#[test]
fn a_page_learns_that_the_hook_gave_the_input_back() {
    let mut client = Client::new();
    let page = client.shown("panel");
    client.focus(page, true);
    client.tick(16_000);
    client.tick(16_000);
    assert_eq!(client.hook.taken(), [true]);
    assert_eq!(client.lost(), []);

    client.hook.2.store(true, Ordering::Relaxed);
    client.tick(16_000);
    assert_eq!(client.hook.taken(), [false]);
    assert_eq!(client.lost(), [page]);
    assert_eq!(client.service.focus(), None);
}

#[test]
fn a_hundred_grants_leave_no_input_taken() {
    let mut client = Client::new();
    let page = client.shown("panel");
    for round in 0..100 {
        client.focus(page, true);
        match round % 3 {
            0 => client.focus(page, false),
            1 => client.tick(LEASE_US),
            _ => client.service.revoke_focus(),
        }
    }
    let taken = client.hook.taken();
    assert_eq!(taken.len(), 200);
    assert!(taken.chunks(2).all(|it| it == [true, false]), "{taken:?}");
}

#[test]
fn escape_held_for_two_seconds_gives_the_input_back_and_nobody_takes_it_for_five_more() {
    let mut client = Client::new();
    let page = client.shown("first");
    client.focus(page, true);
    client.hook.taken();

    client.hook.hold_escape(true);
    client.tick(16_000);
    client.tick(1_900_000);
    assert_eq!(client.hook.taken(), [] as [bool; 0], "1.9 s is not enough");
    client.tick(100_000);
    assert_eq!(client.hook.taken(), [false]);
    let why = UiNotice::FocusLost(page, FocusLoss::Escape);
    assert!(client.notices.contains(&why), "{:?}", client.notices);
    client.notices.clear();

    client.hook.hold_escape(false);
    client.tick(4_900_000);
    client.focus(page, true);
    client.tick(1);
    assert_eq!(client.hook.taken(), [] as [bool; 0], "refused");
    assert_eq!(client.lost(), [page]);
    client.tick(99_999);
    client.focus(page, true);
    assert_eq!(client.hook.taken(), [true]);
}

#[test]
fn two_shorter_presses_of_escape_do_not_add_up() {
    let mut client = Client::new();
    let page = client.shown("first");
    client.focus(page, true);
    client.hook.taken();
    for is_held in [true, false, true] {
        client.hook.hold_escape(is_held);
        client.tick(16_000);
        client.tick(900_000);
    }
    assert_eq!(client.hook.taken(), [] as [bool; 0]);
}

#[test]
fn a_script_that_releases_and_asks_again_does_not_start_the_hold_over() {
    let mut client = Client::new();
    let page = client.shown("first");
    client.hook.hold_escape(true);
    for _ in 0..21 {
        client.focus(page, false);
        client.focus(page, true);
        client.tick(100_000);
    }
    assert_eq!(client.service.focus(), None);
    assert_eq!(client.hook.taken().last(), Some(&false));
    client.focus(page, true);
    assert_eq!(client.service.focus(), None);
}

#[test]
fn the_frame_has_a_cursor_only_while_a_page_that_asked_for_one_has_the_input() {
    let mut client = Client::new();
    let page = client.shown("first");
    let source = client.service.frame_source();
    let mut frame = sixm_ui::CompositeFrame::default();
    let mut cursor = |client: &mut Client| {
        client.tick(16_000);
        assert!(source.take_latest(&mut frame));
        frame.cursor
    };
    assert_eq!(cursor(&mut client), None);
    client.focus(page, true);
    assert_eq!(cursor(&mut client), Some((960, 540)));
    client.service.move_pointer(10, -5);
    assert_eq!(cursor(&mut client), Some((970, 535)));
    assert!(source.has_content(), "a cursor alone is drawn");
    client.focus(page, false);
    assert_eq!(cursor(&mut client), None);
    assert!(!source.has_content());
}
