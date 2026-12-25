use std::cell::{Cell, RefCell};
use std::os::unix::fs::symlink;

use super::*;

/// A keyring in memory, that can refuse as a locked one does.
#[derive(Default)]
struct Fake {
    items: RefCell<HashMap<String, (String, String)>>,
    is_locked: Cell<bool>,
}

impl Fake {
    fn open(&self) -> io::Result<()> {
        if self.is_locked.get() {
            return Err(io::Error::other("locked"));
        }
        Ok(())
    }
}

impl Keyring for Fake {
    fn read(&self, name: &str) -> io::Result<Option<Credential>> {
        self.open()?;
        let found = self.items.borrow().get(name).cloned();
        Ok(found.map(|(user, secret)| (user, secret.into())))
    }

    fn write(&self, name: &str, user: &str, secret: &str) -> io::Result<()> {
        self.open()?;
        let item = (user.to_owned(), secret.to_owned());
        self.items.borrow_mut().insert(name.to_owned(), item);
        Ok(())
    }

    fn delete(&self, name: &str) -> io::Result<()> {
        self.open()?;
        self.items.borrow_mut().remove(name);
        Ok(())
    }
}

const NAME: &str = "SixM https://services.example.test";
const USER: &str = "ana@example.test";

/// An empty folder of its own, gone at the end.
struct Scratch(PathBuf);

impl Scratch {
    fn new(test: &str) -> Self {
        let folder = std::env::temp_dir().join(format!("sixm-kept-{}-{test}", std::process::id()));
        let _ = fs::remove_dir_all(&folder);
        fs::create_dir_all(&folder).expect("a folder");
        Self(folder)
    }

