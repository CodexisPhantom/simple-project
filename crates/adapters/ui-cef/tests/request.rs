//! The rules for what a page may load (ui.md §2), as tables.

use sixm_ui_cef::serve::{
    HOST_URL, PAGE_POLICY, Target, content_type, decide, may_navigate, target, url,
};

fn file(resource: &'static str, path: &str) -> Target<'static> {
    let path = path.to_owned();
    Target::File { resource, path }
}

#[test]
fn files_of_an_origin_of_ours() {
    for (url, expected) in [
        ("https://hud.sixm/index.html", file("hud", "index.html")),
        (
            "https://my-resource.sixm/ui/a.js",
            file("my-resource", "ui/a.js"),
        ),
        ("https://app.sixm/host.html", file("app", "host.html")),
        ("https://hud.sixm/a.png?v=2#top", file("hud", "a.png")),
        (
            "https://hud.sixm/my%20file%C3%A9.png",
            file("hud", "my fileé.png"),
        ),
        ("https://hud.sixm/..png", file("hud", "..png")),
    ] {
        assert_eq!(target(url), expected, "{url}");
    }
}

#[test]
fn paths_that_are_not_found() {
    for path in [
        "",
        "../server.lua",
        "ui/../server.lua",
        "ui/./a.js",
        "/etc/passwd",
        "ui//a.js",
        "ui/",
        "C:/Windows/win.ini",
        "ui\\a.js",
        "%2e%2e/server.lua",
        "%2E%2E%2Fserver.lua",
        "ui%2fa.js",
        "ui%5ca.js",
        "C%3A/win.ini",
        "a%00.html",
        "a%",
        "a%2",
        "a%zz",
        "%ff",
    ] {
        let url = format!("https://hud.sixm/{path}");
        assert_eq!(target(&url), Target::NotFound, "{url}");
    }
}

#[test]
fn everything_else_is_aborted() {
    for url in [
        "https://example.com/x",
        "http://hud.sixm/index.html",
        "file:///C:/Windows/win.ini",
        "ftp://hud.sixm/a",
        "ws://hud.sixm/a",
        "wss://hud.sixm/a",
        "chrome://settings/",
        "javascript:alert(1)",
        "about:config",
        "https://hud.sixm",
        "https://hud.sixm.example.com/",
        "https://hud.sixm@example.com/",
        "https://example.com@hud.sixm/",
        "https://hud.sixm:8080/a",
        "https://Hud.sixm/a",
        "https://a.hud.sixm/a",
        "https://.sixm/a",
        "https://example.com/?https://hud.sixm/a",
        "HTTPS://hud.sixm/a",
        "",
    ] {
        assert_eq!(target(url), Target::Abort, "{url}");
    }
}

#[test]
fn what_stays_inside_the_browser() {
    for url in [
        "about:blank",
        "data:text/plain,a",
        "blob:https://hud.sixm/1",
    ] {
        assert_eq!(target(url), Target::Pass, "{url}");
    }
}

#[test]
fn a_callback_is_no_file() {
    let name = "close".to_owned();
    assert_eq!(
        target("https://hud.sixm/__callback/close"),
        Target::Callback {
            resource: "hud",
            name
        }
    );
    // The name is checked with the call (bridge), not here; a path that is no path is no name.
    assert_eq!(target("https://hud.sixm/__callback/"), Target::NotFound);
}

#[test]
fn types_by_extension() {
    for (path, expected) in [
        ("a.html", "text/html"),
        ("ui/a.CSS", "text/css"),
        ("a.js", "text/javascript"),
        ("a.mjs", "text/javascript"),
        ("a.wasm", "application/wasm"),
        ("a.json", "application/json"),
        ("a.png", "image/png"),
        ("a.jpg", "image/jpeg"),
        ("a.svg", "image/svg+xml"),
        ("a.woff2", "font/woff2"),
        ("a.exe", "application/octet-stream"),
        ("html", "application/octet-stream"),
    ] {
        assert_eq!(content_type(path), expected, "{path}");
    }
}

#[test]
fn a_document_loads_from_its_own_origin_only() {
    let own = "https://hud.sixm/a.js";
    let call = "https://hud.sixm/__callback/close";
    for (address, initiator, is_navigation) in [
        (own, "https://hud.sixm", false),
        (own, "https://hud.sixm/", true),
        (call, "https://hud.sixm", false),
        // The host page puts the page of a resource into a frame.
        (own, "https://app.sixm", true),
        // The browser loads the host page.
        ("https://app.sixm/host.html", "", true),
        ("https://app.sixm/host.html", "null", true),
        ("https://app.sixm/host.js", "https://app.sixm", false),
        // A navigation says who asks with a referrer, which may be a whole URL.
        (own, "https://app.sixm/", true),
        (own, "https://hud.sixm/index.html?a=/b", true),
    ] {
        assert_eq!(
            decide(address, initiator, is_navigation),
            target(address),
            "{address} from {initiator}"
        );
    }
    for (address, initiator, is_navigation) in [
        // Another resource, whether it fetches, shows, navigates or calls.
        (own, "https://menu.sixm", false),
        (own, "https://menu.sixm", true),
        (call, "https://menu.sixm", false),
        // The host page shows them and reads nothing of them, and calls no script.
        (own, "https://app.sixm", false),
        (call, "https://app.sixm", true),
        // Nobody: a sandboxed frame or a `data:` document.
        (own, "null", false),
        (own, "", true),
        (call, "null", true),
        (own, "https://hud.sixm.example.com", false),
        (own, "https://menu.sixm/https://app.sixm/", true),
        (own, "https://example.com/.sixm", true),
        ("https://app.sixm/host.html", "https://hud.sixm/", true),
        (own, "http://hud.sixm", false),
        ("https://app.sixm/host.js", "https://hud.sixm", false),
    ] {
        assert_eq!(
            decide(address, initiator, is_navigation),
            Target::Abort,
            "{address} from {initiator}"
        );
    }
}

#[test]
fn the_url_of_a_file_names_it() {
    for path in [
        "index.html",
        "ui/my page#?100%.html",
        "filé.png",
        "a'\"<>.js",
    ] {
        let address = url("hud", path);
        assert_eq!(target(&address), file("hud", path), "{address}");
    }
}

#[test]
fn the_policy_of_a_page_is_the_one_of_the_plan() {
    assert_eq!(
        PAGE_POLICY,
        "default-src 'none'; script-src 'self'; style-src 'self' 'unsafe-inline'; \
         img-src 'self' data:; connect-src 'self'"
    );
}

#[test]
fn a_frame_stays_where_it_is() {
    let own = "https://hud.sixm/index.html";
    let other = "https://menu.sixm/index.html";
    assert!(may_navigate("", HOST_URL, true));
    assert!(may_navigate("", own, false));
    assert!(may_navigate("about:blank", own, false));
    assert!(may_navigate(own, "https://hud.sixm/second.html", false));
    for (current, to, is_top) in [
        (HOST_URL, own, true),
        (HOST_URL, "https://example.com/", true),
        (own, other, false),
        (own, "https://example.com/", false),
        (own, "data:text/html,a", false),
        (own, "about:blank", false),
        (own, "file:///C:/Windows/win.ini", false),
        (own, "https://hud.sixm/", false),
        (own, "https://hud.sixm/__callback/close", false),
        (own, HOST_URL, false),
        ("", HOST_URL, false),
        ("chrome-error://chromewebdata/", own, false),
    ] {
        assert!(!may_navigate(current, to, is_top), "{current} to {to}");
    }
}
