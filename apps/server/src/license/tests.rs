use std::io::{BufReader, Read};
use std::net::TcpListener;
use std::path::PathBuf;
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use sixm_security::{KeyList, RegisteredKid, SigningKey, Validity};

use super::*;

/// The key that this build embeds for certificates until there are real ones, and one it does not
/// know.
const EMBEDDED_SEED: [u8; 32] = [0x22; 32];
const NEWER_SEED: [u8; 32] = [0x33; 32];

/// Services that sign with one key, and know one license key: `good`.
fn services(kid: u16, seed: [u8; 32]) -> ServicesClient {
    let listener = TcpListener::bind("127.0.0.1:0").expect("a port");
    let address = listener.local_addr().expect("address");
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let mut reader = BufReader::new(stream.expect("a request"));
            let mut head = Vec::new();
            while head.last().is_none_or(|line| line != "\r\n") {
                let mut line = String::new();
                reader.read_line(&mut line).expect("a line");
                head.push(line);
            }
            let length = head
                .iter()
                .find_map(|line| line.strip_prefix("content-length: "));
            let length = length.map_or(0, |length| length.trim().parse().expect("a number"));
            let mut body = vec![0; length];
            reader.read_exact(&mut body).expect("the body");

            let key = SigningKey::from_seed(&seed);
            let kid = RegisteredKid(kid);
            let is_good = head
                .iter()
                .any(|line| line.trim_end().ends_with("Bearer good"));
            let (status, body) = if head[0].starts_with("GET /v1/signing-keys ") {
                let mut keys = PublicKeySet::new();
                keys.insert(kid, key.public_key()).expect("a key");
                (200, KeyList::from_set(&keys).encode())
            } else if is_good {
                assert!(head[0].starts_with("POST /v1/licenses/certificates "));
                let asked: serde_json::Value = serde_json::from_slice(&body).expect("JSON");
                let server_key = asked["server_key"].as_str().expect("a key");
                let server_key = URL_SAFE_NO_PAD.decode(server_key).expect("base64url");
                let claims = LicenseClaims {
                    kid,
                    validity: Validity {
                        issued_at: unix_now(),
                        expires_at: unix_now() + 3600,
                    },
                    license: 5,
                    server_key: server_key.try_into().expect("32 bytes"),
                    max_players: 64,
                };
                let certificate = URL_SAFE_NO_PAD.encode(claims.encode(&key));
                let answer = serde_json::json!({"certificate": certificate, "expires_at": 1});
                (200, answer.to_string().into_bytes())
            } else {
                (401, br#"{"error":"invalid_license_key"}"#.to_vec())
            };
            let head = format!(
                "HTTP/1.1 {status} -\r\nconnection: close\r\ncontent-length: {}\r\n\r\n",
                body.len()
            );
            let mut stream = reader.into_inner();
            stream.write_all(head.as_bytes()).expect("written");
            stream.write_all(&body).expect("written");
        }
    });
    ServicesClient::new(&format!("http://{address}"), Duration::from_secs(5)).expect("a client")
}

/// A license file of one test, removed at its end.
struct File(PathBuf);

impl File {
    fn new(test: &str) -> Self {
        let name = format!("sixm-server-license-{test}-{}.toml", std::process::id());
        let path = std::env::temp_dir().join(name);
        let _ = std::fs::remove_file(&path);
        Self(path)
    }

    /// What the operator reads.
    fn issue(&self, services: &ServicesClient, key: &str) -> Result<String, String> {
        let mut output = Vec::new();
        issue(&self.0, Some(services), key.as_bytes(), &mut output)?;
        Ok(String::from_utf8(output).expect("text"))
    }
}

impl Drop for File {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

#[test]
fn issue_prints_fingerprint() {
    let file = File::new("fingerprint");
    let services = services(32_768, EMBEDDED_SEED);
    let printed = file.issue(&services, " good \n").expect("a license");
    let line = printed.lines().last().expect("a line").to_owned();
    let digits = line.strip_prefix("server fingerprint: sha256:");
    let digits = digits.expect("the fingerprint");
    assert!(digits.len() == 64 && digits.bytes().all(|it| it.is_ascii_hexdigit()));

    // The server that starts with the file says the same.
    let license = LicenseFile::load(&file.0).expect("a file");
    assert_eq!(fingerprint_line(&license.identity), line);
    let own = license.identity.public_key().fingerprint();
    assert_eq!(digits, own.to_string());
    let checked = check(&license, None, unix_now()).expect("good without the services");
    assert_eq!(checked.claims.max_players, 64);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&file.0).expect("a file").permissions();
        assert_eq!(mode.mode() & 0o777, 0o600);
    }

    // A new certificate does not make a new server of it.
    let renewed = file.issue(&services, "good\n").expect("a license");
    assert_eq!(renewed.lines().last(), Some(line.as_str()));
}

#[test]
fn a_refused_key_changes_nothing() {
    let file = File::new("refused");
    let services = services(32_768, EMBEDDED_SEED);
    let refused = file.issue(&services, "bad\n").expect_err("refused");
    assert_eq!(refused, "the services answered 401 invalid_license_key");
    assert!(!refused.contains("bad"));
    assert!(file.issue(&services, "\n").is_err(), "no key at all");
    assert!(!file.0.exists());

    // Whatever is in there, it may be the only copy of an identity key.
    std::fs::write(&file.0, "identity_key = 1").expect("written");
    assert!(file.issue(&services, "good\n").is_err());
    let left = std::fs::read_to_string(&file.0).expect("there");
    assert_eq!(left, "identity_key = 1");
    assert!(issue(&file.0, None, &b"good"[..], std::io::sink()).is_err());
}

#[test]
fn a_newer_key_of_the_services_is_asked_for() {
    let file = File::new("newer");
    let services = services(32_769, NEWER_SEED);
    file.issue(&services, "good\n").expect("a license");
    let license = LicenseFile::load(&file.0).expect("a file");
    let now = unix_now();
    let alone = check(&license, None, now).map(|checked| checked.claims);
    assert_eq!(alone, Err(DeveloperReason::ForeignKey));
    let checked = check(&license, Some(&services), now).expect("good");
    assert_eq!(checked.keys.len(), 1);

    // A certificate that is too old stays that, whoever is asked.
    let late = check(&license, Some(&services), now + 86_400).map(|checked| checked.claims);
    assert_eq!(late, Err(DeveloperReason::Expired));
    let nobody = ServicesClient::new("http://127.0.0.1:1", Duration::from_secs(1));
    let nobody = nobody.expect("a client");
    let away = check(&license, Some(&nobody), now).map(|checked| checked.claims);
    assert_eq!(away, Err(DeveloperReason::ForeignKey));
}
