//! What Linux has and macOS has not: who opens `sixm://` links (`links`), and a place for the
//! session of a player (M10-009). That is the Secret Service of the desktop, else a file that only this user can read, else nothing, and then
//! the launcher holds the session until it is closed. What holds it is chosen anew at each start.

mod links;

use std::collections::HashMap;
use std::ffi::OsString;
use std::fmt::Write as _;
use std::fs::{self, DirBuilder, OpenOptions, Permissions};
use std::io::{self, Write as _};
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::sync::{Once, OnceLock};
use std::thread;
use std::time::Duration;

use serde::de::DeserializeOwned;
use serde::ser::Serialize;
use sha2::{Digest, Sha256};
use zbus::blocking::Connection;
use zbus::blocking::connection::Builder;
use zbus::zvariant::{DynamicType, ObjectPath, OwnedObjectPath, OwnedValue, Type, Value};
use zeroize::Zeroizing;

pub(crate) use links::{register_links, unregister_links};

use crate::process::STARTED_VARIABLE;

/// A user and a secret.
type Credential = (String, Zeroizing<String>);

/// What a store has under `name`.
pub(crate) fn read_credential(name: &str) -> io::Result<Option<Credential>> {
    Store::of_this_user().read(name)
}

/// Puts a user and a secret into the store.
pub(crate) fn write_credential(name: &str, user: &str, secret: &str) -> io::Result<()> {
    Store::of_this_user().write(name, user, secret)
}

/// Takes them out of everything that can hold them.
pub(crate) fn delete_credential(name: &str) -> io::Result<()> {
    Store::of_this_user().delete(name)
}

/// The Secret Service, or what stands for it in a test.
trait Keyring {
    fn read(&self, name: &str) -> io::Result<Option<Credential>>;
    fn write(&self, name: &str, user: &str, secret: &str) -> io::Result<()>;
    fn delete(&self, name: &str) -> io::Result<()>;
}

/// What there is to keep a session in.
struct Store<'a> {
    keyring: Option<&'a dyn Keyring>,
    /// Of the files. None without a home folder.
    folder: Option<PathBuf>,
}

impl Store<'static> {
    fn of_this_user() -> Self {
        static SERVICE: OnceLock<Option<SecretService>> = OnceLock::new();
        let service = SERVICE.get_or_init(|| {
            let service = SecretService::connect()
                .inspect_err(|error| tracing::debug!(%error, "no Secret Service answers"))
                .ok();
            let backend = if service.is_some() {
                "secret-service"
            } else {
                "file"
            };
            tracing::info!(backend, "where the session of the player is kept");
            service
        });
        Self {
            keyring: service.as_ref().map(|it| it as &dyn Keyring),
            folder: config_folder(
                std::env::var_os("XDG_CONFIG_HOME"),
                std::env::var_os("HOME"),
            ),
        }
    }
}

