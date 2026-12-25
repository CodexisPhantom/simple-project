//! Client scripts and the page of their resource, with nothing that draws it.

use std::sync::{Arc, Mutex};

use serde_json::{Value, json};
use sixm_client_core::{ClientMetrics, ClientScripts};
use sixm_game_api::fake::FakeGame;
use sixm_game_api::{Game, InputEvent, Key, ModelKey, Vec3};
use sixm_resources::Manifest;
use sixm_scripting::{Config, Script};
use sixm_security::{Capability, CapabilitySet, Grant, ResourceId};
use sixm_telemetry::VirtualClock;
use sixm_telemetry::metrics::{Registry, Sample, names};
use sixm_ui::{
    CallbackError, CefInstallInfo, CssRect, CssSize, MockBackend, PageDescriptor, PageFailure,
    PageId, Paint, Point, RecordedCall, Result, TextureToken, UiBackend, UiConfig, UiEvent,
    UiInput,
};

const MANIFEST: &str = r#"
manifest_version = 1
name = "panel"
version = "1.0.0"
files = ["ui/index.html", "ui/app.js"]
ui_page = "ui/index.html"

[[ui_callbacks]]
name = "show"
direction = "script_to_page"
fields = { title = "string:1..64", at = "optional<vector3>" }

[[ui_callbacks]]
name = "close"
direction = "page_to_script"
fields = { presses = "u32:0..1000" }
returns = "bool"

[[ui_callbacks]]
name = "spare"
direction = "page_to_script"
"#;

/// A mock that the test keeps a hand on.
#[derive(Clone, Default)]
struct Shared(Arc<Mutex<MockBackend>>);

impl Shared {
    /// What it was told about pages: the first of them starts the browser.
    fn taken(&self) -> Vec<RecordedCall> {
        let mut mock = self.0.lock().expect("the mock");
        let calls = mock.calls().iter();
        let calls = calls
            .filter(|it| !matches!(it, RecordedCall::DrainEvents | RecordedCall::Start { .. }));
        let calls = calls.cloned().collect();
        mock.clear_calls();
        calls
    }

    fn replies(&self) -> Vec<(u32, Value)> {
        let replies = self.taken().into_iter().filter_map(|call| match call {
            RecordedCall::Reply { seq, body, .. } => {
                Some((seq, serde_json::from_slice(&body).expect("JSON")))
            }
            _ => None,
        });
        replies.collect()
    }
}

macro_rules! forward {
    ($($name:ident($($arg:ident: $ty:ty),*) -> $out:ty;)*) => {
        impl UiBackend for Shared {
            $(fn $name(&mut self, $($arg: $ty),*) -> $out {
                self.0.lock().expect("the mock").$name($($arg),*)
            })*
        }
    };
}

forward! {
    start(cfg: &UiConfig, install: Option<&CefInstallInfo>) -> Result<()>;
    create_page(page: PageId, descriptor: &PageDescriptor) -> Result<()>;
    destroy_page(page: PageId) -> Result<()>;
    set_visible(page: PageId, visible: bool, rect: CssRect, z: u8) -> Result<()>;
    send_message(page: PageId, payload: &[u8]) -> Result<u32>;
    reply(page: PageId, seq: u32, body: &[u8]) -> Result<()>;
    set_focus(page: Option<PageId>) -> Result<()>;
    send_input(page: PageId, input: UiInput) -> Result<()>;
    set_frame_rate(fps: u32) -> Result<()>;
    resize(viewport: CssSize, scale: f32) -> Result<()>;
    drain_events(out: &mut Vec<UiEvent>) -> Result<usize>;
    drain() -> Result<()>;
    shutdown() -> Result<()>;
}

struct Client {
    clock: Arc<VirtualClock>,
    game: Arc<FakeGame>,
    scripts: ClientScripts,
    mock: Shared,
}

impl Client {
    fn new() -> Self {
        let mut client = Self::without_browser();
        let area = CssRect::new(0.0, 0.0, 1920.0, 1080.0);
        let mock = Box::new(client.mock.clone());
        client
            .scripts
            .show_pages_with(mock, &UiConfig::default(), None, area);
        client
    }

