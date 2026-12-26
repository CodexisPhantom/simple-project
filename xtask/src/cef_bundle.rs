//! `cargo xtask cef-bundle`: the zip of the browser bundle, `sixm-cef-<CEF version>+<protocol>.zip`
//! (ui.md §8), out of the CEF distribution that `data/cef.toml` names and our helper: on Windows its
//! library, on Linux its program. Which system the zip is for, the distribution says.
//!
//! The launcher installs that zip, and the release describes it in its manifest.

use std::fs::{self, File};
use std::io::{self, Read as _};
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context as _, Result, ensure};
use sixm_ui_cef::wire::PROTOCOL;
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, System, ZipWriter};

const USAGE: &str = "usage: cargo xtask cef-bundle <CEF folder> <sixm_ui_helper.dll or sixm-ui-helper-linux> <output folder>";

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
    let is_linux = release.join("libcef.so").is_file();
    let folder = to.parent().context("the zip has no folder")?;
    fs::create_dir_all(folder).with_context(|| folder.display().to_string())?;

    let mut files = if is_linux {
        vec![("sixm-ui-helper".to_owned(), helper.to_owned())]
    } else {
        let bootstrap = release.join("bootstrap.exe");
        // CEF starts neither when only one of the two is signed.
        ensure!(
            is_signed(&bootstrap)? == is_signed(helper)?,
            "bootstrap.exe and the helper library have to be both signed, with one certificate, or both unsigned"
        );
        vec![
            ("sixm-ui-helper.exe".to_owned(), bootstrap),
            ("sixm-ui-helper.dll".to_owned(), helper.to_owned()),
        ]
    };
    for entry in fs::read_dir(&release).with_context(|| release.display().to_string())? {
        let path = entry?.path();
        let name = path.file_name().and_then(|it| it.to_str());
        let name = name.context("a file name that is not a text")?;
        // The console program and what programs are linked with are of no use to a player.
        // `chrome-sandbox` is a program that runs as root: SixM installs none (ui.md §9).
        let is_left_out = name.starts_with("bootstrap")
            || name.ends_with(".lib")
            || name == "chrome-sandbox"
            || path.is_dir();
        if !is_left_out {
            files.push((name.to_owned(), path.clone()));
        }
    }
    let resources = distribution.join("Resources");
    for (from, name) in RESOURCES {
        files.push((name.to_owned(), resources.join(from)));
    }
    files.sort();

    // Beside the zip, so a distribution that is kept for the next build stays as it is.
    let stripped = folder.join("stripped");
    let mut zip = ZipWriter::new(File::create(to).with_context(|| to.display().to_string())?);
    for (name, mut path) in files {
        let is_program = is_linux && name == "sixm-ui-helper";
        if is_linux && is_binary(&path)? {
            path = strip(&path, &stripped)?;
        }
        let mut file = File::open(&path).with_context(|| path.display().to_string())?;
        let mode = if is_program { 0o755 } else { 0o644 };
        // Each file on its own, so that the launcher reads the zip as before: a quarter smaller than
        // with deflate.
        let options = SimpleFileOptions::default()
            .compression_method(CompressionMethod::XZ)
            // Packed on Windows too, the mode is one of Unix.
            .system(System::Unix)
            .unix_permissions(mode);
        zip.start_file(name.as_str(), options)?;
        io::copy(&mut file, &mut zip).with_context(|| name.clone())?;
    }
    zip.finish()?;
    if stripped.exists() {
        fs::remove_dir_all(&stripped).with_context(|| stripped.display().to_string())?;
    }
    Ok(to.to_owned())
}

/// Whether the file at `path` is a program or library of Linux.
fn is_binary(path: &Path) -> Result<bool> {
    let mut start = [0; 4];
    let read = File::open(path).and_then(|mut file| file.read(&mut start));
    let read = read.with_context(|| path.display().to_string())?;
    Ok(start[..read] == *b"\x7fELF")
}

/// A copy of `path` in `folder` without its symbols, which CEF's library is mostly made of. The same
/// file gives the same bytes.
fn strip(path: &Path, folder: &Path) -> Result<PathBuf> {
    fs::create_dir_all(folder).with_context(|| folder.display().to_string())?;
    let to = folder.join(path.file_name().context("no file name")?);
    let status = Command::new("strip")
        .arg("-o")
        .arg(&to)
        .arg(path)
        .status()
        .context("`strip` of binutils cannot be run")?;
    ensure!(status.success(), "`strip` of {} failed", path.display());
    Ok(to)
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
    fn the_zip_of_linux_has_the_program_to_run_and_no_setuid_program() {
        let root = distribution("linux");
        for file in ["Release/libcef.so", "Release/chrome-sandbox", "helper"] {
            fs::write(root.0.join(file), file).unwrap();
        }
        for file in [
            "Release/bootstrap.exe",
            "Release/bootstrapc.exe",
            "Release/libcef.dll",
        ] {
            fs::remove_file(root.0.join(file)).unwrap();
        }
        fs::remove_file(root.0.join("Release/libcef.lib")).unwrap();
        let zip = root.0.join("out/sixm-cef-1.0.0.zip");
        pack(&root.0, &root.0.join("helper"), &zip).unwrap();
        let mut zip = ZipArchive::new(fs::File::open(zip).unwrap()).unwrap();
        let mut names: Vec<String> = zip
            .file_names()
            .map(|it| it.unwrap().into_owned())
            .collect();
        names.sort_unstable();
        assert_eq!(
            names,
            [
                "icudtl.dat",
                "libcef.so",
                "locales/en-US.pak",
                "resources/chrome_100_percent.pak",
                "resources/chrome_200_percent.pak",
                "resources/resources.pak",
                "sixm-ui-helper",
            ]
        );
        let mode = zip.by_name("sixm-ui-helper").unwrap().unix_mode().unwrap();
        assert_eq!(mode & 0o777, 0o755);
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
