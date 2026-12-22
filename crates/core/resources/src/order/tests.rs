use std::collections::BTreeMap;

use semver::Version;

use super::start_order;
use crate::store::tests::{name, store};

/// The order for `root` as text, or why there is none. `running` is `name version`.
fn order(packages: &[&str], root: &str, running: &[&str]) -> Result<Vec<String>, String> {
    let running = running.iter().map(|line| {
        let (id, version) = line.split_once(' ').expect("a name and a version");
        (name(id), Version::parse(version).expect("a version"))
    });
    let running: BTreeMap<_, _> = running.collect();
    let order = start_order(&store(packages), &name(root), &running);
    let order = order.map_err(|error| error.to_string())?;
    let order = order.iter();
    Ok(order
        .map(|it| format!("{} {}", it.name(), it.version()))
        .collect())
}

const DIAMOND: [&str; 4] = [
    "phone 1.0.0: contacts@^1 sms@^1",
    "contacts 1.4.0: db@^2",
    "sms 1.0.0: db@^2.1",
    "db 2.1.3",
];

#[test]
fn what_two_need_starts_once_and_first() {
    let expected = ["db 2.1.3", "contacts 1.4.0", "sms 1.0.0", "phone 1.0.0"];
    assert_eq!(order(&DIAMOND, "phone", &[]).expect("an order"), expected);
    // What runs stays.
    let rest = order(&DIAMOND, "phone", &["db 2.1.3", "contacts 1.4.0"]);
    assert_eq!(rest.expect("an order"), ["sms 1.0.0", "phone 1.0.0"]);
}

#[test]
fn a_circle_is_named_with_all_in_it() {
    let circle = [
        "a 1.0.0: b@*",
        "b 1.0.0: c@*",
        "c 1.0.0: d@* b@*",
        "d 1.0.0",
    ];
    let error = order(&circle, "a", &[]).unwrap_err();
    assert!(error.ends_with("`b` needs `c` needs `b`"), "{error}");
    let error = order(&["a 1.0.0: a@*"], "a", &[]).unwrap_err();
    assert!(error.ends_with("`a` needs `a`"), "{error}");
}

#[test]
fn a_conflict_names_both_that_ask_and_what_is_there() {
    let packages = [
        "phone 1.0.0: contacts@^1 sms@^1",
        "contacts 1.4.0: db@^1",
        "sms 1.0.0: db@^2",
        "db 1.0.0",
        "db 2.1.3",
    ];
    let error = order(&packages, "phone", &[]).unwrap_err();
    for part in [
        "`db`",
        "1.0.0, 2.1.3",
        "contacts 1.4.0 wants ^1",
        "sms 1.0.0 wants ^2",
    ] {
        assert!(error.contains(part), "{part}: {error}");
    }
    // The one that runs is not replaced for another one.
    let error = order(&packages, "sms", &["db 1.0.0"]).unwrap_err();
    assert!(
        error.contains("1.0.0, which runs; sms 1.0.0 wants ^2"),
        "{error}"
    );
}

#[test]
fn a_missing_one_is_named_with_who_needs_it() {
    let error = order(&["phone 1.0.0: contacts@^1"], "phone", &[]).unwrap_err();
    assert_eq!(error, "`contacts` is not installed; phone 1.0.0 wants ^1");
    let error = order(&[], "phone", &[]).unwrap_err();
    assert_eq!(error, "`phone` is not installed");
}

#[test]
fn the_newest_version_that_all_accept_is_taken() {
    let packages = [
        "phone 1.0.0: sms@* contacts@^1",
        "contacts 1.4.0: db@<1.5",
        "sms 1.0.0: db@^1",
        "db 1.2.0",
        "db 1.4.0",
        "db 1.9.0",
        "db 2.0.0",
    ];
    let order = order(&packages, "phone", &[]).expect("an order");
    assert_eq!(order[0], "db 1.4.0");
}
