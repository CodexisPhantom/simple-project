//! The processes of this machine, and the place of the one launcher.
#![cfg(feature = "install")]

mod common;

use common::Folder;
use sixm_layers::process::Instance;

#[test]
fn there_is_one_launcher_per_folder() {
    let folder = Folder::new();
    let data = folder.0.join("SixM");
    let first = Instance::acquire(&data).expect("a lock").expect("free");
    assert!(Instance::acquire(&data).expect("a lock").is_none());
    let elsewhere = Instance::acquire(&folder.0).expect("a lock");
    assert!(elsewhere.is_some());
    drop(first);
    assert!(Instance::acquire(&data).expect("a lock").is_some());
}

#[cfg(windows)]
#[test]
fn a_process_is_found_by_its_name_and_its_folder() {
    use sixm_layers::process::{ProcessProbe, SystemProbe};
    let exe = std::env::current_exe().expect("a path");
    let name = exe.file_name().expect("a name").to_str().expect("UTF-8");
    let folder = exe.parent().expect("a folder");
    let probe = |name: &str, root| SystemProbe.running(name, root).expect("a list");
    let me = Some(std::process::id());
    assert_eq!(probe(&name.to_uppercase(), folder), me);
    assert_eq!(probe(name, folder.parent().expect("a folder")), me);
    assert_eq!(probe("not-there.exe", folder), None);
    let elsewhere = Folder::new();
    assert_eq!(probe(name, &elsewhere.0), None);
}
