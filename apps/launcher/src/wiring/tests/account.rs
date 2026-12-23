//! The account, from the first mail to the next start of the launcher.

use std::io;

use sixm_security::services::{Kept, TokenStore};

use super::browser::with_services;
use super::http::Services;
use super::*;
use crate::ui::{AccountForm, AccountPage, AccountState, AccountTrouble};

#[derive(Default)]
pub struct Memory(Mutex<Option<Kept>>);

impl TokenStore for Memory {
    fn load(&self) -> io::Result<Option<Kept>> {
        Ok(self.0.lock().expect("the store").clone())
    }

    fn save(&self, kept: &Kept) -> io::Result<()> {
        *self.0.lock().expect("the store") = Some(kept.clone());
        Ok(())
    }

    fn clear(&self) -> io::Result<()> {
        *self.0.lock().expect("the store") = None;
        Ok(())
    }
}

/// Services with one account at most. `r<n>` is its refresh token, once each.
fn services() -> Services {
    let (mut password, mut is_confirmed) = (None::<String>, false);
    let mut number = 0;
    Services::new(move |asked| {
        let body: serde_json::Value = serde_json::from_str(&asked.body).unwrap_or_default();
        let text = |name: &str| body[name].as_str().unwrap_or_default().to_owned();
        let refused = |status, code: &str| (status, format!(r#"{{"error":"{code}"}}"#).into());
        let tokens = |number: u32| {
            let tokens = format!(
                r#"{{"access_token":"access-{number}","access_expires_at":0,"access_expires_in":900,
                    "refresh_token":"r{number}","refresh_expires_at":1800576000}}"#
            );
            (200, tokens.into())
        };
        match &*asked.path {
            "/v1/accounts" if text("password").len() < 8 => {
                let answer = r#"{"error":"invalid_fields","fields":["password"]}"#;
                (422, answer.into())
            }
            "/v1/accounts" => {
                password = Some(text("password"));
                (202, Vec::new())
            }
            "/v1/accounts/verify" if text("secret") != "c0de" => refused(400, "invalid_secret"),
            "/v1/accounts/verify" => {
                is_confirmed = true;
                (204, Vec::new())
            }
            "/v1/accounts/password-resets" => (202, Vec::new()),
            "/v1/accounts/password-resets/c0de" => {
                password = Some(text("password"));
                (204, Vec::new())
            }
            "/v1/sessions" if Some(text("password")) != password => {
                refused(401, "invalid_credentials")
            }
            "/v1/sessions" if !is_confirmed => refused(403, "email_not_verified"),
            "/v1/sessions/refresh" if text("refresh_token") != format!("r{number}") => {
                refused(401, "invalid_token")
            }
            "/v1/sessions" | "/v1/sessions/refresh" => {
                number += 1;
                tokens(number)
            }
            "/v1/reports/diagnostics" if !asked.is_zip => refused(422, "not_a_report"),
            "/v1/reports/diagnostics" => {
                assert!(asked.head.contains(&format!("bearer access-{number}\r\n")));
                (201, r#"{"report_id":"77-ab"}"#.into())
            }
            "/v1/sessions/revoke" => {
                let is_ours = asked.head.contains(&format!("bearer access-{number}\r\n"));
                assert!(is_ours, "{}", asked.head);
                number += 1;
                (204, Vec::new())
            }
            other => panic!("{other}"),
        }
    })
}

struct Launcher {
    app: App,
    window: Rc<MinimalSoftwareWindow>,
    shell: Rc<Shell>,
    store: Arc<Memory>,
}

impl Launcher {
    fn new(folder: &Path, address: &str) -> Self {
        let (app, window) = open();
        let store = Arc::new(Memory::default());
        drop(with_services(&app, folder, address));
        let shell = Self::start(&app, folder, &store);
        Self {
            app,
            window,
            shell,
            store,
        }
    }

    fn start(app: &App, folder: &Path, store: &Arc<Memory>) -> Rc<Shell> {
        let places = Places {
            store: Some(store.clone()),
            ..places(folder)
        };
        let shell = Shell::new(app, places);
        shell.resume_account();
        assert_eq!(app.get_account().state, AccountState::Checking);
        shell.finish_jobs();
        shell
    }

    fn restart(&mut self, folder: &Path) {
        self.shell = Self::start(&self.app, folder, &self.store);
    }

    /// Sends the page with this in its form, and returns where it leads.
    fn submit(&self, fill: impl FnOnce(&mut AccountForm)) -> (AccountPage, AccountTrouble) {
        let mut form = self.app.get_account_form();
        fill(&mut form);
        self.app.set_account_form(form);
        self.app.invoke_submit_account();
        assert!(self.app.get_waits().account);
        self.shell.finish_jobs();
        assert!(!self.app.get_waits().account);
        (self.app.get_account_page(), self.app.get_account_trouble())
    }

    fn token(&self) -> Option<String> {
        let kept = self.store.load().expect("the store");
        kept.map(|it| it.refresh_token.to_string())
    }

    fn state(&self) -> AccountState {
        self.app.get_account().state
    }
}

#[test]
fn a_new_player_is_signed_in_after_the_mail_and_at_the_next_start() {
    let folder = folder("account");
    let services = services();
    let mut it = Launcher::new(&folder, &services.address);
    assert_eq!(it.state(), AccountState::Out);
    it.app.invoke_open_account(AccountPage::Register);
    let answer = it.submit(|form| {
        form.name = "Ana".into();
        form.email = " ana@example.test ".into();
        form.password = "short".into();
    });
    let weak = (AccountPage::Register, AccountTrouble::WeakPassword);
    assert_eq!(answer, weak);
    let answer = it.submit(|form| form.password = "long enough".into());
    assert_eq!(answer, (AccountPage::Confirm, AccountTrouble::None));

    // Without the code there is no way in, and the way leads back to it.
    it.app.invoke_open_account(AccountPage::SignIn);
    assert_eq!(it.submit(|_| {}).0, AccountPage::Confirm);
    let answer = it.submit(|form| form.code = "wrong".into());
    assert_eq!(answer, (AccountPage::Confirm, AccountTrouble::BadCode));
    let answer = it.submit(|form| form.code = "c0de\n".into());
    assert_eq!(answer, (AccountPage::SignedIn, AccountTrouble::None));
    let account = it.app.get_account();
    assert_eq!(account.state, AccountState::SignedIn);
    assert_eq!(account.email, "ana@example.test");
    assert_eq!(account.until, "22 January 2027");
    assert!(account.is_kept);
    assert_eq!(it.app.get_account_form().password, "");
    assert_eq!(it.token().as_deref(), Some("r1"));

    // Nothing of it is in the folder of the launcher.
    let settings = fs::read_to_string(folder.join("config.toml")).expect("a file");
    assert!(!settings.contains("ana@") && !settings.contains("access-1"));

    it.restart(&folder);
    assert_eq!(it.app.get_account(), account);
    assert_eq!(it.token().as_deref(), Some("r2"), "each one works once");

    it.app.invoke_sign_out();
    assert_eq!(it.state(), AccountState::Out);
    it.shell.finish_jobs();
    assert_eq!(it.token(), None);
}

#[test]
fn a_wrong_password_is_one_sentence_and_a_new_one_signs_in() {
    let folder = folder("password");
    let services = services();
    let it = Launcher::new(&folder, &services.address);
    it.app.invoke_open_account(AccountPage::Register);
    it.submit(|form| {
        form.email = "ana@example.test".into();
        form.password = "long enough".into();
    });
    it.submit(|form| form.code = "c0de".into());
    it.app.invoke_sign_out();
    it.shell.finish_jobs();

    it.app.invoke_open_account(AccountPage::SignIn);
    let wrong = (AccountPage::SignIn, AccountTrouble::Wrong);
    let answer = it.submit(|form| {
        form.email = "ana@example.test".into();
        form.password = "forgotten".into();
    });
    assert_eq!(answer, wrong);
    it.app.invoke_open_account(AccountPage::Forgot);
    assert_eq!(it.app.get_account_trouble(), AccountTrouble::None);
    assert_eq!(it.submit(|_| {}).0, AccountPage::Reset);
    assert_eq!(it.app.get_account_form().password, "");
    let answer = it.submit(|form| {
        form.code = "c0de".into();
        form.password = "another one".into();
    });
    assert_eq!(answer, (AccountPage::SignedIn, AccountTrouble::None));

    // Whoever closes the window meanwhile is signed in all the same, and is not asked back.
    it.app.invoke_open_account(AccountPage::SignIn);
    let form = AccountForm {
        email: "ana@example.test".into(),
        password: "another one".into(),
        ..AccountForm::default()
    };
    it.app.set_account_form(form);
    it.app.invoke_submit_account();
    it.app.invoke_open_account(AccountPage::Closed);
    it.shell.finish_jobs();
    assert_eq!(it.state(), AccountState::SignedIn);
    assert_eq!(it.app.get_account_page(), AccountPage::Closed);
}

#[test]
fn a_session_that_ended_elsewhere_asks_for_the_password_and_silence_does_not() {
    let folder = folder("session");
    let first = services();
    let mut it = Launcher::new(&folder, &first.address);
    let kept = Kept {
        email: "ana@example.test".to_owned(),
        refresh_token: "r0".to_owned().into(),
    };
    it.store.save(&kept).expect("saved");
    first.stop();
    it.restart(&folder);
    assert_eq!(it.state(), AccountState::Offline);
    assert_eq!(it.app.get_account().email, "ana@example.test");
    assert_eq!(it.token().as_deref(), Some("r0"), "it may still be good");

    // With another address the launcher has other services, which know another token.
    let second = services();
    let mut stale = kept.clone();
    stale.refresh_token = "stolen".to_owned().into();
    it.store.save(&stale).expect("saved");
    drop(with_services(&it.app, &folder, &second.address));
    it.restart(&folder);
    assert_eq!(it.state(), AccountState::Over);
    assert_eq!(it.token(), None);
    assert_eq!(it.app.get_account_form().email, "ana@example.test");

    // Signed out without an answer is signed out.
    it.store.save(&kept).expect("saved");
    it.restart(&folder);
    assert_eq!(it.state(), AccountState::SignedIn);
    second.stop();
    it.app.invoke_sign_out();
    it.shell.finish_jobs();
    assert_eq!((it.state(), it.token()), (AccountState::Out, None));
}

/// Every page of the dialog, with the mouse and the keyboard.
#[test]
fn the_dialog_opens_from_the_rail_and_works_with_the_keyboard() {
    use crate::screens::tests::{BIG, click, press, shoot};
    use slint::platform::Key;

    let folder = folder("dialog");
    let services = services();
    let it = Launcher::new(&folder, &services.address);
    let (app, window) = (&it.app, &it.window);
    app.set_screen(Screen::Settings);
    click(window, 44.0, 490.0);
    assert_eq!(app.get_account_page(), AccountPage::SignIn);
    shoot(window, "account-sign-in", BIG);
    let type_in = |text: &str| text.chars().for_each(|it| press(window, it));
    type_in("ana@example.test");
    press(window, Key::Tab);
    type_in("some password");
    shoot(window, "account-typed", BIG);
    let form = app.get_account_form();
    assert_eq!(form.email, "ana@example.test");
    assert_eq!(form.password, "some password");
    press(window, Key::Return);
    it.shell.finish_jobs();
    assert_eq!(app.get_account_trouble(), AccountTrouble::Wrong);
    shoot(window, "account-wrong", BIG);
    for (page, name) in [
        (AccountPage::Register, "account-register"),
        (AccountPage::Confirm, "account-confirm"),
        (AccountPage::Forgot, "account-forgot"),
        (AccountPage::Reset, "account-reset"),
    ] {
        app.invoke_open_account(page);
        shoot(window, name, (860, 560));
    }
    app.set_account(crate::ui::Account {
        state: AccountState::SignedIn,
        email: "ana@example.test".into(),
        until: "22 January 2027".into(),
        is_kept: true,
    });
    app.invoke_open_account(AccountPage::SignedIn);
    shoot(window, "account", BIG);
    press(window, Key::Escape);
    assert_eq!(app.get_account_page(), AccountPage::Closed);
    assert_eq!(app.get_account_form().password, "");
}

#[test]
fn a_report_is_sent_after_a_yes_and_never_by_itself() {
    let folder = folder("send");
    let services = services();
    let it = Launcher::new(&folder, &services.address);
    let app = &it.app;
    app.invoke_prepare_report();
    it.shell.finish_jobs();
    app.invoke_write_report();
    it.shell.finish_jobs();
    let written = app.get_report_written();
    assert!(!written.is_empty());

    let kept = Kept {
        email: "ana@example.test".to_owned(),
        refresh_token: "r0".to_owned().into(),
    };
    it.store.save(&kept).expect("saved");
    it.shell.resume_account();
    it.shell.finish_jobs();
    app.invoke_send_report();
    let ask = app.get_ask();
    assert_eq!(
        (ask.question, &ask.subject),
        (Question::SendReport, &written)
    );
    assert!(!app.get_waits().sending, "only asked so far");
    app.invoke_agreed(ask.clone());
    assert!(app.get_waits().sending);
    it.shell.finish_jobs();
    assert_eq!(app.get_report_sent(), "77-ab");
    assert!(!app.get_waits().sending);

    app.set_has_dumps(true);
    app.invoke_send_report();
    assert_eq!(app.get_ask().question, Question::SendDump);

    // What the services do not take is said, and the file stays.
    fs::write(&*written, "no zip").expect("a file");
    app.invoke_agreed(ask.clone());
    it.shell.finish_jobs();
    let trouble = app.get_trouble();
    assert_eq!(trouble.problem, Problem::ReportNotSent);
    assert!(trouble.details.contains("not_a_report"));
    fs::remove_file(&*written).expect("a file");
    app.invoke_agreed(ask);
    it.shell.finish_jobs();
    assert_eq!(app.get_trouble().problem, Problem::ReportNotSent);
    assert_eq!(it.state(), AccountState::SignedIn);
}
