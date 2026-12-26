//! The codegen pipeline: parse `wit/api`, validate metadata and names, render, then write the
//! committed outputs or compare them with `--check`.

use std::fmt;
use std::path::{Path, PathBuf};

use anyhow::Result;

use self::golden::GeneratedFile;
use self::lua_names::NameMap;
use self::source::Source;
use self::wit_model::{Finding, WitModel};

mod docs_md;
pub mod golden;
pub mod lua_names;
mod luau_stub;
mod luau_types;
pub mod rust_api;
mod rust_glue;
mod rust_types;
mod source;
#[cfg(test)]
mod tests;
mod type_defs;
pub mod wit_model;

pub fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_else(|| PathBuf::from("."))
}

#[derive(Debug)]
struct FindingsError {
    findings: Vec<Finding>,
}

impl fmt::Display for FindingsError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("codegen validation failed:")?;
        for finding in &self.findings {
            write!(formatter, "\n{finding}")?;
        }
        Ok(())
    }
}

impl std::error::Error for FindingsError {}

fn findings_error(findings: Vec<Finding>) -> anyhow::Error {
    FindingsError { findings }.into()
}

/// Render every output, sorted by path so writes and diffs are deterministic.
pub fn render(model: &WitModel, capabilities: &NameMap, names: &NameMap) -> Vec<GeneratedFile> {
    let source = Source::new(model, capabilities, names);
    let mut files = rust_api::render(&source);
    files.push(rust_types::render(&source));
    files.extend(rust_glue::render(&source));
    files.extend(luau_stub::render(&source));
    files.extend(docs_md::render(&source));
    files.sort_by(|left, right| left.path.cmp(&right.path));
    files
}

/// Parse, validate, render, and then write or check the generated files.
pub fn run(root: &Path, check: bool) -> Result<()> {
    let model = wit_model::parse(root).map_err(findings_error)?;
    let capabilities = NameMap::load(root, "wit/capabilities.toml")
        .map_err(|finding| findings_error(vec![finding]))?;
    let lua_names = NameMap::load(root, "wit/lua-names.toml")
        .map_err(|finding| findings_error(vec![finding]))?;

    let mut findings = wit_model::validate(&model, &capabilities, &lua_names);
    findings.extend(wit_model::validate_schema_version(root, &model));
    findings.sort_by(|left, right| {
        (&left.path, left.line, &left.message).cmp(&(&right.path, right.line, &right.message))
    });
    findings.dedup();
    if !findings.is_empty() {
        return Err(findings_error(findings));
    }

    let outputs = render(&model, &capabilities, &lua_names);
    let size_findings = wit_model::validate_generated(&outputs);
    if !size_findings.is_empty() {
        return Err(findings_error(size_findings));
    }

    let api_functions = rust_api::api_function_count(&outputs);
    let wit_functions: usize = model
        .interfaces
        .iter()
        .map(|interface| interface.functions.len())
        .sum();

    if check {
        golden::check(root, &outputs).map_err(anyhow::Error::new)?;
        println!(
            "codegen: {api_functions} functions in {}",
            rust_api::API_PATH
        );
        println!("codegen: up to date ({wit_functions} WIT functions)");
    } else {
        golden::write(root, &outputs)?;
        for file in &outputs {
            println!("codegen: wrote {}", file.path);
        }
        println!(
            "codegen: {api_functions} functions in {}",
            rust_api::API_PATH
        );
        println!(
            "codegen: {wit_functions} WIT functions, {} capabilities",
            capability_count(&capabilities)
        );
    }
    Ok(())
}

/// Capabilities that no line of `wit/capabilities.toml` names, because the host asks for them only
/// for some arguments: `GetConvar` of a secret one.
const ASKED_BY_THE_HOST: [&str; 1] = ["convar.read"];

fn capability_count(capabilities: &NameMap) -> usize {
    let mut values: Vec<&str> = capabilities
        .iter()
        .map(|(_, entry)| entry.value.as_str())
        .filter(|value| *value != "none")
        .chain(ASKED_BY_THE_HOST)
        .collect();
    values.sort_unstable();
    values.dedup();
    values.len()
}
