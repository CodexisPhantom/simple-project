//! Integration tests proving the public mock backend contract.

use sixm_ui::{
    CallbackName, CssRect, CssSize, MockBackend, PageDescriptor, PageFailure, PageId, Payload,
    RecordedCall, UiBackend, UiConfig, UiEvent,
};

fn descriptor() -> PageDescriptor {
    PageDescriptor::new(
        "hud",
        "html/index.html",
        vec!["html/index.html".to_owned(), "style.css".to_owned()],
        vec![CallbackName::new("close").unwrap()],
        false,
    )
    .unwrap()
}

#[test]
fn mock_backend_records_start_create_page_and_set_visible_in_order() {
    let mut backend = MockBackend::new();
    let cfg = UiConfig::default();
    let descriptor = descriptor();
    let page = PageId::new(1);
    let rect = CssRect::new(10.0, 20.0, 640.0, 480.0);

    backend.start(&cfg, None).unwrap();
    backend.create_page(page, &descriptor).unwrap();
    backend.set_visible(page, true, rect, 3).unwrap();

    assert_eq!(
        backend.calls(),
        &[
            RecordedCall::Start {
                cfg: UiConfig::default(),
                install: None,
            },
            RecordedCall::CreatePage {
                page,
                descriptor: descriptor.clone(),
            },
            RecordedCall::SetVisible {
                page,
                visible: true,
                rect,
                z: 3,
            },
        ]
    );
}

#[test]
fn mock_backend_is_send_and_usable_as_a_trait_object() {
    fn assert_send<T: Send>() {}
    assert_send::<MockBackend>();
    let mut backend: Box<dyn UiBackend> = Box::new(MockBackend::new());
    assert_eq!(backend.drain_events(&mut Vec::new()).unwrap(), 0);
}

#[test]
fn mock_backend_drains_every_ui_event_payload() {
    let mut backend = MockBackend::new();
    let page = PageId::new(4);
    let name = CallbackName::new("close").unwrap();
    let events = vec![
        UiEvent::PageLoaded { page },
        UiEvent::PageFailed {
            page,
            reason: PageFailure::LoadError("404 index.html".to_owned()),
        },
        UiEvent::Callback {
            page,
            seq: 9,
            name: name.clone(),
            payload: Payload::from(r#"{"ok":true}"#),
        },
        UiEvent::Crashed { page },
        UiEvent::CpuPaintDropped { page },
    ];
    for event in &events {
        backend.push_event(event.clone());
    }
    assert_eq!(backend.pending_events(), events.len());

    let mut drained = Vec::new();
    let count = backend.drain_events(&mut drained).unwrap();
    assert_eq!(count, events.len());
    assert_eq!(drained, events);
    assert_eq!(backend.pending_events(), 0);
    assert_eq!(backend.calls(), &[RecordedCall::DrainEvents]);
}

#[test]
fn mock_backend_default_starts_send_sequence_at_one() {
    let mut backend = MockBackend::default();
    let page = PageId::new(1);
    assert_eq!(backend.send_message(page, b"first").unwrap(), 1);
}

#[test]
fn mock_backend_records_remaining_commands_and_sequences() {
    let mut backend = MockBackend::new();
    let page = PageId::new(2);
    backend.destroy_page(page).unwrap();
    assert_eq!(backend.send_message(page, b"one").unwrap(), 1);
    assert_eq!(backend.send_message(page, b"two").unwrap(), 2);
    backend.set_frame_rate(30).unwrap();
    backend.resize(CssSize::new(1280.0, 720.0), 1.5).unwrap();
    backend.shutdown().unwrap();
    assert_eq!(
        backend.calls(),
        &[
            RecordedCall::DestroyPage { page },
            RecordedCall::SendMessage {
                page,
                payload: b"one".to_vec(),
            },
            RecordedCall::SendMessage {
                page,
                payload: b"two".to_vec(),
            },
            RecordedCall::SetFrameRate { fps: 30 },
            RecordedCall::Resize {
                viewport: CssSize::new(1280.0, 720.0),
                scale: 1.5,
            },
            RecordedCall::Shutdown,
        ]
    );
}
