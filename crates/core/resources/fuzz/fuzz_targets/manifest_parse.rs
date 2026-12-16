#![no_main]

use libfuzzer_sys::fuzz_target;
use sixm_resources::{Manifest, canonicalize_path};

// Fuzz target 4 (security.md §6): arbitrary bytes as `resource.toml`.
//
// Parsing must never panic, and any manifest that parses must keep every declared path a
// canonical relative path inside the package store root. The loader resolves paths with the same
// `canonicalize_path` rules, so a path that passes here cannot escape the package root via `..`,
// an absolute/drive path or a backslash.
fuzz_target!(|data: &[u8]| {
    if let Ok(manifest) = Manifest::parse_bytes(data) {
        for path in manifest.declared_paths() {
            match canonicalize_path(path.as_str()) {
                Ok(canonical) => {
                    assert_eq!(canonical.as_str(), path.as_str());
                    assert!(
                        canonical
                            .components()
                            .all(|component| matches!(component, camino::Utf8Component::Normal(_))),
                        "declared path escaped the canonical relative form: {path}"
                    );
                }
                Err(reason) => panic!("parsed manifest kept an invalid path {path}: {reason}"),
            }
        }
    }
});
