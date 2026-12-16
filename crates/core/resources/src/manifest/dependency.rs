//! `dependencies` entries: `name@semver-req` (scripting.md §8).
//!
//! Resolution and the dependency graph belong to M6-004; this module only parses and validates the
//! requirement syntax so a malformed dependency fails at manifest validation with the key named.

use std::fmt;

use semver::VersionReq;

use crate::error::{Error, Result};
use crate::manifest::ResourceName;

/// One declared dependency requirement, `name@semver-req`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DependencyReq {
    /// Required resource name.
    pub name: ResourceName,
    /// Required version range.
    pub req: VersionReq,
}

impl DependencyReq {
    /// Parse one `name@semver-req` entry. Errors name the `dependencies` key.
    pub fn parse(spec: &str) -> Result<Self> {
        let (name, req) = parse_parts(spec).map_err(|reason| Error::Manifest {
            key: "dependencies".to_owned(),
            reason: format!("dependency `{spec}`: {reason}"),
        })?;
        Ok(Self { name, req })
    }
}

fn parse_parts(spec: &str) -> std::result::Result<(ResourceName, VersionReq), String> {
    let (name_text, req_text) = spec
        .split_once('@')
        .ok_or_else(|| "expected `name@semver-req`".to_owned())?;
    if name_text.contains('@') || req_text.contains('@') {
        return Err("expected exactly one `@` between name and version requirement".to_owned());
    }
    let name = ResourceName::checked(name_text)?;
    if req_text.trim().is_empty() {
        return Err("version requirement is empty".to_owned());
    }
    let req = VersionReq::parse(req_text)
        .map_err(|error| format!("invalid version requirement: {error}"))?;
    Ok((name, req))
}

impl fmt::Display for DependencyReq {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{}@{}", self.name, self.req)
    }
}

#[cfg(test)]
mod tests {
    use super::DependencyReq;

    #[test]
    fn parses_name_and_range() {
        let dep = DependencyReq::parse("sixm-db@>=1.0,<2").unwrap();
        assert_eq!(dep.name.as_str(), "sixm-db");
        assert_eq!(dep.req.to_string(), ">=1.0, <2");
        assert_eq!(dep.to_string(), "sixm-db@>=1.0, <2");
    }

    #[test]
    fn rejects_malformed_requirement_with_key() {
        let err = DependencyReq::parse("core").unwrap_err();
        assert!(err.to_string().contains("dependencies"), "{err}");
        assert!(err.to_string().contains("name@semver-req"), "{err}");

        let err = DependencyReq::parse("Bad@^1").unwrap_err();
        assert!(err.to_string().contains("dependencies"), "{err}");

        let err = DependencyReq::parse("core@not-a-req").unwrap_err();
        assert!(err.to_string().contains("dependencies"), "{err}");
    }
}
