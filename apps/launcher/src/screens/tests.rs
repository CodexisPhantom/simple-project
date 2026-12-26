//! The window without a display: where its buttons lead, and how every screen looks.
//! `SIXM_SHOTS=<folder>` keeps the pictures.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;
use std::{env, fs};

use slint::platform::software_renderer::{MinimalSoftwareWindow, RepaintBufferType};
use slint::platform::{Clipboard, Key, Platform, PointerEventButton, WindowAdapter, WindowEvent};
use slint::{
    ComponentHandle, LogicalPosition, ModelRc, PhysicalSize, PlatformError, Rgb8Pixel,
    SharedPixelBuffer, SharedString, VecModel,
};

use crate::ui::*;

thread_local! {
    pub static CLIPBOARD: RefCell<String> = const { RefCell::new(String::new()) };
    /// Moved by hand, so that no picture is taken halfway through an animation.
    static NOW: Cell<Duration> = const { Cell::new(Duration::ZERO) };
}

struct NoDisplay(Rc<MinimalSoftwareWindow>);

impl Platform for NoDisplay {
    fn create_window_adapter(&self) -> Result<Rc<dyn WindowAdapter>, PlatformError> {
        Ok(self.0.clone())
    }

    fn set_clipboard_text(&self, text: &str, _: Clipboard) {
        CLIPBOARD.replace(text.to_owned());
    }

    fn duration_since_start(&self) -> Duration {
        NOW.get()
    }
}

fn list<T: Clone + 'static>(items: Vec<T>) -> ModelRc<T> {
    ModelRc::new(VecModel::from(items))
}

fn place(address: &str, favorite: bool) -> Place {
    let (host, port) = match address.rsplit_once(':') {
        Some((host, port)) if !host.contains(':') => (host, port),
        _ => (address, ""),
    };
    Place {
        address: address.into(),
        host: host.into(),
        port: port.into(),
        favorite,
    }
}

fn spot(kind: SpotKind, path: &str) -> Spot {
    Spot {
        kind,
        path: path.into(),
    }
}

fn version(value: &str, verdict: Verdict, other: &str) -> VersionRow {
    VersionRow {
        value: value.into(),
        other: other.into(),
        verdict,
    }
}

fn fill(app: &App) {
    app.set_layer(Layer {
        state: LayerState::Ready,
        name: "larp-amd".into(),
        root: r"D:\Games\larp-amd-4.7.4".into(),
        mods_folder: r"C:\Users\ana\AppData\Local\larp\mods".into(),
        source: "".into(),
        keeps_no_copies: true,
    });
    app.set_last(place("play.vicebeach.net", true));
    app.set_favorites(list(vec![
        place("play.vicebeach.net", true),
        place("grassrivers-rp.example.org:30311", true),
        place("192.0.2.10", true),
    ]));
    app.set_recent(list(vec![
        place("play.vicebeach.net", true),
        place("drift.port-gellhorn.example", false),
        place("grassrivers-rp.example.org:30311", true),
        place("192.0.2.10", true),
        place("[2001:db8::7]:30210", false),
    ]));
    app.set_usual_port("30210".into());
    app.set_versions(Versions {
        launcher: version("0.1.0", Verdict::Current, ""),
        client: version("0.1.0", Verdict::NewerAvailable, "0.2.0"),
        layer: version("larp-amd 4.7.4", Verdict::Unknown, ""),
        game: version("1.0.2.7", Verdict::Unknown, ""),
        protocol: version("7", Verdict::Refused, "8"),
    });
    app.set_candidates(list(vec![
        Candidate {
            name: "larp-amd".into(),
            root: r"D:\Games\larp-amd-4.7.4".into(),
            supported: true,
        },
        Candidate {
            name: "VIctory".into(),
            root: r"C:\Users\ana\Downloads\victory".into(),
            supported: false,
        },
    ]));
    app.set_check_on_start(true);
    app.set_can_update(true);
    app.set_has_game(true);
    app.set_include_layer_log(true);
    app.set_game(r"D:\Games\GTA VI\game_scarlett_master.exe".into());
    app.set_mods_folders(list(vec![
        r"D:\Games\larp-amd-4.7.4\mods".into(),
        r"D:\Games\larp-amd-4.7.4\bin\mods".into(),
        r"C:\Users\ana\AppData\Local\larp\mods".into(),
    ]));
    app.set_copies(list(vec![
        ModFile {
            path: r"D:\Games\larp-amd-4.7.4\mods\sixm-client.dll".into(),
            version: "0.0.9".into(),
            wins: true,
            installed: false,
            ours: true,
        },
        ModFile {
            path: r"C:\Users\ana\AppData\Local\larp\mods\sixm-client.dll".into(),
            version: "0.1.0".into(),
            wins: false,
            installed: true,
            ours: true,
        },
    ]));
    app.set_status(ClientStatus {
        is_there: true,
        phase: "in_game".into(),
        loader: "initialised".into(),
        version: "0.1.0".into(),
        path: r"C:\Users\ana\AppData\Local\larp\mods\sixm-client.dll".into(),
        build: "9f2c4b1e77aa".into(),
        server: "play.vicebeach.net:30210, connected".into(),
        error: "".into(),
        pid: "19044".into(),
    });
    app.set_log("10:42:07.113  INFO  layer found  id=larp-amd root=D:\\Games\\larp-amd-4.7.4\n10:42:09.480  INFO  started  pid=19044 nonce=9f2c4b1e\n10:42:31.002  WARN  the status file is 12 s old".into());
    app.set_trip(Trip {
        place: place("grassrivers-rp.example.org:30311", true),
        leg: Leg::Game,
        file: "".into(),
        done: 0.0,
        can_cancel: false,
    });
}

