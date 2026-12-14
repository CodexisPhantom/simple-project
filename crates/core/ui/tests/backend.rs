//! Integration tests proving the mock backend is public.

use sixm_ui::{
    CallbackName, CssRect, CssSize, MockBackend, PageDescriptor, PageFailure, PageId, Payload,
    RecordedCall, UiBackend, UiConfig, UiEvent,
};

#[test]
fn mock_drives_start_create_page_set_visible_in_order() {
    let mut backend = MockBackend::new();
    backend.start(&UiConfig::default(), None).unwrap();
    let descriptor = PageDescriptor::new(
        "hud",
        "html/index.html",
        vec!["html/index.html".into()],
        vec![CallbackName::new("close").unwrap()],
        false,
    )
    .unwrap();
    let page = PageId(1);
    backend.create_page(&descriptor).unwrap();
    backend
        .set_visible(page, true, CssRect::new(0.0, 0.0, 800.0, 600.0), 0)
        .unwrap();

    let calls = backend.calls();
    assert_eq!(calls.len(), 3);
    match &calls[0] {
        RecordedCall::Start { cfg, .. } => assert_eq!(cfg.max_pages, 4),
        other => panic!("unexpected call {other:?}"),
    }
    match &calls[1] {
        RecordedCall::CreatePage { descriptor } => assert_eq!(descriptor.resource, "hud"),
        other => panic!("unexpected call {other:?}"),
    }
    match &calls[2] {
        RecordedCall::SetVisible {
            page: p,
            visible,
            rect,
            z,
        } => {
            assert_eq!(*p, page);
            assert!(*visible);
            assert_eq!(*z, 0);
            assert_eq!(rect.width, 800.0);
        }
        other => panic!("unexpected call {other:?}"),
    }
}

#[test]
fn mock_drains_queued_events_with_payloads() {
    let mut backend = MockBackend::new();
    let page = PageId(1);
    let expected = vec![
        UiEvent::PageLoaded { page },
        UiEvent::PageFailed {
            page,
            reason: PageFailure::NotFound,
        },
        UiEvent::Callback {
            page,
            seq: 41,
            name: CallbackName::new("close").unwrap(),
            payload: Payload::from_bytes(b"{}"),
        },
        UiEvent::Crashed { page },
        UiEvent::CpuPaintDropped { page },
    ];
    for event in &expected {
        backend.push_event(event.clone());
    }

    let mut out = Vec::new();
    let n = backend.drain_events(&mut out).unwrap();
    assert_eq!(n, 5);
    assert_eq!(out, expected);
    assert_eq!(backend.pending_events(), 0);
    let n2 = backend.drain_events(&mut out).unwrap();
    assert_eq!(n2, 0);
}

#[test]
fn mock_records_remaining_calls_and_increments_send_seq() {
    let mut backend = MockBackend::new();
    let page = PageId(2);
    backend.set_frame_rate(60).unwrap();
    backend.resize(CssSize::new(1920.0, 1080.0), 1.5).unwrap();
    let seq1 = backend.send_message(page, b"one").unwrap();
    let seq2 = backend.send_message(page, b"two").unwrap();
    assert_eq!((seq1, seq2), (1, 2));
    backend.destroy_page(page).unwrap();
    backend.shutdown().unwrap();

    let calls = backend.calls();
    assert_eq!(calls.len(), 6);
    assert!(matches!(&calls[0], RecordedCall::SetFrameRate { fps: 60 }));
    match &calls[1] {
        RecordedCall::Resize { viewport, scale } => {
            assert_eq!(*viewport, CssSize::new(1920.0, 1080.0));
            assert_eq!(*scale, 1.5);
        }
        other => panic!("unexpected call {other:?}"),
    }
    match (&calls[2], &calls[3]) {
        (
            RecordedCall::SendMessage {
                page: p1,
                payload: b1,
            },
            RecordedCall::SendMessage {
                page: p2,
                payload: b2,
            },
        ) => {
            assert_eq!((*p1, *p2), (page, page));
            assert_eq!(b1, b"one");
            assert_eq!(b2, b"two");
        }
        other => panic!("unexpected calls {other:?}"),
    }
    assert!(matches!(
        &calls[4],
        RecordedCall::DestroyPage { page: p } if *p == page
    ));
    assert!(matches!(&calls[5], RecordedCall::Shutdown));
}
