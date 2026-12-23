//! The HTTP client of the services.

use std::fmt;
use std::fs::File;
use std::sync::Arc;
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use ureq::http::{Response, Uri};
use ureq::tls::{RootCerts, TlsConfig};
use ureq::{Agent, Body, RequestBuilder};
use zeroize::Zeroizing;

use super::api::{
    BrowseQuery, DeletedResponse, LoginRequest, RefreshRequest, RegisterRequest, ReportCategory,
    ReportResponse, ResetMailRequest, ResetRequest, ServerReportRequest, TicketRequest,
    TicketResponse, TokensResponse, VerifyRequest, escaped,
};
use crate::identity::ServerIdentity;
use crate::key::{KeyList, PUBLIC_KEY_LEN, PublicKeySet};
use crate::listing::{
    Delist, Heartbeat, HeartbeatAck, ListingMessage, ListingPage, Registered, Registration,
    SIGNATURE_HEADER, seal,
};
use crate::token::ticket::JOIN_TICKET_LEN;

/// No answer of the services comes near it: a full page of the browser is about 25 KB.
const MAX_ANSWER_BYTES: u64 = 1024 * 1024;
/// How long a report may take: 100 MB at 1 Mbit/s.
const UPLOAD_TIMEOUT: Duration = Duration::from_secs(15 * 60);
/// How long an upload may stand still. The services wait as long.
const UPLOAD_PAUSE: Duration = Duration::from_secs(30);

type Result<T> = std::result::Result<T, ServicesError>;

/// Why the services gave no good answer.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ServicesError {
    /// Passwords and tokens would cross the network in the open.
    #[error("the address of the services must start with https://")]
    Address,
    /// No answer came.
    #[error("the services cannot be reached: {0}")]
    Unreachable(String),
    /// They said no.
    #[error("the services answered {status} {code}{}", list(.fields))]
    Refused {
        /// The HTTP status.
        status: u16,
        /// The code in the answer, such as `invalid_token`. Empty if there is none.
        code: String,
        /// The fields that are wrong, with the code `invalid_fields`.
        fields: Vec<String>,
        /// How long to wait before the next request.
        retry_after: Option<Duration>,
    },
    /// The answer is not the one of this request.
    #[error("the answer of the services cannot be read")]
    Answer,
}

impl ServicesError {
    /// Whether the session is over, so that only the password helps.
    pub fn is_session_over(&self) -> bool {
        matches!(self, Self::Refused { status: 401, .. })
    }
}

fn list(fields: &[String]) -> String {
    if fields.is_empty() {
        return String::new();
    }
    format!(": {}", fields.join(", "))
}

/// The services at one address.
///
/// Every call blocks, for at most the timeout: a caller with something else to do makes it on a
/// thread of its own. It is cheap to clone, and the clones share their connections.
#[derive(Clone)]
pub struct ServicesClient {
    agent: Agent,
    base_url: String,
}

impl fmt::Debug for ServicesClient {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ServicesClient")
            .field("base_url", &self.base_url)
            .finish_non_exhaustive()
    }
}

impl ServicesClient {
    /// A client for the services at `base_url`, which is `https://` unless it is this machine.
    pub fn new(base_url: &str, timeout: Duration) -> Result<Self> {
        let address: Uri = base_url.parse().map_err(|_| ServicesError::Address)?;
        let is_here = matches!(address.host(), Some("127.0.0.1" | "[::1]" | "localhost"));
        match address.scheme_str() {
            Some("https") => {}
            Some("http") if is_here => {}
            _ => return Err(ServicesError::Address),
        }
        // The system decides which certificates are good, as for its browser.
        let tls = TlsConfig::builder()
            .root_certs(RootCerts::PlatformVerifier)
            .unversioned_rustls_crypto_provider(ring())
            .build();
        let config = Agent::config_builder()
            .tls_config(tls)
            .timeout_global(Some(timeout))
            // Tokens go to this address and nowhere else.
            .max_redirects(0)
            .http_status_as_error(false)
            .build();
        Ok(Self {
            agent: config.new_agent(),
            base_url: base_url.trim_end_matches('/').to_owned(),
        })
    }

    /// Makes an account. A mail brings the code for [`verify_email`](Self::verify_email); the answer
    /// is the same for an address that has an account.
    pub fn register(&self, email: &str, password: &str, display_name: &str) -> Result<()> {
        let request = RegisterRequest {
            email: email.to_owned(),
            password: password.to_owned(),
            display_name: display_name.to_owned(),
        };
        self.post_json("/v1/accounts", None, &request).map(drop)
    }

