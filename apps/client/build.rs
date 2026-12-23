//! Gives the DLL a version resource. The launcher knows a copy of it by the product in there
//! (launcher.md §6), and Windows shows it in the properties of the file.
//!
//! The linker takes a `.res` file as it is, so this needs no resource compiler and works the same
//! wherever the DLL is built.

use std::path::Path;
use std::{env, fs, io};

const RT_VERSION: u16 = 16;
/// English, and UTF-16.
const LANGUAGE: u16 = 0x0409;
const TRANSLATION: [u16; 2] = [LANGUAGE, 1200];

fn main() -> io::Result<()> {
    println!("cargo::rerun-if-changed=build.rs");
    let is_msvc = env::var("CARGO_CFG_TARGET_ENV").is_ok_and(|it| it == "msvc");
    if !is_msvc {
        return Ok(());
    }
    let folder = env::var("OUT_DIR").map_err(io::Error::other)?;
    let file = Path::new(&folder).join("version.res");
    let version = version_resource(env!("CARGO_PKG_VERSION"));
    fs::write(&file, resource_file(&version))?;
    println!("cargo::rustc-link-arg-cdylib={}", file.display());
    Ok(())
}

/// `VS_VERSIONINFO`: numbers for Windows, and texts.
fn version_resource(version: &str) -> Vec<u8> {
    let numbers = version.split(['.', '-', '+']).map(str::parse::<u32>);
    let mut numbers = numbers.map_while(Result::ok);
    let mut next = || numbers.next().unwrap_or(0);
    let high = next() << 16 | next();
    let low = next() << 16;
    // Signature, structure version, file version, product version, flags, NT, DLL, no date.
    let fixed = [
        0xfeef_04bd,
        0x0001_0000,
        high,
        low,
        high,
        low,
        0x3f,
        0,
        0x0004_0004,
        2,
        0,
        0,
        0,
    ];
    let fixed = fixed.map(u32::to_le_bytes).concat();
    let texts = [
        ("CompanyName", "SixM"),
        ("FileDescription", "SixM client"),
        ("FileVersion", version),
        ("OriginalFilename", "sixm-client.dll"),
        ("ProductName", "SixM"),
        ("ProductVersion", version),
    ];
    let texts = texts.map(|(key, text)| block(key, Value::Text(text), &[]));
    let [language, code_page] = TRANSLATION;
    let table = format!("{language:04x}{code_page:04x}");
    let table = block(&table, Value::Text(""), &texts.concat());
    let translation = block("Translation", Value::Bytes(&words(&TRANSLATION)), &[]);
    let children = [
        block("StringFileInfo", Value::Text(""), &table),
        block("VarFileInfo", Value::Text(""), &translation),
    ];
    block("VS_VERSION_INFO", Value::Bytes(&fixed), &children.concat())
}

enum Value<'a> {
    /// Its length is given in characters. An empty one is none.
    Text(&'a str),
    Bytes(&'a [u8]),
}

/// A block and what fills it up to the next one.
fn block(key: &str, value: Value<'_>, children: &[u8]) -> Vec<u8> {
    let (value, length, is_text) = match value {
        Value::Text("") => (Vec::new(), 0, 1),
        Value::Text(text) => (text_z(text), text.encode_utf16().count() + 1, 1),
        Value::Bytes(bytes) => (bytes.to_vec(), bytes.len(), 0),
    };
    let mut bytes = words(&[0, length as u16, is_text]);
    bytes.extend(text_z(key));
    pad(&mut bytes);
    bytes.extend(value);
    if !children.is_empty() {
        pad(&mut bytes);
        bytes.extend(children);
    }
    let length = (bytes.len() as u16).to_le_bytes();
    bytes[..2].copy_from_slice(&length);
    pad(&mut bytes);
    bytes
}

/// A `.res` file with one resource. The empty one in front says that it is one of 32 bits.
fn resource_file(version: &[u8]) -> Vec<u8> {
    let mut file = entry(0, 0, 0, &[]);
    file.extend(entry(RT_VERSION, 1, LANGUAGE, version));
    file
}

fn entry(kind: u16, name: u16, language: u16, data: &[u8]) -> Vec<u8> {
    let mut bytes = Vec::new();
    // The sizes of the data and of this header.
    bytes.extend((data.len() as u32).to_le_bytes());
    bytes.extend(32_u32.to_le_bytes());
    // Numbers and not names, version of the data, flags, language, version, characteristics.
    bytes.extend(words(&[0xffff, kind, 0xffff, name, 0, 0, 0, language]));
    bytes.extend([0; 8]);
    bytes.extend(data);
    pad(&mut bytes);
    bytes
}

fn words(words: &[u16]) -> Vec<u8> {
    words.iter().copied().flat_map(u16::to_le_bytes).collect()
}

fn text_z(text: &str) -> Vec<u8> {
    let units = text.encode_utf16().chain([0]);
    units.flat_map(u16::to_le_bytes).collect()
}

fn pad(bytes: &mut Vec<u8>) {
    bytes.resize(bytes.len().next_multiple_of(4), 0);
}
