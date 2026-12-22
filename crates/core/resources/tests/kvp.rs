//! What resources keep across restarts: the caps, one folder each, and a server that dies.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use sixm_resources::kvp::{MAX_KEY_BYTES, MAX_VALUE_BYTES};
use sixm_resources::{KvpError, KvpLimits, KvpStore, ResourceName};
use sixm_telemetry::VirtualClock;

/// A folder of its own, removed at the end, and a clock that stands still.
struct Disk {
    root: PathBuf,
    clock: Arc<VirtualClock>,
}

impl Disk {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let number = NEXT.fetch_add(1, Ordering::Relaxed);
        let folder = format!("sixm-kvp-{}-{number}", std::process::id());
        Self {
            root: std::env::temp_dir().join(folder).join("kvp"),
            clock: Arc::new(VirtualClock::new(0, 0)),
        }
    }

    fn open(&self, limits: KvpLimits) -> KvpStore {
        KvpStore::open(&self.root, limits, self.clock.clone()).expect("a store")
    }

    /// The files of a resource.
    fn files(&self, resource: &str) -> Vec<PathBuf> {
        let entries = std::fs::read_dir(self.root.join(resource)).expect("its folder");
        entries
            .map(|entry| entry.expect("an entry").path())
            .collect()
    }
}

impl Drop for Disk {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(self.root.parent().expect("its folder"));
    }
}

fn name(name: &str) -> ResourceName {
    ResourceName::parse(name).expect("a name")
}

/// Limits that a test about something else does not meet.
fn roomy() -> KvpLimits {
    KvpLimits {
        writes_per_s: u32::MAX,
        ..KvpLimits::default()
    }
}

fn value(store: &mut KvpStore, resource: &str, key: &str) -> Option<String> {
    store.get(&name(resource), key).expect("readable")
}

#[test]
fn values_outlive_the_server_and_belong_to_one_resource() {
    let disk = Disk::new();
    let mut store = disk.open(roomy());
    assert_eq!(value(&mut store, "bank", "owner"), None);
    assert!(!disk.root.exists(), "reading makes no folder");
    let (bank, shop) = (name("bank"), name("shop"));
    store.set(&bank, "owner", "ann").expect("room");
    store.set(&bank, "owner", "bob").expect("room");
    store.set(&bank, "", "").expect("room");
    store.set(&shop, "till", "42").expect("room");
    store.delete(&shop, "till").expect("deleted");
    store.delete(&shop, "till").expect("nothing to delete");
    store.flush();

    for mut store in [store, disk.open(roomy())] {
        assert_eq!(value(&mut store, "bank", "owner").as_deref(), Some("bob"));
        assert_eq!(value(&mut store, "bank", "").as_deref(), Some(""));
        assert_eq!(value(&mut store, "shop", "owner"), None, "not its own");
        assert_eq!(value(&mut store, "shop", "till"), None);
    }

    let mut store = disk.open(roomy());
    assert!(store.clear(&bank).expect("cleared"));
    assert!(!store.clear(&bank).expect("nothing there"));
    assert_eq!(value(&mut store, "bank", "owner"), None);
    assert!(!disk.root.join("bank").exists());
}

#[test]
fn no_key_names_a_path() {
    let disk = Disk::new();
    let mut store = disk.open(roomy());
    let keys = ["../shop/till", "/etc/passwd", "..", "a\\b", "c:nul", "é\0"];
    for key in keys {
        store
            .set(&name("bank"), key, key)
            .expect("a key like others");
    }
    store.flush();
    let mut again = disk.open(roomy());
    for key in keys {
        assert_eq!(value(&mut again, "bank", key).as_deref(), Some(key));
    }
    let files = disk.files("bank");
    assert_eq!(files.len(), keys.len());
    let is_hash = |file: &PathBuf| file.file_name().is_some_and(|name| name.len() == 64);
    assert!(files.iter().all(is_hash), "{files:?}");
    let folders = std::fs::read_dir(&disk.root).expect("the root");
    assert_eq!(folders.count(), 1);
}