    /// Uses the code of a mail.
    pub fn verify_email(&self, secret: &str) -> Result<()> {
        let secret = secret.to_owned();
        self.post_json("/v1/accounts/verify", None, &VerifyRequest { secret })
            .map(drop)
    }

    /// Asks for a mail with a code for [`reset_password`](Self::reset_password). The answer is the same
    /// for an address without an account.
    pub fn ask_password_reset(&self, email: &str) -> Result<()> {
        let email = email.to_owned();
        let path = "/v1/accounts/password-resets";
        self.post_json(path, None, &ResetMailRequest { email })
            .map(drop)
    }

    /// Sets a new password with the code of a mail. That ends every session of the account.
    pub fn reset_password(&self, secret: &str, password: &str) -> Result<()> {
        let password = password.to_owned();
        let path = format!("/v1/accounts/password-resets/{}", escaped(secret));
        self.post_json(&path, None, &ResetRequest { password })
            .map(drop)
    }

    /// Starts a session.
    pub fn login(&self, email: &str, password: &str) -> Result<TokensResponse> {
        let request = LoginRequest {
            email: email.to_owned(),
            password: password.to_owned(),
        };
        json(&self.post_json("/v1/sessions", None, &request)?)
    }

    /// Changes a refresh token into a new pair. A second use of the old one ends the session. After
    /// [`ServicesError::Unreachable`] nobody knows whether that was the first one, and trying again is
    /// the only way to find out.
    pub fn refresh(&self, refresh_token: &str) -> Result<TokensResponse> {
        let refresh_token = refresh_token.to_owned();
        let request = RefreshRequest { refresh_token };
        json(&self.post_json("/v1/sessions/refresh", None, &request)?)
    }

    /// The address that this client was made with.
    pub fn base_url(&self) -> &str {
        &self.base_url
    }

    /// Ends the session of `access_token`.
    pub fn revoke(&self, access_token: &str) -> Result<()> {
        let request = self.post("/v1/sessions/revoke", Some(access_token));
        answer(request.send_empty()).map(drop)
    }

    /// Closes the account of `access_token` and says until when it can be had back, in Unix seconds.
    /// Every session of it ends.
    pub fn delete_account(&self, access_token: &str) -> Result<u64> {
        let request = self.agent.delete(format!("{}/v1/account", self.base_url));
        let body = answer(with_token(request, access_token).call())?;
        json::<DeletedResponse>(&body).map(|it| it.recoverable_until)
    }

    /// Asks for a ticket to the server with `server_key`. It is good for 60 seconds, once.
    pub fn request_join_ticket(
        &self,
        access_token: &str,
        server_key: &[u8; PUBLIC_KEY_LEN],
    ) -> Result<[u8; JOIN_TICKET_LEN]> {
        let server_key = URL_SAFE_NO_PAD.encode(server_key);
        let request = TicketRequest { server_key };
        let body = self.post_json("/v1/join-tickets", Some(access_token), &request)?;
        bytes(&json::<TicketResponse>(&body)?.ticket)
    }

    /// Sends a diagnostics report and returns its number. Only for a player who has said so.
    pub fn upload_diagnostics(&self, access_token: &str, report: &File) -> Result<String> {
        let request = self.post("/v1/reports/diagnostics", Some(access_token));
        let request = request
            .header("content-type", "application/zip")
            .config()
            .timeout_global(Some(UPLOAD_TIMEOUT))
            .timeout_per_write(Some(UPLOAD_PAUSE))
            .build();
        json::<ReportResponse>(&answer(request.send(report))?).map(|it| it.report_id)
    }

    /// Reports the entry of the server with `server_key` in the list, with at most
    /// [`MAX_REPORT_TEXT_BYTES`](super::MAX_REPORT_TEXT_BYTES) of text.
    pub fn report_server(
        &self,
        access_token: &str,
        server_key: &[u8; PUBLIC_KEY_LEN],
        category: ReportCategory,
        text: &str,
    ) -> Result<()> {
        let request = ServerReportRequest {
            server_key: URL_SAFE_NO_PAD.encode(server_key),
            category,
            text: text.to_owned(),
        };
        self.post_json("/v1/server-reports", Some(access_token), &request)
            .map(drop)
    }

    /// Reads one page of the server browser.
    pub fn browse(&self, query: &BrowseQuery) -> Result<ListingPage> {
        let request = self.get(&format!("/v1/servers?{}", query.encode()));
        ListingPage::decode(&answer(request.call())?).map_err(|_| ServicesError::Answer)
    }

    /// The keys the services sign with now, for a program that is older than they are.
    pub fn signing_keys(&self) -> Result<PublicKeySet> {
        let body = answer(self.get("/v1/signing-keys").call())?;
        let keys = KeyList::decode(&body).and_then(|list| list.key_set());
        keys.map_err(|_| ServicesError::Answer)
    }

