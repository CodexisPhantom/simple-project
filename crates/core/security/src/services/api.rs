//! The JSON bodies of the services' routes.
//!
//! None of them has `Debug`: most hold a password, a key or a token.

use serde::{Deserialize, Serialize};

/// `POST /v1/accounts`.
#[derive(Clone, Serialize, Deserialize)]
pub struct RegisterRequest {
    /// The address that a code goes to.
    pub email: String,
    /// The password as the player typed it.
    pub password: String,
    /// What others see.
    pub display_name: String,
}

/// `POST /v1/accounts/verify`.
#[derive(Clone, Serialize, Deserialize)]
pub struct VerifyRequest {
    /// The code, as the mail has it.
    pub secret: String,
}

/// `POST /v1/sessions`.
#[derive(Clone, Serialize, Deserialize)]
pub struct LoginRequest {
    /// The address of the account.
    pub email: String,
    /// Its password.
    pub password: String,
}

/// `POST /v1/sessions/refresh`.
#[derive(Clone, Serialize, Deserialize)]
pub struct RefreshRequest {
    /// The one of the last [`TokensResponse`]. It works once.
    pub refresh_token: String,
}

/// The answer to a login and to a refresh. Both tokens are unpadded base64url.
#[derive(Clone, Serialize, Deserialize)]
pub struct TokensResponse {
    /// Names the player to the services, for 15 minutes.
    pub access_token: String,
    /// When the access token expires, in Unix seconds.
    pub access_expires_at: u64,
    /// Gets the next pair.
    pub refresh_token: String,
}

/// `POST /v1/join-tickets`.
#[derive(Clone, Serialize, Deserialize)]
pub struct TicketRequest {
    /// The public key of the server, in unpadded base64url.
    pub server_key: String,
}

/// The answer to a [`TicketRequest`].
#[derive(Clone, Serialize, Deserialize)]
pub struct TicketResponse {
    /// Unpadded base64url.
    pub ticket: String,
    /// In Unix seconds.
    pub expires_at: u64,
}

/// `POST /v1/licenses/certificates`.
#[derive(Clone, Serialize, Deserialize)]
pub struct CertificateRequest {
    /// The public key of the server, in unpadded base64url.
    pub server_key: String,
}

/// The answer to a [`CertificateRequest`].
#[derive(Clone, Serialize, Deserialize)]
pub struct CertificateResponse {
    /// Unpadded base64url.
    pub certificate: String,
    /// In Unix seconds.
    pub expires_at: u64,
    /// Until when the public key before this one stays good, in Unix seconds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub previous_until: Option<u64>,
}
