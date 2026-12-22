//! What client scripts do with the page of their resource (ui.md §5 and §6): through the bridge to
//! whatever draws it, and back.

use std::collections::BTreeMap;
use std::sync::Arc;

use sixm_scripting::api::{
    self, CallbackId, Caller, ErrorKind, HandlerId, HostError, HostResult, Ui,
};
use sixm_scripting::{LuaHost, ScriptBackend, Ticket};
use sixm_security::ResourceId;
use sixm_telemetry::Clock;
use sixm_ui::{
    Bridge, CallbackError, CallbackName, CssRect, Envelope, PageDescriptor, PageId, Reply,
    UiBackend, UiConfig, UiEvent,
};

use super::game::GameApi;

/// The event a script gets when too much was dropped (ui.md §6).
const OVERLOADED: &str = "ui:bridge_overloaded";

/// The pages of the resources that run.
pub(super) struct Pages {
    backend: Box<dyn UiBackend>,
    bridge: Bridge,
    clock: Arc<dyn Clock>,
    /// Where a page is: all of the picture.
    area: CssRect,
    pages: Vec<Open>,
    asked: Vec<Asked>,
    /// How many pages there were.
    made: u32,
    replies: Vec<Reply>,
}

struct Open {
    id: PageId,
    resource: ResourceId,
    descriptor: PageDescriptor,
    /// Whether the backend has it. It does from the first time a script shows it.
    is_made: bool,
    handlers: BTreeMap<String, HandlerId>,
}

/// A question of a page that a script works on.
struct Asked {
    page: PageId,
    seq: u32,
    resource: ResourceId,
    name: String,
    ticket: Ticket,
}

fn refused(error: CallbackError) -> HostError {
    let kind = match error {
        CallbackError::UnknownCallback | CallbackError::ResourceStopped => ErrorKind::NotFound,
        CallbackError::InvalidPayload(_) => ErrorKind::InvalidArgument,
        CallbackError::Busy | CallbackError::RateLimited => ErrorKind::RateLimited,
        CallbackError::HandlerError => ErrorKind::GameUnavailable,
    };
    HostError::new(kind, format!("{}: {error}", error.code()))
}

fn failed(error: sixm_ui::Error) -> HostError {
    HostError::new(ErrorKind::GameUnavailable, error.to_string())
}

fn describe(caller: &Caller) -> HostResult<PageDescriptor> {
    let page = caller.page()?;
    let callbacks = page.callbacks().map(CallbackName::new);
    let callbacks = callbacks.collect::<sixm_ui::Result<_>>();
    let descriptor = callbacks.and_then(|callbacks| {
        let resource = caller.resource().as_str();
        PageDescriptor::new(
            resource,
            page.file(),
            page.files().to_vec(),
            callbacks,
            false,
        )
    });
    descriptor.map_err(|error| HostError::new(ErrorKind::InvalidArgument, error.to_string()))
}

impl Pages {
    pub fn new(
        backend: Box<dyn UiBackend>,
        config: &UiConfig,
        area: CssRect,
        clock: Arc<dyn Clock>,
    ) -> Self {
        Self {
            backend,
            bridge: Bridge::new(config),
            clock,
            area,
            pages: Vec::new(),
            asked: Vec::new(),
            made: 0,
            replies: Vec::new(),
        }
    }

    /// The page of the resource that calls. The bridge opens with its first call.
    fn of(&mut self, caller: &Caller) -> HostResult<usize> {
        let mut pages = self.pages.iter();
        if let Some(index) = pages.position(|it| it.resource == caller.id()) {
            return Ok(index);
        }
        let descriptor = describe(caller)?;
        self.made += 1;
        let id = PageId::new(self.made);
        let now = self.clock.monotonic_us();
        self.replies.extend(self.bridge.open(id, &descriptor, now));
        self.pages.push(Open {
            id,
            resource: caller.id(),
            descriptor,
            is_made: false,
            handlers: BTreeMap::new(),
        });
        Ok(self.pages.len() - 1)
    }

    fn register(&mut self, caller: &Caller, name: &str, handler: HandlerId) -> HostResult<()> {
        let index = self.of(caller)?;
        let before = self.pages[index].handlers.insert(name.to_owned(), handler);
        if let Some(before) = before.filter(|before| *before != handler) {
            caller.release(before);
        }
        Ok(())
    }

    fn send(&mut self, caller: &Caller, message: &api::Payload) -> HostResult<()> {
        let payload = caller.page()?.message(message)?;
        let index = self.of(caller)?;
        let envelope = Envelope::from_script(caller.resource().as_str(), &payload);
        let sent = self.bridge.send(&envelope, self.clock.monotonic_us());
        let sent = sent.map_err(refused)?;
        let sent = self.backend.send_message(self.pages[index].id, &sent);
        sent.map(|_| ()).map_err(failed)
    }

    fn show(&mut self, caller: &Caller, visible: bool) -> HostResult<()> {
        let index = self.of(caller)?;
        let page = &mut self.pages[index];
        if !page.is_made {
            if !visible {
                return Ok(());
            }
            self.backend.create_page(&page.descriptor).map_err(failed)?;
            page.is_made = true;
        }
        let shown = self.backend.set_visible(page.id, visible, self.area, 0);
        shown.map_err(failed)
    }

