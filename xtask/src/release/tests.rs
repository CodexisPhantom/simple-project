use sixm_layers::cef;
use sixm_ui_cef::wire::PROTOCOL;

use super::*;

const NOW: Duration = Duration::from_secs(1_771_545_600);

/// A release in a folder of its own, with keys made for the test.
struct Release {
    folder: std::path::PathBuf,
    anchors: Vec<TrustAnchor>,
}

impl Release {
    fn new(tag: &str) -> Self {
        let folder =
            std::env::temp_dir().join(format!("sixm-release-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&folder);
        fs::create_dir_all(folder.join("files")).expect("folder");
        let root = SigningKey::from_seed(&[1; 32]);
        let release = Self {
            anchors: vec![TrustAnchor {
                key: *root.public_key().as_bytes(),
                retires_after: None,
            }],
            folder,
        };
        // 32 bytes of 2 in base64.
        let seed = "AgICAgICAgICAgICAgICAgICAgICAgICAgICAgICAgI=";
        fs::write(release.path("key"), seed).expect("key");
        release.put("sixm-client-0.2.0.dll", "client");
        release.put("sixm-launcher-0.2.0-windows-x64.exe", "launcher");
        release.put("sixm-launcher-0.2.0-linux-x64", "for Linux");
        release.put("SHA256SUMS", "not of the manifest");

        let id = root.public_key().key_id().to_string();
        let (key, out) = (release.path("key"), release.path("cert"));
        let args = [
            "--root",
            &id,
            "--days",
            "90",
            "--release-key",
            &key,
            "--out",
            &out,
        ];
        certificate(&options(&args), time(0), &release.anchors).expect("a certificate");
        let bytes = fs::read(&out).expect("certificate");
        fs::write(release.path("cert.sig"), root.sign(&bytes)).expect("signature");
        release
    }

    fn path(&self, name: &str) -> String {
        self.folder.join(name).display().to_string()
    }

    fn put(&self, name: &str, content: &str) {
        fs::write(self.folder.join("files").join(name), content).expect("file");
    }

    /// Makes a manifest `day` days after the certificate, and returns its text.
    fn publish(&self, channel: &str, day: u64, more: &[&str]) -> Result<String> {
        let paths = ["files", "key", "cert", "cert.sig"].map(|name| self.path(name));
        let [files, key, cert, signature] = &paths;
        let args = [
            "--channel",
            channel,
            "--files",
            files,
            "--min-launcher",
            "0.2.0",
            "--release-key",
            key,
            "--certificate",
            cert,
            "--root-signature",
            signature,
        ];
        manifest(&options(&[&args, more].concat()), time(day), &self.anchors)?;
        Ok(fs::read_to_string(format!("{files}/manifest.toml"))?)
    }

    /// Keeps the manifest that was made last, as the update server does.
    fn keep(&self, name: &str) -> String {
        let to = self.path(name);
        fs::copy(self.path("files/manifest.toml"), &to).expect("manifest");
        to
    }
}

impl Drop for Release {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.folder);
    }
}

fn time(day: u64) -> SystemTime {
    SystemTime::UNIX_EPOCH + NOW + Duration::from_secs(day * DAY)
}

fn options(args: &[&str]) -> Options {
    let args: Vec<String> = args.iter().map(|it| (*it).to_owned()).collect();
    Options::parse(&args).expect("options")
}

fn refused(result: Result<String>) -> String {
    format!("{:#}", result.expect_err("refused"))
}

#[test]
fn a_launcher_accepts_what_the_release_wrote_and_the_numbers_go_up() {
    let release = Release::new("numbers");
    let text = release.publish("beta", 1, &["--previous", "none"]);
    let first = Manifest::parse(text.expect("a manifest").as_bytes()).expect("a manifest");
    assert_eq!((first.sequence, first.channel), (1, Channel::Beta));
    assert_eq!(first.client.sha256, FileDigest::of(b"client"));
    assert_eq!(first.client.size, 6);
    assert_eq!(first.launcher.platform.len(), 2);
    assert_eq!(
        first.expires_at - first.published,
        Duration::from_secs(30 * DAY)
    );

    let kept = release.keep("beta.toml");
    let text = release.publish("beta", 2, &["--previous", &kept]);
    let second = Manifest::parse(text.expect("a manifest").as_bytes()).expect("a manifest");
    assert_eq!(second.sequence, 2);

    // As the launcher of the next day sees it, after both.
    let read = |name: &str| fs::read(release.path(name)).expect("a file");
    let (bytes, signature) = (read("files/manifest.toml"), read("files/manifest.toml.sig"));
    let own = Version::new(0, 2, 0);
    let last = Published::read(&kept, Channel::Beta)
        .expect("a manifest")
        .accepted;
    let mut request = Request {
        channel: Channel::Beta,
        own: &own,
        now: time(3),
        last: Some(last),
    };
    verify(&bytes, &signature, &release.anchors, &[], &request).expect("accepted");
    request.last = Some(Accepted {
        sequence: 3,
        ..last
    });
    verify(&bytes, &signature, &release.anchors, &[], &request).expect_err("replayed");
}