/// In the place of the pictures, which are no part of what is looked at here: from white to dark, so
/// that text without something behind it is seen.
fn stand_in() -> slint::Image {
    let (width, height) = (320, 200);
    let mut pixels = SharedPixelBuffer::<Rgb8Pixel>::new(width, height);
    for (at, pixel) in pixels.make_mut_slice().iter_mut().enumerate() {
        let (x, y) = (at as u32 % width, at as u32 / width);
        let light = 255 - (x * 160 / width) as u8;
        let is_stripe = (x / 20 + y / 20) % 2 == 0;
        *pixel = Rgb8Pixel::new(light, light - 40 * u8::from(is_stripe), light / 2 + 40);
    }
    slint::Image::from_rgb8(pixels)
}

pub fn shoot(window: &MinimalSoftwareWindow, name: &str, size: (u32, u32)) {
    window.set_size(PhysicalSize::new(size.0, size.1));
    // Once for the elements to come up, once for their animations to end.
    for _ in 0..2 {
        slint::platform::update_timers_and_animations();
        window.request_redraw();
        window.draw_if_needed(|_| {});
        NOW.set(NOW.get() + Duration::from_secs(1));
    }
    slint::platform::update_timers_and_animations();
    let mut buffer = SharedPixelBuffer::<Rgb8Pixel>::new(size.0, size.1);
    window.request_redraw();
    window.draw_if_needed(|renderer| {
        renderer.render(buffer.make_mut_slice(), size.0 as usize);
    });
    if let Ok(folder) = env::var("SIXM_SHOTS") {
        let mut ppm = format!("P6 {} {} 255\n", size.0, size.1).into_bytes();
        ppm.extend_from_slice(buffer.as_bytes());
        fs::write(format!("{folder}/{name}.ppm"), ppm).expect("written");
    }
}

pub const BIG: (u32, u32) = (1080, 720);

/// A window nobody sees, with something in every place.
pub fn open() -> (App, Rc<MinimalSoftwareWindow>) {
    let window = MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
    let platform = Box::new(NoDisplay(window.clone()));
    slint::platform::set_platform(platform).expect("one per thread");
    let app = App::new().expect("a window");
    fill(&app);
    app.set_front(stand_in());
    app.set_is_front(true);
    app.show().expect("shown");
    window.set_size(PhysicalSize::new(BIG.0, BIG.1));
    (app, window)
}

pub fn click(window: &MinimalSoftwareWindow, x: f32, y: f32) {
    let position = LogicalPosition::new(x, y);
    let button = PointerEventButton::Left;
    window.dispatch_event(WindowEvent::PointerMoved { position });
    window.dispatch_event(WindowEvent::PointerPressed { position, button });
    window.dispatch_event(WindowEvent::PointerReleased { position, button });
}

