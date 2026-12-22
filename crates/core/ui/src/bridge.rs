//! Between the script of a resource and its page: the envelope, who may say what, and how much
//! (ui.md §6).
//!
//! What a page says is not trusted. Who it is comes from the host of its URL, and which call it is
//! from the number given here. Whatever is refused is refused before it is parsed or copied.

mod json;
pub mod limits;
pub mod route;

use sixm_telemetry::MonotonicUs;

pub use json::MAX_DEPTH;
pub use route::{CallbackError, reply};

use crate::backend::{Payload, UiEvent};
use crate::config::UiConfig;
use crate::page::{CallbackName, PageDescriptor, PageId};
use limits::{CALLBACK_BYTES_PER_SEC, Drops, Quota, SEND_BYTES_PER_SEC};
use route::Open;

/// The version of the envelope.
pub const ENVELOPE_VERSION: u16 = 1;

/// Which way a message goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// From the script to its page.
    Send,
    /// From the page to its script.
    Callback,
}

impl Kind {
    fn as_str(self) -> &'static str {
        match self {
            Self::Send => "send",
            Self::Callback => "callback",
        }
    }
}

/// A message as it arrived, before anything of it is believed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Envelope<'a> {
    /// The version its sender speaks.
    pub version: u16,
    /// What it says it is.
    pub kind: Kind,
    /// The resource it is from: that of the script, or the host of the URL without `.sixm`.
    pub resource: &'a str,
    /// The callback, for one.
    pub name: Option<&'a str>,
    /// JSON.
    pub payload: &'a [u8],
}

impl<'a> Envelope<'a> {
    /// What a page posted to `https://<host>/__callback/<name>`.
    pub fn from_request(host: &'a str, name: &'a str, body: &'a [u8]) -> Self {
        Self {
            version: ENVELOPE_VERSION,
            kind: Kind::Callback,
            // Another host is no resource, and is refused as one that does not run.
            resource: host.strip_suffix(".sixm").unwrap_or(""),
            name: Some(name),
            payload: body,
        }
    }

    /// What a script gives to `SendNUIMessage`.
    pub fn from_script(resource: &'a str, payload: &'a [u8]) -> Self {
        Self {
            version: ENVELOPE_VERSION,
            kind: Kind::Send,
            resource,
            name: None,
            payload,
        }
    }

    /// The JSON the other side gets.
    fn write(&self, seq: u32) -> Vec<u8> {
        let (version, kind) = (self.version, self.kind.as_str());
        // A name of a resource or a callback has no letter that JSON would want escaped.
        let mut out = format!(
            "{{\"v\":{version},\"seq\":{seq},\"resource\":\"{}\",\"kind\":\"{kind}\",",
            self.resource
        );
        if let Some(name) = self.name {
            out.push_str("\"name\":\"");
            out.push_str(name);
            out.push_str("\",");
        }
        out.push_str("\"payload\":");
        let mut out = out.into_bytes();
        out.reserve_exact(self.payload.len() + 1);
        out.extend_from_slice(self.payload);
        out.push(b'}');
        out
    }
}

/// The answer to a callback, for the page that waits for it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Reply {
    /// The page that called.
    pub page: PageId,
    /// Which of its calls it is.
    pub seq: u32,
    /// The body of the response.
    pub body: Vec<u8>,
}

/// One resource with a page.
#[derive(Debug)]
struct Lane {
    page: PageId,
    resource: String,
    callbacks: Vec<CallbackName>,
    /// The number of the last message, both ways.
    seq: u32,
    sends: Quota,
    calls: Quota,
    open: Open,
    drops: Drops,
}

/// The bridge of all resources of a client. None of them can use up what another one has.
#[derive(Debug)]
pub struct Bridge {
    max_message_bytes: usize,
    max_send_per_sec: u32,
    max_callback_per_sec: u32,
    lanes: Vec<Lane>,
    /// Resources whose script has to hear `ui:bridge_overloaded`.
    overloaded: Vec<PageId>,
}

