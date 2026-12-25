//! Reporting a server of the list, from its flag to the answer.

use sixm_proto::{PROTOCOL, encode_version};
use sixm_security::Accounts;
use sixm_security::listing::{Listing, ListingPage};
use sixm_security::services::{Kept, TokenStore};
use slint::platform::Key;

use super::account::Memory;
use super::browser::with_services;
use super::http::Services;
use super::*;
use crate::screens::tests::{BIG, press, shoot};
use crate::ui::{AccountPage, AccountState, ReportAnswer, ReportReason};

const SMALL: (u32, u32) = (860, 560);
/// As long as the list allows, so that the pictures have the tallest dialog.
const NAME: &str = "Vice Beach Roleplay, the serious one with jobs and a harbour, EU";

/// Services with one server on their list. A report gets the status and the code in `answer`, and after
/// a 401 the session cannot be renewed either.
fn services(answer: Arc<Mutex<(u16, &'static str)>>) -> (Services, Arc<Mutex<Vec<String>>>) {
    let reports = Arc::new(Mutex::new(Vec::new()));
    let heard = Arc::clone(&reports);
    let services = Services::new(move |asked| {
        let (status, code) = *answer.lock().expect("the answer");
        let refused = |status, code: &str| (status, format!(r#"{{"error":"{code}"}}"#).into());
        match &*asked.path {
            "/v1/sessions/refresh" if status == 401 => refused(401, "invalid_token"),
            "/v1/sessions/refresh" => {
                let tokens = r#"{"access_token":"access","access_expires_at":0,"access_expires_in":900,
                    "refresh_token":"r","refresh_expires_at":1800576000}"#;
                (200, tokens.into())
            }
            "/v1/server-reports" => {
                assert!(asked.head.contains("bearer access\r\n"), "{}", asked.head);
                heard.lock().expect("the reports").push(asked.body.clone());
                match status {
                    204 => (204, Vec::new()),
                    _ => refused(status, code),
                }
            }
            path if path.starts_with("/v1/servers?") => {
                let server = Listing {
                    server_key: [7; 32],
                    name: NAME.to_owned(),
                    address: "192.0.2.7:30210".to_owned(),
                    region: "eu".to_owned(),
                    tags: Vec::new(),
                    players_online: 31,
                    max_players: 64,
                    protocol_version: encode_version(PROTOCOL),
                    accounts: Accounts::Optional,
                    last_seen: 0,
                };
                let page = ListingPage {
                    servers: vec![server],
                    has_more: false,
                };
                (200, page.encode())
            }
            other => panic!("{other}"),
        }
    });
    (services, reports)
}

#[test]
fn a_listed_server_is_reported_and_every_answer_is_said() {
    let folder = folder("report");
    let answer = Arc::new(Mutex::new((204, "")));
    let (services, reports) = services(Arc::clone(&answer));
    let (app, window) = open();
    drop(with_services(&app, &folder, &services.address));
    let store = Arc::new(Memory::default());
    let places = Places {
        store: Some(store.clone()),
        ..places(&folder)
    };
    let shell = Shell::new(&app, places);
    app.invoke_go(Screen::Browser);
    shell.finish_jobs();
    let sent = || reports.lock().expect("the reports").len();
    // The flag of the first row comes after the filters and the list.
    let flag = || {
        app.invoke_go(Screen::Connect);
        shoot(&window, "report-elsewhere", BIG);
        app.invoke_go(Screen::Browser);
        shell.finish_jobs();
        shoot(&window, "report-servers", BIG);
        (0..9).for_each(|_| press(&window, Key::Tab));
        shoot(&window, "report-flag", BIG);
        press(&window, Key::Return);
        assert_eq!(app.get_server_report().name, NAME);
        shoot(&window, "report-dialog", BIG);
    };
    let tabs = |count: usize| (0..count).for_each(|_| press(&window, Key::Tab));

    // Who is not signed in is led to signing in, and nothing goes out.
    flag();
    shoot(&window, "report-signed-out", BIG);
    shoot(&window, "report-signed-out-small", SMALL);
    // Cancel, then "Sign in".
    tabs(2);
    press(&window, Key::Return);
    assert_eq!(app.get_server_report().key, "");
    assert_eq!(app.get_account_page(), AccountPage::SignIn);
    app.invoke_open_account(AccountPage::Closed);
    assert_eq!(sent(), 0);

    let kept = Kept {
        email: "ana@example.test".to_owned(),
        refresh_token: "r".to_owned().into(),
    };
    store.save(&kept).expect("saved");
    shell.resume_account();
    shell.finish_jobs();

    flag();
    shoot(&window, "report-empty", BIG);
    shoot(&window, "report-empty-small", SMALL);
    // Without a reason there is nothing to send.
    app.invoke_send_server_report();
    assert!(!app.get_waits().reporting_server);
    // The first of the reasons, the text after the last one, and past "Cancel" to "Send".
    tabs(1);
    press(&window, Key::Return);
    assert_eq!(app.get_server_report_reason(), ReportReason::Impersonation);
    tabs(4);
    "It is not them".chars().for_each(|it| press(&window, it));
    assert_eq!(app.get_server_report_text(), "It is not them");
    shoot(&window, "report-filled", BIG);
    shoot(&window, "report-filled-small", SMALL);
    tabs(2);
    // The services do not answer before this is let go: a picture also looks after the jobs.
    let held = answer.lock().expect("the answer");
    press(&window, Key::Return);
    assert!(app.get_waits().reporting_server);
    shoot(&window, "report-busy", BIG);
    // Neither a second press nor Escape does anything while it is on its way.
    press(&window, Key::Return);
    app.invoke_send_server_report();
    press(&window, Key::Escape);
    assert_ne!(app.get_server_report().key, "");
    drop(held);
    shell.finish_jobs();
    assert_eq!(app.get_server_report_answer(), ReportAnswer::Sent);
    let body: serde_json::Value =
        serde_json::from_str(&reports.lock().expect("the reports")[0]).expect("JSON");
    let key = "BwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwc";
    let expected = serde_json::json!({
        "server_key": key, "category": "impersonation", "text": "It is not them"
    });
    assert_eq!(body, expected);
    shoot(&window, "report-sent-thanks", BIG);
    shoot(&window, "report-sent-thanks-small", SMALL);
    press(&window, Key::Escape);
    assert_eq!(app.get_server_report().key, "");
    assert_eq!(sent(), 1);

    // Bytes are counted, not letters: 257 of these are one too many.
    flag();
    assert_eq!(app.get_server_report_text(), "", "a new report is empty");
    app.set_server_report_reason(ReportReason::Other);
    app.set_server_report_text("\u{e9}".repeat(257).into());
    shoot(&window, "report-too-long", BIG);
    shoot(&window, "report-too-long-small", SMALL);
    app.invoke_send_server_report();
    assert!(!app.get_waits().reporting_server);
    app.set_server_report_text("a line\n".repeat(12).into());
    shoot(&window, "report-many-lines", BIG);

    app.set_server_report_text("".into());
    for (status, code, expected, name) in [
        (429, "rate_limited", ReportAnswer::TooMany, "too-many"),
        (
            403,
            "email_not_verified",
            ReportAnswer::Unconfirmed,
            "unconfirmed",
        ),
        (422, "invalid_fields", ReportAnswer::Refused, "refused"),
        (503, "unavailable", ReportAnswer::Offline, "offline"),
        (404, "not_found", ReportAnswer::Gone, "gone"),
    ] {
        *answer.lock().expect("the answer") = (status, code);
        app.invoke_send_server_report();
        shell.finish_jobs();
        assert_eq!(app.get_server_report_answer(), expected, "{status}");
        shoot(&window, &format!("report-{name}"), BIG);
        shoot(&window, &format!("report-{name}-small"), SMALL);
    }
    press(&window, Key::Escape);
    assert_eq!(
        app.get_server_report().key,
        "",
        "the keyboard is still there"
    );

    // The session ends elsewhere.
    *answer.lock().expect("the answer") = (401, "invalid_token");
    flag();
    app.set_server_report_reason(ReportReason::FakeCounts);
    app.invoke_send_server_report();
    shell.finish_jobs();
    assert_eq!(app.get_account().state, AccountState::Over);
    assert_eq!(app.get_server_report_answer(), ReportAnswer::Over);
    shoot(&window, "report-over", BIG);
    shoot(&window, "report-over-small", SMALL);
    press(&window, Key::Escape);
    assert_eq!(app.get_server_report().key, "");

    // Nobody there at all.
    *answer.lock().expect("the answer") = (204, "");
    shell.resume_account();
    store.save(&kept).expect("saved");
    shell.resume_account();
    shell.finish_jobs();
    flag();
    services.stop();
    app.set_server_report_reason(ReportReason::Abusive);
    app.invoke_send_server_report();
    shell.finish_jobs();
    assert_eq!(app.get_server_report_answer(), ReportAnswer::Offline);
}