pub fn scroll(window: &MinimalSoftwareWindow, x: f32, y: f32, by: f32) {
    window.dispatch_event(WindowEvent::PointerScrolled {
        position: LogicalPosition::new(x, y),
        delta_x: 0.0,
        delta_y: by,
    });
}

pub fn press(window: &MinimalSoftwareWindow, text: impl Into<SharedString>) {
    let text = text.into();
    window.dispatch_event(WindowEvent::KeyPressed { text: text.clone() });
    window.dispatch_event(WindowEvent::KeyReleased { text });
}

#[test]
fn every_screen_has_a_reachable_route() {
    let (app, window) = open();
    app.set_is_travelling(true);
    let at = |y: f32| (44.0, y);
    for ((x, y), screen) in [
        (at(170.0), Screen::Connect),
        (at(618.0), Screen::Diagnostics),
        (at(682.0), Screen::Settings),
        (at(554.0), Screen::Setup),
        (at(234.0), Screen::Progress),
        // A trip has no rail, only its own way back.
        (at(170.0), Screen::Progress),
        ((890.0, 646.0), Screen::Home),
        (at(170.0), Screen::Connect),
        (at(106.0), Screen::Home),
    ] {
        click(&window, x, y);
        assert_eq!(app.get_screen(), screen);
    }
    // The one after the favourites.
    click(&window, 938.0, 535.0);
    assert_eq!(app.get_screen(), Screen::Connect);
    // Before the setup the sign is the only way on, and the setup ends by itself.
    let layer = app.get_layer();
    app.set_layer(Layer::default());
    app.set_screen(Screen::Home);
    click(&window, 44.0, 170.0);
    assert_eq!(app.get_screen(), Screen::Home);
    click(&window, 120.0, 648.0);
    assert_eq!(app.get_screen(), Screen::Setup);
    click(&window, 44.0, 170.0);
    assert_eq!(app.get_screen(), Screen::Setup);
    shoot(&window, "setup-first", BIG);
    app.set_layer(layer);
    shoot(&window, "setup-ended", BIG);
    assert_eq!(app.get_screen(), Screen::Home);
}

#[test]
fn progress_cancel_returns_to_home() {
    let (app, window) = open();
    let mut trip = app.get_trip();
    trip.can_cancel = true;
    app.set_trip(trip);
    app.set_screen(Screen::Progress);
    shoot(&window, "progress-cancel", BIG);
    let is_cancelled = Rc::new(Cell::new(false));
    let heard = Rc::clone(&is_cancelled);
    app.on_cancel_trip(move || heard.set(true));
    click(&window, 890.0, 646.0);
    assert!(is_cancelled.get());
    assert_eq!(app.get_screen(), Screen::Home);
}

#[test]
fn every_screen_is_a_key_away() {
    let (app, window) = open();
    for (key, screen) in [
        ("2", Screen::Connect),
        ("3", Screen::Diagnostics),
        ("4", Screen::Settings),
        ("1", Screen::Home),
        ("k", Screen::Connect),
    ] {
        let control = SharedString::from(Key::Control);
        let text = control.clone();
        window.dispatch_event(WindowEvent::KeyPressed { text });
        press(&window, key);
        window.dispatch_event(WindowEvent::KeyReleased { text: control });
        assert_eq!(app.get_screen(), screen, "{key}");
    }
    // The field has the focus, and Return sends what is in it.
    let sent = Rc::new(RefCell::new(String::new()));
    let heard = Rc::clone(&sent);
    app.on_connect(move |address| *heard.borrow_mut() = address.to_string());
    "play.example.net".chars().for_each(|it| press(&window, it));
    press(&window, Key::Return);
    assert_eq!(*sent.borrow(), "play.example.net");
}

