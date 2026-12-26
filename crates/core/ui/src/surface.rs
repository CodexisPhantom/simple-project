//! The one thing the client talks to for the pages of its resources (ui.md §2): it starts and stops
//! the backend, decides which pages are loaded, and holds the bridge to them.

mod record;

use std::sync::Arc;

use sixm_telemetry::MonotonicUs;

use crate::backend::{
    CefInstallInfo, CssRect, CssSize, PageFailure, Paint, Payload, UiBackend, UiEvent,
};
use crate::bridge::{Bridge, CallbackError, ENVELOPE_VERSION, Envelope, Kind, Reply, reply};
use crate::config::{CursorMode, UiConfig};
use crate::error::Result;
use crate::focus::{Focus, InputRouter};
use crate::frame::{
    AlphaMode, CompositeFrame, FrameQuad, FrameSource, PixelRect, PixelSize, TextureToken, UvRect,
};
use crate::input::{Point, UiInput};
use crate::lifecycle::{Lifecycle, Step, UiState};
use crate::page::{CallbackName, PageDescriptor, PageId, UiPage};
use crate::slot::Slot;
use record::Record;

/// Why a page has no focus although its script asked for it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FocusLoss {
    /// The player holds Escape, or did so a moment ago.
    Escape,
    /// The page does not answer.
    Unresponsive,
    /// The page is gone, the input cannot be taken, or something else took the focus.
    Revoked,
}

impl FocusLoss {
    /// The reason that scripts get.
    pub const fn code(self) -> &'static str {
        match self {
            Self::Escape => "escape",
            Self::Unresponsive => "unresponsive",
            Self::Revoked => "revoked",
        }
    }
}

/// What the script of a resource has to hear about its page.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum UiNotice {
    /// The page asks something: always a [`UiEvent::Callback`].
    Asked(UiEvent),
    /// `ui:focus_lost`: the keyboard went back to the game without the script asking.
    FocusLost(PageId, FocusLoss),
    /// `ui:bridge_overloaded`: too much was dropped.
    Overloaded(PageId),
    /// `ui:page_crashed`: the page is loaded again, and knows nothing any more.
    Crashed(PageId),
    /// `ui:page_failed`: the page is gone until its resource restarts.
    Failed(PageId, PageFailure),
    /// `ui:unavailable`: no page of any resource is loaded. After `Draining` the next one that is
    /// shown brings them back, after `Failed` nothing does.
    Unavailable(PageId, UiState),
    /// `ui:unavailable` for good: there is no sandbox for the browser here (ui.md §8).
    NoSandbox(PageId),
}

/// A question that came through the backend and waits for its script.
#[derive(Debug)]
struct Asked {
    page: PageId,
    /// Its number in the bridge, which the script and the page see.
    seq: u32,
    /// The backend's own number, which the reply goes back under.
    number: u32,
}

/// Far more than two textures for each of the pages that can be loaded at once.
const MAX_RETIRED: usize = 64;

/// What the browser has painted since the service was made. It gives one picture for all pages.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PaintCounts {
    pub paints: u64,
    /// Painted on the CPU, which is not drawn.
    pub dropped: u64,
}

/// What the present hook draws from, for as long as the process lives: the services of one session
/// after another draw on it, one at a time.
pub struct Screen(Arc<Slot>);

impl Screen {
    pub fn new() -> Self {
        Self(Arc::new(Slot::new()))
    }

    pub fn frame_source(&self) -> Arc<dyn FrameSource> {
        self.0.clone()
    }
}

impl Default for Screen {
    fn default() -> Self {
        Self::new()
    }
}

/// The pages of the resources that run, and the backend that shows them.
pub struct UiService {
    backend: Box<dyn UiBackend>,
    config: UiConfig,
    install: Option<CefInstallInfo>,
    /// Where a page is: all of the picture.
    area: CssRect,
    /// Pixels of the window per CSS pixel.
    scale: f32,
    focus: Focus,
    /// Where the mouse is while a page has it, in pixels of the window.
    pointer: Point,
    bridge: Bridge,
    lifecycle: Lifecycle,
    /// Whether that is why the UI failed.
    no_sandbox: bool,
    records: Vec<Record>,
    /// How many pages there were.
    made: u32,
    /// How many times one was shown.
    shows: u64,
    notices: Vec<UiNotice>,
    replies: Vec<Reply>,
    asked: Vec<Asked>,
    events: Vec<UiEvent>,
    /// The frame the present hook draws.
    slot: Arc<Slot>,
    epoch: u64,
    /// The newest picture of the whole view, from a backend that draws all pages in one: that of
    /// [`PageId::HOST`].
    view: Option<Paint>,
    /// The texture that the last frame with the view had.
    view_published: Option<TextureToken>,
    /// Textures that the GPU may still read, each with the first frame that is without it.
    retired: Vec<(u64, TextureToken)>,
    unloads: u64,
    painted: PaintCounts,
}

