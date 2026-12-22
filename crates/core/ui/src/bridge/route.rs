//! The callbacks of a page that wait for their script, and what the page gets to read.

use sixm_telemetry::MonotonicUs;

use super::ENVELOPE_VERSION;

/// Callbacks of one resource that may wait at once.
pub const MAX_OPEN: usize = 64;
/// How long a page waits for its script.
pub const REPLY_TIMEOUT_US: i64 = 5_000_000;

/// Why a page gets no answer to a callback.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum CallbackError {
    /// The manifest declares no callback of this name.
    #[error("the resource declares no such callback")]
    UnknownCallback,
    /// The request is not what a page may send, and why.
    #[error("{0}")]
    InvalidPayload(&'static str),
    /// Too many wait already, or the script took too long.
    #[error("the script is busy")]
    Busy,
    /// More than the resource may send in a second.
    #[error("too many messages, or too large ones")]
    RateLimited,
    /// The script raised an error, or gave nothing a page can read.
    #[error("the script failed")]
    HandlerError,
    /// Nobody is there to answer.
    #[error("the resource does not run")]
    ResourceStopped,
}

impl CallbackError {
    /// The `code` in the reply.
    pub fn code(self) -> &'static str {
        match self {
            Self::UnknownCallback => "unknown_callback",
            Self::InvalidPayload(_) => "invalid_payload",
            Self::Busy => "busy",
            Self::RateLimited => "rate_limited",
            Self::HandlerError => "handler_error",
            Self::ResourceStopped => "resource_stopped",
        }
    }
}

/// The callbacks of one resource that have no answer yet.
#[derive(Debug, Default)]
pub(super) struct Open {
    /// Oldest first, since all wait equally long.
    waiting: Vec<(u32, MonotonicUs)>,
}

impl Open {
    pub fn is_full(&self) -> bool {
        self.waiting.len() >= MAX_OPEN
    }

    pub fn add(&mut self, seq: u32, now: MonotonicUs) {
        self.waiting.push((seq, now));
    }

    /// Whether it waited. It does not any more.
    pub fn close(&mut self, seq: u32) -> bool {
        let found = self.waiting.iter().position(|(it, _)| *it == seq);
        found.map(|index| self.waiting.remove(index)).is_some()
    }

    /// Those that waited too long.
    pub fn expired(&mut self, now: MonotonicUs) -> impl Iterator<Item = u32> + '_ {
        let is_late = |(_, since): &(u32, MonotonicUs)| now.0 - since.0 >= REPLY_TIMEOUT_US;
        let late = self.waiting.iter().take_while(|it| is_late(it)).count();
        self.waiting.drain(..late).map(|(seq, _)| seq)
    }

    pub fn all(self) -> impl Iterator<Item = u32> {
        self.waiting.into_iter().map(|(seq, _)| seq)
    }
}

/// The body of the response to a `fetch`. A request that was refused before it got a number has 0.
pub fn reply(seq: u32, answer: Result<&[u8], CallbackError>) -> Vec<u8> {
    let start = format!("{{\"v\":{ENVELOPE_VERSION},\"seq\":{seq},\"ok\":");
    let mut body = start.into_bytes();
    match answer {
        Ok(payload) => {
            body.extend_from_slice(b"true,\"payload\":");
            body.extend_from_slice(payload);
            body.push(b'}');
        }
        Err(error) => {
            // Neither has a letter that JSON would want escaped.
            let (code, message) = (error.code(), error);
            let rest =
                format!("false,\"error\":{{\"code\":\"{code}\",\"message\":\"{message}\"}}}}");
            body.extend_from_slice(rest.as_bytes());
        }
    }
    body
}
