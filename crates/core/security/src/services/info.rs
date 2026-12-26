//! What a server says of itself to anybody who asks (ADR-0041): `GET /info.json` on the TCP port
//! with the number of its UDP port. No central service has a part in it.

use serde::{Deserialize, Serialize};

use crate::admission::Accounts;
use crate::key::PUBLIC_KEY_LEN;

/// Longest name of a server.
pub const MAX_NAME_CHARS: usize = 64;
/// Longest description in bytes. As JSON it fits into the detail page of the master list.
pub const MAX_DESCRIPTION_BYTES: usize = 500;
/// Longest region.
pub const MAX_REGION_CHARS: usize = 16;
/// Most tags of a server.
pub const MAX_TAGS: usize = 8;
/// Longest tag.
pub const MAX_TAG_CHARS: usize = 16;
/// Where it is.
pub const INFO_PATH: &str = "/info.json";

/// The body of the answer. Names and addresses of players are never in it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ServerInfo {
    /// The name the operator gave it.
    pub name: String,
    /// What the operator says of it. May be empty.
    pub description: String,
    /// Free text of the operator.
    pub region: String,
    /// Free texts of the operator.
    pub tags: Vec<String>,
    /// Players on the server now.
    pub players_online: u16,
    /// Places on the server.
    pub max_players: u16,
    /// Whether players need an account.
    pub accounts: Accounts,
    /// The version of the server.
    pub version: String,
    /// The protocol a client needs.
    pub protocol: u16,
    /// The build of the game a client needs, if the server checks it.
    pub game_build: Option<String>,
    /// The identity key, in unpadded base64url. Nothing vouches for it here: it only says which
    /// server a join ticket is for, and the connection shows whether that server has the key.
    pub server_key: String,
    /// Whether anything installed on it has a page. A launcher gets the browser before it joins,
    /// unless this says no. `None` from a server that does not say it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pages: Option<bool>,
}

/// Whether `text` is something to read on one line, of at most `most` characters.
pub fn is_text(text: &str, most: usize) -> bool {
    !text.trim().is_empty() && text.chars().count() <= most && !text.chars().any(char::is_control)
}

/// Whether these are not too many tags, and none too long.
pub fn are_tags(tags: &[String]) -> bool {
    tags.len() <= MAX_TAGS && tags.iter().all(|tag| is_text(tag, MAX_TAG_CHARS))
}

impl ServerInfo {
    /// What is wrong with it, for the operator who wrote them and for a launcher, which shows
    /// them as they are.
    pub fn problem(&self) -> Option<&'static str> {
        if !is_text(&self.name, MAX_NAME_CHARS) {
            return Some("name must have 1 to 64 characters, on one line");
        }
        let said = &self.description;
        if said.len() > MAX_DESCRIPTION_BYTES || said.chars().any(char::is_control) {
            return Some("description must have at most 500 bytes, on one line");
        }
        if !is_text(&self.region, MAX_REGION_CHARS) {
            return Some("region must have 1 to 16 characters");
        }
        if !are_tags(&self.tags) {
            return Some("tags must be at most 8, of 1 to 16 characters each");
        }
        (self.max_players == 0).then_some("max_players must be at least 1")
    }

    /// The identity key, if it is one.
    pub fn key(&self) -> Option<[u8; PUBLIC_KEY_LEN]> {
        use base64::Engine as _;
        let bytes = base64::engine::general_purpose::URL_SAFE_NO_PAD.decode(&self.server_key);
        bytes.ok()?.try_into().ok()
    }
}

/// Asks the server at `address`, for at most `timeout`.
///
/// It goes over plain HTTP, since a server that anybody can run has no certificate that a browser
/// knows. So whoever is on the way can change it: show it, and trust it with nothing.
#[cfg(feature = "services")]
pub fn ask(
    address: &crate::ServerAddress,
    timeout: std::time::Duration,
) -> Result<ServerInfo, super::ServicesError> {
    use super::ServicesError::{Answer, Unreachable};

    /// Far above the longest one.
    const MAX_BYTES: u64 = 16 * 1024;
    let agent = ureq::Agent::config_builder()
        .timeout_global(Some(timeout))
        .max_redirects(0)
        .proxy(None)
        .build()
        .new_agent();
    let answer = agent.get(format!("http://{address}{INFO_PATH}")).call();
    let mut answer = answer.map_err(|error| Unreachable(error.to_string()))?;
    let body = answer.body_mut().with_config().limit(MAX_BYTES);
    let body = body.read_to_vec().map_err(|_| Answer)?;
    let info: ServerInfo = serde_json::from_slice(&body).map_err(|_| Answer)?;
    match info.problem() {
        None => Ok(info),
        Some(_) => Err(Answer),
    }
}

#[cfg(test)]
mod tests {
    use super::{MAX_DESCRIPTION_BYTES, ServerInfo};
    use crate::Accounts;

    #[test]
    fn a_server_that_does_not_speak_of_pages_is_understood() {
        let old = r#"{"name":"n","description":"","region":"eu","tags":[],"players_online":0,
            "max_players":1,"accounts":"off","version":"0.1.0","protocol":1,"game_build":null,
            "server_key":"AAAA"}"#;
        let info: ServerInfo = serde_json::from_str(old).expect("an old answer");
        assert_eq!(info.pages, None);
    }

    #[test]
    fn texts_that_nobody_could_show_are_named() {
        let good = ServerInfo {
            name: "Los Santos Nights".to_owned(),
            description: String::new(),
            region: "eu-west".to_owned(),
            tags: vec!["rp".to_owned()],
            players_online: 0,
            max_players: 32,
            accounts: Accounts::Optional,
            version: "0.1.0".to_owned(),
            protocol: 1,
            game_build: None,
            server_key: "AAAA".to_owned(),
            pages: None,
        };
        assert_eq!((good.problem(), good.key()), (None, None));
        type Change = fn(&mut ServerInfo);
        let wrong: [(&str, Change); 7] = [
            ("max_players", |it| it.max_players = 0),
            ("name", |it| it.name = " ".to_owned()),
            ("name", |it| it.name = "a\nb".to_owned()),
            ("description", |it| it.description = "\u{1b}[2J".to_owned()),
            ("description", |it| {
                it.description = "\u{e9}".repeat(MAX_DESCRIPTION_BYTES / 2 + 1);
            }),
            ("region", |it| it.region = "r".repeat(17)),
            ("tags", |it| it.tags = vec!["t".to_owned(); 9]),
        ];
        for (field, change) in wrong {
            let mut info = good.clone();
            change(&mut info);
            let problem = info.problem().expect("a problem");
            assert!(problem.starts_with(field), "{problem}");
        }
    }
}
