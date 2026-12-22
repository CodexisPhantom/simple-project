//! Packages on their way from a server to a client, over loopback (scripting.md §4.6).

mod cache;
mod harness;
mod resume;
mod trust;

use sixm_proto::{CapKind, ControlMessage, ResourceWant, WantFile, frame_control};
use sixm_resources::{Config, Reason, Uploads};
use sixm_security::admission::AdmissionMode;

use harness::{Link, Player, Server, names};

const CLIENT: &str = "client_scripts = [\"client/main.lua\"]\n";
const SCRIPT: (&str, &str) = ("client/main.lua", "print('hello')");

#[tokio::test]
async fn a_client_fetches_what_it_lacks_and_nothing_the_second_time() {
    let mut server = Server::new("fetch");
    let large = "x".repeat(300_000);
    let more = format!("{CLIENT}ui_page = \"ui/index.html\"\nfiles = [\"data/empty.txt\"]\n");
    let files = [SCRIPT, ("ui/index.html", &large), ("data/empty.txt", "")];
    server.install("phone", &more, &files);
    server.install("maps", CLIENT, &[SCRIPT]);
    let player = Player::new("fetch");

    let first = player.join(&server.offer()).await;
    assert_eq!(first.failed, []);
    assert_eq!(names(&first.ready), ["maps", "phone"]);
    assert_eq!(first.wanted(), 3 + 2 + 1);
    let mut ready = first.ready.iter().map(|it| &it.package);
    let phone = ready.find(|it| it.manifest.name.as_str() == "phone");
    let phone = phone.expect("it is there");
    assert_eq!(phone.digest, server.packages[0].package.digest);
    assert!(
        phone
            .root
            .path()
            .starts_with(player.folder.path().canonicalize().unwrap())
    );
    for (path, contents) in files {
        let read = phone
            .read(path)
            .expect("it is in the package")
            .expect("read");
        assert_eq!(read, contents.as_bytes(), "{path}");
    }
    assert!(phone.read("client/other.lua").is_none());

    // The second join asks for nothing, so nothing is sent.
    let second = player.join(&server.offer()).await;
    assert_eq!(names(&second.ready), ["maps", "phone"]);
    assert_eq!(second.told, []);
    assert!(!player.has_error());
}

#[tokio::test]
async fn what_only_the_server_runs_never_leaves_it() {
    const SECRET: &str = "local password = 'swordfish'";
    let mut server = Server::new("secret");
    let more = format!("{CLIENT}server_scripts = [\"server/main.lua\"]\n");
    server.install("bank", &more, &[SCRIPT, ("server/main.lua", SECRET)]);
    server.install(
        "ledger",
        "server_scripts = [\"main.lua\"]\n",
        &[("main.lua", SECRET)],
    );
    let offer = server.offer();
    // One without a client side is not even spoken of.
    let adverts: Vec<_> = offer.adverts().collect();
    assert_eq!(adverts.len(), 1);
    assert_eq!(adverts[0].withheld.len(), 1);
    let mut frame = [0; 4096];
    for page in adverts[0].pages().expect("pages") {
        let len = frame_control(&page, &mut frame).expect("a frame");
        for part in ["server", "swordfish"] {
            let part = part.as_bytes();
            assert!(!frame[..len].windows(part.len()).any(|it| it == part));
        }
    }

    // Asking for it does not help.
    let link = Link::new().await;
    let mut uploads = Uploads::new(&link.server, Config::default().transfer_stall);
    let digest = adverts[0].digest;
    let want = |path: &str, have| ResourceWant {
        package_digest: digest,
        files: vec![WantFile {
            path: path.to_owned(),
            have,
        }],
    };
    assert_eq!(
        uploads.want(&[want("client/main.lua", 0)]),
        1,
        "before it is offered"
    );
    uploads.offer(&offer);
    for path in ["server/main.lua", "../server.cfg", "/etc/passwd", ""] {
        assert_eq!(uploads.want(&[want(path, 0)]), 1, "{path}");
    }
    assert_eq!(
        uploads.want(&[want("client/main.lua", 15)]),
        1,
        "past its end"
    );
    let twice = [want("client/main.lua", 0), want("client/main.lua", 3)];
    assert_eq!(uploads.want(&twice), 0);
    assert_eq!(uploads.want(&twice[..1]), 1, "a third time");

    let player = Player::new("secret");
    let joined = player.join(&offer).await;
    assert_eq!(names(&joined.ready), ["bank"]);
    assert!(joined.ready[0].package.read("server/main.lua").is_none());
    assert!(!player.folder.contains("swordfish"));
}

