//! The way of a resource through the real program: made, checked, packed, signed.

use std::path::{Path, PathBuf};
use std::process::Command;

/// A folder for one test.
struct Folder(PathBuf);

impl Folder {
    fn new(tag: &str) -> Self {
        let name = format!("sixm-cli-{tag}-{}", std::process::id());
        let folder = std::env::temp_dir().join(name);
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(&folder).expect("a folder");
        Self(folder)
    }

    /// Runs `sixm` in it. Returns the exit code and all it said.
    fn sixm(&self, line: &str) -> (i32, String) {
        let output = Command::new(env!("CARGO_BIN_EXE_sixm"))
            .args(line.split_whitespace())
            .current_dir(&self.0)
            .output()
            .expect("sixm runs");
        let mut text = String::from_utf8_lossy(&output.stdout).into_owned();
        text.push_str(&String::from_utf8_lossy(&output.stderr));
        (output.status.code().expect("it ends"), text)
    }

    fn ok(&self, line: &str) -> String {
        let (code, text) = self.sixm(line);
        assert_eq!(code, 0, "sixm {line}: {text}");
        text
    }

    fn path(&self, path: &str) -> PathBuf {
        self.0.join(path)
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn append(path: &Path, text: &str) {
    let old = std::fs::read_to_string(path).expect("it is there");
    std::fs::write(path, old + text).expect("written");
}

#[test]
fn from_a_new_resource_to_a_signed_archive() {
    let folder = Folder::new("way");
    for template in ["basic", "server", "ui"] {
        folder.ok(&format!("new demo-{template} --template {template}"));
        let said = folder.ok(&format!("lint demo-{template}"));
        assert!(said.contains("0.1.0: 0 errors, 0 warnings"), "{said}");
    }
    folder.ok("types demo-ui");

    let said = folder.ok("pack demo-basic -o demo.sixm");
    assert!(
        said.contains("demo.sixm: demo-basic 0.1.0, sha256:"),
        "{said}"
    );
    std::fs::write(folder.path("key"), format!("{}=\n", "A".repeat(43))).expect("a key");
    let said = folder.ok("sign demo.sixm -k key");
    assert!(said.contains("sv_trusted_key "), "{said}");
    assert!(
        !said.contains(&"A".repeat(43)),
        "the key is nobody's business"
    );
    folder.ok("lint demo.sixm");

    // A signed folder that changes is not packed with a signature nobody will take.
    folder.ok("sign demo-basic -k key");
    folder.ok("pack demo-basic");
    append(&folder.path("demo-basic/server/main.lua"), "-- more\n");
    let (code, said) = folder.sixm("pack demo-basic");
    assert_eq!(code, 1, "{said}");
    assert!(said.contains("server/main.lua is not the file"), "{said}");
}

#[test]
fn what_is_wrong_has_an_exit_code() {
    let folder = Folder::new("wrong");
    folder.ok("new demo");
    append(&folder.path("demo/client/main.lua"), "local = 3\n");
    let (code, said) = folder.sixm("lint demo");
    assert_eq!(code, 1);
    assert!(said.contains("client/main.lua:7: error: "), "{said}");

    let manifest = folder.path("demo/resource.toml");
    let old = std::fs::read_to_string(&manifest).expect("a manifest");
    std::fs::write(&manifest, format!("colour = 3\n{old}")).expect("written");
    let (code, said) = folder.sixm("lint demo");
    assert_eq!(code, 1);
    assert!(said.contains("colour"), "{said}");

    assert_eq!(folder.sixm("new demo").0, 1, "it is there already");
    assert_eq!(folder.sixm("bake demo").0, 2);
    assert!(folder.ok("--help").starts_with("usage: sixm"));
}

#[test]
fn the_values_of_a_resource_are_forgotten() {
    let folder = Folder::new("kvp");
    let kept = folder.path("server/kvp/phone");
    std::fs::create_dir_all(&kept).expect("a folder");
    folder.ok("kvp delete bank --server server");
    assert!(kept.exists(), "it belongs to another resource");
    folder.ok("kvp delete phone --server server");
}
