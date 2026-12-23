//! The one thing the client talks to for the pages of its resources (ui.md §2): it starts and stops
//! the backend, decides which pages are loaded, and holds the bridge to them.

mod record;

use sixm_telemetry::MonotonicUs;

use crate::backend::{CefInstallInfo, CssRect, PageFailure, UiBackend, UiEvent};
use crate::bridge::{Bridge, CallbackError, Envelope, Reply};
use crate::config::UiConfig;
use crate::error::Result;
use crate::lifecycle::{Lifecycle, Step, UiState};
use crate::page::{PageDescriptor, PageId, UiPage};
use record::Record;

/// What the script of a resource has to hear about its page.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum UiNotice {
    /// The page asks something: always a [`UiEvent::Callback`].
    Asked(UiEvent),
    /// `ui:bridge_overloaded`: too much was dropped.
    Overloaded(PageId),
    /// `ui:page_crashed`: the page is loaded again, and knows nothing any more.
    Crashed(PageId),
    /// `ui:page_failed`: the page is gone until its resource restarts.
    Failed(PageId, PageFailure),
    /// `ui:unavailable`: no page of any resource is loaded. After `Draining` the next one that is
    /// shown brings them back, after `Failed` nothing does.
    Unavailable(PageId, UiState),
}

/// The pages of the resources that run, and the backend that shows them.
pub struct UiService {
    backend: Box<dyn UiBackend>,
    config: UiConfig,
    install: Option<CefInstallInfo>,
    /// Where a page is: all of the picture.
    area: CssRect,
    bridge: Bridge,
    lifecycle: Lifecycle,
    records: Vec<Record>,
    /// How many pages there were.
    made: u32,
    /// How many times one was shown.
    shows: u64,
    notices: Vec<UiNotice>,
    replies: Vec<Reply>,
    events: Vec<UiEvent>,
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
            bridge: Bridge::new(&config),
            lifecycle: Lifecycle::new(&config),
            config,
            records: Vec::new(),
            made: 0,
            shows: 0,
            notices: Vec::new(),
            replies: Vec::new(),
            events: Vec::new(),
        }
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
            self.notices.push(UiNotice::Unavailable(id, state));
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
        if visible {
            self.need_backend(now);
        }
        if self.state() == UiState::Running {
            self.apply(index);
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
        let mut events = std::mem::take(&mut self.events);
        if let Err(error) = self.backend.drain_events(&mut events) {
            tracing::warn!(%error, "no events of pages");
        }
        for event in events.drain(..) {
            self.take(event, now);
        }
        self.events = events;

        self.unload_idle(now);
        let loaded = self.loaded().count();
        match self.lifecycle.tick(loaded, now) {
            Step::Nothing => {}
            Step::Drain => self.drain(),
            Step::GiveUp => self.fail("the host page did not load in time"),
        }
        self.bridge.expire(now, &mut self.replies);
        self.answer();
        let overloaded = self.bridge.take_overloaded();
        self.notices
            .extend(overloaded.into_iter().map(UiNotice::Overloaded));
        notices.append(&mut self.notices);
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
            } => self.fail(&reason.to_string()),
            UiEvent::Crashed { page: PageId::HOST } => self.host_crashed(now),
            UiEvent::PageFailed { page, reason } => self.fail_page(page, reason),
            UiEvent::Crashed { page } => self.page_crashed(page, now),
            UiEvent::Callback { .. } => self.notices.push(UiNotice::Asked(event)),
            // The backend counts them.
            UiEvent::PageLoaded { .. } | UiEvent::CpuPaintDropped { .. } => {}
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
        let page = record.page.id();
        if let Err(error) = self.backend.destroy_page(page) {
            tracing::warn!(%page, %error, "a page stays");
        }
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
        for record in &mut self.records {
            if record.page.is_materialized() {
                record.set_loaded(false);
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
        let told = pages.map(|page| UiNotice::Unavailable(page, state));
        self.notices.extend(told);
    }

    fn answer(&mut self) {
        for Reply { page, seq, body } in self.replies.drain(..) {
            if let Err(error) = self.backend.reply(page, seq, &body) {
                tracing::warn!(%page, seq, %error, "a page gets no answer");
            }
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
            | Self::Overloaded(page)
            | Self::Crashed(page)
            | Self::Failed(page, _)
            | Self::Unavailable(page, _) => *page,
            Self::Asked(_) => PageId::HOST,
        }
    }
}
