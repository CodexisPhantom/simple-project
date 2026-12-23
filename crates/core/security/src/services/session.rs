//! The session of a player, as the launcher holds it (services.md §3).
//!
//! The access token is in memory only. The refresh token is in the [`TokenStore`], and a new one is
//! there before anything else happens, because the old one is used up.

use std::fmt;
use std::sync::Arc;

use sixm_telemetry::{Clock, MonotonicUs};
use zeroize::Zeroizing;

use super::api::{ReportCategory, TokensResponse};
use super::client::{ServicesClient, ServicesError};
use super::store::{Kept, TokenStore};
use crate::key::PUBLIC_KEY_LEN;
use crate::token::ticket::JOIN_TICKET_LEN;

/// What an access token has left when it is time for the next one.
const REFRESH_AT_LEFT_SECS: u64 = 5 * 60;

/// What a session needs around it.
#[derive(Clone)]
pub struct Surroundings {
    /// The services that the session is for.
    pub client: ServicesClient,
    /// Where the refresh token goes.
    pub store: Arc<dyn TokenStore>,
    /// Says when the access token gets old.
    pub clock: Arc<dyn Clock>,
}

/// A player who is logged in.
pub struct Session {
    around: Surroundings,
    kept: Kept,
    is_kept: bool,
    access_token: Zeroizing<String>,
    /// On the clock that nobody can set: the one on the wall may be wrong.
    refresh_at: MonotonicUs,
    expires_at: u64,
}

impl fmt::Debug for Session {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Session").finish_non_exhaustive()
    }
}

impl Session {
    /// Logs in.
    pub fn login(around: Surroundings, email: &str, password: &str) -> Result<Self, ServicesError> {
        let tokens = around.client.login(email, password)?;
        Ok(Self::new(around, email.to_owned(), tokens))
    }

    /// Goes on with the session of an earlier run. When the services do not want it any more, it is not
    /// in the store either; after any other error it still is.
    pub fn resume(around: Surroundings, kept: &Kept) -> Result<Self, ServicesError> {
        let tokens = around.refresh(kept)?;
        Ok(Self::new(around, kept.email.clone(), tokens))
    }

    fn new(around: Surroundings, email: String, tokens: TokensResponse) -> Self {
        let mut session = Self {
            around,
            kept: Kept {
                email,
                refresh_token: Zeroizing::default(),
            },
            is_kept: false,
            access_token: Zeroizing::default(),
            refresh_at: MonotonicUs(0),
            expires_at: 0,
        };
        session.take(tokens);
        session
    }

    fn take(&mut self, tokens: TokensResponse) {
        self.kept.refresh_token = tokens.refresh_token.into();
        self.is_kept = self.around.store.save(&self.kept).is_ok();
        if !self.is_kept {
            // The one that may still be there is used up.
            let _ = self.around.store.clear();
        }
        self.access_token = tokens.access_token.into();
        self.expires_at = tokens.refresh_expires_at;
        let left = tokens
            .access_expires_in
            .saturating_sub(REFRESH_AT_LEFT_SECS);
        let left_us = i64::try_from(left).map_or(i64::MAX, |secs| secs.saturating_mul(1_000_000));
        let now = self.around.clock.monotonic_us().0;
        self.refresh_at = MonotonicUs(now.saturating_add(left_us));
    }

    /// The token for a request: a new one if this one is good for 5 minutes or less.
    pub fn access_token(&mut self) -> Result<&str, ServicesError> {
        if self.around.clock.monotonic_us() >= self.refresh_at {
            let tokens = self.around.refresh(&self.kept)?;
            self.take(tokens);
        }
        Ok(&self.access_token)
    }

    /// Makes a request with the access token. If the services do not take it although it has time
    /// left, they are asked once more with a new one.
    fn ask<T>(
        &mut self,
        request: impl Fn(&ServicesClient, &str) -> Result<T, ServicesError>,
    ) -> Result<T, ServicesError> {
        let client = self.around.client.clone();
        let answer = request(&client, self.access_token()?);
        if !(answer.as_ref()).is_err_and(ServicesError::is_session_over) {
            return answer;
        }
        let tokens = self.around.refresh(&self.kept)?;
        self.take(tokens);
        request(&client, &self.access_token)
    }

    /// A ticket to the server with `server_key`.
    pub fn join_ticket(
        &mut self,
        server_key: &[u8; PUBLIC_KEY_LEN],
    ) -> Result<[u8; JOIN_TICKET_LEN], ServicesError> {
        self.ask(|client, token| client.request_join_ticket(token, server_key))
    }

    /// Reports the entry of the server with `server_key` in the list of the services.
    pub fn report_server(
        &mut self,
        server_key: &[u8; PUBLIC_KEY_LEN],
        category: ReportCategory,
        text: &str,
    ) -> Result<(), ServicesError> {
        self.ask(|client, token| client.report_server(token, server_key, category, text))
    }

    /// Closes the account, and says until when it can be had back, in Unix seconds. The services end
    /// every session with it, so there is none left to log out of.
    pub fn delete_account(&mut self) -> Result<u64, ServicesError> {
        let until = self.ask(ServicesClient::delete_account)?;
        let _ = self.around.store.clear();
        Ok(until)
    }

    /// Who is logged in.
    pub fn email(&self) -> &str {
        &self.kept.email
    }

    /// When the session ends if nobody uses it, in Unix seconds.
    pub fn expires_at(&self) -> u64 {
        self.expires_at
    }

    /// Whether the next run of the launcher can go on with it.
    pub fn is_kept(&self) -> bool {
        self.is_kept
    }

    /// Ends the session: on this computer in any case, and at the services if they answer.
    pub fn logout(&mut self) -> Result<(), ServicesError> {
        let token = self.access_token().map(|it| Zeroizing::new(it.to_owned()));
        // After the last refresh, which puts a new one there.
        let _ = self.around.store.clear();
        self.around.client.revoke(&token?)
    }
}

impl Surroundings {
    fn refresh(&self, kept: &Kept) -> Result<TokensResponse, ServicesError> {
        let tokens = self.client.refresh(&kept.refresh_token);
        if (tokens.as_ref()).is_err_and(ServicesError::is_session_over) {
            let _ = self.store.clear();
        }
        tokens
    }
}