    /// Takes what a page posted to `https://<host>/__callback/<name>`. The number is the one of the
    /// reply, which the backend gets.
    pub fn request(
        &mut self,
        host: &str,
        name: &str,
        body: &[u8],
    ) -> Result<(UiEvent, PageId, u32), CallbackError> {
        let envelope = Envelope::from_request(host, name, body);
        let event = self.bridge.call(&envelope, self.clock.monotonic_us())?;
        match event {
            UiEvent::Callback { page, seq, .. } => Ok((event, page, seq)),
            _ => Err(CallbackError::UnknownCallback),
        }
    }

    /// Takes what the backend saw since the last frame.
    pub fn begin(&mut self, host: &mut LuaHost) {
        let mut events = Vec::new();
        if let Err(error) = self.backend.drain_events(&mut events) {
            tracing::warn!(%error, "no events of pages");
        }
        for event in events {
            self.take(host, event);
        }
    }

    /// Hands the question of a page to its script. What else happens to a page is for the service
    /// that keeps it.
    pub fn take(&mut self, host: &mut LuaHost, event: UiEvent) {
        let UiEvent::Callback {
            page,
            seq,
            name,
            payload,
        } = event
        else {
            return;
        };
        let answer = |pages: &mut Self, error| {
            pages
                .replies
                .extend(pages.bridge.complete(page, seq, Err(error)));
        };
        let Some(open) = self.pages.iter().find(|it| it.id == page) else {
            return;
        };
        let resource = open.resource;
        // The manifest declares it, and no script answers.
        let Some(&handler) = open.handlers.get(name.as_str()) else {
            return answer(self, CallbackError::UnknownCallback);
        };
        match host.ask_for_page(resource, &name, handler, &payload) {
            Ok(ticket) => self.asked.push(Asked {
                page,
                seq,
                resource,
                name: name.to_string(),
                ticket,
            }),
            Err(error) => {
                let error_code = match error.kind {
                    ErrorKind::BudgetExceeded => CallbackError::Busy,
                    _ => CallbackError::InvalidPayload("not what the manifest declares"),
                };
                let resource = &*open.descriptor.resource;
                tracing::warn!(resource, callback = %name, %error, "a page is refused");
                answer(self, error_code);
            }
        }
    }

    /// Answers what the scripts are done with, and clears away what resources that stopped have
    /// left.
    pub fn end(&mut self, host: &mut LuaHost) {
        let bridge = &mut self.bridge;
        let replies = &mut self.replies;
        self.asked.retain(|asked| {
            let answer = host.answer_for_page(asked.resource, &asked.name, asked.ticket);
            let Some(answer) = answer else {
                return host.vm(asked.resource).is_some();
            };
            let answer = answer.as_deref().ok_or(CallbackError::HandlerError);
            replies.extend(bridge.complete(asked.page, asked.seq, answer));
            false
        });
        bridge.expire(self.clock.monotonic_us(), replies);
        for id in bridge.take_overloaded() {
            let Some(page) = self.pages.iter().find(|it| it.id == id) else {
                continue;
            };
            let nothing = api::Payload { fields: Vec::new() };
            // It has no room for one more event, and the log told already.
            let _ = host.dispatch_event(page.resource, OVERLOADED, &nothing, None);
        }
        self.pages.retain(|page| {
            let is_running = host.vm(page.resource).is_some();
            if !is_running {
                replies.extend(bridge.close(page.id));
                if page.is_made
                    && let Err(error) = self.backend.destroy_page(page.id)
                {
                    tracing::warn!(page = %page.id, %error, "a page stays");
                }
            }
            is_running
        });
        for Reply { page, seq, body } in replies.drain(..) {
            if let Err(error) = self.backend.reply(page, seq, &body) {
                tracing::warn!(%page, seq, %error, "a page gets no answer");
            }
        }
    }
}

impl GameApi {
    fn with_pages<T>(&self, work: impl FnOnce(&mut Pages) -> HostResult<T>) -> HostResult<T> {
        match &mut *self.pages() {
            Some(pages) => work(pages),
            None => {
                let why = "this client shows no pages";
                Err(HostError::new(ErrorKind::GameUnavailable, why))
            }
        }
    }
}

impl Ui for GameApi {
    fn register_callback(
        &self,
        caller: &Caller,
        name: &str,
        handler: HandlerId,
    ) -> HostResult<CallbackId> {
        let registered = caller
            .page_with(name)
            .and_then(|_| self.with_pages(|pages| pages.register(caller, name, handler)));
        if let Err(error) = registered {
            caller.release(handler);
            return Err(error);
        }
        Ok(CallbackId(handler.0))
    }

    fn send(&self, caller: &Caller, message: api::Payload) -> HostResult<()> {
        self.with_pages(|pages| pages.send(caller, &message))
    }

    /// Nobody can hold the keyboard yet: the lease of ui.md §7 comes with the input hook.
    fn set_focus(&self, caller: &Caller, _has_focus: bool, _has_cursor: bool) -> HostResult<()> {
        self.with_pages(|pages| pages.of(caller).map(|_| ()))
    }

    fn set_page_visible(&self, caller: &Caller, visible: bool) -> HostResult<()> {
        self.with_pages(|pages| pages.show(caller, visible))
    }
}