#[test]
fn the_window_has_its_own_buttons() {
    let (app, window) = open();
    // Also while there is a question.
    app.set_ask(Ask {
        question: Question::Link,
        subject: SharedString::from("play.example.net"),
    });
    shoot(&window, "bar", BIG);
    click(&window, 1014.0, 16.0);
    assert!(app.window().is_maximized());
    click(&window, 1014.0, 16.0);
    assert!(!app.window().is_maximized());
    click(&window, 970.0, 16.0);
    assert!(app.window().is_minimized());
    assert!(app.window().is_visible());
    click(&window, 1058.0, 16.0);
    assert!(!app.window().is_visible());
}

#[test]
fn a_question_takes_the_keyboard() {
    let (app, window) = open();
    let subject = SharedString::from("play.example.net");
    app.set_ask(Ask {
        question: Question::Link,
        subject,
    });
    shoot(&window, "ask-first", BIG);
    let control = SharedString::from(Key::Control);
    window.dispatch_event(WindowEvent::KeyPressed {
        text: control.clone(),
    });
    press(&window, "2");
    window.dispatch_event(WindowEvent::KeyReleased { text: control });
    assert_eq!(app.get_screen(), Screen::Home);
    click(&window, 100.0, 150.0);
    assert_eq!(
        app.get_screen(),
        Screen::Home,
        "the window behind it is shut"
    );
    press(&window, Key::Escape);
    assert_eq!(app.get_ask().question, Question::None);
}

/// Every step of the browser is a key, and a long list moves with the one in hand.
#[test]
fn the_folders_work_with_the_keyboard() {
    let (app, window) = open();
    let steps = Rc::new(RefCell::new(Vec::new()));
    let heard = Rc::clone(&steps);
    app.on_browse_to(move |path| heard.borrow_mut().push(path.to_string()));
    let heard = Rc::clone(&steps);
    app.on_browse_up(move || heard.borrow_mut().push("up".to_owned()));
    let heard = Rc::clone(&steps);
    app.on_stop_browsing(move || heard.borrow_mut().push("stop".to_owned()));
    app.set_browsing(Browsing {
        wanted: Wanted::Layer,
        folder: r"D:\Games".into(),
        folders: list((0..100).map(|it| format!("Folder {it}").into()).collect()),
        ..Browsing::default()
    });
    shoot(&window, "browse-first", BIG);
    (0..30).for_each(|_| press(&window, Key::DownArrow));
    press(&window, Key::UpArrow);
    shoot(&window, "browse-far", BIG);
    press(&window, Key::Return);
    press(&window, Key::Backspace);
    press(&window, Key::Escape);
    assert_eq!(*steps.borrow(), ["Folder 29", "up", "stop"]);
    // The last row that fits is the one in hand.
    steps.borrow_mut().clear();
    click(&window, 600.0, 520.0);
    assert_eq!(steps.borrow().len(), 1, "a row is a button");
}

fn servers(count: usize) -> ServerList {
    let names = [
        ("Vice Beach Roleplay", "eu-west, rp, serious", 211, 256),
        ("Port Gellhorn Drift", "us-east, drift, cars", 64, 64),
        (
            "Grassrivers Survival, a server with a long name that does not fit into one line of the window",
            "eu-central",
            58,
            0,
        ),
        ("Leonida Racing", "sa-east, racing", 12, 32),
    ];
    let row = |at: usize| {
        let (name, about, players, places) = names[at % names.len()];
        ServerRow {
            key: "".into(),
            place: place(&format!("192.0.2.{at}"), at == 1),
            name: name.into(),
            about: about.into(),
            players,
            places,
            version: if at == 3 { "0.2" } else { "" }.into(),
            needs_account: at == 0,
        }
    };
    ServerList {
        servers: list((0..count).map(row).collect()),
        has_more: count > 100,
        ..ServerList::default()
    }
}