/// Over the files that release-build.yml made, which CI names:
/// `SIXM_RELEASE_FILES=<folder> cargo test -p xtask -- --ignored this_release_build`.
#[test]
#[ignore = "needs the files of a release build"]
fn the_launcher_takes_the_files_of_this_release_build() {
    let built = std::env::var_os("SIXM_RELEASE_FILES").expect("SIXM_RELEASE_FILES");
    let built = std::path::PathBuf::from(built);
    let release = Release::new("built");
    let files = release.folder.join("files");
    fs::remove_dir_all(&files).expect("the files of the test");
    fs::create_dir_all(&files).expect("folder");
    for entry in fs::read_dir(&built).expect("the files of the build") {
        let entry = entry.expect("a file");
        fs::copy(entry.path(), files.join(entry.file_name())).expect("copied");
    }

    // It has passed the check of the launcher when it is written.
    let text = release.publish("beta", 1, &["--previous", "none"]);
    let manifest = Manifest::parse(text.expect("a manifest").as_bytes()).expect("a manifest");
    assert_eq!(manifest.launcher.platform.len(), 2);
    let cef = manifest.cef.expect("a browser bundle");
    assert_eq!(cef.version.build.as_str(), PROTOCOL.to_string());
    let into = release.folder.join("cef");
    let own = Version::parse(env!("CARGO_PKG_VERSION")).expect("a version");
    let started = std::time::Instant::now();
    cef::install(&files.join(&cef.file), &cef, &own, &into).expect("installed");
    println!("unpacked {} bytes in {:?}", cef.size, started.elapsed());
    assert!(cef::is_whole(&into, &cef.version));
    for needed in ["libcef.dll", "sixm-ui-helper.exe", "sixm-ui-helper.dll"] {
        assert!(
            into.join(cef.version.to_string()).join(needed).is_file(),
            "{needed}"
        );
    }
}

#[test]
fn stable_gets_only_what_beta_has() {
    let release = Release::new("stable");
    let alone = refused(release.publish("stable", 1, &["--previous", "none"]));
    assert!(alone.contains("--beta"), "{alone}");
    release
        .publish("beta", 1, &["--previous", "none"])
        .expect("beta");
    let beta = release.keep("beta.toml");
    let promote = ["--previous", "none", "--beta", beta.as_str()];
    release.put("sixm-client-0.2.0.dll", "another build");
    let other = refused(release.publish("stable", 2, &promote));
    assert!(other.contains("not the ones that beta has"), "{other}");
    release.put("sixm-client-0.2.0.dll", "client");
    release.publish("stable", 2, &promote).expect("stable");
}

#[test]
fn nothing_is_written_that_a_launcher_would_refuse() {
    let release = Release::new("refused");
    let first = ["--previous", "none"];
    let late = refused(release.publish("beta", 91, &first));
    assert!(late.contains("expired"), "{late}");
    // The number of a lost server has to be said, and one of another channel is not one.
    let missing = refused(release.publish("beta", 1, &["--previous", "/nowhere"]));
    assert!(missing.contains("/nowhere"), "{missing}");
    release.put("sixm-client-0.3.0.dll", "client");
    let two = refused(release.publish("beta", 1, &first));
    assert!(two.contains("two clients"), "{two}");
    fs::remove_file(release.path("files/sixm-client-0.3.0.dll")).expect("file");

    fs::write(release.path("cert.sig"), [0; SIGNATURE_LEN]).expect("signature");
    let forged = refused(release.publish("beta", 1, &first));
    assert!(forged.contains("did not sign"), "{forged}");
    let nobody = Release {
        folder: release.folder.clone(),
        anchors: Vec::new(),
    };
    let unknown = refused(nobody.publish("beta", 1, &first));
    assert!(unknown.contains("does not trust"), "{unknown}");
    assert!(!Path::new(&release.path("files/manifest.toml")).exists());
}

#[test]
fn a_leaked_key_is_taken_back_and_stays_on_the_list() {
    let release = Release::new("revoked");
    let first = ["--previous", "none"];
    release.publish("beta", 1, &first).expect("beta");
    let root = SigningKey::from_seed(&[1; 32]);
    let id = root.public_key().key_id().to_string();
    let names = ["list", "list.sig", "revoked.sig", "files/manifest.toml.sig"];
    let [list, signature, file, leaked] = names.map(|name| release.path(name));
    let take_back = |leaked: &str, previous: &str| {
        let args = ["--root", &id, "--leaked", leaked, "--previous", previous];
        let args = [&args[..], &["--out", &list]].concat();
        revocation(&options(&args), &release.anchors).expect("a list");
        let bytes = fs::read(&list).expect("a list");
        fs::write(&signature, root.sign(&bytes)).expect("signature");
        let args = ["--list", &list, "--root-signature", &signature];
        let args = [&args[..], &["--out", &file]].concat();
        revoke(&options(&args), &release.anchors)
    };
    let keys = || {
        let text = fs::read(&file).expect("a list");
        let own = own().expect("a version");
        let list = Revocations::verify(&text, &release.anchors, &own);
        list.expect("signed").keys
    };
    let key = |seed| *SigningKey::from_seed(&[seed; 32]).public_key().as_bytes();
    take_back(&leaked, "none").expect("a file");
    assert_eq!(keys(), [key(2)]);
    take_back(&leaked, &file).expect("a file");
    assert_eq!(keys(), [key(2)], "once");

    // The next key leaks too.
    let text = fs::read(&leaked).expect("a signature");
    let mut other = ManifestSignature::parse(&text).expect("a signature");
    other.certificate.key = key(3);
    let next = release.path("next.sig");
    fs::write(&next, other.to_text()).expect("a signature");
    take_back(&next, &file).expect("a file");
    assert_eq!(keys(), [key(2), key(3)]);

    // With the signature of something else the launchers could install nothing any more.
    fs::write(&signature, root.sign(b"something else")).expect("signature");
    let args = ["--list", &list, "--root-signature", &signature];
    let bad = release.path("bad.sig");
    let args = [&args[..], &["--out", &bad]].concat();
    let error = revoke(&options(&args), &release.anchors).expect_err("refused");
    assert!(error.to_string().contains("did not sign"), "{error}");
    assert!(!Path::new(&bad).exists());
}
