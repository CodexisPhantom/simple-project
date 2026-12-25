use std::cell::RefCell;
use std::os::unix::fs::PermissionsExt;
use std::process::Stdio;
use std::thread;
use std::time::Duration;

use super::*;

const KIND: &str = "x-scheme-handler/sixm";

/// An empty folder of its own, gone at the end.
struct Scratch(PathBuf);

impl Scratch {
    fn new(test: &str) -> Self {
        let folder =
            std::env::temp_dir().join(format!("sixm-desktop-{}-{test}", std::process::id()));
        let _ = fs::remove_dir_all(&folder);
        fs::create_dir_all(&folder).expect("a folder");
        Self(folder)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn the_program_is_one_quoted_argument_of_the_entry() {
    let value = |program: &str| exec(Path::new(program)).expect("a value");
    assert_eq!(
        value("/opt/sixm/sixm-launcher"),
        "/opt/sixm/sixm-launcher %u"
    );
    assert_eq!(value("/home/a b/100%/sixm"), r#""/home/a b/100%%/sixm" %u"#);
    assert_eq!(value("/x/a$b"), r#""/x/a\\$b" %u"#);
    assert_eq!(value(r"/x/a\b"), r#""/x/a\\\\b" %u"#);
    assert_eq!(value("/x/a\"`b"), r#""/x/a\\"\\`b" %u"#);
    assert_eq!(value("/x/a\nb"), r#""/x/a\nb" %u"#);
    assert!(exec(Path::new("/x/a=b/sixm")).is_err());
}

#[test]
fn registering_twice_leaves_one_entry_and_unregistering_nothing() {
    let scratch = Scratch::new("twice");
    let asked = RefCell::new(Vec::new());
    let list = scratch.0.join("config").join("mimeapps.list");
    // What `xdg-mime` does with its list, as far as this needs it.
    let xdg_mime = |args: &[&str]| -> io::Result<String> {
        asked.borrow_mut().push(args.join(" "));
        if args[0] == "query" {
            let text = fs::read_to_string(&list).unwrap_or_default();
            let ours = text.contains(&format!("{KIND}={ENTRY}"));
            return Ok(if ours { ENTRY } else { "" }.to_owned());
        }
        fs::create_dir_all(list.parent().expect("a folder"))?;
        let text = format!(
            "[Default Applications]\ntext/plain=editor.desktop;\n{KIND}={ENTRY}\n\
             [Added Associations]\n{KIND}={ENTRY};other.desktop;\n"
        );
        fs::write(&list, text)?;
        Ok(String::new())
    };
    let desktop = Desktop {
        data: scratch.0.join("data"),
        config: scratch.0.join("config"),
        xdg_mime: &xdg_mime,
    };
    let program = Path::new("/opt/six m/sixm-launcher");

    desktop.register("sixm", program).expect("registered");
    desktop.register("sixm", program).expect("registered");
    let text = fs::read_to_string(desktop.entry()).expect("an entry");
    assert!(
        text.contains("\nExec=\"/opt/six m/sixm-launcher\" %u\n"),
        "{text}"
    );
    assert!(
        text.contains("\nMimeType=x-scheme-handler/sixm;\n"),
        "{text}"
    );
    let applications = scratch.0.join("data").join("applications");
    assert_eq!(fs::read_dir(applications).expect("a folder").count(), 1);
    let set = asked
        .borrow()
        .iter()
        .filter(|it| it.starts_with("default"))
        .count();
    assert_eq!(set, 1, "the second time it is the default already");

    // Another launcher has the entry by now.
    desktop
        .unregister("sixm", Path::new("/usr/bin/other"))
        .expect("nothing to do");
    assert!(desktop.entry().exists());

    desktop.unregister("sixm", program).expect("gone");
    assert!(!desktop.entry().exists());
    let left = fs::read_to_string(&list).expect("the list of the user");
    assert_eq!(
        left,
        format!(
            "[Default Applications]\ntext/plain=editor.desktop;\n\
             [Added Associations]\n{KIND}=other.desktop;\n"
        )
    );
    desktop.unregister("sixm", program).expect("nothing to do");
}

/// Needs `xdg-mime`, `xdg-open`, `gio`, and `XDG_DATA_HOME` and `XDG_CONFIG_HOME` of its own,
/// because it registers with the desktop for real.
#[test]
#[ignore = "needs a desktop, and changes its settings"]
fn a_real_desktop_opens_the_program_with_the_link() {
    let scratch = Scratch::new("real");
    // What the quoting is for. No `%`: see the note on `exec`.
    let folder = scratch.0.join(r#"a b$c`d"e\f'g(h)"#);
    fs::create_dir(&folder).expect("a folder");
    let program = folder.join("sixm-launcher");
    let got = scratch.0.join("got");
    let script = format!("#!/bin/sh\nprintf '%s\\n' \"$@\" >> '{}'\n", got.display());
    fs::write(&program, script).expect("written");
    fs::set_permissions(&program, fs::Permissions::from_mode(0o755)).expect("runnable");

    register_links("sixm", &program).expect("registered");
    assert_eq!(xdg_mime(&["query", "default", KIND]).expect("asked"), ENTRY);
    let entry = Desktop::of_this_user().expect("folders").entry();
    let link = "sixm://127.0.0.1:30210";
    for opener in [&["gio", "launch"][..], &["gio", "open"]] {
        let _ = fs::remove_file(&got);
        let mut command = Command::new(opener[0]);
        command.arg(opener[1]);
        if opener[1] == "launch" {
            command.arg(&entry);
        }
        let status = command
            .arg(link)
            .stdin(Stdio::null())
            .status()
            .expect("run");
        assert!(status.success(), "{opener:?}");
        let mut argument = String::new();
        for _ in 0..100 {
            argument = fs::read_to_string(&got).unwrap_or_default();
            if argument.ends_with('\n') {
                break;
            }
            thread::sleep(Duration::from_millis(50));
        }
        assert_eq!(argument, format!("{link}\n"), "{opener:?}");
    }
    unregister_links("sixm", &program).expect("unregistered");
    assert_eq!(xdg_mime(&["query", "default", KIND]).expect("asked"), "");
}
