//! What client scripts do with the page of their resource (ui.md §5 and §6): through the bridge to
//! whatever draws it, and back.

use std::collections::BTreeMap;
use std::sync::Arc;

use sixm_game_api::{Game, Input, InputEvent, Key, MouseButton};
use sixm_scripting::api::{
    self, CallbackId, Caller, ErrorKind, HandlerId, HostError, HostResult, Scalar, Ui,
};
use sixm_scripting::{LuaHost, ScriptBackend, Ticket};
use sixm_security::ResourceId;
use sixm_telemetry::Clock;
use sixm_ui::{
    CallbackError, CallbackName, InputRouter, PageDescriptor, PageId, PaintCounts, Screen, UiEvent,
    UiInput, UiNotice, UiService, UiState,
};

use super::game::GameApi;

/// The events a script gets about its page (ui.md §6 and §8).
const OVERLOADED: &str = "ui:bridge_overloaded";
const CRASHED: &str = "ui:page_crashed";
const FAILED: &str = "ui:page_failed";
const UNAVAILABLE: &str = "ui:unavailable";
const FOCUS_LOST: &str = "ui:focus_lost";

/// Events of the input taken in one frame.
const MAX_INPUT: usize = 256;

/// The input hook of the game, as the pages take it over.
pub(super) struct Hook(pub Arc<dyn Game>);

impl InputRouter for Hook {
    fn set_capture(&mut self, captured: bool) -> sixm_ui::Result<()> {
        let input = self.0.input();
        let done = match captured {
            true => input.capture(),
            false => input.release(),
        };
        done.map_err(|error| sixm_ui::Error::Backend(error.to_string()))
    }

    fn escape_down(&mut self) -> bool {
        self.0.input().is_down(Key::ESCAPE)
    }

    fn is_captured(&mut self) -> bool {
        self.0.input().captured()
    }
}

/// The pages of the resources that run.
pub(super) struct Pages {
    service: UiService,
    clock: Arc<dyn Clock>,
    pages: Vec<Open>,
    asked: Vec<Asked>,
    notices: Vec<UiNotice>,
    input: Vec<InputEvent>,
    counted: PaintCounts,
}

struct Open {
    id: PageId,
    resource: ResourceId,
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

/// The event for the script of a page, and why, where there is more than one reason.
fn event_of(notice: &UiNotice) -> Option<(&'static str, Option<&'static str>)> {
    match notice {
        UiNotice::Asked(_) => None,
        UiNotice::FocusLost(_, why) => Some((FOCUS_LOST, Some(why.code()))),
        UiNotice::Overloaded(_) => Some((OVERLOADED, None)),
        UiNotice::Crashed(_) => Some((CRASHED, None)),
        UiNotice::Failed(_, reason) => Some((FAILED, Some(reason.code()))),
        UiNotice::Unavailable(_, UiState::Failed) => Some((UNAVAILABLE, Some("failed"))),
        UiNotice::Unavailable(..) => Some((UNAVAILABLE, Some("idle"))),
        UiNotice::NoSandbox(_) => Some((UNAVAILABLE, Some("sandbox_not_enforced"))),
    }
}

impl Pages {
    pub fn new(service: UiService, clock: Arc<dyn Clock>) -> Self {
        Self {
            service,
            clock,
            pages: Vec::new(),
            asked: Vec::new(),
            notices: Vec::new(),
            input: Vec::with_capacity(MAX_INPUT),
            counted: PaintCounts::default(),
        }
    }

    pub fn draw_on(&mut self, screen: &Screen) {
        self.service.draw_on(screen);
    }

    /// What was painted since the last call.
    pub fn painted(&mut self) -> PaintCounts {
        let now = self.service.paint_counts();
        let before = std::mem::replace(&mut self.counted, now);
        PaintCounts {
            paints: now.paints - before.paints,
            dropped: now.dropped - before.dropped,
        }
    }

