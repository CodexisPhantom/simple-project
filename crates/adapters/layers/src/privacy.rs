//! What a text must not say once it leaves this machine (observability.md §8).
//!
//! SixM keeps secrets out of its own logs already. This is for the text of others, such as the log of
//! a layer, and for what got in by mistake. When in doubt it takes away too much.

use std::net::{Ipv4Addr, Ipv6Addr, SocketAddrV4};

use serde_json::Value;

const REDACTED: &str = "<redacted>";
const HOME: &str = "<home>";
/// The last word of the names whose value is secret, in lower case.
const SECRET: [&str; 10] = [
    "token",
    "authorization",
    "password",
    "secret",
    "license_key",
    "apikey",
    "api_key",
    "private_key",
    "cookie",
    "email",
];
/// The key of the join ticket in a launch file.
const TICKET: &str = "ticket";

/// A text without its secrets.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Scrubbed {
    /// What is left.
    pub text: String,
    /// How much was replaced.
    pub count: usize,
}

/// Takes the secrets out of a text: the values of secret names, `known` secrets wherever they are,
/// addresses, and the folder of the user.
pub fn scrub(text: &str, known: &[String]) -> Scrubbed {
    let mut result = Scrubbed {
        text: text.to_owned(),
        count: 0,
    };
    for secret in known {
        result.count += result.text.matches(secret).count();
        result.text = result.text.replace(secret, REDACTED);
    }
    for pass in [named_values, homes, emails, addresses] {
        let lines = result.text.split_inclusive('\n').map(|line| {
            let end = line.trim_end_matches(['\r', '\n']).len();
            let (line, ending) = line.split_at(end);
            let (scrubbed, count) = pass(line);
            result.count += count;
            scrubbed + ending
        });
        result.text = lines.collect();
    }
    result
}

/// Takes the values of secret names out of a JSON or TOML document, whatever their form, and returns
/// how many there were.
pub(crate) fn scrub_values(value: &mut Value) -> usize {
    match value {
        Value::Object(fields) => {
            let fields = fields.iter_mut().map(|(key, value)| {
                if (is_secret(key) || key == TICKET) && !value.is_null() {
                    *value = REDACTED.into();
                    return 1;
                }
                scrub_values(value)
            });
            fields.sum()
        }
        Value::Array(items) => items.iter_mut().map(scrub_values).sum(),
        _ => 0,
    }
}

/// The texts of the join ticket in a launch file, to look for them elsewhere.
pub(crate) fn ticket_of(launch_file: &Value) -> Vec<String> {
    /// A shorter text is no secret, and may be a part of anything.
    const SHORTEST: usize = 16;
    fn texts(value: &Value, found: &mut Vec<String>) {
        match value {
            Value::String(text) if text.len() >= SHORTEST => found.push(text.clone()),
            Value::Array(items) => items.iter().for_each(|it| texts(it, found)),
            Value::Object(fields) => fields.values().for_each(|it| texts(it, found)),
            _ => {}
        }
    }
    let mut found = Vec::new();
    if let Some(ticket) = launch_file.get(TICKET) {
        texts(ticket, &mut found);
    }
    found
}

fn is_secret(key: &str) -> bool {
    let key = key.to_ascii_lowercase().replace('-', "_");
    SECRET.iter().any(|it| key.ends_with(it))
}

fn is_word(it: char) -> bool {
    it.is_ascii_alphanumeric() || it == '_' || it == '-'
}

/// `name = value`, `name: value` and `"name": "value"`. A value in quotes ends with them, any other
/// one with the line: nobody knows where else.
fn named_values(line: &str) -> (String, usize) {
    let (mut done, mut rest, mut count) = (String::new(), line, 0);
    while let Some(at) = rest.find(['=', ':']) {
        let (before, after) = rest.split_at(at + 1);
        done.push_str(before);
        rest = after;
        let name = before[..at].trim_end_matches([' ', '\t', '"', '\'']);
        let name = name.rsplit(|it| !is_word(it)).next().unwrap_or_default();
        if !is_secret(name) {
            continue;
        }
        let value = rest.trim_start();
        if value.is_empty() {
            break;
        }
        done.push_str(&rest[..rest.len() - value.len()]);
        rest = value;
        let quote = value.chars().next().filter(|it| ['"', '\''].contains(it));
        if value.trim_start_matches(['"', '\'']).starts_with(REDACTED) {
            continue;
        }
        count += 1;
        let Some(quote) = quote else {
            done.push_str(REDACTED);
            rest = "";
            break;
        };
        done.push(quote);
        done.push_str(REDACTED);
        done.push(quote);
        rest = after_quote(&value[1..], quote);
    }
    done.push_str(rest);
    (done, count)
}

