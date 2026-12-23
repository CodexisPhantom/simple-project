//! Streams that end early, and what is left of them.

use std::time::Duration;

use sixm_net::ConnectionLike;
use sixm_proto::{ControlMessage, ResourceFileHeader, ResourceWant};
use sixm_resources::{Advert, Fetched, Reason};
use sixm_security::admission::AdmissionMode;

use crate::harness::{Joining, Link, Player, Server, names};

/// Three frames and a bit.
const LENGTH: usize = 3 * 4096 + 100;

fn contents() -> String {
    (0..LENGTH)
        .map(|it| char::from(b'a' + (it % 23) as u8))
        .collect()
}

fn server(name: &str) -> Server {
    let mut server = Server::new(name);
    server.install("phone", "files = [\"a.txt\"]\n", &[("a.txt", &contents())]);
    server
}

/// Plays a server that sends `bytes` of a file, after a header that `change` may have changed, and
/// then ends the stream.
async fn send_part(
    link: &Link,
    advert: &Advert,
    (path, from): (&str, u64),
    bytes: &[u8],
    change: impl FnOnce(&mut ResourceFileHeader),
) {
    let entry = advert
        .files
        .iter()
        .find(|it| it.path == path)
        .expect("a file");
    let mut header = ResourceFileHeader {
        package_digest: advert.digest,
        path: path.to_owned(),
        size: entry.size,
        sha256: entry.sha256,
        offset: from,
    };
    change(&mut header);
    let mut stream = link.server.open_stream().await.expect("a stream");
    let header = header.frame().expect("a header");
    stream.write_frame(&header).await.expect("sent");
    for frame in bytes.chunks(4096) {
        // It may be refused already.
        if stream.write_frame(frame).await.is_err() {
            return;
        }
    }
    let _ = stream.finish().await;
}

/// The next want list.
async fn wants(session: &mut Joining) -> Vec<ResourceWant> {
    match session.hear().await {
        Fetched::Tell(ControlMessage::ResourceWantList { wants }) => wants,
        other => panic!("{other:?}"),
    }
}

#[tokio::test]
async fn a_cut_stream_goes_on_where_it_ended() {
    let server = server("cut");
    let offer = server.offer();
    let advert = offer.adverts().next().expect("one");
    let (player, link) = (Player::new("cut"), Link::new().await);
    let mut session = player.session(&link, AdmissionMode::Offline);
    session.offer(&offer).await;
    assert_eq!(wants(&mut session).await[0].files.len(), 2);
    send_part(
        &link,
        advert,
        ("a.txt", 0),
        &contents().as_bytes()[..5000],
        |_| {},
    )
    .await;
    let again = wants(&mut session).await;
    assert_eq!(
        (again[0].files[0].path.as_str(), again[0].files[0].have),
        ("a.txt", 5000)
    );
    // From here on the real server.
    assert_eq!(session.uploads.want(&again), 0);
    let manifest = &advert.files[1];
    let raw = &server.packages[0].package.manifest_raw;
    send_part(&link, advert, (manifest.path.as_str(), 0), raw, |_| {}).await;
    session.until(1).await;
    let joined = session.end().await;
    let read = joined.ready[0].package.read("a.txt").expect("there");
    assert_eq!(read.expect("read"), contents().as_bytes());
}

