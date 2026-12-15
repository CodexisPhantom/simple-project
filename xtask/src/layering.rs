//! The layering check of `docs/plan/architecture.md`: the folder a crate lives in is its layer.
//!
//! The checking logic works on an in-memory graph (`Member`, `Dep`) so the unit tests need no
//! cargo. `workspace_members` is the only part that talks to the outside world.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use anyhow::Context;

/// The layer a crate belongs to, read from its path inside the workspace.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Layer {
    /// `apps/`: binaries only.
    App,
    /// `crates/core/`: game-agnostic.
    Core,
    /// `crates/adapters/`: the only code that knows a third-party tool or the game.
    Adapter,
    /// `xtask/`: repository tooling.
    Tool,
}

impl Layer {
    fn classify(rel_path: &Path) -> Option<Self> {
        let mut parts = rel_path.components();
        match parts.next()?.as_os_str().to_str()? {
            "apps" => Some(Self::App),
            "xtask" => Some(Self::Tool),
            "crates" => match parts.next()?.as_os_str().to_str()? {
                "core" => Some(Self::Core),
                "adapters" => Some(Self::Adapter),
                _ => None,
            },
            _ => None,
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::App => "app",
            Self::Core => "core",
            Self::Adapter => "adapter",
            Self::Tool => "tool",
        }
    }
}

/// A dependency of a workspace member, as `cargo metadata` reports it.
pub struct Dep {
    /// Package name of the dependency, after a rename is resolved.
    pub name: String,
    /// Manifest directory of a path dependency; `None` for a registry dependency.
    pub path: Option<PathBuf>,
}

/// A workspace member and the dependencies it declares, of every kind.
pub struct Member {
    pub name: String,
    /// Directory of the crate's `Cargo.toml`, relative to the workspace root.
    pub rel_path: PathBuf,
    pub deps: Vec<Dep>,
}

/// Runs the check over the real workspace, prints a report and fails on a violation.
pub fn check() -> anyhow::Result<()> {
    let members = workspace_members()?;
    println!("crates by layer:");
    for member in &members {
        let layer = Layer::classify(&member.rel_path).map_or("unknown", |layer| layer.name());
        println!(
            "  {layer:8} {} ({})",
            member.name,
            member.rel_path.display()
        );
    }

    let findings = check_rules(&members);
    println!("\nviolation counts:");
    for rule in Rule::ALL {
        let count = findings
            .iter()
            .filter(|finding| finding.rule == rule)
            .count();
        println!("  {}: {count}", rule.label());
    }
    if findings.is_empty() {
        println!("\nlayering ok: {} crates checked", members.len());
        return Ok(());
    }
    eprintln!();
    for finding in &findings {
        eprintln!("error: {} [{}]", finding.message, finding.rule.label());
    }
    anyhow::bail!("{} layering violation(s)", findings.len())
}

/// One rule the layering check applies.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Rule {
    Layer,
    ThirdParty,
    Anyhow,
}

impl Rule {
    const ALL: [Self; 3] = [Self::Layer, Self::ThirdParty, Self::Anyhow];

    fn label(self) -> &'static str {
        match self {
            Self::Layer => "layering (rule 1)",
            Self::ThirdParty => "third_party path dependency (rule 6)",
            Self::Anyhow => "anyhow in crates/core and crates/adapters (D16)",
        }
    }
}

struct Finding {
    rule: Rule,
    message: String,
}

/// The layering rules, as a pure function over a member graph. Empty result means the graph is
/// legal.
#[cfg(test)]
pub fn violations(members: &[Member]) -> Vec<String> {
    check_rules(members)
        .into_iter()
        .map(|finding| finding.message)
        .collect()
}