    fn store<'a>(&self, keyring: Option<&'a Fake>) -> Store<'a> {
        Store {
            keyring: keyring.map(|it| it as &dyn Keyring),
            folder: Some(self.0.join("sixm")),
        }
    }

    fn file(&self) -> PathBuf {
        self.store(None).file(NAME).expect("a folder")
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn mode(path: &Path) -> u32 {
    fs::metadata(path).expect("there").mode() & 0o777
}

fn token(store: &Store<'_>) -> Option<String> {
    let found = store.read(NAME).expect("readable");
    found.map(|(user, secret)| {
        assert_eq!(user, USER);
        secret.to_string()
    })
}

#[test]
fn with_a_keyring_the_token_is_there_and_in_no_file() {
    let (scratch, keyring) = (Scratch::new("keyring"), Fake::default());
    let store = scratch.store(Some(&keyring));
    assert_eq!(token(&store), None);
    store.write(NAME, USER, "first").expect("kept");
    store.write(NAME, USER, "second").expect("kept");
    assert!(!scratch.file().exists());
    assert_eq!(
        token(&scratch.store(Some(&keyring))).as_deref(),
        Some("second")
    );
    store.delete(NAME).expect("gone");
    assert!(keyring.items.borrow().is_empty());
}

#[test]
fn without_a_keyring_a_file_that_only_the_user_can_read_keeps_it() {
    let scratch = Scratch::new("file");
    let store = scratch.store(None);
    store.write(NAME, USER, "first").expect("kept");
    store.write(NAME, USER, "second").expect("kept");
    assert_eq!(mode(&scratch.file()), 0o600);
    assert_eq!(mode(&scratch.0.join("sixm")), 0o700);
    assert_eq!(token(&scratch.store(None)).as_deref(), Some("second"));
    // Other services have another file.
    assert!(
        store
            .read("SixM https://other.test")
            .expect("none")
            .is_none()
    );
    store.delete(NAME).expect("gone");
    assert!(!scratch.0.join("sixm").exists());
    store.delete(NAME).expect("nothing to do");
}

#[test]
fn a_keyring_that_does_not_take_it_leaves_it_to_the_file() {
    let (scratch, keyring) = (Scratch::new("locked"), Fake::default());
    keyring.is_locked.set(true);
    let store = scratch.store(Some(&keyring));
    store.write(NAME, USER, "first").expect("kept");
    assert_eq!(token(&store).as_deref(), Some("first"));
    assert!(scratch.file().exists());
    // Signing out takes the file although the keyring cannot be asked, and says so.
    store.delete(NAME).expect_err("the keyring did not answer");
    assert!(!scratch.file().exists());
}

#[test]
fn where_nothing_is_safe_nothing_is_kept() {
    let (scratch, keyring) = (Scratch::new("nowhere"), Fake::default());
    keyring.is_locked.set(true);
    // A file where the folder would be: nobody can write there, root neither.
    fs::write(scratch.0.join("sixm"), "").expect("written");
    let without_home = Store {
        keyring: None,
        folder: None,
    };
    for store in [scratch.store(Some(&keyring)), without_home] {
        let error = store
            .write(NAME, USER, "secret-token")
            .expect_err("nowhere");
        assert!(!error.to_string().contains("secret-token"));
    }
}

#[test]
fn a_file_that_others_can_read_is_neither_read_nor_narrowed() {
    let scratch = Scratch::new("open");
    let store = scratch.store(None);
    store.write(NAME, USER, "secret-token").expect("kept");
    let file = scratch.file();
    fs::set_permissions(&file, Permissions::from_mode(0o644)).expect("opened");
    let error = store.read(NAME).expect_err("refused");
    assert_eq!(error.kind(), io::ErrorKind::PermissionDenied);
    assert!(!error.to_string().contains("secret-token"));
    assert_eq!(mode(&file), 0o644);
    // Neither is a link followed.
    fs::remove_file(&file).expect("removed");
    let elsewhere = scratch.0.join("elsewhere");
    fs::write(&elsewhere, encode(USER, "planted").as_str()).expect("written");
    fs::set_permissions(&elsewhere, Permissions::from_mode(0o600)).expect("closed");
    symlink(&elsewhere, &file).expect("linked");
    store.read(NAME).expect_err("refused");
    // The next session takes the place of the link, and what it points at stays.
    store.write(NAME, USER, "new").expect("kept");
    assert_eq!(token(&store).as_deref(), Some("new"));
    assert!(
        fs::read_to_string(&elsewhere)
            .expect("there")
            .ends_with("planted")
    );
}

#[test]
fn a_folder_that_others_can_enter_is_closed() {
    let scratch = Scratch::new("folder");
    let folder = scratch.0.join("sixm");
    fs::create_dir(&folder).expect("made");
    fs::set_permissions(&folder, Permissions::from_mode(0o755)).expect("opened");
    scratch.store(None).write(NAME, USER, "one").expect("kept");
    assert_eq!(mode(&folder), 0o700);
}

#[test]
fn a_token_moves_to_the_keyring_once_there_is_one() {
    let (scratch, keyring) = (Scratch::new("moves"), Fake::default());
    // Left by a run before the one without a keyring, and used up since.
    keyring.write(NAME, USER, "old").expect("put");
    scratch
        .store(None)
        .write(NAME, USER, "newer")
        .expect("kept");
    let store = scratch.store(Some(&keyring));
    assert_eq!(token(&store).as_deref(), Some("newer"));
    assert!(!scratch.file().exists());
    assert_eq!(token(&store).as_deref(), Some("newer"));
}

#[test]
fn the_config_folder_is_the_one_of_xdg() {
    let folder = |xdg: Option<&str>, home: Option<&str>| {
        config_folder(xdg.map(OsString::from), home.map(OsString::from))
    };
    assert_eq!(folder(Some("/x"), Some("/h")), Some("/x/sixm".into()));
    assert_eq!(
        folder(Some("relative"), Some("/h")),
        Some("/h/.config/sixm".into())
    );
    assert_eq!(folder(None, Some("")), None);
}

/// Needs a session bus with a provider whose keyring is unlocked, as on a desktop, or headless:
/// `dbus-run-session -- sh -c 'echo | gnome-keyring-daemon --unlock && cargo test -p sixm-layers
/// --features install -- --ignored'`.
#[test]
#[ignore = "needs a Secret Service"]
fn a_real_secret_service_keeps_the_token_for_the_next_start() {
    let name = format!("SixM https://test-{}.invalid", std::process::id());
    let first = SecretService::connect().expect("a Secret Service");
    assert!(first.read(&name).expect("searched").is_none());
    first.write(&name, USER, "first").expect("kept");
    first.write(&name, USER, "second").expect("replaced");
    // Another connection, as the next start of the launcher has.
    let next = SecretService::connect().expect("a Secret Service");
    let (user, secret) = next.read(&name).expect("searched").expect("there");
    assert_eq!((user.as_str(), secret.as_str()), (USER, "second"));
    next.delete(&name).expect("deleted");
    assert!(next.read(&name).expect("searched").is_none());
}

#[test]
fn a_process_is_told_by_its_command_line() {
    let is = |line: &str, name| is_command(line.replace(' ', "\0").as_bytes(), name);
    assert!(is(
        "/home/ana/.local/share/PengVIn/current/pengvin title --handoff-fd 3",
        "pengvin title"
    ));
    assert!(!is("/usr/bin/pengvin gui", "pengvin title"));
    assert!(!is("/usr/bin/pengvin", "pengvin run"));
    assert!(is(r"Z:\games\clancy\bin\Clancy.exe run", "clancy.exe"));
    assert!(!is("bash clancy.exe", "clancy.exe"));
}

#[test]
fn ending_a_start_reaches_what_left_its_group_and_nothing_else() {
    let started = format!("{STARTED_VARIABLE}={}", std::process::id());
    let mark = || marked(&started).expect("/proc");
    let other = Command::new("sleep").arg("30").spawn().expect("sleep");
    // As wineserver does: `setsid` takes the second one out of the group and from its parent.
    let script = "setsid sleep 30 & sleep 30";
    let mut command = Command::new("sh");
    command
        .args(["-c", script])
        .env(STARTED_VARIABLE, std::process::id().to_string());
    let mut child = command.spawn().expect("sh");
    let since = Instant::now();
    while mark().len() < 3 {
        assert!(since.elapsed() < Duration::from_secs(10), "{:?}", mark());
        thread::sleep(Duration::from_millis(10));
    }
    end(&mut child).expect("ended");
    assert_eq!(mark(), Vec::<String>::new());
    let mut other = other;
    assert!(
        other.try_wait().expect("sleep").is_none(),
        "it was not ours"
    );
    other.kill().and_then(|()| other.wait()).expect("ended");
}
