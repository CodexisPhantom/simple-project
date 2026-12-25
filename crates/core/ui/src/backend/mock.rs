//! Always-public mock backend recording calls and replaying queued events.
//!
//! It is compiled in normal builds, not behind `cfg(test)`, because later
//! issues' integration tests (`tests/lifecycle.rs` and headless resource tests)
//! drive it from outside this crate.

use std::collections::VecDeque;

use crate::backend::{CefInstallInfo, CssRect, CssSize, UiBackend, UiEvent};
use crate::config::UiConfig;
use crate::error::Result;
use crate::frame::TextureToken;
use crate::input::UiInput;
use crate::page::{PageDescriptor, PageId};

/// One backend call recorded by [`MockBackend`].
#[derive(Clone, Debug, PartialEq)]
pub enum RecordedCall {
    /// [`UiBackend::start`] was called.
    Start {
        /// Config passed to `start`.
        cfg: UiConfig,
        /// Install info passed to `start`.
        install: Option<CefInstallInfo>,
    },
    /// [`UiBackend::create_page`] was called.
    CreatePage {
        /// Page passed to `create_page`.
        page: PageId,
        /// Descriptor passed to `create_page`.
        descriptor: PageDescriptor,
    },
    /// [`UiBackend::destroy_page`] was called.
    DestroyPage {
        /// Page passed to `destroy_page`.
        page: PageId,
    },
    /// [`UiBackend::set_visible`] was called.
    SetVisible {
        /// Target page.
        page: PageId,
        /// Requested visibility.
        visible: bool,
        /// Target CSS rectangle.
        rect: CssRect,
        /// Z order.
        z: u8,
    },
    /// [`UiBackend::send_message`] was called.
    SendMessage {
        /// Target page.
        page: PageId,
        /// Payload bytes.
        payload: Vec<u8>,
    },
    /// [`UiBackend::reply`] was called.
    Reply {
        /// Page that called.
        page: PageId,
        /// Which of its calls.
        seq: u32,
        /// Body of the response.
        body: Vec<u8>,
    },
    /// [`UiBackend::set_focus`] was called.
    Focus {
        /// The page that has it now.
        page: Option<PageId>,
    },
    /// [`UiBackend::send_input`] was called.
    Input {
        /// The focused page.
        page: PageId,
        /// What it got.
        input: UiInput,
    },
    /// [`UiBackend::set_frame_rate`] was called.
    SetFrameRate {
        /// Frame rate.
        fps: u32,
    },
    /// [`UiBackend::resize`] was called.
    Resize {
        /// Viewport size in CSS pixels.
        viewport: CssSize,
        /// Device scale factor.
        scale: f32,
    },
    /// [`UiBackend::drain_events`] was called.
    DrainEvents,
    /// [`UiBackend::drain`] was called.
    Drain,
    /// [`UiBackend::shutdown`] was called.
    Shutdown,
    /// [`UiBackend::release_texture`] was called.
    ReleaseTexture {
        /// The texture that is free again.
        token: TextureToken,
    },
}

/// Mock [`UiBackend`] that records calls and replays queued events. Its host page loads at once.
#[derive(Clone, Debug)]
pub struct MockBackend {
    calls: Vec<RecordedCall>,
    events: VecDeque<UiEvent>,
    next_seq: u32,
    is_stuck: bool,
}

impl Default for MockBackend {
    fn default() -> Self {
        Self::new()
    }
}

impl MockBackend {
    /// Creates an empty mock backend; send sequence numbers start at 1.
    pub fn new() -> Self {
        Self {
            calls: Vec::new(),
            events: VecDeque::new(),
            next_seq: 1,
            is_stuck: false,
        }
    }

    /// Whether the host page never loads from now on.
    pub fn set_stuck(&mut self, is_stuck: bool) {
        self.is_stuck = is_stuck;
    }

    /// Returns the recorded calls in call order.
    pub fn calls(&self) -> &[RecordedCall] {
        &self.calls
    }

    /// Clears the recorded calls without touching queued events.
    pub fn clear_calls(&mut self) {
        self.calls.clear();
    }

    /// Queues an event for the next [`UiBackend::drain_events`] call.
    pub fn push_event(&mut self, event: UiEvent) {
        self.events.push_back(event);
    }

    /// Returns the number of queued events.
    pub fn pending_events(&self) -> usize {
        self.events.len()
    }
}

impl UiBackend for MockBackend {
    fn start(&mut self, cfg: &UiConfig, install: Option<&CefInstallInfo>) -> Result<()> {
        self.calls.push(RecordedCall::Start {
            cfg: cfg.clone(),
            install: install.cloned(),
        });
        if !self.is_stuck {
            self.push_event(UiEvent::PageLoaded { page: PageId::HOST });
        }
        Ok(())
    }

    fn create_page(&mut self, page: PageId, descriptor: &PageDescriptor) -> Result<()> {
        self.calls.push(RecordedCall::CreatePage {
            page,
            descriptor: descriptor.clone(),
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

    fn reply(&mut self, page: PageId, seq: u32, body: &[u8]) -> Result<()> {
        self.calls.push(RecordedCall::Reply {
            page,
            seq,
            body: body.to_vec(),
        });
        Ok(())
    }

    fn set_focus(&mut self, page: Option<PageId>) -> Result<()> {
        self.calls.push(RecordedCall::Focus { page });
        Ok(())
    }

    fn send_input(&mut self, page: PageId, input: UiInput) -> Result<()> {
        self.calls.push(RecordedCall::Input { page, input });
        Ok(())
    }

    fn release_texture(&mut self, token: TextureToken) -> Result<()> {
        self.calls.push(RecordedCall::ReleaseTexture { token });
        Ok(())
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

    fn drain(&mut self) -> Result<()> {
        self.calls.push(RecordedCall::Drain);
        Ok(())
    }

    fn shutdown(&mut self) -> Result<()> {
        self.calls.push(RecordedCall::Shutdown);
        Ok(())
    }
}
