//! `sixm new`: a resource to begin with.

use std::path::Path;
use std::process::ExitCode;

use sixm_resources::{ResourceName, Template, scaffold};

use super::Done;

pub fn run(name: &ResourceName, template: Template) -> Done {
    scaffold(Path::new(name.as_str()), name, template)?;
    println!("{name} is ready: `sixm dev {name}` runs it, and starts it again when you save");
    Ok(ExitCode::SUCCESS)
}