impl UiService {
    /// Nothing is loaded yet, and nothing is until a resource with a page starts.
    pub fn new(
        backend: Box<dyn UiBackend>,
        config: UiConfig,
        install: Option<CefInstallInfo>,
        area: CssRect,
    ) -> Self {
        Self {
            backend,
            install,
            area,
            scale: 1.0,
            focus: Focus::default(),
            pointer: Point::default(),
            bridge: Bridge::new(&config),
            lifecycle: Lifecycle::new(&config),
            no_sandbox: false,
            config,
            records: Vec::new(),
            made: 0,
            shows: 0,
            notices: Vec::new(),
            replies: Vec::new(),
            asked: Vec::new(),
            events: Vec::new(),
            slot: Arc::new(Slot::new()),
            epoch: 0,
            view: None,
            view_published: None,
            retired: Vec::new(),
            unloads: 0,
            painted: PaintCounts::default(),
        }
    }

    pub fn paint_counts(&self) -> PaintCounts {
        self.painted
    }

    /// What the present hook draws from, on its own thread.
    pub fn frame_source(&self) -> Arc<dyn FrameSource> {
        self.slot.clone()
    }

    /// Draws on `screen` from now on, in the size that its window has. To be called before the
    /// first tick.
    pub fn draw_on(&mut self, screen: &Screen) {
        self.slot = Arc::clone(&screen.0);
        // Its epochs go on: a late report of a frame that was drawn is then of none of ours.
        self.epoch = self.slot.epoch();
        self.slot.report_size_again();
    }

    /// Where the UI is.
    pub fn state(&self) -> UiState {
        self.lifecycle.state()
    }

    /// The page of a resource, while it runs.
    pub fn page(&self, page: PageId) -> Option<&UiPage> {
        self.record(page).map(|record| &record.page)
    }

    /// A resource that declares a page has started. One of the same name has restarted, and its last
    /// page is gone.
    pub fn resource_started(
        &mut self,
        descriptor: PageDescriptor,
        now: MonotonicUs,
    ) -> Result<PageId> {
        let is_same = |it: &&Record| it.page.resource() == descriptor.resource;
        if let Some(last) = self.records.iter().find(is_same).map(|it| it.page.id()) {
            self.resource_stopped(last);
        }
        let id = PageId::new(self.made + 1);
        let page = UiPage::new(id, descriptor)?;
        self.made += 1;
        self.bridge.open(id, page.descriptor(), now);
        self.records.push(Record::new(page));
        let state = self.state();
        self.need_backend(now);
        // The others heard it when it happened.
        if state == UiState::Failed {
            self.notices.push(self.unavailable(id, state));
        }
        Ok(id)
    }

    /// A resource has stopped. Its page gets `resource_stopped` for everything it waits for, and is
    /// gone.
    pub fn resource_stopped(&mut self, page: PageId) {
        let Some(index) = self.records.iter().position(|it| it.page.id() == page) else {
            return;
        };
        self.replies.extend(self.bridge.close(page));
        self.answer();
        // Its script is gone: nobody is told.
        if self.focus.holder() == Some(page) {
            self.release_focus();
        }
        self.notices.retain(|notice| notice.page() != page);
        self.unload(index);
        self.records.remove(index);
    }

    /// The player left the server: every resource has stopped.
    pub fn disconnected(&mut self) {
        while let Some(record) = self.records.last() {
            self.resource_stopped(record.page.id());
        }
        if self.lifecycle.leave() == Step::Drain {
            self.drain();
        }
        self.publish();
    }