impl Bridge {
    /// No resource has a page yet.
    pub fn new(config: &UiConfig) -> Self {
        Self {
            max_message_bytes: config.max_message_bytes,
            max_send_per_sec: config.max_send_per_sec,
            max_callback_per_sec: config.max_callback_per_sec,
            lanes: Vec::new(),
            overloaded: Vec::new(),
        }
    }

    /// Opens the bridge of a resource that started. One of the same name has restarted, and gives
    /// what is left to answer of its last run.
    pub fn open(
        &mut self,
        page: PageId,
        descriptor: &PageDescriptor,
        now: MonotonicUs,
    ) -> Vec<Reply> {
        let last = self
            .lanes
            .iter()
            .find(|it| it.resource == descriptor.resource);
        let left = last.map(|it| it.page).map(|last| self.close(last));
        self.lanes.push(Lane {
            page,
            resource: descriptor.resource.clone(),
            callbacks: descriptor.callbacks.clone(),
            seq: 0,
            sends: Quota::full(self.max_send_per_sec, SEND_BYTES_PER_SEC, now),
            calls: Quota::full(self.max_callback_per_sec, CALLBACK_BYTES_PER_SEC, now),
            open: Open::default(),
            drops: Drops::default(),
        });
        left.unwrap_or_default()
    }

    /// Closes the bridge of a resource that stopped. Its page gets `resource_stopped` for everything
    /// it waits for.
    pub fn close(&mut self, page: PageId) -> Vec<Reply> {
        self.overloaded.retain(|it| *it != page);
        let Some(index) = self.lanes.iter().position(|it| it.page == page) else {
            return Vec::new();
        };
        let lane = self.lanes.swap_remove(index);
        let stopped = |seq| failed(page, seq, CallbackError::ResourceStopped);
        lane.open.all().map(stopped).collect()
    }

    /// Takes a message of a script, and gives the envelope for its page.
    pub fn send(
        &mut self,
        message: &Envelope<'_>,
        now: MonotonicUs,
    ) -> Result<Vec<u8>, CallbackError> {
        self.pass(Kind::Send, message, now, |lane| message.write(lane.seq))
    }

    /// Takes the request of a page, and gives the event for its script. The page waits until
    /// [`complete`](Self::complete), [`expire`](Self::expire) or [`close`](Self::close) gives a reply.
    /// The body of a refusal is [`reply`] with the number 0.
    pub fn call(
        &mut self,
        message: &Envelope<'_>,
        now: MonotonicUs,
    ) -> Result<UiEvent, CallbackError> {
        let name = message.name.unwrap_or("");
        let event = self.pass(Kind::Callback, message, now, |lane| {
            let declared = lane.callbacks.iter().find(|it| it.as_str() == name)?;
            lane.open.add(lane.seq, now);
            Some(UiEvent::Callback {
                page: lane.page,
                seq: lane.seq,
                name: declared.clone(),
                payload: Payload::from_bytes(message.payload),
            })
        });
        event?.ok_or(CallbackError::UnknownCallback)
    }

    /// Checks a message that has to be of `kind`, gives it a number and hands it on, or counts it as
    /// dropped.
    fn pass<T>(
        &mut self,
        kind: Kind,
        message: &Envelope<'_>,
        now: MonotonicUs,
        done: impl FnOnce(&mut Lane) -> T,
    ) -> Result<T, CallbackError> {
        let most = self.max_message_bytes;
        let mut lanes = self.lanes.iter_mut();
        let lane = lanes.find(|it| it.resource == message.resource);
        let lane = lane.ok_or(CallbackError::ResourceStopped)?;
        let Err(error) = lane.admit(kind, message, most, now) else {
            lane.seq = lane.seq.wrapping_add(1);
            return Ok(done(lane));
        };
        let is_over = matches!(error, CallbackError::Busy | CallbackError::RateLimited);
        let tell = lane.drops.add(is_over, now);
        if let Some(count) = tell.log {
            let (resource, kind) = (&*lane.resource, kind.as_str());
            tracing::warn!(resource, kind, count, code = error.code(), %error, "ui messages dropped");
        }
        if tell.script {
            self.overloaded.push(lane.page);
        }
        Err(error)
    }

