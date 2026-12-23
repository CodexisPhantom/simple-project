//! `sixm test`: the tests of a resource, without the game.

use std::io;
use std::path::Path;
use std::process::ExitCode;

use super::Done;

pub fn run(path: &Path) -> Done {
    let summary = sixm_spec::run(path, &mut io::stdout().lock())?;
    Ok(if summary.failed == 0 {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    })
}
