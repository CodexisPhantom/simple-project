//! Files of a resource that change under the real server.

mod common;

use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use common::{Server, write};
use sixm_security::SigningKey;

const DIAL: &str = "
    [[commands]]
    name = \"dial\"
";

fn says(what: &str) -> String {
    format!("RegisterCommand('dial', function() print('{what}') end)")
}

#[test]
fn a_developer_sees_each_save_run() {
    let mut server = Server::with("reload", |folder| {
        let lines = "[resources]\nstart = [\"phone\"]\n";
        std::fs::write(folder.join(common::CONFIG), lines).expect("server.toml");
        write(folder, "phone", DIAL, &says("the first"));
    });
    let folder = server.folder.clone();
    server.logs("phone 1.0.0 started");
    server.type_line("dial");
    server.logs("the first");

    write(&folder, "phone", DIAL, &says("the second"));
    server.logs("phone reloaded in ");
    server.type_line("dial");
    server.logs("the second");

    write(&folder, "phone", DIAL, "RegisterCommand('dial'");
    server.logs("reload of phone failed, previous version is running: phone/main.lua:");
    write(&folder, "phone", "colour = 3", &says("the third"));
    server.logs_times("reload of phone failed, previous version is running: ", 2);
    server.type_line("dial");
    let log = server.logs_times("the second", 2);
    assert!(!log.contains("the third"), "{log}");
}

#[test]
fn without_developer_mode_a_change_on_disk_changes_nothing() {
    let mut server = Server::with("strict", |folder| {
        write(folder, "phone", DIAL, &says("the first"));
        let package = sixm_resources::load_dir(&folder.join("resources/phone")).expect("loads");
        let key = SigningKey::from_seed(&[7; 32]);
        let signature = sixm_resources::PackageSignature::sign(&package, &key).expect("signed");
        signature.write(package.root.path()).expect("written");
        let digest = sixm_resources::hex_encode(&package.digest);
        let public = key.public_key();
        let (id, bytes) = (public.key_id(), STANDARD.encode(public.as_bytes()));
        let trust = format!(
            "[[publisher]]\nkey_id = \"{id}\"\npublic_key = \"base64:{bytes}\"\n\
             name = \"Example\"\n\n[[enabled]]\nname = \"phone\"\nversion = \"1.0.0\"\n\
             key_id = \"{id}\"\ndigest = \"sha256:{digest}\"\n"
        );
        std::fs::write(folder.join("trust.toml"), trust).expect("trust.toml");
        let lines = "[resources]\ndev_mode = false\nstart = [\"phone\"]\n";
        std::fs::write(folder.join(common::CONFIG), lines).expect("server.toml");
    });
    let folder = server.folder.clone();
    server.logs("phone 1.0.0 started");
    write(&folder, "phone", DIAL, &says("the second"));
    std::thread::sleep(Duration::from_secs(1));
    server.type_line("dial");
    let log = server.logs("the first");
    assert!(!log.contains("reload"), "{log}");
}