/// What follows the closing quote. Nothing when it is missing.
fn after_quote(text: &str, quote: char) -> &str {
    let mut is_escaped = false;
    for (at, it) in text.char_indices() {
        if it == quote && !is_escaped {
            return &text[at + 1..];
        }
        is_escaped = it == '\\' && !is_escaped;
    }
    ""
}

/// `C:\Users\<name>` and `/home/<name>`, with any slashes, also those of a JSON text.
fn homes(line: &str) -> (String, usize) {
    let (mut done, mut rest, mut count) = (String::new(), line, 0);
    while let Some((start, name)) = find_home(rest) {
        done.push_str(&rest[..start]);
        done.push_str(HOME);
        count += 1;
        let end = rest[name..].find(['\\', '/', '"', '\'', '<', '>', '|', ':', '*', '?']);
        rest = end.map_or("", |end| &rest[name + end..]);
    }
    done.push_str(rest);
    (done, count)
}

/// Where the path of a home folder starts, and the name of the user in it.
fn find_home(text: &str) -> Option<(usize, usize)> {
    let lower = text.to_ascii_lowercase();
    ["users", "home"]
        .into_iter()
        .filter_map(|folder| {
            let mut found = lower.match_indices(folder);
            found.find_map(|(at, _)| {
                let is_slash = |it| it == '\\' || it == '/';
                let before = lower[..at].trim_end_matches(is_slash);
                let after = lower[at + folder.len()..].trim_start_matches(is_slash);
                let name = lower.len() - after.len();
                if before.len() == at || name == at + folder.len() || after.is_empty() {
                    return None;
                }
                let drive = before.strip_suffix(':').and_then(|it| it.chars().last());
                match drive {
                    Some(drive) if drive.is_ascii_alphabetic() => Some((before.len() - 2, name)),
                    // `/srv/home/x` is no home folder, and `(/home/x` is one.
                    _ if before.ends_with(is_word) => None,
                    _ => Some((before.len(), name)),
                }
            })
        })
        .min()
}

fn emails(line: &str) -> (String, usize) {
    let (mut done, mut rest, mut count) = (String::new(), line, 0);
    while let Some(at) = rest.find('@') {
        let is_local = |it: char| is_word(it) || ".%+".contains(it);
        let start = rest[..at].trim_end_matches(is_local).len();
        let domain = rest[at + 1..].trim_start_matches(|it| is_word(it) || it == '.');
        let end = rest.len() - domain.len();
        let name = rest[at + 1..end].trim_end_matches('.');
        // `phone@1.2.0` is a version of a resource.
        let last = name.rsplit_once('.').map_or("", |(_, last)| last);
        let is_email = start < at && last.len() > 1 && last.chars().all(|it| it.is_alphabetic());
        if is_email {
            done.push_str(&rest[..start]);
            done.push_str(REDACTED);
            count += 1;
            rest = &rest[at + 1 + name.len()..];
        } else {
            done.push_str(&rest[..=at]);
            rest = &rest[at + 1..];
        }
    }
    done.push_str(rest);
    (done, count)
}

/// An address keeps its first number: enough to tell a home network from the internet.
fn addresses(line: &str) -> (String, usize) {
    let is_part = |it: char| it.is_ascii_hexdigit() || it == ':' || it == '.';
    let (mut done, mut rest, mut count) = (String::new(), line, 0);
    let mut follows_word = false;
    while !rest.is_empty() {
        let part = rest.len() - rest.trim_start_matches(is_part).len();
        if part == 0 {
            let next = rest.find(is_part).unwrap_or(rest.len());
            done.push_str(&rest[..next]);
            follows_word = rest[..next].ends_with(is_word);
            rest = &rest[next..];
            continue;
        }
        let (whole, after) = rest.split_at(part);
        let candidate = whole.trim_end_matches(['.', ':']);
        match prefix_of(candidate) {
            Some(prefix) if !follows_word && !after.starts_with(is_word) => {
                done.push_str(&prefix);
                done.push_str(&whole[candidate.len()..]);
                count += 1;
            }
            _ => done.push_str(whole),
        }
        follows_word = whole.ends_with(is_word);
        rest = after;
    }
    (done, count)
}

