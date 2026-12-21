//! The codegen pipeline: parse `wit/api`, validate metadata and names, render, then write the
//! committed outputs or compare them with `--check`.

use std::fmt;
use std::path::{Path, PathBuf};

use anyhow::Result;

use self::wit_model::Finding;

pub mod golden;
pub mod lua_names;
pub mod rust_glue;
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

/// Parse, validate, render, and then write or check the generated files.
pub fn run(root: &Path, check: bool) -> Result<()> {
    let model = wit_model::parse(root).map_err(findings_error)?;
    let capabilities = lua_names::NameMap::load(root, "wit/capabilities.toml")
        .map_err(|finding| findings_error(vec![finding]))?;
    let lua_names = lua_names::NameMap::load(root, "wit/lua-names.toml")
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

    let outputs = rust_glue::render(&model, &capabilities);
    let size_findings = wit_model::validate_generated(&outputs);
    if !size_findings.is_empty() {
        return Err(findings_error(size_findings));
    }

    let api_functions = rust_glue::api_function_count(&outputs);
    let wit_functions: usize = model
        .interfaces
        .iter()
        .map(|interface| interface.functions.len())
        .sum();

    if check {
        golden::check(root, &outputs).map_err(anyhow::Error::new)?;
        println!(
            "codegen: {api_functions} functions in {}",
            rust_glue::API_PATH
        );
        println!("codegen: up to date ({wit_functions} WIT functions)");
    } else {
        golden::write(root, &outputs)?;
        for file in &outputs {
            println!("codegen: wrote {}", file.path);
        }
        println!(
            "codegen: {api_functions} functions in {}",
            rust_glue::API_PATH
        );
        println!(
            "codegen: {wit_functions} WIT functions, {} capabilities",
            capability_count(&capabilities)
        );
    }
    Ok(())
}

fn capability_count(capabilities: &lua_names::NameMap) -> usize {
    let mut values: Vec<&str> = capabilities
        .iter()
        .map(|(_, entry)| entry.value.as_str())
        .filter(|value| *value != "none")
        .collect();
    values.sort_unstable();
    values.dedup();
    values.len()
}
