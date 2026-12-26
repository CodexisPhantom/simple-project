//! The no-wall-clock rule of observability.md §7.5: below the apps, time is read through
//! `sixm_telemetry::Clock`, or a replay would not see the same time twice.
//!
//! This is a text search, not a parser. It skips comments, test folders and everything from the
//! `mod tests` of a file on: clippy refuses code after it (`items_after_test_module`).

use std::path::{Path, PathBuf};

use anyhow::Context;

/// What reads the wall clock.
const FORBIDDEN: [&str; 3] = ["Instant::now", "SystemTime::now", "SystemTime::elapsed"];
/// Folders with no product code.
const SKIPPED_FOLDERS: [&str; 5] = ["tests", "benches", "examples", "fuzz", "target"];

/// A file or folder that may read the wall clock.
struct Allowed {
    /// From the root of the repository, with `/`.
    path: &'static str,
    /// Why a replay does not depend on it.
    reason: &'static str,
}

const ALLOWED: [Allowed; 8] = [
    Allowed {
        path: "crates/core/telemetry",
        reason: "it has the clock that everything else uses",
    },
    Allowed {
        path: "crates/core/thread-time",
        reason: "below the clock: it measures the rate that turns cycles into microseconds",
    },
    Allowed {
        path: "crates/core/common/src/logging",
        reason: "names, rotates and flushes log files, and limits how often a line is logged",
    },
    Allowed {
        path: "crates/core/net/src/quic.rs",
        reason: "handshake deadlines of real sockets, which a replay does not have",
    },
    Allowed {
        path: "crates/core/net/src/handshake/server.rs",
        reason: "the same deadline, on the server side only",
    },
    Allowed {
        path: "crates/core/net/src/record/writer.rs",
        reason: "decides when a recording is flushed, not what is in it",
    },
    Allowed {
        path: "crates/core/net/src/probe.rs",
        reason: "measures real round trips for the M1 spike, and goes away with it",
    },
    Allowed {
        path: "crates/adapters/layers/src/scan.rs",
        reason: "limits how long the scan of the disk may take when the client starts",
    },
];

#[derive(Debug, PartialEq, Eq)]
struct Finding {
    path: String,
    line: usize,
    call: &'static str,
}

/// Searches `crates/`, prints what it finds and fails if there is something.
pub fn check(root: &Path) -> anyhow::Result<()> {
    let mut findings = Vec::new();
    let mut allowed_findings = [0usize; ALLOWED.len()];
    let files = rust_files(&root.join("crates"))?;
    for file in &files {
        let text = std::fs::read_to_string(file)
            .with_context(|| format!("cannot read {}", file.display()))?;
        let path = file.strip_prefix(root).unwrap_or(file);
        let path = path.to_string_lossy().replace('\\', "/");
        let found = search(&path, &text);
        match allowed(&path) {
            Some(index) => allowed_findings[index] += found.len(),
            None => findings.extend(found),
        }
    }

    for Finding { path, line, call } in &findings {
        eprintln!("error: {path}:{line}: `{call}`: read the time through sixm_telemetry::Clock");
    }
    let mut unused = 0;
    for (allowed, _) in ALLOWED
        .iter()
        .zip(allowed_findings)
        .filter(|(_, n)| *n == 0)
    {
        eprintln!(
            "error: {} no longer reads the wall clock: remove it from ALLOWED",
            allowed.path
        );
        unused += 1;
    }
    let errors = findings.len() + unused;
    anyhow::ensure!(errors == 0, "{errors} wall-clock violation(s)");
    println!("lints ok: {} files checked", files.len());
    for Allowed { path, reason } in &ALLOWED {
        println!("  allowed: {path} ({reason})");
    }
    Ok(())
}

/// The entry of [`ALLOWED`] that covers `path`.
fn allowed(path: &str) -> Option<usize> {
    ALLOWED.iter().position(|allowed| {
        let rest = path.strip_prefix(allowed.path);
        rest.is_some_and(|rest| rest.is_empty() || rest.starts_with('/') || rest == ".rs")
    })
}

fn search(path: &str, text: &str) -> Vec<Finding> {
    let lines = text.lines().enumerate();
    lines
        .take_while(|(_, line)| !line.starts_with("mod tests"))
        .flat_map(|(index, line)| {
            let code = line.split("//").next().unwrap_or_default();
            let calls = FORBIDDEN.into_iter().filter(|call| code.contains(call));
            calls.map(move |call| Finding {
                path: path.to_owned(),
                line: index + 1,
                call,
            })
        })
        .collect()
}

/// Every `.rs` file under `folder` that may hold product code, in a fixed order.
fn rust_files(folder: &Path) -> anyhow::Result<Vec<PathBuf>> {
    let mut files = Vec::new();
    let mut folders = vec![folder.to_owned()];
    while let Some(folder) = folders.pop() {
        let entries = std::fs::read_dir(&folder)
            .with_context(|| format!("cannot read {}", folder.display()))?;
        for entry in entries {
            let entry = entry?;
            let name = entry.file_name();
            if entry.file_type()?.is_dir() {
                if !SKIPPED_FOLDERS.iter().any(|skipped| name == *skipped) {
                    folders.push(entry.path());
                }
            } else if name != "tests.rs" && entry.path().extension().is_some_and(|it| it == "rs") {
                files.push(entry.path());
            }
        }
    }
    files.sort();
    Ok(files)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_wall_clock_is_found_with_its_line() {
        let text = "use std::time::Instant;\n\nfn f() {\n    let now = Instant::now();\n}\n";
        let finding = Finding {
            path: "crates/core/net/src/session.rs".to_owned(),
            line: 4,
            call: "Instant::now",
        };
        assert_eq!(search("crates/core/net/src/session.rs", text), [finding]);
        let text = "let a = std::time::SystemTime::now();\nlet b = tokio::time::Instant::now();";
        assert_eq!(search("a.rs", text).len(), 2);
    }

    #[test]
    fn comments_and_tests_are_not_searched() {
        let text = "/// Unlike `Instant::now`.\nlet a = 1; // SystemTime::now\n\
                    #[cfg(test)]\nmod tests {\n    let now = Instant::now();\n}\n";
        assert_eq!(search("a.rs", text), []);
    }

    #[test]
    fn an_entry_covers_its_folder_and_nothing_next_to_it() {
        assert!(allowed("crates/core/telemetry/src/clock.rs").is_some());
        assert!(allowed("crates/core/common/src/logging.rs").is_some());
        assert!(allowed("crates/core/common/src/logging/guard.rs").is_some());
        assert!(allowed("crates/core/net/src/probe.rs").is_some());
        assert!(allowed("crates/core/telemetry_extra/src/lib.rs").is_none());
        assert!(allowed("crates/core/net/src/session.rs").is_none());
    }

    #[test]
    fn every_entry_says_why() {
        for allowed in &ALLOWED {
            assert!(allowed.reason.len() > 20, "{}: why?", allowed.path);
        }
    }
}