    /// Answers a callback with what its script gave: JSON, or why there is none. `None` when nobody
    /// waits for it any more.
    pub fn complete(
        &mut self,
        page: PageId,
        seq: u32,
        answer: Result<&[u8], CallbackError>,
    ) -> Option<Reply> {
        let lane = self.lanes.iter_mut().find(|it| it.page == page)?;
        if !lane.open.close(seq) {
            return None;
        }
        let fits =
            |answer: &&[u8]| answer.len() <= self.max_message_bytes && json::check(answer).is_ok();
        let answer = answer.and_then(|it| Some(it).filter(fits).ok_or(CallbackError::HandlerError));
        let body = reply(seq, answer);
        Some(Reply { page, seq, body })
    }

    /// Gives up the callbacks whose scripts take longer than 5 s. To be called in every frame.
    pub fn expire(&mut self, now: MonotonicUs, replies: &mut Vec<Reply>) {
        for lane in &mut self.lanes {
            let page = lane.page;
            let expired = lane.open.expired(now);
            replies.extend(expired.map(|seq| failed(page, seq, CallbackError::Busy)));
        }
    }

    /// Takes the pages whose scripts have to hear `ui:bridge_overloaded`.
    pub fn take_overloaded(&mut self) -> Vec<PageId> {
        std::mem::take(&mut self.overloaded)
    }

    /// How many messages of a resource were dropped since it started.
    pub fn dropped(&self, page: PageId) -> u64 {
        let lane = self.lanes.iter().find(|it| it.page == page);
        lane.map_or(0, |lane| lane.drops.total())
    }
}

fn failed(page: PageId, seq: u32, error: CallbackError) -> Reply {
    let body = reply(seq, Err(error));
    Reply { page, seq, body }
}

impl Lane {
    /// The cheap checks come first, and nothing is read that is over a limit.
    fn admit(
        &mut self,
        kind: Kind,
        message: &Envelope<'_>,
        most: usize,
        now: MonotonicUs,
    ) -> Result<(), CallbackError> {
        if message.version != ENVELOPE_VERSION {
            return Err(CallbackError::InvalidPayload(
                "another version of the envelope",
            ));
        }
        if message.kind != kind || message.name.is_some() != (kind == Kind::Callback) {
            return Err(CallbackError::InvalidPayload("the wrong direction"));
        }
        if message.payload.len() > most {
            return Err(CallbackError::InvalidPayload("the message is too long"));
        }
        let quota = match kind {
            Kind::Send => &mut self.sends,
            Kind::Callback => {
                // A name outside the pattern is none that a manifest can declare.
                let is_declared = |name: &str| self.callbacks.iter().any(|it| it.as_str() == name);
                if !message.name.is_some_and(is_declared) {
                    return Err(CallbackError::UnknownCallback);
                }
                if self.open.is_full() {
                    return Err(CallbackError::Busy);
                }
                &mut self.calls
            }
        };
        if !quota.take(message.payload.len(), now) {
            return Err(CallbackError::RateLimited);
        }
        let claims = json::check(message.payload).map_err(CallbackError::InvalidPayload)?;
        if kind == Kind::Send {
            return Ok(());
        }
        if claims.has_seq {
            return Err(CallbackError::InvalidPayload(
                "a page does not number its calls",
            ));
        }
        let is_own = |claim: &[u8]| {
            let name = claim
                .strip_prefix(b"\"")
                .and_then(|it| it.strip_suffix(b"\""));
            name == Some(self.resource.as_bytes())
        };
        if !claims.resource.is_none_or(is_own) {
            return Err(CallbackError::InvalidPayload(
                "the name of another resource",
            ));
        }
        Ok(())
    }
}
