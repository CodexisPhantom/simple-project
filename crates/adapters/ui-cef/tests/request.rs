//! The rules for what a page may load (ui.md §2), as tables.

use sixm_ui_cef::serve::{Target, content_type, target};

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