    /// Puts a server on the master list.
    pub fn register_server(
        &self,
        identity: &ServerIdentity,
        message: &Registration,
    ) -> Result<Registered> {
        let body = self.post_signed("/v1/servers", identity, message)?;
        Registered::decode(&body).map_err(|_| ServicesError::Answer)
    }

    /// Says that a server is still there.
    pub fn heartbeat(
        &self,
        identity: &ServerIdentity,
        message: &Heartbeat,
    ) -> Result<HeartbeatAck> {
        let path = format!("/v1/servers/{:032x}/heartbeat", message.server_id);
        let body = self.post_signed(&path, identity, message)?;
        HeartbeatAck::decode(&body).map_err(|_| ServicesError::Answer)
    }

    /// Takes a server off the list.
    pub fn delist(&self, identity: &ServerIdentity, message: &Delist) -> Result<()> {
        let path = format!("/v1/servers/{:032x}/delist", message.server_id);
        self.post_signed(&path, identity, message).map(drop)
    }

    fn get(&self, path: &str) -> RequestBuilder<ureq::typestate::WithoutBody> {
        self.agent.get(format!("{}{path}", self.base_url))
    }

    fn post(&self, path: &str, bearer: Option<&str>) -> RequestBuilder<ureq::typestate::WithBody> {
        let request = self.agent.post(format!("{}{path}", self.base_url));
        match bearer {
            Some(token) => with_token(request, token),
            None => request,
        }
    }

    fn post_json(
        &self,
        path: &str,
        bearer: Option<&str>,
        body: &impl Serialize,
    ) -> Result<Zeroizing<Vec<u8>>> {
        let body = serde_json::to_vec(body).map_err(|_| ServicesError::Answer)?;
        let request = self.post(path, bearer);
        let request = request.header("content-type", "application/json");
        answer(request.send(Zeroizing::new(body).as_slice()))
    }

    fn post_signed<M: ListingMessage>(
        &self,
        path: &str,
        identity: &ServerIdentity,
        message: &M,
    ) -> Result<Zeroizing<Vec<u8>>> {
        let (body, signature) = seal(message, |bytes| identity.sign(bytes));
        let request = self.post(path, None);
        let request = request.header(SIGNATURE_HEADER, URL_SAFE_NO_PAD.encode(signature));
        answer(request.send(&body))
    }
}

/// The request of somebody who is logged in.
fn with_token<B>(request: RequestBuilder<B>, token: &str) -> RequestBuilder<B> {
    let value = Zeroizing::new(format!("Bearer {token}"));
    request.header("authorization", value.as_str())
}

/// The body of a good answer, or what the services said instead.
fn answer(
    answered: std::result::Result<Response<Body>, ureq::Error>,
) -> Result<Zeroizing<Vec<u8>>> {
    #[derive(Default, Deserialize)]
    struct Refusal {
        error: String,
        #[serde(default)]
        fields: Vec<String>,
    }

    let unreachable = |error: ureq::Error| ServicesError::Unreachable(error.to_string());
    let mut answered = answered.map_err(unreachable)?;
    let status = answered.status();
    let retry_after = answered.headers().get("retry-after");
    let retry_after = retry_after.and_then(|secs| secs.to_str().ok()?.parse().ok());
    let body = answered.body_mut().with_config().limit(MAX_ANSWER_BYTES);
    let body = Zeroizing::new(body.read_to_vec().map_err(unreachable)?);
    if status.is_success() {
        return Ok(body);
    }
    let refusal: Refusal = serde_json::from_slice(&body).unwrap_or_default();
    Err(ServicesError::Refused {
        status: status.as_u16(),
        code: refusal.error,
        fields: refusal.fields,
        retry_after: retry_after.map(Duration::from_secs),
    })
}

fn json<T: DeserializeOwned>(body: &[u8]) -> Result<T> {
    serde_json::from_slice(body).map_err(|_| ServicesError::Answer)
}

fn bytes<const N: usize>(text: &str) -> Result<[u8; N]> {
    let bytes = URL_SAFE_NO_PAD.decode(text).ok();
    let bytes = bytes.and_then(|bytes| bytes.try_into().ok());
    bytes.ok_or(ServicesError::Answer)
}

/// The provider that the workspace uses. It is deprecated for its lack of post-quantum key exchange,
/// and no secret that goes through it is worth anything years later.
#[allow(deprecated)]
fn ring() -> Arc<rustls::crypto::CryptoProvider> {
    Arc::new(rustls::crypto::ring::default_provider())
}
