//! What a player may do, from the lines of `server.toml` (scripting.md §10.8).

use sixm_security::ace::{AceError, AcePolicy, AceRule, Membership, Principal};

fn policy(rules: &[(&str, &str, bool)], memberships: &[(&str, &str)]) -> AcePolicy {
    let rule = |(who, ace, allow): &(&str, &str, bool)| AceRule::parse(who, ace, *allow);
    AcePolicy {
        rules: rules.iter().map(|it| rule(it).expect("a rule")).collect(),
        memberships: memberships
            .iter()
            .map(|(member, group)| Membership {
                member: member.parse().expect("a principal"),
                group: (*group).to_owned(),
            })
            .collect(),
    }
}

const ANN: &str = "identifier:account:7";

fn may(policy: &AcePolicy, player: &Principal, ace: &str) -> bool {
    policy.resolve(player).allows(ace)
}

#[test]
fn nothing_is_allowed_that_no_line_allows() {
    let ann = Principal::account(7);
    assert!(!may(&AcePolicy::default(), &ann, "command.kick"));
    let kicks = policy(&[(ANN, "command.kick", true)], &[]);
    assert!(may(&kicks, &ann, "command.kick"));
    for (player, ace) in [
        (&ann, "command.ban"),
        (&ann, "command"),
        (&Principal::account(8), "command.kick"),
        (&Principal::dev("7"), "command.kick"),
    ] {
        assert!(!may(&kicks, player, ace), "{player:?} {ace}");
    }
}

#[test]
fn a_member_of_a_group_holds_what_its_groups_hold() {
    let policy = policy(
        &[
            ("group.mod", "command.kick", true),
            ("group.admin", "command.ban", true),
        ],
        &[(ANN, "admin"), ("group.admin", "mod")],
    );
    let ann = Principal::account(7);
    assert!(may(&policy, &ann, "command.kick") && may(&policy, &ann, "command.ban"));
    let moderator = Principal::Group("mod".to_owned());
    assert!(!may(&policy, &moderator, "command.ban"), "not downwards");
}

#[test]
fn a_deny_wins_in_any_order() {
    let ann = Principal::account(7);
    let mut lines = [
        ("group.mod", "command.kick", true),
        ("group.muted", "command.kick", false),
    ];
    for _ in 0..2 {
        let policy = policy(&lines, &[(ANN, "mod"), (ANN, "muted")]);
        assert!(!may(&policy, &ann, "command.kick"), "{lines:?}");
        lines.reverse();
    }
}

#[test]
fn a_circle_of_groups_ends() {
    let policy = policy(
        &[("group.b", "bank.open", true)],
        &[(ANN, "a"), ("group.a", "b"), ("group.b", "a")],
    );
    assert!(may(&policy, &Principal::account(7), "bank.open"));
}

#[test]
fn words_that_are_none_are_refused() {
    for word in ["ann", "identifier:dev:", "identifier::x", "identifier:dev"] {
        assert_eq!(
            word.parse::<Principal>(),
            Err(AceError::Principal),
            "{word}"
        );
    }
    for word in ["group.", "group.a b", "group.a..b"] {
        let refused = word.parse::<Principal>().expect_err(word).to_string();
        assert!(refused.starts_with("a group name"), "{refused}");
    }
    let refused = AceRule::parse(ANN, "command..kick", true).unwrap_err();
    assert_eq!(refused, AceError::Name("an ACE"));
    let named = "identifier:dev:ann: the 1st".parse();
    assert_eq!(named, Ok(Principal::dev("ann: the 1st")));
}

#[test]
fn a_name_that_players_choose_is_no_boundary() {
    assert!(policy(&[("identifier:dev:ann", "a", true)], &[]).is_spoofable());
    assert!(policy(&[], &[("identifier:dev:ann", "mod")]).is_spoofable());
    assert!(!policy(&[(ANN, "a", true)], &[("group.a", "b")]).is_spoofable());
}