fn check_rules(members: &[Member]) -> Vec<Finding> {
    let layers: HashMap<&str, Layer> = members
        .iter()
        .filter_map(|member| Some((member.name.as_str(), Layer::classify(&member.rel_path)?)))
        .collect();

    let mut findings = Vec::new();
    for member in members {
        let Some(layer) = Layer::classify(&member.rel_path) else {
            findings.push(Finding {
                rule: Rule::Layer,
                message: format!(
                    "crate outside known folders (apps/, crates/core/, crates/adapters/, xtask/): \
                     {} at {}",
                    member.name,
                    member.rel_path.display()
                ),
            });
            continue;
        };
        for dep in &member.deps {
            if let Some(path) = &dep.path
                && is_third_party(path)
            {
                findings.push(Finding {
                    rule: Rule::ThirdParty,
                    message: format!(
                        "{} ({}) depends on {} under third_party/; third-party code is reached \
                         through an adapter, never a path dependency (rule 6)",
                        member.name,
                        member.rel_path.display(),
                        dep.name
                    ),
                });
                continue;
            }
            if is_library(layer) && dep.name == "anyhow" {
                findings.push(Finding {
                    rule: Rule::Anyhow,
                    message: format!(
                        "{} ({}) depends on anyhow; crates in crates/core/ and crates/adapters/ \
                         use thiserror, and anyhow is only for apps and xtask (D16)",
                        member.name,
                        member.rel_path.display(),
                    ),
                });
                continue;
            }
            let Some(&dep_layer) = layers.get(dep.name.as_str()) else {
                continue;
            };
            if is_forbidden(layer, dep_layer) {
                findings.push(Finding {
                    rule: Rule::Layer,
                    message: format!(
                        "{} ({}) depends on {} ({}); {} must not depend on {} (rule 1)",
                        member.name,
                        member.rel_path.display(),
                        dep.name,
                        dep_layer.name(),
                        layer.name(),
                        dep_layer.name()
                    ),
                });
            }
        }
    }
    findings
}

fn is_library(layer: Layer) -> bool {
    matches!(layer, Layer::Core | Layer::Adapter)
}

fn is_forbidden(from: Layer, to: Layer) -> bool {
    matches!(
        (from, to),
        (Layer::Core, Layer::Adapter) | (Layer::Core, Layer::App) | (Layer::Adapter, Layer::App)
    )
}

fn is_third_party(path: &Path) -> bool {
    path.components()
        .any(|component| component.as_os_str() == "third_party")
}

/// Reads the workspace members from `cargo metadata --no-deps`.
fn workspace_members() -> anyhow::Result<Vec<Member>> {
    let cargo = std::env::var("CARGO").unwrap_or_else(|_| String::from("cargo"));
    let output = std::process::Command::new(cargo)
        .args(["metadata", "--format-version", "1", "--no-deps"])
        .output()
        .context("running `cargo metadata`")?;
    anyhow::ensure!(
        output.status.success(),
        "`cargo metadata` failed: {}",
        String::from_utf8_lossy(&output.stderr).trim()
    );

    let metadata: serde_json::Value =
        serde_json::from_slice(&output.stdout).context("parsing `cargo metadata` output")?;
    let root = metadata["workspace_root"]
        .as_str()
        .context("`workspace_root` missing from `cargo metadata`")?;
    let root = Path::new(root);
    let packages = metadata["packages"]
        .as_array()
        .context("`packages` missing from `cargo metadata`")?;

    let mut members = Vec::with_capacity(packages.len());
    for package in packages {
        let name = field(package, "name", "package")?.to_owned();
        let manifest = Path::new(field(package, "manifest_path", &name)?);
        let rel_path = manifest
            .parent()
            .unwrap_or(manifest)
            .strip_prefix(root)
            .with_context(|| format!("`{name}` is outside the workspace at {}", root.display()))?
            .to_owned();

        let mut deps = Vec::new();
        for dep in package["dependencies"]
            .as_array()
            .map_or(&[][..], Vec::as_slice)
        {
            let dep_name = field(dep, "name", &name)?;
            let path = dep["path"].as_str().map(PathBuf::from);
            deps.push(Dep {
                name: dep_name.to_owned(),
                path,
            });
        }
        members.push(Member {
            name,
            rel_path,
            deps,
        });
    }
    members.sort_by(|left, right| left.name.cmp(&right.name));
    Ok(members)
}

