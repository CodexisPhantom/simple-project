//! What scripts can do with convars, with and without the capabilities.

use sixm_resources::{ConvarError, ConvarSet, parse_server_toml};
use sixm_scripting::convar::{ConvarView, Error};
use sixm_security::capability::{Capability, CapabilitySet, Grant, Side};

const CFG: &str = "\
[convars.server]
max_cars = 12
[convars.shared]
locale = \"fr\"
api_secret = \"abc\"
[convars.secret]
db_url = \"postgres\"
";

fn convars() -> ConvarSet {
    parse_server_toml(CFG).expect("valid").convars
}

fn granted(capabilities: &[Capability]) -> CapabilitySet {
    capabilities
        .iter()
        .copied()
        .map(Grant::Capability)
        .collect()
}

fn view<'a>(resource: &'a str, side: Side, capabilities: &'a CapabilitySet) -> ConvarView<'a> {
    ConvarView {
        resource,
        side,
        capabilities,
    }
}

#[test]
fn public_convars_need_no_grant_and_secret_ones_are_not_there() {
    let (convars, nothing) = (convars(), granted(&[]));
    let script = view("bank", Side::Server, &nothing);
    assert_eq!(script.get(&convars, "max_cars"), Some("12"));
    assert_eq!(script.get(&convars, "locale"), Some("fr"));
    for name in ["db_url", "api_secret", "never_set"] {
        assert_eq!(script.get(&convars, name), None, "{name}");
    }
    assert_eq!(script.get_int(&convars, "max_cars", 5), 12);
    assert_eq!(script.get_int(&convars, "never_set", 5), 5);
    assert_eq!(script.get_int(&convars, "locale", 5), 5);

    let read = granted(&[Capability::ConvarRead]);
    let script = view("bank", Side::Server, &read);
    assert_eq!(script.get(&convars, "db_url"), Some("postgres"));
    assert_eq!(script.get(&convars, "api_secret"), Some("abc"));
}

#[test]
fn a_client_script_sees_what_is_replicated_whatever_it_was_granted() {
    let (convars, read) = (convars(), granted(&[Capability::ConvarRead]));
    let script = view("bank", Side::Client, &read);
    assert_eq!(script.get(&convars, "locale"), Some("fr"));
    for name in ["max_cars", "db_url", "api_secret"] {
        assert_eq!(script.get(&convars, name), None, "{name}");
    }
}

#[test]
fn writing_needs_the_grant() {
    let (mut convars, read) = (convars(), granted(&[Capability::ConvarRead]));
    let script = view("bank", Side::Server, &read);
    for written in [
        script.set(&mut convars, "max_cars", "1"),
        script.set_replicated(&mut convars, "max_cars", "1"),
    ] {
        let error = written.expect_err("denied");
        assert!(matches!(error, Error::Denied(_)), "{error}");
        assert!(error.to_string().contains("convar.write"), "{error}");
    }
    // On a client there is no grant for it.
    let write = granted(&[Capability::ConvarWrite]);
    let script = view("bank", Side::Client, &write);
    assert!(script.set(&mut convars, "max_cars", "1").is_err());
    assert_eq!(convars.get("max_cars"), Some("12"));
}

#[test]
fn a_replicated_write_reaches_clients_unless_it_is_secret() {
    let (mut convars, write) = (convars(), granted(&[Capability::ConvarWrite]));
    let script = view("bank", Side::Server, &write);
    for name in ["rate", "bank_secret", "db_url"] {
        script
            .set_replicated(&mut convars, name, "3")
            .expect("granted");
    }
    script.set(&mut convars, "local", "4").expect("granted");
    let replicated: Vec<_> = convars.replicated().collect();
    assert_eq!(replicated, [("locale", "fr"), ("rate", "3")]);

    // It reads back its own, which another resource does not.
    let other = view("chat", Side::Server, &write);
    assert_eq!(script.get(&convars, "bank_secret"), Some("3"));
    assert_eq!(other.get(&convars, "bank_secret"), None);
    let bad = script.set(&mut convars, "a b", "").expect_err("a blank");
    assert_eq!(bad, Error::Convar(ConvarError::Name));
}
