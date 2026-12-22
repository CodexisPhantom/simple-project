//! The cache from one join to the next.

use sixm_resources::hex_encode;

use crate::harness::{Player, Server, names};

const FILES: &str = "files = [\"a.txt\"]\n";

#[tokio::test]
async fn the_package_not_used_for_longest_goes_and_never_one_in_use() {
    let one = "x".repeat(1000);
    let servers = ["old", "new", "now"].map(|name| {
        let mut server = Server::new(name);
        server.install(name, FILES, &[("a.txt", &one)]);
        server
    });
    let digest = |server: &Server| server.packages[0].package.digest;
    let mut player = Player::new("evict");
    let sizes = servers
        .each_ref()
        .map(|it| it.offer().adverts().next().expect("one").size());
    player.config.max_cache_bytes = sizes[0] + sizes[1];
    let wait = || std::thread::sleep(std::time::Duration::from_millis(5));
    player.join(&servers[0].offer()).await;
    wait();
    player.join(&servers[1].offer()).await;
    assert_eq!(player.cached().len(), 2);
    wait();
    // Used again, so the other one is the oldest now.
    player.join(&servers[0].offer()).await;
    wait();
    player.join(&servers[2].offer()).await;
    let cached = player.cached();
    assert_eq!(cached.len(), 2);
    assert!(!cached.contains(&digest(&servers[1])));
    let folder = player
        .config
        .cache_root
        .join(hex_encode(&digest(&servers[1])));
    assert!(!folder.exists());

    // A server that needs more than there is room for gets it, for as long as the player is on it.
    let mut large = Server::new("large");
    for name in ["one", "two", "six"] {
        large.install(name, FILES, &[("a.txt", &one)]);
    }
    let joined = player.join(&large.offer()).await;
    assert_eq!(names(&joined.ready), ["one", "six", "two"]);
    for ready in &joined.ready {
        assert!(ready.package.read("a.txt").expect("there").is_ok());
    }
    assert_eq!(player.cached().len(), 2, "the next start makes room");
}

#[tokio::test]
async fn a_cached_file_that_was_changed_is_fetched_once_more() {
    let mut server = Server::new("tampered");
    server.install("phone", FILES, &[("a.txt", "0123456789")]);
    let player = Player::new("tampered");
    let first = player.join(&server.offer()).await;
    let path = first.ready[0].package.root.path().join("a.txt");
    std::fs::write(&path, "0123456780").expect("written");
    // The package that was loaded does not give it out either.
    assert!(
        first.ready[0]
            .package
            .read("a.txt")
            .expect("there")
            .is_err()
    );

    let second = player.join(&server.offer()).await;
    assert_eq!(second.wanted(), 2);
    assert_eq!(names(&second.ready), ["phone"]);
    assert_eq!(std::fs::read(path).expect("there"), b"0123456789");
    assert_eq!(player.join(&server.offer()).await.wanted(), 0);
}

#[tokio::test]
async fn a_cache_without_its_index_starts_over() {
    let mut server = Server::new("index");
    server.install("phone", FILES, &[("a.txt", "a")]);
    let player = Player::new("index");
    player.join(&server.offer()).await;
    let index = player.folder.path().join("cache/index.toml");
    let text = std::fs::read_to_string(&index).expect("an index");
    assert!(text.contains("name = \"phone\""), "{text}");
    std::fs::write(&index, "not a table").expect("written");
    assert_eq!(player.cached(), [[0; 32]; 0]);
    assert_eq!(player.join(&server.offer()).await.wanted(), 2);
    assert_eq!(player.cached().len(), 1);
}
