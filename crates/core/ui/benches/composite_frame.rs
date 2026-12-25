//! What a frame for the present hook costs the client's thread (ui.md §6): all of a tick of the
//! service with four pages that are seen, of which building the frame is a part.
//!
//! Run with `cargo bench -p sixm-ui --bench composite_frame`. A frame over the budget exits non-zero
//! unless `SIXM_BENCH_ALLOW_BUDGET_EXCESS=1` is set, which the CI bench job does.

use std::hint::black_box;
use std::time::{Duration, Instant};

use criterion::Criterion;
use sixm_telemetry::MonotonicUs;
use sixm_ui::{
    CompositeFrame, CssRect, MockBackend, PageDescriptor, PageId, Paint, TextureToken, UiConfig,
    UiEvent, UiService,
};

const BUDGET: Duration = Duration::from_micros(10);
const RUNS: u32 = 10_001;
const PAGES: usize = 4;

/// Four pages that are shown, loaded and painted.
fn service() -> UiService {
    let area = CssRect::new(0.0, 0.0, 1920.0, 1080.0);
    let mut mock = MockBackend::new();
    // What waits is taken at the first tick, in this order. The pages have their numbers from 1.
    mock.push_event(UiEvent::PageLoaded { page: PageId::HOST });
    for page in 1..=PAGES as u32 {
        let paint = Paint {
            texture: TextureToken::from_u64(u64::from(page)).expect("not zero"),
            handle: page,
            number: 1,
        };
        mock.push_event(UiEvent::Painted {
            page: PageId::new(page),
            paint,
        });
    }
    let mut service = UiService::new(Box::new(mock), UiConfig::default(), None, area);
    let now = MonotonicUs(0);
    for index in 0..PAGES {
        let name = format!("page{index}");
        let page = PageDescriptor::new(&name, "index.html", Vec::new(), Vec::new(), false);
        let page = service.resource_started(page.expect("a page"), now);
        service.set_visible(page.expect("room"), true, now);
    }
    service
}

fn main() {
    let mut service = service();
    let mut notices = Vec::new();
    let mut now = 0;
    let mut tick = |service: &mut UiService| {
        now += 16_667;
        service.tick(MonotonicUs(now), &mut notices);
    };
    tick(&mut service);
    let mut frame = CompositeFrame::default();
    assert!(service.frame_source().take_latest(&mut frame));
    assert_eq!(frame.quad_count(), PAGES, "what is measured is four pages");

    if std::env::args().any(|arg| arg == "--bench") {
        let mut times: Vec<_> = (0..RUNS)
            .map(|_| {
                let started = Instant::now();
                tick(&mut service);
                started.elapsed()
            })
            .collect();
        times.sort_unstable();
        let took = times[times.len() / 2];
        println!("composite_frame/build_4_pages: {took:?} (budget: <= {BUDGET:?})");
        let is_lenient = std::env::var("SIXM_BENCH_ALLOW_BUDGET_EXCESS").is_ok_and(|it| it == "1");
        if took > BUDGET && !is_lenient {
            eprintln!("composite_frame/build_4_pages is over its budget");
            std::process::exit(1);
        }
    }
    // Short, because the mock keeps a note of every tick.
    let mut criterion = Criterion::default()
        .sample_size(10)
        .warm_up_time(Duration::from_millis(50))
        .measurement_time(Duration::from_millis(200))
        .configure_from_args();
    criterion.bench_function("composite_frame/build_4_pages", |bencher| {
        bencher.iter(|| {
            tick(&mut service);
            black_box(service.frame_source().has_content())
        });
    });
    criterion.final_summary();
}