impl Store<'_> {
    /// The file comes first: it is there only if the last run that kept something could not give
    /// it to the keyring. What the keyring still has is then older, and the services end a session
    /// whose used up token is shown again.
    fn read(&self, name: &str) -> io::Result<Option<Credential>> {
        let file = self.file(name);
        let filed = file.as_deref().map_or(Ok(None), read_file);
        let Some(keyring) = self.keyring else {
            return filed;
        };
        match filed {
            Ok(Some((user, secret))) => {
                // The keyring is the better place. If it does not take it, the file stays.
                if keyring.write(name, &user, &secret).is_ok() {
                    self.forget_file(name)?;
                }
                Ok(Some((user, secret)))
            }
            filed => match keyring.read(name) {
                Ok(Some(found)) => Ok(Some(found)),
                // A file that is refused is worth telling, although the keyring has nothing.
                other => filed.and(other),
            },
        }
    }

    fn write(&self, name: &str, user: &str, secret: &str) -> io::Result<()> {
        if let Some(keyring) = self.keyring {
            match keyring.write(name, user, secret) {
                // A file that stays would be taken for the newer one.
                Ok(()) => return self.forget_file(name),
                Err(error) => {
                    static SAID: Once = Once::new();
                    SAID.call_once(|| {
                        tracing::warn!(%error, backend = "file", "the Secret Service does not take the session");
                    });
                }
            }
        }
        let written = self
            .file(name)
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "there is no home folder"))
            .and_then(|file| write_file(&file, &encode(user, secret)));
        written.inspect_err(|error| {
            static SAID: Once = Once::new();
            SAID.call_once(|| {
                tracing::warn!(%error, backend = "memory", "the session is not kept");
            });
        })
    }

    fn delete(&self, name: &str) -> io::Result<()> {
        let file = self.forget_file(name);
        let keyring = self.keyring.map_or(Ok(()), |it| it.delete(name));
        file.and(keyring)
    }

    /// One file for each name, so that other services have another one.
    fn file(&self, name: &str) -> Option<PathBuf> {
        let mut file = String::from("session-");
        for byte in &Sha256::digest(name.as_bytes())[..8] {
            let _ = write!(file, "{byte:02x}");
        }
        self.folder.as_ref().map(|it| it.join(file))
    }

    fn forget_file(&self, name: &str) -> io::Result<()> {
        let Some(file) = self.file(name) else {
            return Ok(());
        };
        remove_if_there(&file)?;
        // Only goes when it is empty: nothing is left of us after the last sign-out.
        if let Some(folder) = &self.folder {
            let _ = fs::remove_dir(folder);
        }
        Ok(())
    }
}

/// One of the base folders of XDG: what its variable says, or `fallback` in the home folder. A
/// relative path counts as not set.
fn base_folder(xdg: Option<OsString>, home: Option<OsString>, fallback: &str) -> Option<PathBuf> {
    let absolute = |it: OsString| Some(PathBuf::from(it)).filter(|it| it.is_absolute());
    let set = xdg.and_then(absolute);
    set.or_else(|| home.and_then(absolute).map(|it| it.join(fallback)))
}

/// `$XDG_CONFIG_HOME/sixm`, or `~/.config/sixm`.
fn config_folder(xdg: Option<OsString>, home: Option<OsString>) -> Option<PathBuf> {
    base_folder(xdg, home, ".config").map(|it| it.join("sixm"))
}

fn encode(user: &str, secret: &str) -> Zeroizing<String> {
    Zeroizing::new(format!("{user}\n{secret}"))
}

/// None for what `encode` does not write.
fn decode(text: &str) -> Option<Credential> {
    let (user, secret) = text.split_once('\n')?;
    Some((user.to_owned(), Zeroizing::new(secret.to_owned())))
}

/// Reads a file only if nobody but its owner can.
fn read_file(file: &Path) -> io::Result<Option<Credential>> {
    let found = match fs::symlink_metadata(file) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        found => found?,
    };
    if !found.is_file() || found.mode() & 0o077 != 0 {
        let why = format!(
            "{} is open to others or no plain file, so it is not read",
            file.display()
        );
        return Err(io::Error::new(io::ErrorKind::PermissionDenied, why));
    }
    let text = Zeroizing::new(fs::read_to_string(file)?);
    Ok(decode(&text))
}

/// Writes a new file with mode 0600 in a folder that others cannot enter, and puts it in the place
/// of the old one in one step. Permissions are only ever narrowed.
fn write_file(file: &Path, text: &str) -> io::Result<()> {
    if let Some(folder) = file.parent() {
        DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(folder)?;
        let mode = fs::metadata(folder)?.mode();
        if mode & 0o077 != 0 {
            fs::set_permissions(folder, Permissions::from_mode(mode & 0o700))?;
        }
    }
    let staged = file.with_extension("new");
    remove_if_there(&staged)?;
    let mut out = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&staged)?;
    out.write_all(text.as_bytes())
        .and_then(|()| out.sync_all())
        .and_then(|()| fs::rename(&staged, file))
        .inspect_err(|_| {
            let _ = fs::remove_file(&staged);
        })
}

fn remove_if_there(file: &Path) -> io::Result<()> {
    match fs::remove_file(file) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
        _ => Ok(()),
    }
}