#[test]
fn the_servers_work_with_the_keyboard_and_the_mouse() {
    let (app, window) = open();
    let steps = Rc::new(RefCell::new(Vec::new()));
    let heard = Rc::clone(&steps);
    app.on_join(move |row| heard.borrow_mut().push(row.place.address.to_string()));
    let heard = Rc::clone(&steps);
    let seen = app.as_weak();
    app.on_list_servers(move || {
        let filter = seen.unwrap().get_filter();
        heard.borrow_mut().push(format!("look {}", filter.name));
    });
    let heard = Rc::clone(&steps);
    app.on_more_servers(move || heard.borrow_mut().push("more".to_owned()));

    // With services the way to the servers leads to their list, and from there to the own ones.
    app.set_can_browse(true);
    app.set_servers(servers(150));
    click(&window, 44.0, 170.0);
    assert_eq!(app.get_screen(), Screen::Browser);
    shoot(&window, "servers", BIG);

    // What is typed goes out in one request.
    "ab".chars().for_each(|it| press(&window, it));
    assert!(steps.borrow().is_empty());
    shoot(&window, "servers-typed", BIG);
    assert_eq!(steps.take(), ["look ab"]);

    // The list is after the three fields and the buttons.
    (0..8).for_each(|_| press(&window, Key::Tab));
    (0..30).for_each(|_| press(&window, Key::DownArrow));
    press(&window, Key::UpArrow);
    shoot(&window, "servers-far", BIG);
    press(&window, Key::Return);
    assert_eq!(steps.take(), ["192.0.2.29"]);
    (0..200).for_each(|_| press(&window, Key::DownArrow));
    shoot(&window, "servers-end", BIG);
    assert_eq!(steps.take(), ["more"], "the end asks for the next page");
    click(&window, 500.0, 500.0);
    assert_eq!(steps.take().len(), 1, "a row is a button");

    click(&window, 960.0, 62.0);
    assert_eq!(app.get_screen(), Screen::Connect);
    shoot(&window, "servers-own", BIG);
    click(&window, 840.0, 62.0);
    assert_eq!(app.get_screen(), Screen::Browser);

    let mut shown = servers(2);
    shown.trouble = ListTrouble::Offline;
    shown.details = "the services cannot be reached: Connection refused".into();
    app.set_servers(shown);
    shoot(&window, "servers-offline", (860, 560));
    app.set_servers(ServerList::default());
    shoot(&window, "servers-none", BIG);
}

#[test]
fn a_server_says_what_it_is_while_its_address_is_typed() {
    let (app, window) = open();
    let asked = Rc::new(RefCell::new(Vec::new()));
    let heard = Rc::clone(&asked);
    app.on_ask_server(move |address| heard.borrow_mut().push(address.to_string()));
    app.invoke_go(Screen::Connect);
    shoot(&window, "connect-empty", BIG);
    "one".chars().for_each(|it| press(&window, it));
    assert!(asked.borrow().is_empty(), "not for every letter");
    shoot(&window, "connect-typed", BIG);
    assert_eq!(asked.take(), ["one"], "once");
    app.set_greeting(Greeting {
        said: Said::Something,
        name: "Vice Beach Roleplay".into(),
        description: "Serious roleplay in Vice Beach. New players start with a bicycle, a phone \
                      and a job in the harbour."
            .into(),
        about: "eu-west, rp".into(),
        players: 31,
        places: 64,
        needs: Needs::Account,
        version: "0.2".into(),
    });
    shoot(&window, "connect-greeting", BIG);
    shoot(&window, "connect-greeting-small", (860, 560));
    app.set_greeting(Greeting {
        said: Said::Silent,
        ..Greeting::default()
    });
    shoot(&window, "connect-silent", BIG);
}