    /// The page of the resource that calls. The service hears of it with its first call, so a resource
    /// that never uses its page costs nothing.
    fn of(&mut self, caller: &Caller) -> HostResult<usize> {
        let mut pages = self.pages.iter();
        if let Some(index) = pages.position(|it| it.resource == caller.id()) {
            return Ok(index);
        }
        let now = self.clock.monotonic_us();
        let started = self.service.resource_started(describe(caller)?, now);
        let id = started
            .map_err(|error| HostError::new(ErrorKind::InvalidArgument, error.to_string()))?;
        self.pages.push(Open {
            id,
            resource: caller.id(),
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

    fn send(&mut self, caller: &Caller, payload: &[u8]) -> HostResult<()> {
        let index = self.of(caller)?;
        let page = self.pages[index].id;
        let now = self.clock.monotonic_us();
        let sent = self.service.send_message(page, payload, now);
        sent.map_err(|error| match error {
            CallbackError::ResourceStopped => HostError::new(
                ErrorKind::NotFound,
                "the page is not loaded: show it with SetNuiPageVisible first",
            ),
            error => refused(error),
        })
    }

    fn focus(&mut self, caller: &Caller, has_focus: bool, has_cursor: bool) -> HostResult<()> {
        let index = self.of(caller)?;
        let now = self.clock.monotonic_us();
        let page = self.pages[index].id;
        self.service.set_focus(page, has_focus, has_cursor, now);
        Ok(())
    }

    /// Hands what the hook took from the game to the page that has the input.
    fn pass_input(&mut self, input: &dyn Input) {
        let mut events = std::mem::take(&mut self.input);
        input.drain(&mut events);
        for event in events.drain(..) {
            let taken = self.taken(event);
            self.service.input(taken);
        }
        self.input = events;
    }

    fn taken(&mut self, event: InputEvent) -> UiInput {
        let at = self.service.pointer();
        let key = |Key(code), down| UiInput::Key { code, down };
        let button = |button, down| UiInput::Button {
            button: match button {
                MouseButton::Left => sixm_ui::MouseButton::Left,
                MouseButton::Right => sixm_ui::MouseButton::Right,
                MouseButton::Middle => sixm_ui::MouseButton::Middle,
                MouseButton::Back => sixm_ui::MouseButton::Back,
                MouseButton::Forward => sixm_ui::MouseButton::Forward,
            },
            down,
            at,
        };
        match event {
            InputEvent::KeyDown(code) => key(code, true),
            InputEvent::KeyUp(code) => key(code, false),
            InputEvent::MouseButtonDown(it) => button(it, true),
            InputEvent::MouseButtonUp(it) => button(it, false),
            InputEvent::MouseMove { dx, dy } => UiInput::Move {
                at: self.service.move_pointer(dx, dy),
            },
            InputEvent::MouseWheel { delta } => UiInput::Wheel { delta, at },
        }
    }

    fn show(&mut self, caller: &Caller, visible: bool) -> HostResult<()> {
        let index = self.of(caller)?;
        let now = self.clock.monotonic_us();
        self.service.set_visible(self.pages[index].id, visible, now);
        Ok(())
    }

    /// Takes what a page posted to `https://<host>/__callback/<name>`. The number is the one of the
    /// reply, which the backend gets.
    pub fn request(
        &mut self,
        host: &str,
        name: &str,
        body: &[u8],
    ) -> Result<(UiEvent, PageId, u32), CallbackError> {
        let now = self.clock.monotonic_us();
        let event = self.service.request(host, name, body, now)?;
        match event {
            UiEvent::Callback { page, seq, .. } => Ok((event, page, seq)),
            _ => Err(CallbackError::UnknownCallback),
        }
    }

    /// The session is over: the pages go, and what draws them ends.
    pub fn leave(mut self) {
        if let Err(error) = self.service.shutdown() {
            tracing::warn!(%error, "the browser does not end");
        }
    }

    /// Takes what happened to the pages since the last frame.
    pub fn begin(&mut self, host: &mut LuaHost, input: &dyn Input) {
        self.pass_input(input);
        let mut notices = std::mem::take(&mut self.notices);
        self.service.tick(self.clock.monotonic_us(), &mut notices);
        for notice in notices.drain(..) {
            if let Some((event, reason)) = event_of(&notice) {
                self.tell(host, notice.page(), event, reason);
            } else if let UiNotice::Asked(event) = notice {
                self.take(host, event);
            }
        }
        self.notices = notices;
    }

    fn tell(&self, host: &mut LuaHost, page: PageId, event: &str, reason: Option<&str>) {
        let Some(page) = self.pages.iter().find(|it| it.id == page) else {
            return;
        };
        let reason = reason.map(|reason| ("reason".into(), Scalar::Text(reason.to_owned())));
        let payload = api::Payload {
            fields: reason.into_iter().collect(),
        };
        // It may have no room for one more event, and the log told already.
        let _ = host.dispatch_event(page.resource, event, &payload, None);
    }

    /// Hands the question of a page to its script.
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
            pages.service.complete_callback(page, seq, Err(error));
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
                let resource = self.service.page(page).map(|page| page.resource());
                tracing::warn!(resource, callback = %name, %error, "a page is refused");
                answer(self, error_code);
            }
        }
    }

    /// Answers what the scripts are done with, and clears away what resources that stopped have
    /// left.
    pub fn end(&mut self, host: &mut LuaHost) {
        let service = &mut self.service;
        self.asked.retain(|asked| {
            let answer = host.answer_for_page(asked.resource, &asked.name, asked.ticket);
            let Some(answer) = answer else {
                return host.vm(asked.resource).is_some();
            };
            let answer = answer.as_deref().ok_or(CallbackError::HandlerError);
            service.complete_callback(asked.page, asked.seq, answer);
            false
        });
        self.pages.retain(|page| {
            let is_running = host.vm(page.resource).is_some();
            if !is_running {
                service.resource_stopped(page.id);
            }
            is_running
        });
    }
}

impl GameApi {
    /// Does `work` on the pages. A client without a browser says so once and leaves it undone, and
    /// its scripts go on (ui.md §9). `false` then.
    fn with_pages(&self, work: impl FnOnce(&mut Pages) -> HostResult<()>) -> HostResult<bool> {
        match &mut *self.pages() {
            Some(pages) => work(pages).map(|()| true),
            None => {
                self.told_no_pages.call_once(|| {
                    tracing::warn!(
                        "this client shows no pages: what scripts do with them is dropped"
                    );
                });
                Ok(false)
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
        // Nobody keeps the handler of a callback that no page can call.
        if !matches!(registered, Ok(true)) {
            caller.release(handler);
        }
        registered.map(|_| CallbackId(handler.0))
    }

    fn send(&self, caller: &Caller, message: api::Payload) -> HostResult<()> {
        let payload = caller.page()?.message(&message)?;
        self.with_pages(|pages| pages.send(caller, &payload))?;
        Ok(())
    }

    fn set_focus(&self, caller: &Caller, has_focus: bool, has_cursor: bool) -> HostResult<()> {
        caller.page()?;
        self.with_pages(|pages| pages.focus(caller, has_focus, has_cursor))?;
        Ok(())
    }

    fn set_page_visible(&self, caller: &Caller, visible: bool) -> HostResult<()> {
        caller.page()?;
        self.with_pages(|pages| pages.show(caller, visible))?;
        Ok(())
    }
}