    fn without_browser() -> Self {
        let clock = Arc::new(VirtualClock::new(0, 0));
        let game = FakeGame::new(Arc::clone(&clock) as _, ModelKey(7), Vec3::default());
        let game = Arc::new(game);
        let scripts = ClientScripts::new(
            Config::default(),
            Arc::clone(&clock) as _,
            Arc::clone(&game) as _,
        );
        let mock = Shared::default();
        Self {
            clock,
            game,
            scripts,
            mock,
        }
    }

    fn start(&mut self, source: &str) -> ResourceId {
        let grants = [Capability::UiPage].map(Grant::Capability);
        self.start_with(CapabilitySet::from_iter(grants), source)
    }

    fn start_with(&mut self, granted: CapabilitySet, source: &str) -> ResourceId {
        let manifest = Manifest::parse(MANIFEST).expect("a manifest");
        let file = "client/main.lua";
        let script = Script { file, source };
        let started = self.scripts.host().start(&manifest, granted, &[script]);
        started.expect("it starts")
    }

    fn frames(&mut self, count: usize) {
        for _ in 0..count {
            self.clock.advance(16_667);
            self.game.advance();
            self.scripts.tick(None);
        }
    }

    fn ask(&mut self, name: &str, body: &str) -> std::result::Result<u32, CallbackError> {
        let asked = self
            .scripts
            .page_request("panel.sixm", name, body.as_bytes());
        asked.map(|(_, seq)| seq)
    }

    fn global(&mut self, resource: ResourceId, name: &str) -> String {
        let vm = self.scripts.host().vm(resource).expect("it runs");
        let read = vm.lua().load(format!("return tostring({name})"));
        read.eval().expect("text")
    }
}

#[test]
fn a_script_shows_its_page_and_sends_what_is_declared() {
    let mut client = Client::new();
    let resource = client.start(
        r#"
        SetNuiPageVisible(false)
        CreateThread(function()
            Wait(50)
            SetNuiPageVisible(true)
            SetNuiFocus(true, true)
            SendNUIMessage({ title = "hi", at = vector.create(1, 2, 3) })
            SetNuiPageVisible(false)
            SetNuiPageVisible(true)
            _, long = pcall(SendNUIMessage, { title = string.rep("x", 65) })
            _, other = pcall(SendNUIMessage, { text = "hi" })
        end)
        "#,
    );
    client.frames(5);
    let calls = client.mock.taken();
    let RecordedCall::CreatePage { descriptor, .. } = &calls[0] else {
        panic!("{calls:?}");
    };
    assert_eq!(descriptor.resource, "panel");
    assert_eq!(descriptor.page, "ui/index.html");
    assert_eq!(descriptor.files, ["ui/index.html", "ui/app.js"]);
    let RecordedCall::SendMessage { payload, .. } = &calls[3] else {
        panic!("{calls:?}");
    };
    let sent: Value = serde_json::from_slice(payload).expect("JSON");
    let expected = json!({
        "v": 1, "seq": 1, "resource": "panel", "kind": "send",
        "payload": { "title": "hi", "at": { "x": 1.0, "y": 2.0, "z": 3.0 } },
    });
    assert_eq!(sent, expected);
    let shown = |call: &RecordedCall| match call {
        RecordedCall::SetVisible { visible, .. } => Some(*visible),
        _ => None,
    };
    let shown: Vec<_> = calls.iter().filter_map(shown).collect();
    assert_eq!(shown, [true, false, true]);
    // The keyboard is taken for the shown page and given back when it is hidden.
    let focus = |call: &RecordedCall| match call {
        RecordedCall::Focus { page } => Some(page.is_some()),
        _ => None,
    };
    let focus: Vec<_> = calls.iter().filter_map(focus).collect();
    assert_eq!(focus, [true, false]);
    assert_eq!(calls.len(), 7, "the page is made once: {calls:?}");
    for (name, why) in [("long", "it is no `show`: title: "), ("other", "text")] {
        let said = client.global(resource, name);
        assert!(
            said.contains("schema-mismatch: ") && said.contains(why),
            "{said}"
        );
    }

    client.scripts.host().stop(resource);
    client.frames(1);
    let gone = client.mock.taken();
    assert!(
        matches!(gone[..], [RecordedCall::DestroyPage { .. }]),
        "{gone:?}"
    );
}