const BUS_NAME: &str = "org.freedesktop.secrets";
const SERVICE: &str = "org.freedesktop.Secret.Service";
const SERVICE_PATH: &str = "/org/freedesktop/secrets";
const COLLECTION: &str = "org.freedesktop.Secret.Collection";
const ITEM: &str = "org.freedesktop.Secret.Item";
/// The path that stands for none.
const NOTHING: &str = "/";

/// `org.freedesktop.secrets` on the session bus: GNOME Keyring, `KWallet`, `KeePassXC`.
///
/// The session is `plain`: the secret is not encrypted on the bus, which only programs of this user
/// are on, and those can ask the service for it anyway.
///
/// shortcut: a locked keyring is not asked to unlock, so it counts as one that does not take the
/// session; call its prompt when players with a locked keyring want it there.
struct SecretService {
    connection: Connection,
    session: OwnedObjectPath,
}

/// A secret as it crosses the bus: session, parameters, value, content type.
type Sent<'a> = (ObjectPath<'a>, &'a [u8], &'a [u8], &'a str);
type Received = (OwnedObjectPath, Vec<u8>, Vec<u8>, String);

impl SecretService {
    fn connect() -> io::Result<Self> {
        // A service that does not answer must not hold the launcher up for ever.
        let connection = Builder::session()
            .and_then(|it| it.method_timeout(Duration::from_secs(10)).build())
            .map_err(failed)?;
        let mut service = Self {
            connection,
            session: OwnedObjectPath::default(),
        };
        let plain = ("plain", Value::from(""));
        let (_, session): (OwnedValue, OwnedObjectPath) =
            service.call(SERVICE_PATH, SERVICE, "OpenSession", &plain)?;
        service.session = session;
        Ok(service)
    }

    fn call<B, R>(&self, path: &str, interface: &str, method: &str, body: &B) -> io::Result<R>
    where
        B: Serialize + DynamicType,
        R: DeserializeOwned + Type,
    {
        let reply = self
            .connection
            .call_method(Some(BUS_NAME), path, Some(interface), method, body)
            .map_err(failed)?;
        reply.body().deserialize().map_err(failed)
    }

    /// The items with this name: those that can be read, and those that are locked.
    fn search(&self, name: &str) -> io::Result<(Vec<OwnedObjectPath>, Vec<OwnedObjectPath>)> {
        self.call(SERVICE_PATH, SERVICE, "SearchItems", &(attributes(name),))
    }
}

/// What an item is found by: a fixed service and account pair, and the program it is of.
fn attributes(name: &str) -> HashMap<&str, &str> {
    HashMap::from([
        ("application", "sixm-launcher"),
        ("service", name),
        ("account", "refresh-token"),
    ])
}

/// The error of the bus. Ours never carry what was sent.
fn failed(error: zbus::Error) -> io::Error {
    io::Error::other(format!("Secret Service: {error}"))
}

/// What a service answers with instead of doing something, when it wants to ask the user first.
fn done(prompt: &OwnedObjectPath) -> io::Result<()> {
    if prompt.as_str() == NOTHING {
        return Ok(());
    }
    Err(io::Error::other(
        "Secret Service: the keyring is locked or asks the user first",
    ))
}

impl Keyring for SecretService {
    fn read(&self, name: &str) -> io::Result<Option<Credential>> {
        let (open, locked) = self.search(name)?;
        let Some(item) = open.first() else {
            if locked.is_empty() {
                return Ok(None);
            }
            return Err(io::Error::other("Secret Service: the keyring is locked"));
        };
        let session = (&*self.session,);
        let (_, _, value, _): Received = self.call(item.as_str(), ITEM, "GetSecret", &session)?;
        let value = Zeroizing::new(value);
        Ok(str::from_utf8(&value).ok().and_then(decode))
    }

