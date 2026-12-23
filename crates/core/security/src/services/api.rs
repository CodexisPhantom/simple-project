//! The JSON bodies of the services' routes, and the query of the server browser.
//!
//! None of the bodies has `Debug`: most hold a password, a key or a token.

use std::fmt::Write as _;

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
    /// How long that is, in seconds. It is right on a computer whose clock is wrong, too.
    pub access_expires_in: u64,
    /// Gets the next pair.
    pub refresh_token: String,
    /// When the refresh token expires, in Unix seconds.
    pub refresh_expires_at: u64,
}

/// `POST /v1/accounts/password-resets`.
#[derive(Clone, Serialize, Deserialize)]
pub struct ResetMailRequest {
    /// The address of the account.
    pub email: String,
}

/// `POST /v1/accounts/password-resets/{code}`, with the code of that mail.
#[derive(Clone, Serialize, Deserialize)]
pub struct ResetRequest {
    /// The new password.
    pub password: String,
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

/// The answer to `POST /v1/reports/diagnostics`, whose body is the zip.
#[derive(Clone, Serialize, Deserialize)]
pub struct ReportResponse {
    /// For the player to name when they ask for help.
    pub report_id: String,
}

/// The answer to `DELETE /v1/account`.
#[derive(Clone, Serialize, Deserialize)]
pub struct DeletedResponse {
    /// Until when the account can be had back, in Unix seconds.
    pub recoverable_until: u64,
}

/// What is wrong with a listed server.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReportCategory {
    /// It passes itself off as somebody else.
    Impersonation,
    /// Its name or its tags insult people.
    AbusiveNameOrTags,
    /// Its number of players is not true.
    FakeCounts,
    /// What the text says.
    Other,
}

/// The longest text of a report that the services take.
pub const MAX_REPORT_TEXT_BYTES: usize = 512;

/// `POST /v1/server-reports`.
#[derive(Clone, Serialize, Deserialize)]
pub struct ServerReportRequest {
    /// The public key of the server, in unpadded base64url.
    pub server_key: String,
    /// What is wrong.
    pub category: ReportCategory,
    /// More about it, or empty: no control characters but line breaks.
    pub text: String,
}

/// The order of a page of the browser.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Sort {
    /// The fullest first.
    #[default]
    Players,
    /// By name.
    Name,
}

/// Which servers `GET /v1/servers` lists. The default is the first page of all of them.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BrowseQuery {
    /// The first page is 0.
    pub page: u16,
    /// Only this region.
    pub region: Option<String>,
    /// Only with this tag.
    pub tag: Option<String>,
    /// Only with this protocol.
    pub protocol: Option<u16>,
    /// A part of the name, in upper or lower case.
    pub name: Option<String>,
    /// The order.
    pub sort: Sort,
}

/// A text as a part of an address.
pub(super) fn escaped(text: &str) -> String {
    let mut escaped = String::with_capacity(text.len());
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || b"-._~".contains(&byte) {
            escaped.push(char::from(byte));
        } else {
            let _ = write!(escaped, "%{byte:02X}");
        }
    }
    escaped
}

impl BrowseQuery {
    /// The query string, without its `?`. What is not asked for is not in it.
    pub fn encode(&self) -> String {
        let mut query = format!("page={}", self.page);
        let protocol = self.protocol.map(|protocol| protocol.to_string());
        let sort = (self.sort == Sort::Name).then(|| "name".to_owned());
        for (name, value) in [
            ("region", &self.region),
            ("tag", &self.tag),
            ("protocol", &protocol),
            ("name", &self.name),
            ("sort", &sort),
        ] {
            let Some(value) = value else { continue };
            query.extend(["&", name, "=", &escaped(value)]);
        }
        query
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn browse_query_encoding() {
        assert_eq!(BrowseQuery::default().encode(), "page=0");
        let filters = [
            ("region", "eu west", "&region=eu%20west"),
            ("tag", "rp", "&tag=rp"),
            ("protocol", "7", "&protocol=7"),
            (
                "name",
                "50% & Ma\u{e7}\u{e3}=1+1 #?/_\\",
                "&name=50%25%20%26%20Ma%C3%A7%C3%A3%3D1%2B1%20%23%3F%2F_%5C",
            ),
            ("sort", "name", "&sort=name"),
        ];
        for chosen in 0..1_u8 << filters.len() {
            let mut query = BrowseQuery {
                page: 3,
                ..BrowseQuery::default()
            };
            let mut expected = "page=3".to_owned();
            for (bit, (field, value, encoded)) in filters.iter().enumerate() {
                if chosen & 1 << bit == 0 {
                    continue;
                }
                expected += encoded;
                let value = Some((*value).to_owned());
                match *field {
                    "region" => query.region = value,
                    "tag" => query.tag = value,
                    "protocol" => query.protocol = Some(7),
                    "name" => query.name = value,
                    _ => query.sort = Sort::Name,
                }
            }
            assert_eq!(query.encode(), expected);
        }
    }
}