    /// Shows or hides the page of a resource. It is loaded when it is shown for the first time, or
    /// again after it was hidden for long. Without a UI nothing happens.
    pub fn set_visible(&mut self, page: PageId, visible: bool, now: MonotonicUs) {
        let Some(index) = self.records.iter().position(|it| it.page.id() == page) else {
            return;
        };
        let record = &mut self.records[index];
        if visible {
            self.shows += 1;
            record.shown = self.shows;
        }
        if record.page.is_visible() != visible {
            record.page.set_visible(visible);
            record.hidden = (!visible).then_some(now);
        }
        self.drop_unseen_view();
        // A page that nobody sees does not keep the keyboard.
        if !visible && self.focus.holder() == Some(page) {
            self.release_focus();
        }
        if visible {
            self.need_backend(now);
        }
        if self.state() == UiState::Running {
            self.apply(index);
        }
    }

    /// The hook that takes the input from the game. Without one a page gets the focus and no input.
    pub fn set_input_router(&mut self, router: Box<dyn InputRouter>) {
        self.focus.set_router(router);
    }

    /// Gives the keyboard and the mouse to a page, or takes them back from it. Another page that had
    /// them loses them. The game keeps its input until the page is shown and loaded.
    pub fn set_focus(&mut self, page: PageId, has_focus: bool, has_cursor: bool, now: MonotonicUs) {
        if !has_focus {
            if self.focus.holder() == Some(page) {
                self.release_focus();
            }
            return;
        }
        let is_dead = |record: &Record| record.has_failed();
        if self.state() == UiState::Failed || self.record(page).is_none_or(is_dead) {
            return;
        }
        if self.focus.is_blocked(now) {
            self.notices
                .push(UiNotice::FocusLost(page, FocusLoss::Escape));
            return;
        }
        if self.focus.holder() != Some(page) {
            self.revoke_focus();
            self.pointer = Point::new(
                self.area.width * self.scale / 2.0,
                self.area.height * self.scale / 2.0,
            );
        }
        self.focus.grant(page, has_cursor);
        self.take_input(now);
    }

    /// Takes the focus from whoever has it, who is told. For what is above all pages, such as a
    /// console of the client.
    pub fn revoke_focus(&mut self) {
        if let Some(page) = self.focus.holder() {
            self.lose_focus(page, FocusLoss::Revoked);
        }
    }

    /// The page that has the focus, or gets it as soon as it is there.
    pub fn focus(&self) -> Option<PageId> {
        self.focus.holder()
    }

    /// Where to draw a cursor, in pixels of the window: nowhere unless a page that asked for one has
    /// the input and the configuration leaves it to us.
    pub fn cursor(&self) -> Option<Point> {
        let asked = self.focus.captured().is_some_and(|(_, cursor)| cursor);
        (asked && self.config.cursor == CursorMode::Drawn).then_some(self.pointer)
    }

    /// Where the mouse is, in pixels of the window.
    pub fn pointer(&self) -> Point {
        self.pointer
    }

    /// Moves the mouse by so many pixels of the window, inside of it, and says where it is now.
    pub fn move_pointer(&mut self, dx: i32, dy: i32) -> Point {
        let moved = |at: f32, by: i32, size: f32| {
            (at + by as f32).clamp(0.0, (size * self.scale - 1.0).max(0.0))
        };
        self.pointer = Point::new(
            moved(self.pointer.x, dx, self.area.width),
            moved(self.pointer.y, dy, self.area.height),
        );
        self.pointer
    }

    /// Takes what the player did, with places in pixels of the window, for the page that has the
    /// input. Without one it is nobody's.
    pub fn input(&mut self, input: UiInput) {
        let Some((page, _)) = self.focus.captured() else {
            return;
        };
        if let Some(input) = input.on_page(self.scale, self.area)
            && let Err(error) = self.backend.send_input(page, input)
        {
            tracing::debug!(%page, %error, "an input is lost");
        }
    }

    /// The window has another size, or other pixels per CSS pixel.
    pub fn resize(&mut self, viewport: CssSize, scale: f32) {
        self.area = CssRect::new(0.0, 0.0, viewport.width, viewport.height);
        self.scale = scale;
        // Of the old size: nothing until the browser painted the new one.
        self.drop_view();
        if let Err(error) = self.backend.resize(viewport, scale) {
            tracing::warn!(%error, "the pages keep their size");
        }
        // Each page fills the window, so each gets its new place.
        for record in &self.records {
            let (id, visible) = (record.page.id(), record.page.is_visible());
            if record.page.is_materialized()
                && let Err(error) = self.backend.set_visible(id, visible, self.area, 0)
            {
                tracing::warn!(page = %id, %error, "a page stays as it was");
            }
        }
    }

