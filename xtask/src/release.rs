//! `cargo xtask release`: the certificate of a release key, and the signed manifest of a channel
//! (launcher.md §7.1, ADR-0027).
//!
//! What it writes has passed the check of the launcher, with the root keys of this build. The runbook is
//! `docs/plan/release-runbook.md`.

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;
use std::time::{Duration, SystemTime};

use anyhow::{Context, Result, anyhow, bail, ensure};
use semver::Version;
use sixm_layers::manifest::{
    Accepted, MANIFEST_SCHEMA, Manifest, ManifestSignature, ReleaseKeyCert, Request, TRUST_ANCHORS,
    TrustAnchor, verify,
};
use sixm_layers::revocation::Revocations;
use sixm_layers::{Channel, FileDigest};
use sixm_resources::read_signing_key;
use sixm_security::{KeyId, PublicKey, SIGNATURE_LEN, SigningKey, Validity};
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;
use toml::{Table, Value};

pub const USAGE: &str = "usage:
  cargo xtask release certificate --root <key id> --release-key <file> --days <n> --out <file>
      writes the bytes that the root key signs, for the public half of the release key
  cargo xtask release manifest --channel <beta|stable> --files <dir> --min-launcher <version>
      --release-key <file> --certificate <file> --root-signature <file>
      --previous <manifest.toml|none> [--beta <manifest.toml>] [--notes-url <url>]
      writes manifest.toml and manifest.toml.sig into <dir>
  cargo xtask release revocation --root <key id> --leaked <manifest.toml.sig>
      --previous <revoked.sig|none> --out <file>
      writes the bytes that the root key signs, to take back the key that signed that manifest
  cargo xtask release revoke --list <file> --root-signature <file> --out <revoked.sig>
      puts the two together into the file for the update server";

const DAY: u64 = 86_400;
/// How long a manifest installs something new (launcher.md §7.1, initial).
const MANIFEST_DAYS: u64 = 30;
/// The files for PengVIn, `sixm-pengvin-<version>` and an ending, by their key in the manifest.
const PENGVIN: [(&str, &str); 3] = [("library", ".so"), ("helper", ".helper"), ("mod", ".toml")];
/// The names of the launchers, and the systems they are for.
const LAUNCHERS: [(&str, &str); 2] = [
    ("-windows-x64.exe", "x86_64-pc-windows-msvc"),
    ("-linux-x64", "x86_64-unknown-linux-gnu"),
];

pub fn run(args: &[String]) -> Result<()> {
    let (command, options) = args.split_first().context(USAGE)?;
    let options = Options::parse(options)?;
    let now = SystemTime::now();
    match command.as_str() {
        "certificate" => certificate(&options, now, TRUST_ANCHORS),
        "manifest" => manifest(&options, now, TRUST_ANCHORS),
        "revocation" => revocation(&options, TRUST_ANCHORS),
        "revoke" => revoke(&options, TRUST_ANCHORS),
        _ => bail!("unknown command `{command}`\n{USAGE}"),
    }
}

/// The `--name value` pairs of a command.
struct Options(BTreeMap<String, String>);

impl Options {
    fn parse(args: &[String]) -> Result<Self> {
        const NAMES: [&str; 14] = [
            "root",
            "release-key",
            "days",
            "out",
            "channel",
            "files",
            "min-launcher",
            "certificate",
            "root-signature",
            "previous",
            "beta",
            "notes-url",
            "leaked",
            "list",
        ];
        let mut options = BTreeMap::new();
        for pair in args.chunks(2) {
            let [name, value] = pair else {
                bail!("`{}` has no value\n{USAGE}", pair[0]);
            };
            let name = name.strip_prefix("--").filter(|it| NAMES.contains(it));
            let name = name.with_context(|| format!("unknown option `{}`\n{USAGE}", pair[0]))?;
            let again = options.insert(name.to_owned(), value.clone());
            ensure!(again.is_none(), "`--{name}` is there twice");
        }
        Ok(Self(options))
    }

    fn get(&self, name: &str) -> Result<&str> {
        let value = self.0.get(name).map(String::as_str);
        value.with_context(|| format!("`--{name}` is missing\n{USAGE}"))
    }

    fn key(&self) -> Result<SigningKey> {
        let key = read_signing_key(Path::new(self.get("release-key")?));
        key.map_err(|error| anyhow!("the release key: {error}"))
    }

    fn read(&self, name: &str) -> Result<Vec<u8>> {
        let file = self.get(name)?;
        fs::read(file).with_context(|| file.to_owned())
    }

    fn root_signature(&self) -> Result<[u8; SIGNATURE_LEN]> {
        let bytes = self.read("root-signature")?.try_into();
        bytes.map_err(|_| anyhow!("`--root-signature` does not have {SIGNATURE_LEN} bytes"))
    }