/// The caps are the client's own. A server that ignores them gets no byte across.
#[tokio::test]
async fn nothing_moves_of_a_package_over_a_cap() {
    let mut server = Server::new("caps");
    let files = [("a.txt", "0123456789"), ("b.txt", "0123456789")];
    server.install("large", "files = [\"a.txt\", \"b.txt\"]\n", &files);
    let offer = server.offer();
    let size = offer.adverts().next().expect("one").size();
    let mut player = Player::new("caps");
    let default = player.config.clone();
    let caps = [
        (
            CapKind::File,
            Config {
                max_file_bytes: 9,
                ..default.clone()
            },
        ),
        (
            CapKind::PackageFiles,
            Config {
                max_package_files: 1,
                ..default.clone()
            },
        ),
        (
            CapKind::PackageBytes,
            Config {
                max_package_bytes: size - 1,
                ..default.clone()
            },
        ),
        (
            CapKind::ServerTotal,
            Config {
                max_server_bytes: size - 1,
                ..default.clone()
            },
        ),
    ];
    for (cap, config) in caps {
        player.config = config;
        let joined = player.join(&offer).await;
        assert_eq!(names(&joined.ready), [""; 0]);
        assert_eq!(joined.failed.len(), 1);
        assert_eq!(joined.failed[0].reason, Reason::OverCap(cap));
        assert_eq!(joined.wanted(), 0, "{cap:?}");
        let ControlMessage::ResourceTransferFailed { reason, .. } = &joined.told[0] else {
            panic!("{:?}", joined.told);
        };
        assert_eq!(*reason, sixm_proto::TransferFailReason::OverCap(cap));
        assert!(
            player.error().contains("\"code\":\"over-cap\""),
            "{}",
            player.error()
        );
    }
    player.config = Config {
        max_server_bytes: size,
        ..default
    };
    assert_eq!(names(&player.join(&offer).await.ready), ["large"]);
}

#[tokio::test]
async fn the_last_ones_over_the_total_of_a_server_are_left_out() {
    let mut server = Server::new("total");
    let one = "x".repeat(1000);
    for name in ["first", "second", "third"] {
        server.install(name, "files = [\"a.txt\"]\n", &[("a.txt", &one)]);
    }
    let sizes: Vec<_> = server.offer().adverts().map(|it| it.size()).collect();
    let config = Config {
        max_server_bytes: sizes[0] + sizes[1],
        ..Config::default()
    };
    let mut player = Player::new("total");
    player.config.max_server_bytes = config.max_server_bytes;
    let joined = player.join(&server.offer()).await;
    assert_eq!(names(&joined.ready), ["first", "second"]);
    assert_eq!(joined.failed[0].resource, "third");

    // A server with the same cap says so itself, and what needs the third one goes with it.
    server.install(
        "fourth",
        "dependencies = [\"third@*\"]\nfiles = [\"a.txt\"]\n",
        &[("a.txt", "")],
    );
    let (offer, refused) = server.offer_with(None, &config);
    assert_eq!(offer.adverts().count(), 2);
    let refused: Vec<_> = refused.iter().map(ToString::to_string).collect();
    assert!(
        refused[0].contains("`third`: the packages of this server"),
        "{refused:?}"
    );
    assert!(
        refused[1].contains("`fourth`: it needs `third`"),
        "{refused:?}"
    );
}

#[tokio::test]
async fn a_changed_file_costs_its_resource_and_those_that_need_it() {
    let mut server = Server::new("changed");
    server.install("core", CLIENT, &[SCRIPT]);
    server.install(
        "phone",
        &format!("{CLIENT}dependencies = [\"core@*\"]\n"),
        &[SCRIPT],
    );
    server.install(
        "sms",
        &format!("{CLIENT}dependencies = [\"phone@*\"]\n"),
        &[SCRIPT],
    );
    server.install("maps", CLIENT, &[SCRIPT]);
    let offer = server.offer();
    // The same length, so only the hash can tell.
    server
        .folder
        .write("core/client/main.lua", "print('jello')");
    let player = Player::new("changed");
    let joined = player.join(&offer).await;
    assert_eq!(names(&joined.ready), ["maps"]);
    let failed: Vec<_> = joined
        .failed
        .iter()
        .map(|it| it.resource.as_str())
        .collect();
    assert_eq!(failed, ["core", "phone", "sms"]);
    let core = &joined.failed[0];
    assert_eq!(core.file.as_deref(), Some("client/main.lua"));
    let Reason::HashMismatch { expected, actual } = core.reason else {
        panic!("{core}");
    };
    assert_eq!(expected, sixm_resources::sha256(SCRIPT.1.as_bytes()));
    assert_eq!(actual, sixm_resources::sha256(b"print('jello')"));
    assert_eq!(
        joined.failed[1].reason,
        Reason::Dependency("core".to_owned())
    );
    assert_eq!(
        joined.failed[2].reason,
        Reason::Dependency("phone".to_owned())
    );

    // Nothing of it is left, and it is not tried again. The server knows it once.
    let digest = server.packages[0].package.digest;
    assert!(!player.cached().contains(&digest));
    assert!(!player.folder.contains("jello"));
    let told: Vec<_> = joined.failures().collect();
    assert_eq!(told.len(), 1);
    let mut uploads = Uploads::new(&Link::new().await.server, player.config.transfer_stall);
    uploads.offer(&offer);
    let (digest, file, reason) = told[0];
    let text = uploads.failed(digest, file, reason).expect("news");
    assert!(text.starts_with("core 1.0.0 (sha256:"), "{text}");
    assert!(
        text.contains("client/main.lua: it is not the file that was advertised"),
        "{text}"
    );
    assert_eq!(uploads.failed(digest, file, reason), None);
    assert_eq!(uploads.failed(&[1; 32], file, reason), None);
}