#[tokio::test]
async fn the_next_session_goes_on_too_unless_it_is_another_package() {
    let server = server("back");
    let offer = server.offer();
    let advert = offer.adverts().next().expect("one");
    let player = Player::new("back");
    {
        let link = Link::new().await;
        let mut session = player.session(&link, AdmissionMode::Offline);
        session.offer(&offer).await;
        wants(&mut session).await;
        let raw = &server.packages[0].package.manifest_raw;
        send_part(&link, advert, ("resource.toml", 0), raw, |_| {}).await;
        // Nobody says when one file is whole, and the connection must not end before it is.
        let staged = player.folder.path().join("cache/staging");
        let is_whole = || {
            let folders = std::fs::read_dir(&staged).into_iter().flatten().flatten();
            let mut manifests = folders.map(|it| it.path().join("package/resource.toml"));
            manifests.any(|manifest| manifest.exists())
        };
        let whole = async {
            while !is_whole() {
                tokio::time::sleep(Duration::from_millis(1)).await;
            }
        };
        let whole = tokio::time::timeout(Duration::from_secs(10), whole).await;
        whole.expect("the manifest arrives");
        send_part(
            &link,
            advert,
            ("a.txt", 0),
            &contents().as_bytes()[..8192],
            |_| {},
        )
        .await;
        // It asks for the rest, but the connection ends.
        wants(&mut session).await;
        link.server.close_with(0, "bye");
        session.end().await;
    }
    // The cache opens again, as after a restart of the game.
    let link = Link::new().await;
    let mut session = player.session(&link, AdmissionMode::Offline);
    session.offer(&offer).await;
    let wanted = wants(&mut session).await;
    assert_eq!(wanted[0].files.len(), 1, "the manifest is there");
    assert_eq!(wanted[0].files[0].have, 8192);
    session.end().await;

    // The same file name in another package starts from nothing.
    let mut other = Server::new("other");
    other.install(
        "phone",
        "files = [\"a.txt\"]\n",
        &[("a.txt", &contents().to_uppercase())],
    );
    let joined = player.join(&other.offer()).await;
    assert_eq!(joined.have(), [0, 0]);
    assert_eq!(names(&joined.ready), ["phone"]);
    let joined = player.join(&offer).await;
    assert_eq!(joined.have(), [8192]);
    assert_eq!(names(&joined.ready), ["phone"]);
    // Nothing is left of either on its way.
    let staged = player.folder.path().join("cache/staging");
    assert_eq!(std::fs::read_dir(staged).expect("there").count(), 0);
}

#[tokio::test]
async fn a_file_that_is_cut_twice_fails_its_package() {
    let server = server("twice");
    let offer = server.offer();
    let advert = offer.adverts().next().expect("one");
    let (player, link) = (Player::new("twice"), Link::new().await);
    let mut session = player.session(&link, AdmissionMode::Offline);
    session.offer(&offer).await;
    wants(&mut session).await;
    send_part(
        &link,
        advert,
        ("a.txt", 0),
        &contents().as_bytes()[..100],
        |_| {},
    )
    .await;
    wants(&mut session).await;
    send_part(&link, advert, ("a.txt", 100), b"", |_| {}).await;
    session.until(1).await;
    let joined = session.end().await;
    assert_eq!(joined.failed[0].reason, Reason::Truncated);
    assert_eq!(joined.failed[0].file.as_deref(), Some("a.txt"));
}

/// A server that goes silent does not keep anybody waiting.
#[tokio::test]
async fn silence_counts_as_a_cut() {
    let server = server("silent");
    let offer = server.offer();
    let mut player = Player::new("silent");
    player.config.transfer_stall = Duration::from_millis(200);
    let link = Link::new().await;
    let mut session = player.session(&link, AdmissionMode::Offline);
    session.offer(&offer).await;
    assert_eq!(wants(&mut session).await[0].files.len(), 2);
    assert_eq!(wants(&mut session).await[0].files.len(), 2, "once more");
    session.until(1).await;
    assert_eq!(session.end().await.failed[0].reason, Reason::Truncated);
}

#[tokio::test]
async fn a_stream_that_is_not_what_was_asked_for_writes_nothing() {
    let server = server("forged");
    let offer = server.offer();
    let advert = offer.adverts().next().expect("one");
    let (player, link) = (Player::new("forged"), Link::new().await);
    let mut session = player.session(&link, AdmissionMode::Offline);
    session.offer(&offer).await;
    let wanted = wants(&mut session).await;
    let changes: [fn(&mut ResourceFileHeader); 5] = [
        |it| it.path = "../../evil.txt".to_owned(),
        |it| it.path = "b.txt".to_owned(),
        |it| it.size += 1,
        |it| it.offset = 1,
        |it| it.package_digest = [0; 32],
    ];
    for change in changes {
        send_part(&link, advert, ("a.txt", 0), b"evil", change).await;
    }
    assert!(!player.folder.contains("evil"));
    // The right one still comes.
    assert_eq!(session.uploads.want(&wanted), 0);
    session.until(1).await;
    assert_eq!(names(&session.end().await.ready), ["phone"]);
}

#[tokio::test]
async fn more_bytes_than_announced_fail_the_package() {
    let server = server("long");
    let offer = server.offer();
    let advert = offer.adverts().next().expect("one");
    let (player, link) = (Player::new("long"), Link::new().await);
    let mut session = player.session(&link, AdmissionMode::Offline);
    session.offer(&offer).await;
    wants(&mut session).await;
    let long = contents().repeat(2);
    send_part(&link, advert, ("a.txt", 0), long.as_bytes(), |_| {}).await;
    session.until(1).await;
    let failed = &session.end().await.failed[0];
    assert!(
        failed.to_string().contains("more than it announced"),
        "{failed}"
    );
}