    /// The root key that is going to sign.
    fn root(&self, anchors: &[TrustAnchor]) -> Result<KeyId> {
        let wanted = self.get("root")?;
        let ids = anchors.iter().map(|it| PublicKey::from_bytes(&it.key));
        let ids = ids
            .map(|key| Ok(key?.key_id()))
            .collect::<Result<Vec<_>>>()?;
        let root = ids.into_iter().find(|id| id.to_string() == wanted);
        root.with_context(|| format!("the launcher does not trust the root key {wanted}"))
    }
}

fn certificate(options: &Options, now: SystemTime, anchors: &[TrustAnchor]) -> Result<()> {
    let root = options.root(anchors)?;
    let days: u64 = options.get("days")?.parse().context("`--days`")?;
    // ADR-0027: that is how long a key that leaks is of use, at most.
    ensure!((1..=90).contains(&days), "a release key lives 1 to 90 days");
    let issued_at = now.duration_since(SystemTime::UNIX_EPOCH)?.as_secs();
    let certificate = ReleaseKeyCert {
        root,
        key: *options.key()?.public_key().as_bytes(),
        validity: Validity {
            issued_at,
            expires_at: issued_at + days * DAY,
        },
    };
    let out = options.get("out")?;
    fs::write(out, certificate.to_bytes()).with_context(|| out.to_owned())?;
    println!("{out}: these are the bytes for the root key {root} to sign");
    Ok(())
}

fn manifest(options: &Options, now: SystemTime, anchors: &[TrustAnchor]) -> Result<()> {
    let channel = match options.get("channel")? {
        "beta" => Channel::Beta,
        "stable" => Channel::Stable,
        other => bail!("there is no channel `{other}`"),
    };
    // The one that is published now. "none" has to be said: a server that does not answer must not make
    // the numbers begin again.
    let previous = match options.get("previous")? {
        "none" => None,
        file => Some(Published::read(file, channel)?),
    };
    let folder = Path::new(options.get("files")?);
    let min_launcher = options.get("min-launcher")?;
    let sequence = previous.as_ref().map_or(1, |it| it.manifest.sequence + 1);
    let notes_url = options.0.get("notes-url").map(String::as_str);
    let text = describe(folder, channel, sequence, min_launcher, notes_url, now)?;

    let release = options.key()?;
    let signature = [
        options.read("certificate")?,
        options.root_signature()?.to_vec(),
        release.sign(text.as_bytes()).to_vec(),
    ];
    let signature = ManifestSignature::from_bytes(&signature.concat())?.to_text();

    // The launcher has the last word.
    let own = min_launcher.parse()?;
    let request = Request {
        channel,
        own: &own,
        now,
        last: previous.map(|it| it.accepted),
    };
    let checked = verify(
        text.as_bytes(),
        signature.as_bytes(),
        anchors,
        &[],
        &request,
    )?;
    if channel == Channel::Stable {
        let beta = Published::read(options.get("beta")?, Channel::Beta)?.manifest;
        let is_tested = (
            &checked.client,
            &checked.cef,
            &checked.pengvin,
            &checked.launcher,
        ) == (&beta.client, &beta.cef, &beta.pengvin, &beta.launcher);
        ensure!(is_tested, "these files are not the ones that beta has");
    }
    fs::write(folder.join("manifest.toml"), &text)?;
    fs::write(folder.join("manifest.toml.sig"), signature)?;
    println!("{}: number {sequence} of {channel:?}", folder.display());
    Ok(())
}

fn revocation(options: &Options, anchors: &[TrustAnchor]) -> Result<()> {
    let root = options.root(anchors)?;
    // "none" has to be said, so that nobody drops the keys of an earlier list by accident.
    let mut keys = match options.get("previous")? {
        "none" => Vec::new(),
        _ => Revocations::verify(&options.read("previous")?, anchors, &own()?)?.keys,
    };
    let leaked = ManifestSignature::parse(&options.read("leaked")?)?;
    let leaked = leaked.certificate.key;
    if !keys.contains(&leaked) {
        keys.push(leaked);
    }
    let out = options.get("out")?;
    let list = Revocations { root, keys };
    fs::write(out, list.to_bytes()).with_context(|| out.to_owned())?;
    println!("{out}: these are the bytes for the root key {root} to sign. They take back:");
    for key in &list.keys {
        println!("  {}", PublicKey::from_bytes(key)?.key_id());
    }
    Ok(())
}

fn revoke(options: &Options, anchors: &[TrustAnchor]) -> Result<()> {
    let text = Revocations::to_text(&options.read("list")?, &options.root_signature()?);
    // A launcher that cannot read the list installs nothing at all.
    Revocations::verify(text.as_bytes(), anchors, &own()?)?;
    let out = options.get("out")?;
    fs::write(out, text).with_context(|| out.to_owned())
}

fn own() -> Result<Version> {
    Ok(env!("CARGO_PKG_VERSION").parse()?)
}

/// A manifest that is on the update server.
struct Published {
    manifest: Manifest,
    accepted: Accepted,
}