/// The manifest is part of what is checked, so a server cannot leave a file out or add one.
#[tokio::test]
async fn an_advertisement_that_is_not_the_package_gets_nothing() {
    let mut server = Server::new("forged");
    let more = format!("{CLIENT}server_scripts = [\"server.lua\"]\n");
    server.install("bank", &more, &[SCRIPT, ("server.lua", "-- server")]);
    let offer = server.offer();
    let honest = offer.adverts().next().expect("one");
    let player = Player::new("forged");
    // The client learns of its script only from a withheld hash.
    let mut hidden = honest.clone();
    let script = hidden.files.remove(0);
    assert_eq!(script.path, "client/main.lua");
    hidden
        .withheld
        .push(sixm_resources::leaf(&script).expect("a leaf"));
    // Another file under the same digest.
    let mut other = honest.clone();
    other.files[0].sha256[0] ^= 1;
    let mut twice = honest.clone();
    twice.files.push(script);
    let mut generous = honest.clone();
    let grant = sixm_security::Grant::Capability(sixm_security::Capability::GameNative);
    generous.capabilities = [grant].into_iter().collect();

    let link = Link::new().await;
    for (advert, why) in [
        (hidden, "not those that were advertised"),
        (other, "not those of its digest"),
        (twice, "differs only in upper and lower case"),
        (generous, "grants what it does not declare: game.native"),
    ] {
        let joined = player.hear(&link, &advert, &offer).await;
        assert_eq!(names(&joined.ready), [""; 0]);
        let text = joined.failed[0].to_string();
        assert!(text.contains(why), "{text}");
    }
    assert_eq!(names(&player.join(&offer).await.ready), ["bank"]);
}

#[tokio::test]
async fn another_version_during_the_session_is_fetched_too() {
    let mut server = Server::new("version");
    server.install("phone", CLIENT, &[SCRIPT]);
    let player = Player::new("version");
    let link = Link::new().await;
    let mut session = player.session(&link, AdmissionMode::Offline);
    session.offer(&server.offer()).await;
    session.until(1).await;
    server.packages.clear();
    server.install("phone", CLIENT, &[("client/main.lua", "print('hi')")]);
    session.offer(&server.offer()).await;
    // Said twice, it is heard once.
    session.offer(&server.offer()).await;
    session.until(2).await;
    let joined = session.end().await;
    assert_eq!(names(&joined.ready), ["phone", "phone"]);
    let script = joined.ready[1].package.read("client/main.lua");
    assert_eq!(script.expect("there").expect("read"), b"print('hi')");
    // Only the script and the manifest of the first are not needed again.
    assert_eq!(player.cached().len(), 2);
}

#[tokio::test]
async fn a_long_list_of_files_takes_several_messages() {
    let mut server = Server::new("long");
    let paths: Vec<_> = (0..300)
        .map(|number| format!("data/{number}.txt"))
        .collect();
    let list: Vec<_> = paths.iter().map(|path| format!("\"{path}\"")).collect();
    let more = format!("files = [{}]\n", list.join(", "));
    let files: Vec<_> = paths.iter().map(|path| (path.as_str(), "x")).collect();
    server.install("atlas", &more, &files);
    let offer = server.offer();
    let pages = offer.adverts().next().expect("one").pages().expect("pages");
    assert!(pages.len() > 3, "{}", pages.len());

    let player = Player::new("long");
    let link = Link::new().await;
    let mut session = player.session(&link, AdmissionMode::Offline);
    session.uploads.offer(&offer);
    // One page is missing.
    let mut gap = pages.clone();
    gap.remove(1);
    gap.truncate(2);
    session.tell(gap).await;
    session.until(1).await;
    let why = session.end().await.failed[0].to_string();
    assert!(why.contains("its advertisement is not in order"), "{why}");

    let joined = player.join(&offer).await;
    assert_eq!(names(&joined.ready), ["atlas"]);
    assert_eq!(joined.wanted(), 301);
    assert!(joined.told.len() > 1, "{}", joined.told.len());
}