fn field<'a>(value: &'a serde_json::Value, key: &str, owner: &str) -> anyhow::Result<&'a str> {
    value[key]
        .as_str()
        .with_context(|| format!("`{key}` missing from `{owner}` in `cargo metadata`"))
}

#[cfg(test)]
mod tests {
    use super::{Dep, Member, violations};
    use std::path::PathBuf;

    /// A member whose dependencies are named by package; `Some(path)` only matters for
    /// `third_party/`.
    fn member(name: &str, rel_path: &str, deps: &[(&str, Option<&str>)]) -> Member {
        Member {
            name: name.to_owned(),
            rel_path: PathBuf::from(rel_path),
            deps: deps
                .iter()
                .map(|(dep, path)| Dep {
                    name: (*dep).to_owned(),
                    path: path.map(PathBuf::from),
                })
                .collect(),
        }
    }

    #[test]
    fn core_may_not_depend_on_an_adapter() {
        let graph = [
            member("sixm-common", "crates/core/common", &[("sixm-host", None)]),
            member("sixm-host", "crates/adapters/host", &[]),
        ];
        let problems = violations(&graph);
        assert_eq!(problems.len(), 1, "{problems:?}");
        assert!(problems[0].contains("sixm-common"), "{problems:?}");
        assert!(problems[0].contains("sixm-host"), "{problems:?}");
    }

    #[test]
    fn core_may_not_depend_on_anyhow() {
        let graph = [member(
            "sixm-common",
            "crates/core/common",
            &[("anyhow", None)],
        )];
        let problems = violations(&graph);
        assert_eq!(problems.len(), 1, "{problems:?}");
        assert!(problems[0].contains("sixm-common"), "{problems:?}");
        assert!(problems[0].contains("anyhow"), "{problems:?}");
    }

    #[test]
    fn core_may_not_depend_on_an_app() {
        let graph = [
            member("sixm-world", "crates/core/world", &[("sixm-server", None)]),
            member("sixm-server", "apps/server", &[]),
        ];
        assert_eq!(violations(&graph).len(), 1);
    }

    #[test]
    fn adapter_may_not_depend_on_an_app() {
        let graph = [
            member("sixm-gta6", "crates/adapters/gta6", &[("sixm-bot", None)]),
            member("sixm-bot", "apps/bot", &[]),
        ];
        assert_eq!(violations(&graph).len(), 1);
    }

    #[test]
    fn crate_outside_known_folders_fails() {
        let graph = [member("stray", "tools/stray", &[])];
        let problems = violations(&graph);
        assert_eq!(problems.len(), 1, "{problems:?}");
        assert!(problems[0].contains("known folders"), "{problems:?}");
    }

    #[test]
    fn valid_graph_passes() {
        let graph = [
            member(
                "sixm-client",
                "apps/client",
                &[
                    ("anyhow", None),
                    ("sixm-host", None),
                    ("sixm-client-core", None),
                ],
            ),
            member(
                "sixm-host",
                "crates/adapters/host",
                &[("sixm-common", None)],
            ),
            member("sixm-common", "crates/core/common", &[]),
            member(
                "sixm-client-core",
                "crates/core/client",
                &[("sixm-common", None)],
            ),
            member("xtask", "xtask", &[("anyhow", None)]),
        ];
        let problems = violations(&graph);
        assert!(problems.is_empty(), "{problems:?}");
    }

    #[test]
    fn third_party_path_dependency_fails() {
        let graph = [member(
            "sixm-common",
            "crates/core/common",
            &[("vicehook", Some("/repo/third_party/vicehook"))],
        )];
        let problems = violations(&graph);
        assert_eq!(problems.len(), 1, "{problems:?}");
        assert!(problems[0].contains("third_party"), "{problems:?}");
    }
}