    /// Takes a message of a script for its page. A page that is about to load gets it then.
    ///
    /// Without a UI, and after the page failed, nothing happens: a script need not check first. A page
    /// that is neither shown nor loaded any more is an error, because the message would be lost.
    pub fn send_message(
        &mut self,
        page: PageId,
        payload: &[u8],
        now: MonotonicUs,
    ) -> std::result::Result<(), CallbackError> {
        let state = self.state();
        let Some(record) = self.records.iter_mut().find(|it| it.page.id() == page) else {
            return Err(CallbackError::ResourceStopped);
        };
        let resource = record.page.resource();
        if state == UiState::Failed || record.has_failed() {
            tracing::debug!(resource, "no page for a message");
            return Ok(());
        }
        let is_loaded = record.page.is_materialized();
        if !is_loaded && !record.page.is_visible() {
            return Err(CallbackError::ResourceStopped);
        }
        if !is_loaded && record.is_full() {
            return Err(CallbackError::RateLimited);
        }
        let envelope = Envelope::from_script(resource, payload);
        let message = self.bridge.send(&envelope, now)?;
        if !is_loaded {
            record.held.push(message);
        } else if let Err(error) = self.backend.send_message(page, &message) {
            tracing::warn!(resource, %error, "a message is lost");
        }
        Ok(())
    }

    /// Takes what a page posted to `https://<host>/__callback/<name>`: a [`UiEvent::Callback`] for its
    /// script. The page waits until [`complete_callback`](Self::complete_callback).
    pub fn request(
        &mut self,
        host: &str,
        name: &str,
        body: &[u8],
        now: MonotonicUs,
    ) -> std::result::Result<UiEvent, CallbackError> {
        let envelope = Envelope::from_request(host, name, body);
        self.bridge.call(&envelope, now)
    }

    /// Answers a callback with what its script gave: JSON, or why there is none.
    pub fn complete_callback(
        &mut self,
        page: PageId,
        seq: u32,
        answer: std::result::Result<&[u8], CallbackError>,
    ) {
        self.replies.extend(self.bridge.complete(page, seq, answer));
        self.answer();
    }

    /// Takes what the backend saw since the last frame, and does what has become due. `notices` gets
    /// what scripts have to hear, in order.
    pub fn tick(&mut self, now: MonotonicUs, notices: &mut Vec<UiNotice>) {
        // Before anything a page or the backend says: this is the player's way out.
        if self.focus.escape_held(now)
            && let Some(page) = self.focus.holder()
        {
            let resource = self.owner(page);
            tracing::info!(resource, "the player held Escape and has the keyboard back");
            self.lose_focus(page, FocusLoss::Escape);
        }
        if let Some(size) = self.slot.take_resized() {
            let css = |pixels: u32| pixels as f32 / self.scale;
            let size = CssSize {
                width: css(size.width),
                height: css(size.height),
            };
            self.resize(size, self.scale);
        }
        let mut events = std::mem::take(&mut self.events);
        if let Err(error) = self.backend.drain_events(&mut events) {
            tracing::warn!(%error, "no events of pages");
        }
        for event in events.drain(..) {
            self.take(event, now);
        }
        self.events = events;
        self.release_drawn();

        self.unload_idle(now);
        let loaded = self.loaded().count();
        match self.lifecycle.tick(loaded, now) {
            Step::Nothing => {}
            Step::Drain => self.drain(),
            Step::GiveUp => self.fail("the host page did not load in time"),
        }
        self.take_input(now);
        if self.focus.is_lost()
            && let Some(page) = self.focus.holder()
        {
            let resource = self.owner(page);
            tracing::info!(
                resource,
                "the input went back to the game and the page loses it"
            );
            self.lose_focus(page, FocusLoss::Revoked);
        }
        if self.focus.is_expired(now)
            && let Some(page) = self.focus.holder()
        {
            let resource = self.owner(page);
            tracing::warn!(resource, "the page does not answer and loses the keyboard");
            self.lose_focus(page, FocusLoss::Unresponsive);
        }
        self.bridge.expire(now, &mut self.replies);
        self.answer();
        let overloaded = self.bridge.take_overloaded();
        self.notices
            .extend(overloaded.into_iter().map(UiNotice::Overloaded));
        notices.append(&mut self.notices);
        self.publish();
    }