impl Published {
    fn read(file: &str, channel: Channel) -> Result<Self> {
        let bytes = fs::read(file).with_context(|| file.to_owned())?;
        let manifest = Manifest::parse(&bytes).with_context(|| file.to_owned())?;
        ensure!(manifest.channel == channel, "{file} is not of {channel:?}");
        let accepted = Accepted {
            sequence: manifest.sequence,
            sha256: FileDigest::of(&bytes),
        };
        Ok(Self { manifest, accepted })
    }
}

/// The text of the manifest for the files in `folder`, which say by their names what they are.
fn describe(
    folder: &Path,
    channel: Channel,
    sequence: u64,
    min_launcher: &str,
    notes_url: Option<&str>,
    now: SystemTime,
) -> Result<String> {
    let mut client = None;
    let mut cef = None;
    let mut pengvin: [Option<(String, Table)>; 3] = Default::default();
    let mut launchers = Vec::new();
    for entry in fs::read_dir(folder).with_context(|| folder.display().to_string())? {
        let path = entry?.path();
        let name = path.file_name().unwrap_or_default();
        let name = name.to_str().context("a file name that is not a text")?;
        let between = |before, after| name.strip_prefix(before)?.strip_suffix(after);
        let launcher = |&(suffix, target)| between("sixm-launcher-", suffix).map(|_| target);
        if let Some(version) = between("sixm-client-", ".dll") {
            let again = client.replace(describe_file(&path, name, ("version", version))?);
            ensure!(again.is_none(), "there are two clients");
        } else if let Some(version) = between("sixm-cef-", ".zip") {
            let again = cef.replace(describe_file(&path, name, ("version", version))?);
            ensure!(again.is_none(), "there are two CEF bundles");
        } else if let Some((part, version)) = PENGVIN
            .iter()
            .enumerate()
            .find_map(|(part, (_, ending))| Some((part, between("sixm-pengvin-", ending)?)))
        {
            let mut file = describe_file(&path, name, ("version", version))?;
            // The three have one version, which the manifest says once.
            file.remove("version");
            let again = pengvin[part].replace((version.to_owned(), file));
            ensure!(
                again.is_none(),
                "there are two of the {} for PengVIn",
                PENGVIN[part].0
            );
        } else if let Some(target) = LAUNCHERS.iter().find_map(launcher) {
            let file = describe_file(&path, name, ("target", target))?;
            launchers.push((target, file));
        } else {
            println!("{name}: not in the manifest");
        }
    }
    // The order of a folder is not the same everywhere.
    launchers.sort_by_key(|&(target, _)| target);
    let is_twice = launchers.windows(2).any(|pair| pair[0].0 == pair[1].0);
    ensure!(!is_twice, "there are two launchers for one system");
    let launchers = launchers.into_iter().map(|(_, file)| Value::Table(file));

    let published = OffsetDateTime::from(now).truncate_to_second();
    let expires_at = published + Duration::from_secs(MANIFEST_DAYS * DAY);
    let mut table = Table::new();
    table.insert("schema".into(), MANIFEST_SCHEMA.into());
    table.insert("channel".into(), Value::try_from(channel)?);
    table.insert("sequence".into(), i64::try_from(sequence)?.into());
    table.insert("published".into(), published.format(&Rfc3339)?.into());
    table.insert("expires_at".into(), expires_at.format(&Rfc3339)?.into());
    if let Some(url) = notes_url {
        table.insert("notes_url".into(), url.into());
    }
    let client = client.context("there is no sixm-client-<version>.dll")?;
    table.insert("client".into(), client.into());
    if let Some(cef) = cef {
        table.insert("cef".into(), cef.into());
    }
    if pengvin.iter().any(Option::is_some) {
        table.insert("pengvin".into(), pengvin_table(pengvin)?.into());
    }
    let mut launcher = Table::new();
    launcher.insert("min_version".into(), min_launcher.into());
    launcher.insert("platform".into(), launchers.collect::<Vec<_>>().into());
    table.insert("launcher".into(), launcher.into());
    Ok(table.to_string())
}

/// The `[pengvin]` table: all three files of one version, or no table.
fn pengvin_table(files: [Option<(String, Table)>; 3]) -> Result<Table> {
    let mut table = Table::new();
    for ((part, ending), file) in PENGVIN.into_iter().zip(files) {
        let (version, file) =
            file.with_context(|| format!("PengVIn has no {part}: sixm-pengvin-<version>{ending}"))?;
        let version = Value::String(version);
        let same = table.entry("version").or_insert_with(|| version.clone());
        ensure!(*same == version, "the files for PengVIn have two versions");
        table.insert(part.into(), file.into());
    }
    Ok(table)
}

fn describe_file(path: &Path, name: &str, (key, value): (&str, &str)) -> Result<Table> {
    let mut table = Table::new();
    table.insert(key.into(), value.into());
    table.insert("file".into(), name.into());
    let sha256 = FileDigest::of_file(path).with_context(|| name.to_owned())?;
    table.insert("sha256".into(), sha256.to_string().into());
    let size = i64::try_from(fs::metadata(path)?.len())?;
    table.insert("size".into(), size.into());
    Ok(table)
}

#[cfg(test)]
#[path = "release/tests.rs"]
mod tests;
