//! Signing in at the services. The tokens stay in [`Session`]; the window never sees one.

use std::rc::Rc;
use std::sync::{Arc, Mutex, PoisonError};

use sixm_security::services::{ServicesError, Session};

use super::Shell;
use crate::screens::account::{day, deletion_trouble, trouble};
use crate::ui::{Account, AccountForm, AccountPage, AccountState, AccountTrouble, App};

/// What came of a form.
enum Done {
    /// It goes on there.
    Next(AccountPage),
    SignedIn(Session),
}

impl Shell {
    pub(super) fn listen_to_account(self: &Rc<Self>, app: &App) {
        let shell = Rc::clone(self);
        app.on_submit_account(move || shell.submit_account());
        let shell = Rc::clone(self);
        app.on_sign_out(move || {
            shell.app().invoke_open_account(AccountPage::Closed);
            shell.sign_out();
        });
        let shell = Rc::clone(self);
        app.on_resume_account(move || shell.resume_account());
        let shell = Rc::clone(self);
        app.on_delete_account(move || shell.delete_account());
    }

    /// Closes the account, after the user has said yes to the question about it.
    fn delete_account(self: &Rc<Self>) {
        let session = self.state().session.clone();
        let (Some(session), false) = (session, self.app().get_waits().account) else {
            return;
        };
        self.wait(|it| it.account = true);
        self.app().set_account_trouble(AccountTrouble::None);
        let job = move || {
            let mut session = session.lock().unwrap_or_else(PoisonError::into_inner);
            session.delete_account()
        };
        self.work(job, |shell, deleted| {
            shell.wait(|it| it.account = false);
            let app = shell.app();
            match deleted {
                Ok(until) => {
                    shell.state().session = None;
                    let email = app.get_account().email;
                    shell.show_account(AccountState::Out, |it| {
                        it.email = email;
                        it.until = day(until).into();
                    });
                    app.set_account_form(AccountForm::default());
                    app.invoke_open_account(AccountPage::Deleted);
                }
                Err(error) => {
                    tracing::warn!(%error, "the account is not deleted");
                    if error.is_session_over() {
                        shell.session_is_over();
                        app.invoke_open_account(AccountPage::SignIn);
                    }
                    app.set_account_trouble(deletion_trouble(&error));
                }
            }
        });
    }

    /// Goes on with the session of the last time, if there was one.
    pub(super) fn resume_account(self: &Rc<Self>) {
        let Some(Ok(services)) = self.services.clone() else {
            return;
        };
        self.wait(|it| it.account = true);
        self.show_account(AccountState::Checking, |_| {});
        let job = move || {
            let kept = services.store.load().unwrap_or_else(|error| {
                tracing::warn!(%error, "the last session cannot be read");
                None
            })?;
            Some((kept.email.clone(), Session::resume(services, &kept)))
        };
        self.work(job, |shell, resumed| {
            shell.wait(|it| it.account = false);
            let Some((email, resumed)) = resumed else {
                return shell.show_account(AccountState::Out, |_| {});
            };
            let error = match resumed {
                Ok(session) => return shell.signed_in(session),
                Err(error) => error,
            };
            tracing::warn!(%error, "the last session does not go on");
            let is_over = error.is_session_over();
            let state = if is_over {
                AccountState::Over
            } else {
                AccountState::Offline
            };
            shell.show_account(state, |it| it.email = email.as_str().into());
            let app = shell.app();
            app.set_account_form(AccountForm {
                email: email.into(),
                ..AccountForm::default()
            });
            if is_over && app.get_account_page() == AccountPage::SignedIn {
                app.invoke_open_account(AccountPage::SignIn);
            }
        });
    }

    fn submit_account(self: &Rc<Self>) {
        let Some(services) = self.services.clone() else {
            return;
        };
        let app = self.app();
        let page = app.get_account_page();
        let AccountForm {
            name,
            email,
            password,
            code,
        } = app.get_account_form();
        self.wait(|it| it.account = true);
        app.set_account_trouble(AccountTrouble::None);
        let job = move || {
            let services = services?;
            let client = &services.client;
            let (email, code) = (email.trim(), code.trim());
            match page {
                AccountPage::Register => {
                    client.register(email, &password, name.trim())?;
                    return Ok(Done::Next(AccountPage::Confirm));
                }
                AccountPage::Forgot => {
                    client.ask_password_reset(email)?;
                    return Ok(Done::Next(AccountPage::Reset));
                }
                AccountPage::Confirm => {
                    client.verify_email(code)?;
                    if password.is_empty() {
                        return Ok(Done::Next(AccountPage::SignIn));
                    }
                }
                AccountPage::Reset => client.reset_password(code, &password)?,
                _ => {}
            }
            Session::login(services, email, &password).map(Done::SignedIn)
        };
        self.work(job, |shell, done: Result<Done, ServicesError>| {
            shell.wait(|it| it.account = false);
            let app = shell.app();
            // Whoever closed it does not want it back.
            let is_open = app.get_account_page() != AccountPage::Closed;
            let next = match done {
                Ok(Done::SignedIn(session)) => {
                    shell.signed_in(session);
                    app.set_account_form(AccountForm::default());
                    AccountPage::SignedIn
                }
                Ok(Done::Next(page)) => page,
                Err(ServicesError::Refused { code, .. }) if code == "email_not_verified" => {
                    AccountPage::Confirm
                }
                Err(error) => {
                    tracing::warn!(%error, "the services refuse the account");
                    return app.set_account_trouble(trouble(&error));
                }
            };
            if is_open {
                app.invoke_open_account(next);
            }
        });
    }

    fn signed_in(&self, session: Session) {
        self.show_account(AccountState::SignedIn, |it| {
            it.email = session.email().into();
            it.until = day(session.expires_at()).into();
            it.is_kept = session.is_kept();
        });
        self.state().session = Some(Arc::new(Mutex::new(session)));
    }

    /// The services do not know the session any more.
    pub(super) fn session_is_over(&self) {
        // A ticket or a report that was under way may say so after the player has signed out or
        // deleted the account, which is no news.
        if self.state().session.take().is_none() {
            return;
        }
        let email = self.app().get_account().email;
        self.show_account(AccountState::Over, |it| it.email = email.clone());
        self.app().set_account_form(AccountForm {
            email,
            ..AccountForm::default()
        });
    }

    /// Signs out here at once. If the services cannot be told, their session ends by itself.
    pub(super) fn sign_out(self: &Rc<Self>) {
        let session = self.state().session.take();
        self.show_account(AccountState::Out, |_| {});
        let Some(Ok(services)) = self.services.clone() else {
            return;
        };
        let job = move || match session {
            Some(session) => {
                let mut session = session.lock().unwrap_or_else(PoisonError::into_inner);
                if let Err(error) = session.logout() {
                    tracing::warn!(%error, "signed out on this computer only");
                }
            }
            None => {
                if let Err(error) = services.store.clear() {
                    tracing::warn!(%error, "the last session is still there");
                }
            }
        };
        self.work(job, |_, ()| {});
    }

    fn show_account(&self, state: AccountState, fill: impl FnOnce(&mut Account)) {
        let mut account = Account {
            state,
            ..Account::default()
        };
        fill(&mut account);
        self.app().set_account(account);
    }
}
