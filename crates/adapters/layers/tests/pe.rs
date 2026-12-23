//! What is read from the version resource of an image, and what is not believed.

mod common;

use common::{Folder, directory, dll, image};
use semver::Version;
use sixm_layers::pe::{Product, has_version_resource, product};

/// Where the number of data directories is, and the size of the optional header.
const DIRECTORIES: usize = 0x44 + 20 + 108;
const OPTIONAL_SIZE: usize = 0x44 + 16;

#[test]
fn an_image_names_its_product() {
    let folder = Folder::new();
    let read = |name, version| {
        let path = folder.file("a.dll", &dll(name, version));
        assert!(has_version_resource(&path).expect("read"));
        product(&path).expect("read").expect("a product")
    };
    let sixm = Product {
        name: "SixM".to_owned(),
        version: Some(Version::new(0, 1, 9)),
    };
    assert_eq!(read("SixM", "0.1.9"), sixm);
    // Four numbers are usual on Windows, and are no semver.
    let other = read("Größe", "1.2.3.4");
    assert_eq!((other.name.as_str(), other.version), ("Größe", None));
}

#[test]
fn what_has_no_version_resource_names_nothing() {
    let folder = Folder::new();
    let mut few = dll("SixM", "0.1.0");
    few[DIRECTORIES] = 2;
    let mut short = dll("SixM", "0.1.0");
    short[OPTIONAL_SIZE] = 104;
    let icon = image(&directory(&[(3, 0)]));
    for (name, bytes) in [
        ("empty", Vec::new()),
        ("text", b"no image".to_vec()),
        ("icon", icon),
        ("few", few),
        ("short", short),
    ] {
        let path = folder.file(name, &bytes);
        assert!(!has_version_resource(&path).expect("read"), "{name}");
        assert_eq!(product(&path).expect("read"), None, "{name}");
    }
    // It has one, but it is nowhere.
    let path = folder.file("nowhere", &image(&directory(&[(3, 0), (16, 1 << 31)])));
    assert!(has_version_resource(&path).expect("read"));
    assert_eq!(product(&path).expect("read"), None);
}

/// Every byte in turn has another value, and the file ends at every place.
#[test]
fn a_broken_image_is_no_reason_to_panic() {
    let folder = Folder::new();
    let whole = dll("SixM", "0.1.0");
    for at in 0..whole.len() {
        for value in [0, 0x7f, 0xff] {
            let mut bytes = whole.clone();
            bytes[at] = value;
            let _ = product(&folder.file("a.dll", &bytes)).expect("read");
        }
        let _ = product(&folder.file("a.dll", &whole[..at])).expect("read");
    }
}
