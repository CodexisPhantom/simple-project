//! The examples of the guide for people who write resources run on the real server
//! (docs/guide/resource-developer-guide.md).

mod common;

use std::path::Path;

use common::Server;

/// Copies an example into the resources of a server. It gets the time of a slow machine.
fn install(folder: &Path, name: &str) {
    let examples = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/guide/examples");
    let mut folders = vec![(examples.join(name), folder.join("resources").join(name))];
    while let Some((from, to)) = folders.pop() {
        std::fs::create_dir_all(&to).expect("a folder");
        for entry in std::fs::read_dir(from).expect("a folder") {
            let entry = entry.expect("an entry");
            let copy = to.join(entry.file_name());
            if entry.path().is_dir() {
                folders.push((entry.path(), copy));
            } else {
                std::fs::copy(entry.path(), copy).expect("copied");
            }
        }
    }
    let manifest = folder.join("resources").join(name).join("resource.toml");
    let text = std::fs::read_to_string(&manifest).expect("a manifest");
    // Git writes another end of a line on Windows.
    let text = text.replace("\r\n", "\n");
    let more = "[limits]\ncpu_ms_per_tick = 4\n";
    let text = match text.contains("[limits]\n") {
        true => text.replace("[limits]\n", more),
        false => text + "\n" + more,
    };
    std::fs::write(manifest, text).expect("written");
}

fn guide() -> String {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/guide");
    let text = std::fs::read_to_string(path.join("resource-developer-guide.md"));
    text.expect("the guide").replace("\r\n", "\n")
}

#[test]
fn the_examples_run_as_the_guide_says() {
    let mut server = Server::with("guide", |folder| {
        install(folder, "phone");
        install(folder, "helpdesk");
        let lines = "grant phone command.broadcast\nensure helpdesk\n";
        assert!(guide().contains(&format!("```cfg\n{lines}```")), "{lines}");
        std::fs::write(folder.join("server.cfg"), lines).expect("server.cfg");
    });
    server.logs("helpdesk 0.1.0 started");
    server.type_line("broadcast 1 hello there");
    server.type_line("calls");
    server.logs("1 messages so far");
    let usage = server.answers("broadcast 9 hello", "usage");
    assert!(guide().contains(&usage), "{usage}");
}

#[test]
fn what_is_not_granted_is_said_as_in_the_guide() {
    let server = Server::with("guide-denied", |folder| {
        install(folder, "phone");
        std::fs::write(folder.join("server.cfg"), "ensure phone\n").expect("server.cfg");
    });
    let line = "grant phone command.broadcast";
    let log = server.logs(line);
    let start = log.find("`phone` may not start").expect("the reason");
    let end = log[start..].find(line).expect("the line") + line.len();
    let said = log[start..].get(..end).expect("text").to_owned();
    assert!(guide().contains(&said), "{said}");
}
