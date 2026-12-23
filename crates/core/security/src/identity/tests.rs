use std::path::PathBuf;

use super::*;

/// A folder of one test, removed at its end.
struct Folder(PathBuf);

impl Folder {
    fn new(test: &str) -> Self {
        let path =
            std::env::temp_dir().join(format!("sixm-identity-{test}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).expect("folder");
        Self(path)
    }

    fn file(&self) -> PathBuf {
        self.0.join("server-identity.toml")
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn a_server_keeps_the_key_of_its_first_start() {
    let folder = Folder::new("kept");
    let first = ServerIdentity::load_or_create(&folder.file()).expect("made");
    let second = ServerIdentity::load_or_create(&folder.file()).expect("read");
    assert_eq!(first.public_key(), second.public_key());
    assert_eq!(fs::read_dir(&folder.0).expect("folder").count(), 1);

    fs::remove_file(folder.file()).expect("removed");
    let other = ServerIdentity::load_or_create(&folder.file()).expect("made");
    assert_ne!(first.public_key(), other.public_key());
}

/// The key in it may be the only copy.
#[test]
fn a_damaged_file_is_an_error_and_stays() {
    let folder = Folder::new("damaged");
    ServerIdentity::load_or_create(&folder.file()).expect("made");
    let text = fs::read_to_string(folder.file()).expect("text");
    for end in 0..text.trim_end().len() {
        fs::write(folder.file(), &text[..end]).expect("written");
        let refused = ServerIdentity::load_or_create(&folder.file());
        assert!(matches!(refused, Err(IdentityError::Malformed)), "{end}");
        let left = fs::read_to_string(folder.file()).expect("text");
        assert_eq!(left, text[..end]);
    }
    let folder_instead = ServerIdentity::load_or_create(&folder.0);
    assert!(matches!(folder_instead, Err(IdentityError::Io(_))));
}

#[cfg(unix)]
#[test]
fn file_is_owner_only() {
    use std::os::unix::fs::PermissionsExt;
    let folder = Folder::new("mode");
    ServerIdentity::load_or_create(&folder.file()).expect("made");
    let mode = fs::metadata(folder.file())
        .expect("file")
        .permissions()
        .mode();
    assert_eq!(mode & 0o777, 0o600);
}

#[cfg(windows)]
#[test]
fn file_is_owner_only() {
    let folder = Folder::new("acl");
    ServerIdentity::load_or_create(&folder.file()).expect("made");
    let list = std::process::Command::new("icacls")
        .arg(folder.file())
        .output()
        .expect("icacls runs");
    let list = String::from_utf8_lossy(&list.stdout).into_owned();
    // An entry reads `name:(rights)`, with `(I)` when the folder gave it.
    assert_eq!(list.matches(":(").count(), 1, "{list}");
    assert!(list.contains(":(F)"), "{list}");
    ServerIdentity::load_or_create(&folder.file()).expect("the owner reads it");
}

#[test]
fn debug_does_not_contain_the_key() {
    let identity = ServerIdentity::generate().expect("random");
    let seed = identity.0.seed();
    let shown = format!("{identity:?} {identity:#?}");
    let list = format!("{:?}", *seed);
    let numbers = list.trim_matches(['[', ']']);
    let text = STANDARD.encode(seed.as_slice());
    assert!(
        !shown.contains(&text) && !shown.contains(numbers),
        "{shown}"
    );
}