    /// Hands the present hook what is to see now.
    fn publish(&mut self) {
        let pixels = |css: f32| (css * self.scale).round() as u32;
        let viewport = PixelSize::new(pixels(self.area.width), pixels(self.area.height));
        let mut frame = CompositeFrame::new(viewport);
        self.epoch += 1;
        frame.epoch = self.epoch;
        frame.unloads = self.unloads;
        frame.cursor = self.cursor().map(|at| (at.x as i32, at.y as i32));
        let full = PixelRect::new(0, 0, viewport.width, viewport.height);
        let quad_of = |page, paint, z| FrameQuad {
            page,
            paint,
            dst: full,
            src: UvRect::new(0.0, 0.0, 1.0, 1.0),
            // What a browser paints off screen is premultiplied; spike 8 confirms it.
            alpha: AlphaMode::Premultiplied,
            z,
        };
        if let Some(paint) = self.view {
            // All pages that are seen are in it, stacked by the browser.
            frame.quads[0] = Some(quad_of(PageId::HOST, paint, 0));
            self.view_published = Some(paint.texture);
        }
        // The page shown last is on top, so they go in the order they were shown in.
        let mut below = 0;
        let pages = frame
            .quads
            .iter_mut()
            .skip(usize::from(self.view.is_some()));
        for (z, quad) in (0..).zip(pages) {
            let next = self
                .records
                .iter()
                .filter(|it| it.shown > below && it.page.is_visible())
                .filter_map(|it| Some((it, it.paint?)))
                .min_by_key(|(it, _)| it.shown);
            let Some((record, paint)) = next else {
                break;
            };
            below = record.shown;
            *quad = Some(quad_of(record.page.id(), paint, z));
        }
        for quad in frame.visible_quads() {
            if let Some(record) = self.records.iter_mut().find(|it| it.page.id() == quad.page) {
                record.published = Some(quad.paint.texture);
            }
        }
        self.slot.publish(&frame);
    }

    /// Ends the backend for good, when the client stops. One that never started has nothing to end.
    pub fn shutdown(&mut self) -> Result<()> {
        self.disconnected();
        if self.state() == UiState::Dormant {
            return Ok(());
        }
        self.lifecycle.fail();
        self.backend.shutdown()
    }

    fn take(&mut self, event: UiEvent, now: MonotonicUs) {
        match event {
            UiEvent::PageLoaded { page: PageId::HOST } => {
                if self.lifecycle.host_loaded(now) {
                    (0..self.records.len()).for_each(|index| self.apply(index));
                }
            }
            UiEvent::PageFailed {
                page: PageId::HOST,
                reason,
            } => {
                self.no_sandbox |= matches!(
                    reason,
                    PageFailure::SandboxNotEnforced | PageFailure::UserNamespacesForbidden
                );
                self.fail(&reason.to_string());
            }
            UiEvent::Crashed { page: PageId::HOST } => self.host_crashed(now),
            UiEvent::PageFailed { page, reason } => self.fail_page(page, reason),
            UiEvent::Crashed { page } => self.page_crashed(page, now),
            UiEvent::Callback {
                page,
                seq,
                name,
                payload,
            } => self.ask(page, seq, &name, &payload, now),
            UiEvent::FocusRenewed { page } => self.focus.renew(page, now),
            UiEvent::Painted { page, paint } => {
                self.painted.paints += 1;
                match page {
                    PageId::HOST => self.painted_view(paint),
                    page => self.painted(page, paint),
                }
            }
            UiEvent::CpuPaintDropped { .. } => self.painted.dropped += 1,
            UiEvent::PageLoaded { .. } => {}
        }
    }