    fn write(&self, name: &str, user: &str, secret: &str) -> io::Result<()> {
        let collection: OwnedObjectPath =
            self.call(SERVICE_PATH, SERVICE, "ReadAlias", &("default",))?;
        if collection.as_str() == NOTHING {
            return Err(io::Error::other("Secret Service: there is no keyring"));
        }
        let properties = HashMap::from([
            (
                "org.freedesktop.Secret.Item.Label",
                Value::from("SixM sign-in"),
            ),
            (
                "org.freedesktop.Secret.Item.Attributes",
                Value::from(attributes(name)),
            ),
        ]);
        let value = encode(user, secret);
        let secret: Sent<'_> = (
            self.session.as_ref(),
            &[],
            value.as_bytes(),
            "text/plain; charset=utf8",
        );
        // True: the item with these attributes is replaced.
        let body = (properties, secret, true);
        let (_, prompt): (OwnedObjectPath, OwnedObjectPath) =
            self.call(collection.as_str(), COLLECTION, "CreateItem", &body)?;
        done(&prompt)
    }

    fn delete(&self, name: &str) -> io::Result<()> {
        let (open, locked) = self.search(name)?;
        for item in open.iter().chain(&locked) {
            done(&self.call(item.as_str(), ITEM, "Delete", &())?)?;
        }
        Ok(())
    }
}

/// A process of this program, by the first word of its command line; Wine puts the Windows path of a
/// program there. A second word in `exe_name` has to be its first argument. Every one of that name
/// counts, wherever its folder is.
pub(crate) fn running(exe_name: &str, _root: &Path) -> io::Result<Option<u32>> {
    for entry in fs::read_dir("/proc")? {
        let entry = entry?;
        let Some(pid) = entry.file_name().to_str().and_then(|it| it.parse().ok()) else {
            continue;
        };
        // One that ends while it is read, or belongs to somebody else, is not the layer.
        let Ok(line) = fs::read(entry.path().join("cmdline")) else {
            continue;
        };
        if is_command(&line, exe_name) {
            return Ok(Some(pid));
        }
    }
    Ok(None)
}

/// Whether `line`, a command line with zeros between its words, is of `exe_name`.
fn is_command(line: &[u8], exe_name: &str) -> bool {
    let mut words = line.split(|it| *it == 0);
    let program = words.next().unwrap_or_default();
    let name = program
        .rsplit(|it| matches!(it, b'/' | b'\\'))
        .next()
        .unwrap_or_default();
    let (wanted, argument) = match exe_name.split_once(' ') {
        Some((wanted, argument)) => (wanted, Some(argument.as_bytes())),
        None => (exe_name, None),
    };
    name.eq_ignore_ascii_case(wanted.as_bytes())
        && argument.is_none_or(|it| words.next() == Some(it))
}

/// How often to look whether what was started has ended. It gets about three seconds by itself, so
/// that a script can put back what it changed.
const LOOKS: u32 = 60;

/// Ends `child` and every process that came of it. A script starts Proton, and Wine has processes
/// that cut loose from their parents, so they are told by the variable that all of them inherit.
pub(crate) fn end(child: &mut Child) -> io::Result<()> {
    let mark = format!("{STARTED_VARIABLE}={}", std::process::id());
    signal("TERM", &marked(&mark)?)?;
    for _ in 0..LOOKS {
        if marked(&mark)?.is_empty() {
            break;
        }
        thread::sleep(Duration::from_millis(50));
    }
    signal("KILL", &marked(&mark)?)?;
    // One that has only just started does not show the variable yet.
    child.kill().and_then(|()| child.wait()).map(drop)
}

/// The processes of this user that have `mark` in their environment. One that has ended has none.
fn marked(mark: &str) -> io::Result<Vec<String>> {
    let mut found = Vec::new();
    for entry in fs::read_dir("/proc")? {
        let entry = entry?;
        let pid = entry.file_name().to_string_lossy().into_owned();
        let has_mark = |it: Vec<u8>| it.split(|it| *it == 0).any(|it| it == mark.as_bytes());
        if pid.parse::<u32>().is_ok() && fs::read(entry.path().join("environ")).is_ok_and(has_mark)
        {
            found.push(pid);
        }
    }
    Ok(found)
}

/// The shell sends it, which every distribution has. One that ended meanwhile is no error.
fn signal(name: &str, pids: &[String]) -> io::Result<()> {
    if !pids.is_empty() {
        let kill = r#"kill -s "$0" "$@" 2>/dev/null"#;
        Command::new("sh")
            .args(["-c", kill, name])
            .args(pids)
            .status()?;
    }
    Ok(())
}

#[cfg(test)]
mod tests;
