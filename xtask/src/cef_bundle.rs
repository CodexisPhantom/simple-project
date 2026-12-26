//! `cargo xtask cef-bundle`: the zip of the browser bundle, `sixm-cef-<CEF version>+<protocol>.zip`
//! (ui.md §8), out of the CEF distribution that `data/cef.toml` names and our helper library.
//!
//! The launcher installs that zip, and the release describes it in its manifest.

use std::fs::{self, File};
use std::io;
use std::path::{Path, PathBuf};

use anyhow::{Context as _, Result, ensure};
use sixm_ui_cef::wire::PROTOCOL;
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipWriter};

const USAGE: &str =
    "usage: cargo xtask cef-bundle <CEF folder> <sixm_ui_helper.dll> <output folder>";

/// What of `Resources` of a distribution goes in, and where.
const RESOURCES: [(&str, &str); 5] = [
    ("icudtl.dat", "icudtl.dat"),
    ("resources.pak", "resources/resources.pak"),
    ("chrome_100_percent.pak", "resources/chrome_100_percent.pak"),
    ("chrome_200_percent.pak", "resources/chrome_200_percent.pak"),
    ("locales/en-US.pak", "locales/en-US.pak"),
];

pub(crate) fn run(root: &Path, args: &[String]) -> Result<()> {
    let [distribution, helper, out] = args else {
        anyhow::bail!(USAGE);
    };
    let text = fs::read_to_string(root.join("data/cef.toml")).context("data/cef.toml")?;
    let version = text
        .parse::<toml::Table>()?
        .get("version")
        .and_then(|it| it.as_str().map(str::to_owned))
        .context("data/cef.toml names no version")?;
    let zip = pack(
        Path::new(distribution),
        Path::new(helper),
        // A new one for another CEF, and for another helper that the client talks to differently.
        &Path::new(out).join(format!("sixm-cef-{version}+{PROTOCOL}.zip")),
    )?;
    println!("{}", zip.display());
    Ok(())
}

/// Writes the zip at `to`, which is what comes back.
fn pack(distribution: &Path, helper: &Path, to: &Path) -> Result<PathBuf> {
    let release = distribution.join("Release");
    let bootstrap = release.join("bootstrap.exe");
    // CEF starts neither when only one of the two is signed.
    ensure!(
        is_signed(&bootstrap)? == is_signed(helper)?,
        "bootstrap.exe and the helper library have to be both signed, with one certificate, or both unsigned"
    );

    let mut files = vec![
        ("sixm-ui-helper.exe".to_owned(), bootstrap),
        ("sixm-ui-helper.dll".to_owned(), helper.to_owned()),
    ];
    for entry in fs::read_dir(&release).with_context(|| release.display().to_string())? {
        let path = entry?.path();
        let name = path.file_name().and_then(|it| it.to_str());
        let name = name.context("a file name that is not a text")?;
        // The console program and what programs are linked with are of no use to a player.
        let is_left_out = name.starts_with("bootstrap") || name.ends_with(".lib") || path.is_dir();
        if !is_left_out {
            files.push((name.to_owned(), path.clone()));
        }
    }
    let resources = distribution.join("Resources");
    for (from, name) in RESOURCES {
        files.push((name.to_owned(), resources.join(from)));
    }
    files.sort();

    let folder = to.parent().context("the zip has no folder")?;
    fs::create_dir_all(folder).with_context(|| folder.display().to_string())?;
    let mut zip = ZipWriter::new(File::create(to).with_context(|| to.display().to_string())?);
    for (name, path) in files {
        let mut file = File::open(&path).with_context(|| path.display().to_string())?;
        // Each file on its own, so that the launcher reads the zip as before: a quarter smaller than
        // with deflate.
        let options = SimpleFileOptions::default().compression_method(CompressionMethod::XZ);
        zip.start_file(name.as_str(), options)?;
        io::copy(&mut file, &mut zip).with_context(|| name.clone())?;
    }
    zip.finish()?;
    Ok(to.to_owned())
}

/// Whether the 64 bit program or library at `path` carries a signature.
fn is_signed(path: &Path) -> Result<bool> {
    let bytes = fs::read(path).with_context(|| path.display().to_string())?;
    let number = |at: usize| -> Option<u32> {
        let four = bytes.get(at..at.checked_add(4)?)?;
        Some(u32::from_le_bytes(four.try_into().ok()?))
    };
    // The new header, its optional header for 64 bit, and in it the size of the fifth data folder,
    // which is the one of certificates.
    let size_of_certificates = number(0x3c).and_then(|start| {
        let optional = (start as usize).checked_add(24)?;
        (number(optional)? & 0xffff == 0x20b).then_some(())?;
        number(optional.checked_add(112 + 4 * 8 + 4)?)
    });
    let size =
        size_of_certificates.with_context(|| format!("{} is no 64 bit image", path.display()))?;
    Ok(size != 0)
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::{Path, PathBuf};

    use zip::ZipArchive;

    use super::pack;

    struct Folder(PathBuf);

    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    /// The least that is read of a 64 bit image.
    fn image(path: &Path, is_signed: bool) {
        let mut bytes = vec![0; 0x200];
        bytes[0x3c] = 0x40;
        bytes[0x40 + 24..0x40 + 26].copy_from_slice(&0x20b_u16.to_le_bytes());
        bytes[0x40 + 24 + 148] = u8::from(is_signed);
        fs::write(path, bytes).unwrap();
    }

    fn distribution(name: &str) -> Folder {
        let root = std::env::temp_dir().join(format!("sixm-{name}-{}", std::process::id()));
        for file in [
            "Release/bootstrapc.exe",
            "Release/libcef.dll",
            "Release/libcef.lib",
            "Resources/icudtl.dat",
            "Resources/resources.pak",
            "Resources/chrome_100_percent.pak",
            "Resources/chrome_200_percent.pak",
            "Resources/locales/en-US.pak",
            "Resources/locales/de.pak",
        ] {
            let path = root.join(file);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, file).unwrap();
        }
        image(&root.join("Release/bootstrap.exe"), false);
        image(&root.join("helper.dll"), false);
        Folder(root)
    }

    #[test]
    fn the_zip_is_the_layout_of_the_bundle() {
        let root = distribution("bundle");
        let zip = root.0.join("out/sixm-cef-1.0.0.zip");
        pack(&root.0, &root.0.join("helper.dll"), &zip).unwrap();
        let mut zip = ZipArchive::new(fs::File::open(zip).unwrap()).unwrap();
        let method = zip.by_index_raw(0).unwrap().compression();
        assert_eq!(method, zip::CompressionMethod::XZ);
        let mut names: Vec<String> = zip
            .file_names()
            .map(|it| it.unwrap().into_owned())
            .collect();
        names.sort_unstable();
        assert_eq!(
            names,
            [
                "icudtl.dat",
                "libcef.dll",
                "locales/en-US.pak",
                "resources/chrome_100_percent.pak",
                "resources/chrome_200_percent.pak",
                "resources/resources.pak",
                "sixm-ui-helper.dll",
                "sixm-ui-helper.exe",
            ]
        );
    }

    #[test]
    fn one_signed_file_of_the_two_is_refused() {
        let root = distribution("signing");
        image(&root.0.join("helper.dll"), true);
        let zip = root.0.join("out.zip");
        let error = pack(&root.0, &root.0.join("helper.dll"), &zip).unwrap_err();
        assert!(error.to_string().contains("both"), "{error}");
        assert!(!zip.exists());
    }
}