#[test]
fn a_page_asks_and_the_script_answers_when_it_likes() {
    let mut client = Client::new();
    let resource = client.start(
        r#"
        RegisterNUICallback("close", function(asked)
            if asked.presses == 13 then error("unlucky") end
            if asked.presses == 14 then return "yes" end
            Wait(100)
            last = asked.presses
            return asked.presses > 5
        end)
        "#,
    );
    assert_eq!(client.ask("close", r#"{"presses":7}"#), Ok(1));
    assert_eq!(client.ask("close", r#"{"presses":3}"#), Ok(2));
    client.frames(3);
    assert_eq!(client.mock.replies(), [], "it waits");
    client.frames(6);
    let answer =
        |seq: u32, payload: bool| json!({"v": 1, "seq": seq, "ok": true, "payload": payload});
    let replies = client.mock.replies();
    assert_eq!(replies, [(1, answer(1, true)), (2, answer(2, false))]);
    assert_eq!(client.global(resource, "last"), "3");

    for presses in [13, 14] {
        let body = format!("{{\"presses\":{presses}}}");
        client.ask("close", &body).expect("it is passed on");
        client.frames(1);
        let replies = client.mock.replies();
        assert_eq!(replies[0].1["error"]["code"], "handler_error", "{presses}");
    }
    let errors = client.scripts.host().take_errors();
    assert_eq!(errors[0].message, "unlucky");
    assert!(
        errors[1].message.contains("`close` answered: result: "),
        "{errors:?}"
    );
}

#[test]
fn a_page_hears_why_it_is_refused() {
    let mut client = Client::new();
    let resource = client.start(
        r#"
        overloads = 0
        AddEventHandler("ui:bridge_overloaded", function() overloads += 1 end)
        RegisterNUICallback("close", function() return true end)
        _, undeclared = pcall(RegisterNUICallback, "open", function() end)
        "#,
    );
    let said = client.global(resource, "undeclared");
    assert!(
        said.contains("no ui callback `open`; it has `close`, `spare`"),
        "{said}"
    );

    // Refused at once, before a script hears of it.
    assert_eq!(
        client.ask("open", "{}"),
        Err(CallbackError::UnknownCallback)
    );
    let long = format!("{{\"presses\":\"{}\"}}", "x".repeat(65_536));
    let refused = client.ask("close", &long).expect_err("too long");
    assert_eq!(refused.code(), "invalid_payload");
    // Not what the manifest declares, or declared and never registered.
    client.ask("close", r#"{"presses":"many"}"#).expect("JSON");
    client.ask("spare", "{}").expect("declared");
    client.frames(1);
    let codes: Vec<_> = client
        .mock
        .replies()
        .into_iter()
        .map(|(_, it)| it["error"]["code"].clone())
        .collect();
    assert_eq!(codes, ["invalid_payload", "unknown_callback"]);

    client.clock.advance(2_000_000);
    let asked: Vec<_> = (0..95)
        .map(|_| client.ask("close", r#"{"presses":1}"#))
        .collect();
    assert_eq!(asked.iter().filter(|it| it.is_ok()).count(), 30);
    assert_eq!(asked[30], Err(CallbackError::RateLimited));
    client.frames(2);
    assert_eq!(client.global(resource, "overloads"), "1");

    client.clock.advance(2_000_000);
    client
        .ask("close", r#"{"presses":1}"#)
        .expect("a new second");
    client.mock.taken();
    client.scripts.host().stop(resource);
    client.frames(1);
    let replies = client.mock.replies();
    assert_eq!(replies[0].1["error"]["code"], "resource_stopped");
    assert_eq!(
        client.ask("close", "{}"),
        Err(CallbackError::ResourceStopped)
    );
}

/// Which events a script got, in their order and with their reason.
const LISTEN: &str = r#"
    heard = ""
    for _, name in { "ui:page_crashed", "ui:page_failed", "ui:unavailable" } do
        AddEventHandler(name, function(event)
            heard ..= name .. " " .. tostring(event.reason) .. ";"
        end)
    end
    SetNuiPageVisible(true)
    SendNUIMessage({ title = "early" })
"#;

#[test]
fn a_script_hears_what_became_of_its_page() {
    let mut client = Client::new();
    let resource = client.start(LISTEN);
    client.frames(1);
    let calls = client.mock.taken();
    let [
        RecordedCall::CreatePage { page, .. },
        RecordedCall::SetVisible { visible: true, .. },
        RecordedCall::SendMessage { .. },
    ] = calls[..]
    else {
        panic!("{calls:?}");
    };
    for _ in 0..2 {
        let crash = UiEvent::Crashed { page };
        client.mock.0.lock().expect("the mock").push_event(crash);
        client.frames(2);
    }
    let heard = client.global(resource, "heard");
    assert_eq!(heard, "ui:page_crashed nil;ui:page_failed crashed;");
}

#[test]
fn a_script_runs_on_where_no_browser_does() {
    let mut client = Client::new();
    client.mock.0.lock().expect("the mock").set_stuck(true);
    let resource = client.start(LISTEN);
    client.frames(1);
    client.clock.advance(10_000_000);
    client.frames(2);
    assert_eq!(client.global(resource, "heard"), "ui:unavailable failed;");
    let again = r#"SendNUIMessage({ title = "still" }) SetNuiPageVisible(false)"#;
    let vm = client.scripts.host().vm(resource).expect("it runs");
    vm.lua().load(again).exec().expect("no error");
    assert_eq!(client.mock.taken(), []);
}

#[test]
fn a_client_without_a_browser_runs_its_scripts_on() {
    let mut client = Client::without_browser();
    let resource = client.start(
        r#"
        RegisterNUICallback("close", function() return true end)
        SetNuiPageVisible(true)
        SetNuiFocus(true, true)
        SendNUIMessage({ title = "hi" })
        SetNuiFocus(false, false)
        _, wrong = pcall(SendNUIMessage, { text = "hi" })
        ran = true
        "#,
    );
    client.frames(1);
    assert_eq!(client.global(resource, "ran"), "true");
    // What is wrong stays wrong, so that a browser finds no surprise.
    assert!(client.global(resource, "wrong").contains("schema-mismatch"));
    assert_eq!(
        client.ask("close", "{}"),
        Err(CallbackError::ResourceStopped)
    );
}

#[test]
fn a_resource_that_is_not_granted_a_page_reaches_none() {
    let mut client = Client::new();
    let resource = client.start_with(
        CapabilitySet::default(),
        r#"
        denied = 0
        for _, call in {
            function() SendNUIMessage({ title = "hi" }) end,
            function() RegisterNUICallback("close", function() end) end,
            function() SetNuiFocus(true, true) end,
            function() SetNuiPageVisible(true) end,
        } do
            local ok, why = pcall(call)
            if not ok and string.find(why, "`ui.page` is not granted", 1, true) then
                denied += 1
            end
        end
        "#,
    );
    client.frames(2);
    assert_eq!(client.global(resource, "denied"), "4");
    assert_eq!(client.mock.taken(), []);
}

#[test]
fn a_page_that_stops_answering_gives_the_keyboard_back() {
    let mut client = Client::new();
    let resource = client.start(
        r#"
        lost = 0
        AddEventHandler("ui:focus_lost", function() lost += 1 end)
        SetNuiPageVisible(true)
        SetNuiFocus(true, true)
        "#,
    );
    client.frames(2);
    assert!(client.game.input().captured());
    let calls = client.mock.taken();
    let Some(&RecordedCall::Focus { page: Some(page) }) = calls.last() else {
        panic!("{calls:?}");
    };

    let renew = |client: &mut Client| {
        let renewed = UiEvent::FocusRenewed { page };
        client.mock.0.lock().expect("the mock").push_event(renewed);
    };
    for _ in 0..5 {
        renew(&mut client);
        client.frames(60);
    }
    client.game.push_event(InputEvent::KeyDown(Key(65)));
    client
        .game
        .push_event(InputEvent::MouseMove { dx: 10, dy: -5 });
    renew(&mut client);
    client.frames(1);
    assert!(client.game.input().captured());
    let key = UiInput::Key {
        code: 65,
        down: true,
    };
    let moved = UiInput::Move {
        at: Point::new(970.0, 535.0),
    };
    let expected = [key, moved].map(|input| RecordedCall::Input { page, input });
    assert_eq!(client.mock.taken(), expected);

    // The page hangs. The browser runs on: its host page and the rest still send.
    let alive = |client: &mut Client| {
        let mut mock = client.mock.0.lock().expect("the mock");
        mock.push_event(UiEvent::PageLoaded { page: PageId::HOST });
        mock.push_event(UiEvent::FocusRenewed { page: PageId::HOST });
    };
    for _ in 0..5 {
        alive(&mut client);
        client.frames(35);
    }
    assert!(client.game.input().captured(), "before the third miss");
    client.frames(10);
    assert!(!client.game.input().captured());
    assert_eq!(client.mock.taken(), [RecordedCall::Focus { page: None }]);
    assert_eq!(client.global(resource, "lost"), "1");
}

#[test]
fn a_player_who_holds_escape_gets_the_keyboard_back_from_a_page_that_answers() {
    let mut client = Client::new();
    let resource = client.start(
        r#"
        lost = ""
        AddEventHandler("ui:focus_lost", function(event) lost ..= event.reason end)
        SetNuiPageVisible(true)
        SetNuiFocus(true, true)
        "#,
    );
    client.frames(2);
    let calls = client.mock.taken();
    let Some(&RecordedCall::Focus { page: Some(page) }) = calls.last() else {
        panic!("{calls:?}");
    };

    client.game.push_event(InputEvent::KeyDown(Key(0x1B)));
    for _ in 0..4 {
        let renewed = UiEvent::FocusRenewed { page };
        client.mock.0.lock().expect("the mock").push_event(renewed);
        client.frames(35);
    }
    assert!(!client.game.input().captured());
    assert_eq!(client.global(resource, "lost"), "escape");
    // The page had the press like any other one.
    let press = UiInput::Key {
        code: 0x1B,
        down: true,
    };
    let taken = client.mock.taken();
    assert!(taken.contains(&RecordedCall::Input { page, input: press }));
}

#[test]
fn a_script_hears_that_the_sandbox_is_not_enforced() {
    let mut client = Client::new();
    client.mock.0.lock().expect("the mock").set_stuck(true);
    let resource = client.start(LISTEN);
    client.frames(1);
    let refused = UiEvent::PageFailed {
        page: PageId::HOST,
        reason: PageFailure::SandboxNotEnforced,
    };
    client.mock.0.lock().expect("the mock").push_event(refused);
    client.frames(2);
    let heard = client.global(resource, "heard");
    assert_eq!(heard, "ui:unavailable sandbox_not_enforced;");
}

/// Two servers never share a browser: what a page stored is in its memory (ui.md §8). `Play` calls
/// `clear` however a session ends, left, lost or for the next server, and starts the next one only
/// once that gives `true`.
#[test]
fn a_session_that_ends_ends_the_browser() {
    // While the browser still starts, and while it runs.
    for is_loaded in [false, true] {
        let mut client = Client::new();
        client.start("SetNuiPageVisible(true)");
        client.frames(2);
        if is_loaded {
            let loaded = UiEvent::PageLoaded { page: PageId::HOST };
            client.mock.0.lock().expect("the mock").push_event(loaded);
            client.frames(1);
        }
        client.mock.taken();
        assert!(
            client.scripts.clear(),
            "nothing of the script is in the game"
        );
        assert!(client.mock.taken().contains(&RecordedCall::Shutdown));
        assert!(client.scripts.clear());
        assert_eq!(client.mock.taken(), []);
    }
}

#[test]
fn what_the_browser_paints_is_counted() {
    let mut client = Client::new();
    let registry = Registry::new();
    let metrics = ClientMetrics::register(&registry).expect("a new registry");
    client.scripts.count_into(metrics);
    client.start("SetNuiPageVisible(true)");
    client.frames(2);
    let paint = |number| {
        let paint = Paint {
            texture: TextureToken::from_u64(number).expect("not zero"),
            handle: 0x40,
            number: 1,
        };
        UiEvent::Painted {
            page: PageId::HOST,
            paint,
        }
    };
    let dropped = UiEvent::CpuPaintDropped { page: PageId::HOST };
    for event in [paint(1), paint(2), dropped] {
        client.mock.0.lock().expect("the mock").push_event(event);
    }
    // The second frame counts nothing twice.
    client.frames(2);
    let mut samples = Vec::new();
    registry.snapshot(&mut samples);
    let counted = |name| {
        samples.iter().find_map(|sample| match sample {
            Sample::Counter { name: of, value } if *of == name => Some(*value),
            _ => None,
        })
    };
    assert_eq!(counted(names::CLIENT_UI_PAINTS_TOTAL), Some(2));
    assert_eq!(counted(names::CLIENT_UI_PAINTS_DROPPED_TOTAL), Some(1));
}
