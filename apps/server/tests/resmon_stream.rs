//! What `sixm dev` asks of the server: a package from elsewhere, and what it costs as a stream.

mod common;

use std::io::{BufRead, BufReader};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::time::Duration;

use common::{Server, give_time, write};
use sixm_resources::{ResourceName, Template, scaffold};
use sixm_scripting::ResourceProfile;

/// A port nobody has right now.
fn free_address() -> String {
    let listener = TcpListener::bind("127.0.0.1:0").expect("a port");
    listener.local_addr().expect("its address").to_string()
}

/// Writes the package `phone` where the server does not look by itself.
fn elsewhere(tag: &str) -> PathBuf {
    let root = std::env::temp_dir().join(format!("sixm-{tag}-{}", std::process::id()));
    write(&root, "phone", "", "print('it is me')");
    root
}

#[test]
fn a_lone_resource_runs_and_says_what_it_costs() {
    let root = elsewhere("lone");
    let package = root.join("resources/phone");
    let address = free_address();
    let package = package.to_str().expect("UTF-8");
    let arguments = ["--resource", package, "--resmon", &address];
    let server = Server::with_arguments("stream", &arguments, |_| {});
    server.logs("phone 1.0.0 started");
    server.logs("resmon streams");

    let stream = TcpStream::connect(&address).expect("it listens");
    stream
        .set_read_timeout(Some(Duration::from_secs(10)))
        .expect("a time");
    let lines = BufReader::new(stream).lines().take(4);
    let lines: Vec<_> = lines.map(|line| line.expect("a line")).collect();
    assert!(lines[0].contains("\"resource\":\"phone\""), "{lines:?}");
    assert_eq!([&*lines[1], &*lines[3]], ["", ""], "each look ends");

    // A save is told with what it costs, within a second.
    write(&root, "phone", "", "print('and still')");
    server.logs("phone reloaded in ");
    server.logs("resmon: phone: ");
    std::fs::remove_dir_all(root).expect("removed");
}

#[test]
fn every_template_of_the_cli_runs() {
    for (tag, template) in Template::ALL {
        let root = std::env::temp_dir().join(format!("sixm-made-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let name = ResourceName::parse("made").expect("a name");
        scaffold(&root, &name, template).expect("written");
        give_time(&root);
        let arguments = ["--resource", root.to_str().expect("UTF-8")];
        let mut server = Server::with_arguments(tag, &arguments, |_| {});
        server.logs("made 0.1.0 started");
        if template != Template::Ui {
            let (line, said) = match template {
                Template::Basic => ("say hello you", ""),
                _ => ("count", "counted to 1"),
            };
            server.type_line(line);
            server.logs(said);
        }
        server.type_line("resmon json");
        let row = ResourceProfile::parse(&server.read_line()).expect("a record");
        assert_eq!(row.errors, 0, "{tag}: {}", server.logs(""));
        drop(server);
        std::fs::remove_dir_all(root).expect("removed");
    }
}

#[test]
fn nothing_streams_without_developer_mode() {
    let address = free_address();
    let server = Server::with_arguments("quiet", &["--resmon", &address], |folder| {
        let lines = "[resources]\ndev_mode = false\n";
        std::fs::write(folder.join(common::CONFIG), lines).expect("server.toml");
    });
    server.logs("nothing streams what the resources cost");
    assert!(TcpStream::connect(&address).is_err());
}
