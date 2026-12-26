//! The examples of the guide for people who write resources run on the real server
//! (docs/guide/resource-developer-guide.md and the pages in docs/guide/resources).

mod common;

use std::path::Path;

use common::{Server, install};

fn guide() -> String {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/guide");
    let pages = std::fs::read_dir(path.join("resources")).expect("the pages of the guide");
    let text = |page: std::io::Result<std::fs::DirEntry>| {
        std::fs::read_to_string(page.expect("a page").path()).expect("its text")
    };
    pages.map(text).collect::<String>().replace("\r\n", "\n")
}

#[test]
fn the_examples_run_as_the_guide_says() {
    let mut server = Server::with("guide", |folder| {
        install(folder, "phone");
        install(folder, "helpdesk");
        let lines = "# server.toml\n[resources]\nstart = [\"helpdesk\"]\n\n\
                     [capabilities.phone]\ngrant = [\"command.broadcast\"]\n";
        assert!(guide().contains(&format!("```toml\n{lines}```")), "{lines}");
        std::fs::write(folder.join(common::CONFIG), lines).expect("server.toml");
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
        let lines = "[resources]\nstart = [\"phone\"]\n";
        std::fs::write(folder.join(common::CONFIG), lines).expect("server.toml");
    });
    let line = "grant = [\"command.broadcast\"]";
    let log = server.logs(line);
    let start = log.find("`phone` may not start").expect("the reason");
    let end = log[start..].find(line).expect("the line") + line.len();
    let said = log[start..].get(..end).expect("text").to_owned();
    assert!(guide().contains(&said), "{said}");
}