#[test]
fn every_screen_can_be_drawn() {
    let (app, window) = open();
    for (name, screen) in [
        ("home", Screen::Home),
        ("connect", Screen::Connect),
        ("setup", Screen::Setup),
        ("settings", Screen::Settings),
        ("progress", Screen::Progress),
        ("diagnostics", Screen::Diagnostics),
    ] {
        app.set_screen(screen);
        shoot(&window, name, BIG);
    }
    app.set_waits(Waits {
        folder: true,
        copies: true,
        saves: true,
        report: true,
        sending: true,
        writing: false,
        removing: r"D:\Games\larp-amd-4.7.4\mods\sixm-client.dll".into(),
        taking_away: true,
        updates: true,
        servers: true,
        account: true,
        reporting_server: true,
    });
    app.set_is_searching(true);
    app.set_is_travelling(true);
    app.set_seconds(75);
    for (name, screen) in [
        ("setup-busy", Screen::Setup),
        ("settings-busy", Screen::Settings),
        ("progress-busy", Screen::Progress),
        ("diagnostics-busy", Screen::Diagnostics),
    ] {
        app.set_screen(screen);
        app.set_notice(Notice::Copied);
        shoot(&window, name, BIG);
    }
    app.set_notice(Notice::None);
    app.set_waits(Waits::default());
    let report = app.get_report();
    app.set_report(list(Vec::new()));
    app.set_report_written(r"C:\Users\ana\exports\sixm-report-2026-12-23T190500Z.zip".into());
    app.set_account(crate::ui::Account {
        state: crate::ui::AccountState::SignedIn,
        ..crate::ui::Account::default()
    });
    app.set_screen(Screen::Diagnostics);
    shoot(&window, "report-written", BIG);
    app.set_report_sent("0b0e7a3e-6b7a-4a34-9c06-2f0c3f7f7d11".into());
    shoot(&window, "report-sent", BIG);
    app.set_ask(Ask {
        question: Question::SendDump,
        subject: app.get_report_written(),
    });
    shoot(&window, "ask-send", (860, 560));
    app.set_ask(Ask::default());
    app.set_account(crate::ui::Account::default());
    app.set_report(report);
    app.set_is_searching(false);
    app.set_screen(Screen::Home);
    app.set_last(place("grassrivers-rp.example.org:30311", true));
    shoot(&window, "home-small", (860, 560));
    app.set_trouble(Trouble {
        problem: Problem::Refused,
        subject: "play.vicebeach.net".into(),
        details: "wrong protocol version: the server speaks 8, this client 7".into(),
    });
    app.set_can_retry(true);
    shoot(&window, "trouble", BIG);
    app.set_can_retry(false);
    app.set_trouble(Trouble {
        problem: Problem::NoAccount,
        subject: "play.vicebeach.net".into(),
        details: "".into(),
    });
    shoot(&window, "trouble-no-account", BIG);
    click(&window, 752.0, 416.0);
    assert_eq!(app.get_account_page(), AccountPage::SignIn);
    assert_eq!(app.get_trouble().problem, Problem::None);
    app.invoke_open_account(AccountPage::Closed);
    app.set_trouble(Trouble::default());
    app.set_ask(Ask {
        question: Question::Link,
        subject: "play.vicebeach.net:30311".into(),
    });
    shoot(&window, "ask", BIG);
    let key = ["0123abcd"; 8].join(" ");
    app.set_ask(Ask {
        question: Question::Trust,
        subject: format!("play.vicebeach.net:30311\n{key}").into(),
    });
    shoot(&window, "ask-trust", BIG);
    app.set_ask(Ask::default());
    app.set_browsing(Browsing {
        wanted: Wanted::Layer,
        folder: r"D:\Games".into(),
        folders: list((1..2000).map(|it| format!("Folder {it}").into()).collect()),
        at: 3,
        found: "larp-amd".into(),
        is_refused: false,
        has_parent: true,
    });
    app.set_spots(list(vec![
        spot(SpotKind::Downloads, r"C:\Users\ana\Downloads"),
        spot(SpotKind::Desktop, r"C:\Users\ana\Desktop"),
        spot(SpotKind::Home, r"C:\Users\ana"),
        spot(SpotKind::Disk, r"C:\"),
        spot(SpotKind::Disk, r"D:\"),
    ]));
    shoot(&window, "browse", BIG);
    let mut browsing = app.get_browsing();
    browsing.wanted = Wanted::Game;
    browsing.folder = r"D:\Games\empty".into();
    browsing.folders = list(vec![]);
    browsing.found = "".into();
    app.set_browsing(browsing);
    shoot(&window, "browse-empty", (860, 560));
    app.set_browsing(Browsing::default());
    app.set_last(Place::default());
    app.set_favorites(list(vec![]));
    app.set_layer(Layer::default());
    shoot(&window, "first", BIG);
    app.set_screen(Screen::Setup);
    shoot(&window, "setup-1", BIG);
    app.set_layer(Layer {
        state: LayerState::Ready,
        name: "larp-amd".into(),
        ..Layer::default()
    });
    app.set_has_game(false);
    app.set_game("".into());
    shoot(&window, "setup-2", BIG);
}
