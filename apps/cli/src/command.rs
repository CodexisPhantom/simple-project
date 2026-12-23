//! The commands of `sixm`, each in a file of its own.

mod dev;
mod kvp;
mod lint;
mod new;
mod pack;
mod resmon;
mod test;
mod types;

use std::error::Error;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::process::ExitCode;

use sixm_resources::{ResourceName, Template};

/// How a command ends when nothing kept it from its work.
type Done = Result<ExitCode, Box<dyn Error>>;

/// What to do.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Command {
    New {
        name: ResourceName,
        template: Template,
    },
    Dev {
        path: PathBuf,
        resmon: SocketAddr,
    },
    Lint {
        path: PathBuf,
    },
    Test {
        path: PathBuf,
    },
    Pack {
        path: PathBuf,
        output: Option<PathBuf>,
    },
    Sign {
        path: PathBuf,
        key: PathBuf,
    },
    Types {
        path: PathBuf,
    },
    Resmon {
        json: bool,
        server: SocketAddr,
    },
    KvpDelete {
        resource: ResourceName,
        server: PathBuf,
    },
}

impl Command {
    pub fn run(self) -> Done {
        match self {
            Self::New { name, template } => new::run(&name, template),
            Self::Dev { path, resmon } => dev::run(&path, resmon),
            Self::Lint { path } => lint::run(&path),
            Self::Test { path } => test::run(&path),
            Self::Pack { path, output } => pack::pack(&path, output),
            Self::Sign { path, key } => pack::sign(&path, &key),
            Self::Types { path } => types::run(&path),
            Self::Resmon { json, server } => resmon::run(json, server),
            Self::KvpDelete { resource, server } => kvp::delete(&resource, &server),
        }
    }
}
