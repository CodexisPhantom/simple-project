//! Capability names, deny by default, the grant sources and their order.

use sixm_net::auth::AdmissionMode::{self, Developer, Licensed};
use sixm_security::{
    Capability, CapabilitySet, Error, Grant, GrantRule, MissingGrants, Side, UnknownCapability,
};

fn set(names: &[&str]) -> CapabilitySet {
    names
        .iter()
        .map(|name| Grant::parse(name).expect("known name"))
        .collect()
}

/// `+game.spawn` is a `grant` line, `-game.spawn` a `revoke` line.
fn rules(lines: &[&str]) -> Vec<GrantRule> {
    lines
        .iter()
        .map(|line| {
            let (sign, name) = line.split_at(1);
            GrantRule {
                grant: Grant::parse(name).expect("known name"),
                allow: sign == "+",
            }
        })
        .collect()
}

/// What a resource start does: declared set, side, mode and `server.cfg`.
fn start(
    declared: &[&str],
    side: Side,
    mode: AdmissionMode,
    lines: &[&str],
) -> Result<CapabilitySet, MissingGrants> {
    let declared = set(declared).on_side(side);
    let granted = CapabilitySet::granted(&declared, side, mode, &rules(lines));
    CapabilitySet::effective(&declared, &granted)
}

#[test]
fn every_name_round_trips_and_matches_the_wit_table() {
    let table = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../../wit/capabilities.toml"
    );
    let table = std::fs::read_to_string(table).expect("wit/capabilities.toml");
    let mut used: Vec<&str> = table
        .lines()
        .filter(|line| !line.trim_start().starts_with('#'))
        .filter_map(|line| line.split('"').nth(1))
        .filter(|name| *name != "none")
        .collect();
    used.sort_unstable();
    used.dedup();
    assert_eq!(used, Capability::ALL.map(Capability::as_str));

    for capability in Capability::ALL {
        assert_eq!(Capability::parse(capability.as_str()), Ok(capability));
        assert_eq!(capability.to_string(), capability.as_str());
    }
}

#[test]
fn an_unknown_name_is_refused_with_the_name() {
    for name in ["http.request", "", "command.", "command.a b", "GAME.READ"] {
        let refused = Grant::parse(name).expect_err("unknown");
        assert_eq!(refused, UnknownCapability(name.to_owned()));
        assert!(refused.to_string().contains(&format!("`{name}`")));
    }
}

#[test]
fn an_empty_set_grants_nothing() {
    let empty = CapabilitySet::default();
    assert!(empty.is_empty());
    assert!(!empty.grants_command("kick"));
    for capability in Capability::ALL {
        assert!(!empty.grants(capability));
        assert_eq!(
            empty.check(capability),
            Err(Error::CapabilityDenied(capability))
        );
    }
}

#[test]
fn each_capability_is_granted_and_revoked_alone() {
    for capability in Capability::ALL {
        let mut set = CapabilitySet::default();
        set.grant(capability);
        assert_eq!(set.check(capability), Ok(()));
        assert_eq!(
            set.iter().collect::<Vec<_>>(),
            [Grant::Capability(capability)]
        );
        set.revoke(capability);
        assert!(set.is_empty());
    }
}

#[test]
fn a_missing_grant_lists_every_name_and_the_lines_to_paste() {
    let refused = start(
        &[
            "players.admin",
            "players.read",
            "game.spawn",
            "command.kick",
        ],
        Side::Server,
        Licensed,
        &[],
    )
    .expect_err("three of them are denied by default");
    assert_eq!(
        refused.0,
        set(&["game.spawn", "players.admin", "command.kick"])
    );
    assert_eq!(
        refused.to_string(),
        "not granted: game.spawn, players.admin, command.kick"
    );
    assert_eq!(
        refused.grant_lines("phone"),
        "grant phone game.spawn\ngrant phone players.admin\ngrant phone command.kick\n"
    );
}

#[test]
fn an_unrequested_grant_is_reported_and_not_given() {
    let lines = [
        "+game.spawn",
        "+players.admin",
        "-players.admin",
        "+players.ban",
    ];
    let declared = set(&["game.spawn"]);
    let effective = start(&["game.spawn"], Side::Server, Licensed, &lines).expect("granted");
    assert_eq!(effective, declared);
    assert_eq!(declared.unrequested(&rules(&lines)), set(&["players.ban"]));
}

#[test]
fn a_server_cfg_line_grants_and_a_later_revoke_denies_again() {
    let declared = ["game.spawn"];
    // An explicit grant is needed on the server in either mode.
    for mode in [Licensed, Developer] {
        assert!(start(&declared, Side::Server, mode, &[]).is_err());
        let granted = start(&declared, Side::Server, mode, &["+game.spawn"]).expect("granted");
        assert!(granted.grants(Capability::GameSpawn));
        assert!(
            start(
                &declared,
                Side::Server,
                mode,
                &["+game.spawn", "-game.spawn"]
            )
            .is_err()
        );
        assert!(
            start(
                &declared,
                Side::Server,
                mode,
                &["-game.spawn", "+game.spawn"]
            )
            .is_ok()
        );
    }
}

#[test]
fn developer_mode_grants_what_is_declared_until_a_line_revokes_it() {
    let declared = ["game.spawn", "game.write"];
    let granted = start(&declared, Side::Client, Developer, &[]).expect("auto-granted");
    assert_eq!(granted, set(&declared));
    for mode in [AdmissionMode::Offline, Licensed] {
        assert!(start(&declared, Side::Client, mode, &[]).is_err());
    }

    let refused = start(&declared, Side::Client, Developer, &["-game.spawn"]).expect_err("revoked");
    assert_eq!(refused.0, set(&["game.spawn"]));
    // Any native needs an operator who means it.
    assert!(start(&["game.native"], Side::Client, Developer, &[]).is_err());
}

#[test]
fn a_revoke_line_takes_a_default_away() {
    let declared = ["statebag.write"];
    assert!(start(&declared, Side::Server, Licensed, &[]).is_ok());
    assert!(start(&declared, Side::Server, Licensed, &["-statebag.write"]).is_err());
}

#[test]
fn a_capability_of_the_other_side_is_neither_asked_nor_given() {
    let declared = ["game.write", "players.read", "convar.read"];
    let lines = ["+convar.read", "+game.write"];
    let server = start(&declared, Side::Server, Licensed, &lines).expect("server side");
    assert_eq!(server, set(&["players.read", "convar.read"]));
    let client = start(&declared, Side::Client, Licensed, &lines).expect("client side");
    assert_eq!(client, set(&["game.write"]));
}

#[test]
fn a_command_is_granted_by_its_exact_name() {
    let granted = start(
        &["command.kick"],
        Side::Server,
        Licensed,
        &["+command.kick"],
    )
    .expect("granted");
    assert!(granted.grants_command("kick"));
    for name in ["kickx", "kic", "Kick", "command.kick", ""] {
        assert!(!granted.grants_command(name), "{name}");
    }
    assert!(
        start(
            &["command.kick"],
            Side::Server,
            Licensed,
            &["+command.kickx"]
        )
        .is_err()
    );
    // Restricted commands are the operator's call in developer mode too.
    assert!(start(&["command.kick"], Side::Server, Developer, &[]).is_err());
}
