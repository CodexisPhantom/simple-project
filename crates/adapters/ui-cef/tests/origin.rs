//! A resource name as the host of its pages. The packer refuses the same names with the same function.

use sixm_ui::page::Origin;

#[test]
fn a_dns_label_has_an_origin() {
    assert_eq!(
        Origin::for_resource("hud").unwrap().as_str(),
        "https://hud.sixm"
    );
    assert_eq!(
        Origin::for_resource("my-resource").unwrap().as_str(),
        "https://my-resource.sixm"
    );
}

#[test]
fn other_names_have_none() {
    for name in [
        "",
        "Hud",
        "hud_ui",
        "-hud",
        "hud-",
        "a.b",
        "app",
        &"a".repeat(64),
    ] {
        assert!(Origin::for_resource(name).is_err(), "{name}");
    }
}