    /// A page asks through the backend, under the backend's `number`. The bridge decides whether
    /// its script hears of it: what a page sends has no other way in.
    fn ask(
        &mut self,
        page: PageId,
        number: u32,
        name: &CallbackName,
        payload: &Payload,
        now: MonotonicUs,
    ) {
        let record = self.records.iter().find(|it| it.page.id() == page);
        // Its frame is gone, and the question with it.
        let Some(record) = record.filter(|it| it.page.is_materialized()) else {
            return;
        };
        let envelope = Envelope {
            version: ENVELOPE_VERSION,
            kind: Kind::Callback,
            resource: record.page.resource(),
            name: Some(name.as_str()),
            payload: payload.as_bytes(),
        };
        match self.bridge.call(&envelope, now) {
            Ok(event) => {
                if let UiEvent::Callback { seq, .. } = event {
                    self.asked.push(Asked { page, seq, number });
                }
                self.notices.push(UiNotice::Asked(event));
            }
            Err(error) => self.reply(page, number, &reply(0, Err(error))),
        }
    }

    /// Forgets what the page of a frame that is gone has asked. Nobody reads an answer, and a new
    /// browser may number its questions like the old one.
    fn forget_asked(&mut self, page: PageId) {
        let bridge = &mut self.bridge;
        self.asked.retain(|it| {
            if it.page == page {
                bridge.complete(page, it.seq, Err(CallbackError::ResourceStopped));
            }
            it.page != page
        });
    }

    /// The newest picture of a page is the one that is drawn, and every other one goes back to the
    /// backend. Handle 0 is no picture: the host keeps it for one of its own.
    fn painted(&mut self, page: PageId, paint: Paint) {
        let record = self.records.iter_mut().find(|it| it.page.id() == page);
        let loaded = record.filter(|it| it.page.is_materialized() && paint.handle != 0);
        let Some(record) = loaded else {
            return self.release(paint.texture);
        };
        self.retired
            .retain(|&(_, texture)| texture != paint.texture);
        let old = record.paint.replace(paint).map(|old| old.texture);
        let published = record.published;
        if let Some(old) = old.filter(|&old| old != paint.texture) {
            self.retire(old, published);
        }
    }

    /// The same for the picture of the whole view, which is kept only while a page is seen.
    fn painted_view(&mut self, paint: Paint) {
        if !self.is_any_seen() || paint.handle == 0 {
            return self.release(paint.texture);
        }
        self.retired
            .retain(|&(_, texture)| texture != paint.texture);
        let old = self.view.replace(paint).map(|old| old.texture);
        if let Some(old) = old.filter(|&old| old != paint.texture) {
            self.retire(old, self.view_published);
        }
    }

    fn is_any_seen(&self) -> bool {
        let mut records = self.records.iter();
        records.any(|it| it.page.is_visible() && it.page.is_materialized())
    }

    /// The picture of the view shows what was there before: it is not drawn again.
    fn drop_view(&mut self) {
        if let Some(old) = self.view.take() {
            self.retire(old.texture, self.view_published);
        }
    }

    /// A page that is shown next must not flash with what was there before.
    fn drop_unseen_view(&mut self) {
        if !self.is_any_seen() {
            self.drop_view();
        }
    }

    /// A texture that the next frame does not have. `published` is the one that the last frame with
    /// it had.
    fn retire(&mut self, old: TextureToken, published: Option<TextureToken>) {
        if published != Some(old) {
            return self.release(old);
        }
        // Only a present hook that draws nothing for long gets this far. It reads the newest frame
        // only, so the oldest texture is long out of its sight.
        if self.retired.len() >= MAX_RETIRED {
            let (_, oldest) = self.retired.remove(0);
            self.release(oldest);
        }
        // The next frame is the first one without it.
        self.retired.push((self.epoch + 1, old));
    }

    /// Gives back what the GPU is done with.
    fn release_drawn(&mut self) {
        let drawn = self.slot.drawn_epoch();
        // They are in the order of their frames.
        while self
            .retired
            .first()
            .is_some_and(|&(epoch, _)| epoch <= drawn)
        {
            let (_, texture) = self.retired.remove(0);
            self.release(texture);
        }
    }

    fn release(&mut self, texture: TextureToken) {
        if let Err(error) = self.backend.release_texture(texture) {
            tracing::debug!(%error, "the backend does not take a texture back");
        }
    }

    /// Starts the backend if it does not run. It may have run before: then only the library is there.
    fn need_backend(&mut self, now: MonotonicUs) {
        if !self.config.enabled {
            self.fail("the configuration says so");
        } else if self.lifecycle.need(now) {
            self.start();
        }
    }

