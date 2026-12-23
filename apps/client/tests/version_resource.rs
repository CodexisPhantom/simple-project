//! The launcher knows the DLL by its version resource.
#![cfg(all(windows, target_env = "msvc"))]

use semver::Version;
use sixm_layers::pe::product;
use sixm_layers::shadow::PRODUCT;

#[test]
fn the_dll_says_that_it_is_sixm() {
    // Cargo builds the DLL before this test, into the same folder.
    let test = std::env::current_exe().expect("a path");
    let dll = test.with_file_name("sixm_client.dll");
    let product = product(&dll).expect("the DLL").expect("a version resource");
    assert_eq!(product.name, PRODUCT);
    let version = Version::parse(env!("CARGO_PKG_VERSION")).expect("a version");
    assert_eq!(product.version, Some(version));
}
