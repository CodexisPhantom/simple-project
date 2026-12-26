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
    assert!(said.contains("[trusted_keys]\n\""), "{said}");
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

/// What a reader of the Test Anything Protocol takes from a report: whether each test passed.
fn read_tap(text: &str) -> Vec<bool> {
    let mut lines = text.lines();
    assert_eq!(lines.next(), Some("TAP version 14"));
    let (mut results, mut plan) = (Vec::new(), None);
    for line in lines {
        // The details of a failure are indented, and a comment is for people.
        if line.starts_with(' ') || line.starts_with('#') {
            continue;
        }
        if let Some(count) = line.strip_prefix("1..") {
            assert_eq!(plan.replace(count), None, "one plan");
            continue;
        }
        let rest = line.strip_prefix("not ").unwrap_or(line);
        let number = rest.strip_prefix("ok ").and_then(|it| it.split(' ').next());
        assert_eq!(number, Some(&*(results.len() + 1).to_string()), "{line}");
        results.push(rest == line);
    }
    assert_eq!(plan, Some(&*results.len().to_string()), "{text}");
    results
}

#[test]
fn a_new_resource_passes_its_tests() {
    let folder = Folder::new("green");
    for (template, tests) in [("basic", 2), ("server", 1), ("ui", 4)] {
        folder.ok(&format!("new demo-{template} --template {template}"));
        let said = folder.ok(&format!("test demo-{template}"));
        assert_eq!(read_tap(&said), vec![true; tests], "{said}");
    }
}

#[test]
fn a_red_test_has_an_exit_code_and_a_place() {
    let folder = Folder::new("red");
    folder.ok("new demo");
    let more = "Test(\"sums\", function() Expect(1 + 1):toBe(3) end)\n";
    append(&folder.path("demo/tests/server_spec.lua"), more);
    let (code, said) = folder.sixm("test demo");
    assert_eq!(code, 1, "{said}");
    assert_eq!(read_tap(&said), [true, true, false]);
    assert!(
        said.contains("not ok 3 - tests/server_spec.lua: sums\n"),
        "{said}"
    );
    assert!(said.contains("expected 3, got 2"), "{said}");
    assert!(said.contains("at: \"tests/server_spec.lua:7\""), "{said}");

    std::fs::remove_dir_all(folder.path("demo/tests")).expect("removed");
    let (code, said) = folder.sixm("test demo");
    assert_eq!(code, 1);
    assert!(said.starts_with("error: no tests"), "{said}");
}

#[test]
fn a_new_resource_has_the_folder_its_server_writes_to() {
    let folder = Folder::new("dev");
    folder.ok("new demo");
    // The server of this test is `sixm` itself: it refuses the arguments and ends.
    let exe = |name: &str| folder.path(&format!("{name}{}", std::env::consts::EXE_SUFFIX));
    for name in ["sixm", "sixm-server"] {
        std::fs::copy(env!("CARGO_BIN_EXE_sixm"), exe(name)).expect("copied");
    }
    let mut dev = Command::new(exe("sixm"));
    dev.args(["dev", "demo"]).current_dir(&folder.0);
    let output = dev.output().expect("sixm runs");
    assert!(folder.path("demo/.sixm/server").is_dir(), "{output:?}");
}