fn prefix_of(address: &str) -> Option<String> {
    let v4 = |ip: Ipv4Addr| format!("{}.x.x.x", ip.octets()[0]);
    if let Ok(ip) = address.parse() {
        return Some(v4(ip));
    }
    if let Ok(address) = address.parse::<SocketAddrV4>() {
        return Some(format!("{}:{}", v4(*address.ip()), address.port()));
    }
    let ip: Ipv6Addr = address.parse().ok()?;
    Some(format!("{:x}:x", ip.segments()[0]))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[track_caller]
    fn check(text: &str, expected: &str, count: usize) {
        let found = scrub(text, &[]);
        assert_eq!((found.text.as_str(), found.count), (expected, count));
    }

    #[test]
    fn values_of_secret_names_go() {
        check("token=abc", "token=<redacted>", 1);
        check("password = my long pass", "password = <redacted>", 1);
        check(
            r#"{"session_token": "a\"b", "port": 1}"#,
            r#"{"session_token": "<redacted>", "port": 1}"#,
            1,
        );
        check(
            "GET /\r\nAuthorization: Bearer abc\r\nHost: x\r\n",
            "GET /\r\nAuthorization: <redacted>\r\nHost: x\r\n",
            1,
        );
        check("x-api-key: 1", "x-api-key: <redacted>", 1);
        check(
            "a='1' accessToken='2' b='3'",
            "a='1' accessToken='<redacted>' b='3'",
            1,
        );
        check(r#"secret="never closed"#, r#"secret="<redacted>""#, 1);
        check(r#""email": "<redacted>""#, r#""email": "<redacted>""#, 0);
    }

    #[test]
    fn a_text_without_secrets_stays_as_it_is() {
        for text in [
            "",
            "\n\n",
            "2026-01-01T12:34:56Z INFO sixm_host::attach: phone@1.2.0 started, 0.1.0",
            "tokens spent: many; token",
            "the homework of all users / nobody",
            "/srv/home/x and C:\\Users\\",
            "a@b, @example.com, crate::dead::beef",
        ] {
            check(text, text, 0);
        }
    }

    #[test]
    fn addresses_keep_their_first_number() {
        check("from 203.0.113.9:4242.", "from 203.x.x.x:4242.", 1);
        check("10.1.2.3,10.1.2.4", "10.x.x.x,10.x.x.x", 2);
        check("[2001:db8::1]:30120", "[2001:x]:30120", 1);
        check(
            "write to ann.b+c@mail.example.com.",
            "write to <redacted>.",
            1,
        );
    }

    #[test]
    fn nobody_learns_the_name_of_the_user() {
        check(r"in C:\Users\Ann Lee\AppData", r"in <home>\AppData", 1);
        check(r#""C:\\Users\\ann\\x""#, r#""<home>\\x""#, 1);
        check("c:/users/ann", "<home>", 1);
        check("(/home/ann/x, /home/bob/y)", "(<home>/x, <home>/y)", 2);
        check(r"\\?\D:\Users\ann\x", r"\\?\<home>\x", 1);
    }

    #[test]
    fn a_known_secret_goes_wherever_it_is() {
        let ticket = "abcdefghijklmnopqrst".to_owned();
        let found = scrub("got abcdefghijklmnopqrst!", &[ticket]);
        assert_eq!((found.text.as_str(), found.count), ("got <redacted>!", 1));
    }

    #[test]
    fn every_form_of_a_secret_field_goes() {
        let mut value = serde_json::json!({
            "ticket": { "seal": "abcdefghijklmnopqrst", "key": 7 },
            "list": [{ "api_key": ["a", "b"] }],
            "cookie": null,
            "name": "ann",
        });
        assert_eq!(ticket_of(&value), ["abcdefghijklmnopqrst"]);
        assert_eq!(scrub_values(&mut value), 2);
        let expected = serde_json::json!({
            "ticket": REDACTED,
            "list": [{ "api_key": REDACTED }],
            "cookie": null,
            "name": "ann",
        });
        assert_eq!(value, expected);
    }
}