    fn start(&mut self) {
        let started = self.backend.start(&self.config, self.install.as_ref());
        if let Err(error) = started {
            self.fail(&error.to_string());
        }
    }

    /// Brings the backend to what the record says, once it can show pages.
    fn apply(&mut self, index: usize) {
        let record = &self.records[index];
        let (id, visible) = (record.page.id(), record.page.is_visible());
        if record.has_failed() || (!visible && !record.page.is_materialized()) {
            return;
        }
        if !record.page.is_materialized() {
            self.make_room();
            let record = &mut self.records[index];
            if let Err(error) = self.backend.create_page(id, record.page.descriptor()) {
                return self.fail_page(id, PageFailure::LoadError(error.to_string()));
            }
            record.set_loaded(true);
        }
        if let Err(error) = self.backend.set_visible(id, visible, self.area, 0) {
            tracing::warn!(page = %id, %error, "a page stays as it was");
        }
        for message in self.records[index].held.drain(..) {
            if let Err(error) = self.backend.send_message(id, &message) {
                tracing::warn!(page = %id, %error, "a message is lost");
            }
        }
    }

    /// Unloads the page that was shown least recently, if there are as many as may be. A hidden one
    /// goes before any that is still shown.
    fn make_room(&mut self) {
        if self.loaded().count() < self.config.max_pages as usize {
            return;
        }
        let order = |record: &Record| (record.page.is_visible(), record.hidden, record.shown);
        let Some(oldest) = self
            .loaded()
            .min_by_key(|&index| order(&self.records[index]))
        else {
            return;
        };
        let resource = self.records[oldest].page.resource();
        tracing::info!(
            resource,
            most = self.config.max_pages,
            "a page makes room for another"
        );
        self.unload(oldest);
        self.records[oldest].page.set_visible(false);
    }

    fn unload_idle(&mut self, now: MonotonicUs) {
        for index in 0..self.records.len() {
            if self.records[index].is_idle(self.config.idle_page_secs, now) {
                self.unload(index);
            }
        }
    }

    /// Takes a page from the backend. What its resource says of it stays.
    fn unload(&mut self, index: usize) {
        let record = &mut self.records[index];
        record.held.clear();
        if !record.page.is_materialized() {
            return;
        }
        record.set_loaded(false);
        self.unloads += 1;
        let page = record.page.id();
        self.forget_asked(page);
        self.lose_focus(page, FocusLoss::Revoked);
        if let Err(error) = self.backend.destroy_page(page) {
            tracing::warn!(%page, %error, "a page stays");
        }
        self.drop_unseen_view();
    }

    /// Releases everything but the library, which a process can load only once.
    fn drain(&mut self) {
        (0..self.records.len()).for_each(|index| self.unload(index));
        if let Err(error) = self.backend.drain() {
            tracing::warn!(%error, "the backend keeps what it has");
        }
        self.tell_all(UiState::Draining);
    }

    fn page_crashed(&mut self, page: PageId, now: MonotonicUs) {
        let Some(index) = self.records.iter().position(|it| it.page.id() == page) else {
            return;
        };
        let record = &mut self.records[index];
        // It was unloaded before the news came.
        if !record.page.is_materialized() {
            return;
        }
        if record.crashes_again(self.config.page_crash_window_secs, now) {
            return self.fail_page(page, PageFailure::Crashed);
        }
        let resource = record.page.resource();
        tracing::warn!(resource, "a page crashed and is loaded again");
        self.notices.push(UiNotice::Crashed(page));
        self.unload(index);
        self.apply(index);
    }

    fn fail_page(&mut self, page: PageId, reason: PageFailure) {
        let Some(index) = self.records.iter().position(|it| it.page.id() == page) else {
            return;
        };
        if self.records[index].has_failed() {
            return;
        }
        self.unload(index);
        let record = &mut self.records[index];
        record.set_failed();
        let resource = record.page.resource();
        tracing::warn!(resource, %reason, "a page is gone until its resource restarts");
        self.notices.push(UiNotice::Failed(page, reason));
    }

