//! Always-public mock backend recording every call.

use std::collections::VecDeque;

use crate::backend::{CefInstallInfo, CssRect, CssSize, UiBackend, UiEvent};
use crate::config::UiConfig;
use crate::error::Result;
use crate::page::{PageDescriptor, PageId};

/// One recorded backend call.
#[derive(Clone, Debug, PartialEq)]
pub enum RecordedCall {
    /// `start` was called.
    Start {
        /// Config passed to `start`.
        cfg: UiConfig,
        /// Install info passed to `start`.
        install: Option<CefInstallInfo>,
    },
    /// `create_page` was called.
    CreatePage {
        /// Descriptor passed to `create_page`.
        descriptor: PageDescriptor,
    },
    /// `destroy_page` was called.
    DestroyPage {
        /// Page passed to `destroy_page`.
        page: PageId,
    },
    /// `set_visible` was called.
    SetVisible {
        /// Target page.
        page: PageId,
        /// Visibility flag.
        visible: bool,
        /// Target rectangle.
        rect: CssRect,
        /// Z order.
        z: u8,
    },
    /// `send_message` was called.
    SendMessage {
        /// Target page.
        page: PageId,
        /// Payload bytes.
        payload: Vec<u8>,
    },
    /// `set_frame_rate` was called.
    SetFrameRate {
        /// Frame rate.
        fps: u32,
    },
    /// `resize` was called.
    Resize {
        /// New viewport.
        viewport: CssSize,
        /// Device scale factor.
        scale: f32,
    },
    /// `drain_events` was called.
    DrainEvents,
    /// `shutdown` was called.
    Shutdown,
}

/// Mock backend recording calls and replaying queued events.
#[derive(Clone, Debug)]
pub struct MockBackend {
    calls: Vec<RecordedCall>,
    events: VecDeque<UiEvent>,
    next_seq: u32,
}

impl MockBackend {
    /// Creates an empty mock backend (send sequence starts at 1).
    pub fn new() -> Self {
        Self {
            calls: Vec::new(),
            events: VecDeque::new(),
            next_seq: 1,
        }
    }

    /// Returns the recorded calls in order.
    pub fn calls(&self) -> &[RecordedCall] {
        &self.calls
    }

    /// Clears the recorded calls.
    pub fn clear_calls(&mut self) {
        self.calls.clear();
    }

    /// Queues an event for the next `drain_events`.
    pub fn push_event(&mut self, event: UiEvent) {
        self.events.push_back(event);
    }

    /// Returns the number of queued events.
    pub fn pending_events(&self) -> usize {
        self.events.len()
    }
}

impl Default for MockBackend {
    fn default() -> Self {
        Self::new()
    }
}

impl UiBackend for MockBackend {
    fn start(&mut self, cfg: &UiConfig, install: Option<&CefInstallInfo>) -> Result<()> {
        self.calls.push(RecordedCall::Start {
            cfg: cfg.clone(),
            install: install.cloned(),
        });
        Ok(())
    }

    fn create_page(&mut self, page: &PageDescriptor) -> Result<()> {
        self.calls.push(RecordedCall::CreatePage {
            descriptor: page.clone(),
        });
        Ok(())
    }

    fn destroy_page(&mut self, page: PageId) -> Result<()> {
        self.calls.push(RecordedCall::DestroyPage { page });
        Ok(())
    }

    fn set_visible(&mut self, page: PageId, visible: bool, rect: CssRect, z: u8) -> Result<()> {
        self.calls.push(RecordedCall::SetVisible {
            page,
            visible,
            rect,
            z,
        });
        Ok(())
    }

    fn send_message(&mut self, page: PageId, payload: &[u8]) -> Result<u32> {
        self.calls.push(RecordedCall::SendMessage {
            page,
            payload: payload.to_vec(),
        });
        let seq = self.next_seq;
        self.next_seq = self.next_seq.wrapping_add(1);
        Ok(seq)
    }

    fn set_frame_rate(&mut self, fps: u32) -> Result<()> {
        self.calls.push(RecordedCall::SetFrameRate { fps });
        Ok(())
    }

    fn resize(&mut self, viewport: CssSize, scale: f32) -> Result<()> {
        self.calls.push(RecordedCall::Resize { viewport, scale });
        Ok(())
    }

    fn drain_events(&mut self, out: &mut Vec<UiEvent>) -> Result<usize> {
        self.calls.push(RecordedCall::DrainEvents);
        let count = self.events.len();
        out.extend(self.events.drain(..));
        Ok(count)
    }

    fn shutdown(&mut self) -> Result<()> {
        self.calls.push(RecordedCall::Shutdown);
        Ok(())
    }
}