#[test]
fn each_cap_is_named() {
    let disk = Disk::new();
    let bank = name("bank");
    let limits = KvpLimits {
        keys: 2,
        resource_bytes: 100,
        server_bytes: 150,
        writes_per_s: u32::MAX,
    };
    let mut store = disk.open(limits);
    let text = |bytes: usize| "x".repeat(bytes);

    let error = store.set(&bank, &text(MAX_KEY_BYTES + 1), "").unwrap_err();
    assert_eq!(error.to_string(), "a key has at most 128 bytes, not 129");
    assert!(store.get(&bank, &text(MAX_KEY_BYTES + 1)).is_err());
    let error = store.set(&bank, "a", &text(MAX_VALUE_BYTES + 1));
    let error = error.unwrap_err().to_string();
    assert_eq!(error, "a value has at most 65536 bytes, not 65537");

    // The key counts too, and a value that is replaced does not count any more.
    store.set(&bank, "a", &text(99)).expect("as much as fits");
    store.set(&bank, "a", &text(99)).expect("in its place");
    let error = store.set(&bank, "a", &text(100)).unwrap_err();
    assert!(matches!(error, KvpError::ResourceFull(100)), "{error}");
    store.set(&bank, "a", "").expect("less");
    store.set(&bank, "b", "").expect("a second one");
    let error = store.set(&bank, "c", "").unwrap_err();
    assert!(matches!(error, KvpError::TooManyKeys(2)), "{error}");
    store
        .set(&bank, "b", &text(98))
        .expect("a hundred together");
    store.flush();

    // What a store finds on the disk counts like what it wrote.
    let mut store = disk.open(limits);
    let shop = name("shop");
    store.set(&shop, "a", &text(50)).unwrap_err();
    store.set(&shop, "a", &text(49)).expect("the rest");
    let error = store.set(&shop, "b", "").unwrap_err();
    assert!(matches!(error, KvpError::ServerFull(150)), "{error}");
    store.delete(&bank, "b").expect("deleted");
    store.set(&shop, "b", "").expect("room again");
    assert_eq!(value(&mut store, "bank", "a").as_deref(), Some(""));
}

#[test]
fn the_largest_value_fits() {
    let disk = Disk::new();
    let bank = name("bank");
    let (key, text) = ("k".repeat(MAX_KEY_BYTES), "v".repeat(MAX_VALUE_BYTES));
    disk.open(roomy()).set(&bank, &key, &text).expect("room");
    assert_eq!(value(&mut disk.open(roomy()), "bank", &key), Some(text));
}

#[test]
fn a_loop_that_writes_is_stopped_until_the_next_second() {
    let disk = Disk::new();
    let (bank, shop) = (name("bank"), name("shop"));
    let mut store = disk.open(KvpLimits::default());
    for write in 0..30 {
        store.set(&bank, "a", &write.to_string()).expect("in time");
        store.delete(&bank, "b").expect("in time");
    }
    let error = store.set(&bank, "a", "61").unwrap_err();
    assert_eq!(
        error.to_string(),
        "a resource writes at most 60 times per second"
    );
    assert_eq!(value(&mut store, "bank", "a").as_deref(), Some("29"));
    store.set(&shop, "a", "").expect("another one may");
    disk.clock.advance(1_000_000);
    store.set(&bank, "a", "62").expect("a new second");
}

#[test]
fn a_write_that_a_dying_server_did_not_finish_never_happened() {
    let disk = Disk::new();
    let bank = name("bank");
    disk.open(roomy()).set(&bank, "a", "old").expect("room");
    let [file] = &disk.files("bank")[..] else {
        panic!("one key");
    };
    let half = std::fs::read(file).expect("a file")[..36].to_vec();
    let unfinished = file.with_extension("tmp");
    std::fs::write(&unfinished, &half).expect("half a file");
    let mut store = disk.open(roomy());
    assert_eq!(value(&mut store, "bank", "a").as_deref(), Some("old"));
    assert!(!unfinished.exists());

    // A power cut, which may tear the file itself.
    std::fs::write(file, &half).expect("half a file");
    let mut store = disk.open(roomy());
    let error = store.get(&bank, "a").unwrap_err();
    assert!(matches!(error, KvpError::Damaged(_)), "{error}");
    store.set(&bank, "a", "new").expect("room");
    store.flush();
    let mut store = disk.open(roomy());
    assert_eq!(value(&mut store, "bank", "a").as_deref(), Some("new"));
}

#[test]
fn what_the_disk_refuses_is_told_with_the_next_write() {
    let disk = Disk::new();
    let (bank, shop) = (name("bank"), name("shop"));
    let mut store = disk.open(roomy());
    // A file where the folder of the resource should be.
    std::fs::create_dir_all(&disk.root).expect("the root");
    std::fs::write(disk.root.join("bank"), "").expect("a file");
    store
        .set(&bank, "a", "1")
        .expect("the disk has not said a word");
    store.set(&shop, "a", "1").expect("room");
    store.flush();

    store
        .set(&shop, "a", "2")
        .expect("it is not about the shop");
    let error = store.set(&bank, "a", "2").unwrap_err();
    assert!(matches!(error, KvpError::Lost(_)), "{error}");
    std::fs::remove_file(disk.root.join("bank")).expect("removed");
    store.set(&bank, "a", "2").expect("it is told once");
    drop(store);
    let mut store = disk.open(roomy());
    assert_eq!(value(&mut store, "bank", "a").as_deref(), Some("2"));
}