    /// Nothing of the pages is left. Those that are shown come back with the host page.
    fn host_crashed(&mut self, now: MonotonicUs) {
        if !self.lifecycle.host_crashed(now) {
            return self.fail("the host page crashed");
        }
        tracing::warn!("the host page crashed and is loaded again");
        // Its textures went with it. The backend still hears of each once no frame has it: it holds
        // handles of them.
        self.drop_view();
        self.revoke_focus();
        for index in 0..self.records.len() {
            self.forget_asked(self.records[index].page.id());
            let record = &mut self.records[index];
            if record.page.is_materialized() {
                record.set_loaded(false);
                self.unloads += 1;
                self.notices.push(UiNotice::Crashed(record.page.id()));
            }
        }
        self.start();
    }

    /// The client goes on without a UI.
    fn fail(&mut self, reason: &str) {
        if !self.lifecycle.fail() {
            return;
        }
        tracing::error!(reason, "no UI in this session");
        (0..self.records.len()).for_each(|index| self.unload(index));
        self.tell_all(UiState::Failed);
    }

    fn tell_all(&mut self, state: UiState) {
        let pages = self.records.iter().map(|record| record.page.id());
        let told: Vec<_> = pages.map(|page| self.unavailable(page, state)).collect();
        self.notices.extend(told);
    }

    /// What the script of `page` hears when no page is loaded.
    fn unavailable(&self, page: PageId, state: UiState) -> UiNotice {
        if self.no_sandbox && state == UiState::Failed {
            UiNotice::NoSandbox(page)
        } else {
            UiNotice::Unavailable(page, state)
        }
    }

    /// Takes the input from the game for a lease that waits for its page to be there.
    fn take_input(&mut self, now: MonotonicUs) {
        let Some(page) = self.focus.holder() else {
            return;
        };
        let is_there =
            |it: &Record| it.page.is_visible() && it.page.is_materialized() && !it.has_failed();
        if !self.record(page).is_some_and(is_there) {
            return;
        }
        match self.focus.capture(now) {
            Ok(false) => {}
            Ok(true) => self.tell_focus(Some(page)),
            Err(error) => {
                tracing::warn!(%page, %error, "a page does not get the keyboard");
                self.notices
                    .push(UiNotice::FocusLost(page, FocusLoss::Revoked));
            }
        }
    }

    /// The focus of `page` ends, without its script having asked.
    fn lose_focus(&mut self, page: PageId, why: FocusLoss) {
        if self.focus.holder() == Some(page) {
            self.release_focus();
            self.notices.push(UiNotice::FocusLost(page, why));
        }
    }

    fn owner(&self, page: PageId) -> Option<&str> {
        self.page(page).map(UiPage::resource)
    }

    fn release_focus(&mut self) {
        if self.focus.release() {
            self.tell_focus(None);
        }
    }

    fn tell_focus(&mut self, page: Option<PageId>) {
        if let Err(error) = self.backend.set_focus(page) {
            tracing::warn!(%error, "the browser keeps its focus");
        }
    }

    fn answer(&mut self) {
        for Reply { page, seq, body } in std::mem::take(&mut self.replies) {
            // A question of the backend goes back under its number, one of `request` under the
            // bridge's.
            let mut asked = self.asked.iter();
            let found = asked.position(|it| (it.page, it.seq) == (page, seq));
            let number = found.map_or(seq, |index| self.asked.swap_remove(index).number);
            self.reply(page, number, &body);
        }
    }

    fn reply(&mut self, page: PageId, number: u32, body: &[u8]) {
        if let Err(error) = self.backend.reply(page, number, body) {
            tracing::warn!(%page, number, %error, "a page gets no answer");
        }
    }

    fn loaded(&self) -> impl Iterator<Item = usize> + '_ {
        (0..self.records.len()).filter(|&index| self.records[index].page.is_materialized())
    }

    fn record(&self, page: PageId) -> Option<&Record> {
        self.records.iter().find(|it| it.page.id() == page)
    }
}

impl UiNotice {
    /// The page it is about.
    pub fn page(&self) -> PageId {
        match self {
            Self::Asked(UiEvent::Callback { page, .. })
            | Self::FocusLost(page, _)
            | Self::Overloaded(page)
            | Self::Crashed(page)
            | Self::Failed(page, _)
            | Self::Unavailable(page, _)
            | Self::NoSandbox(page) => *page,
            Self::Asked(_) => PageId::HOST,
        }
    }
}
