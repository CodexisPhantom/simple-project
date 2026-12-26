//! The command line of `sixm`.

use std::ffi::OsString;
use std::net::SocketAddr;
use std::path::PathBuf;

use sixm_resources::{ResourceName, Template};

use crate::command::Command;

pub const USAGE: &str = "\
usage: sixm <command>

  new <name> [--template basic|server|ui]  write a new resource into the folder <name>
  dev [path] [--resmon <address>]          run a server for a resource, or for a folder with a
                                           server.toml, and reload what is saved
  lint [path]                              say what is wrong with a resource
  test [path]                              run the tests of a resource, without the game
  pack [path] [-o <file>]                  write a resource into one .sixm file
  sign <path> -k <key file>                sign a folder or .sixm file; a key comes from
                                           `openssl rand -base64 32`
  types [path]                             write what an editor has to know, after each change of
                                           resource.toml
  resmon [--json] [--server <address>]     show what each resource of a `sixm dev` costs
  kvp delete <resource> [--server <folder>]  forget what a resource stored; stop the server first

[path] is the folder you are in when you leave it out.
";

/// Where `sixm dev` lets its server stream, and where `sixm resmon` looks.
const RESMON: ([u8; 4], u16) = ([127, 0, 0, 1], 30121);

/// Parses the arguments after the program name. `None` is a call for help.
pub fn parse(args: impl IntoIterator<Item = OsString>) -> Result<Option<Command>, String> {
    let mut words = Words::read(args)?;
    if words.flag("--help") || words.flag("-h") || words.plain.is_empty() {
        return Ok(None);
    }
    let here = || PathBuf::from(".");
    let name = words.plain.remove(0);
    let command = match name.to_str().unwrap_or_default() {
        "new" => Command::New {
            name: words.resource()?,
            template: match words.value("--template")? {
                Some(it) => template(&it)?,
                None => Template::default(),
            },
        },
        "dev" => Command::Dev {
            path: words.path().unwrap_or_else(here),
            resmon: words.address("--resmon")?,
        },
        "lint" => Command::Lint {
            path: words.path().unwrap_or_else(here),
        },
        "test" => Command::Test {
            path: words.path().unwrap_or_else(here),
        },
        "pack" => Command::Pack {
            path: words.path().unwrap_or_else(here),
            output: words.value("-o")?.map(PathBuf::from),
        },
        "sign" => Command::Sign {
            path: words.path().ok_or("sign needs a folder or a .sixm file")?,
            key: words.value("-k")?.ok_or("sign needs -k <key file>")?.into(),
        },
        "types" => Command::Types {
            path: words.path().unwrap_or_else(here),
        },
        "resmon" => Command::Resmon {
            json: words.flag("--json"),
            server: words.address("--server")?,
        },
        "kvp" => {
            if words.path() != Some("delete".into()) {
                return Err("kvp has one command: delete <resource>".to_owned());
            }
            Command::KvpDelete {
                resource: words.resource()?,
                server: words.value("--server")?.map_or_else(here, PathBuf::from),
            }
        }
        other => return Err(format!("there is no command `{other}`")),
    };
    words.end()?;
    Ok(Some(command))
}

fn template(name: &OsString) -> Result<Template, String> {
    let known = name.to_str().and_then(Template::parse);
    known.ok_or_else(|| {
        let names = Template::ALL.map(|(name, _)| name).join(", ");
        format!("there is no template {name:?}, only {names}")
    })
}

/// What is left of the command line.
struct Words {
    plain: Vec<OsString>,
    /// Flags, some with a value.
    flags: Vec<(String, Option<OsString>)>,
}

impl Words {
    /// Flags may stand anywhere, and both `--flag value` and `--flag=value` work.
    fn read(args: impl IntoIterator<Item = OsString>) -> Result<Self, String> {
        let (mut plain, mut flags) = (Vec::new(), Vec::new());
        let mut args = args.into_iter();
        while let Some(arg) = args.next() {
            let text = arg.to_string_lossy();
            if !text.starts_with('-') {
                plain.push(arg);
                continue;
            }
            let (flag, value) = match text.split_once('=') {
                Some((flag, value)) => (flag.to_owned(), Some(OsString::from(value))),
                None => (text.into_owned(), None),
            };
            let needs_value = !matches!(flag.as_str(), "--help" | "-h" | "--json");
            let value = value.or_else(|| needs_value.then(|| args.next()).flatten());
            if needs_value && value.as_ref().is_none_or(|it| it.is_empty()) {
                return Err(format!("{flag} needs a value"));
            }
            flags.push((flag, value));
        }
        Ok(Self { plain, flags })
    }

    fn flag(&mut self, name: &str) -> bool {
        let before = self.flags.len();
        self.flags.retain(|(flag, _)| flag != name);
        self.flags.len() < before
    }

    fn value(&mut self, name: &str) -> Result<Option<OsString>, String> {
        let mut found = self.flags.extract_if(.., |(flag, _)| flag == name);
        let value = found.next().and_then(|(_, value)| value);
        match found.next() {
            Some(_) => Err(format!("{name} is there twice")),
            None => Ok(value),
        }
    }

    fn address(&mut self, name: &str) -> Result<SocketAddr, String> {
        let Some(value) = self.value(name)? else {
            return Ok(RESMON.into());
        };
        let address = value.to_str().and_then(|it| it.parse().ok());
        address.ok_or_else(|| format!("{name} needs an address such as 127.0.0.1:30121"))
    }

    fn path(&mut self) -> Option<PathBuf> {
        (!self.plain.is_empty()).then(|| self.plain.remove(0).into())
    }

    fn resource(&mut self) -> Result<ResourceName, String> {
        let name = self.path().ok_or("the name of a resource is missing")?;
        ResourceName::parse(&name.to_string_lossy()).map_err(|error| error.to_string())
    }

    /// Whatever nobody asked for is a mistake.
    fn end(&self) -> Result<(), String> {
        let flags = self.flags.iter().map(|(flag, _)| flag.clone());
        let plain = self
            .plain
            .iter()
            .map(|it| it.to_string_lossy().into_owned());
        match flags.chain(plain).next() {
            Some(word) => Err(format!("what is `{word}` for?")),
            None => Ok(()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(line: &str) -> Result<Option<Command>, String> {
        parse(line.split_whitespace().map(Into::into))
    }

    #[test]
    fn flags_may_stand_anywhere() {
        let expected = Command::Pack {
            path: "phone".into(),
            output: Some("out.sixm".into()),
        };
        for line in [
            "pack phone -o out.sixm",
            "pack -o out.sixm phone",
            "pack -o=out.sixm phone",
        ] {
            assert_eq!(run(line), Ok(Some(expected.clone())), "{line}");
        }
    }

    #[test]
    fn what_is_left_out_has_a_default() {
        let here = PathBuf::from(".");
        assert_eq!(run("lint"), Ok(Some(Command::Lint { path: here })));
        let expected = Command::Resmon {
            json: true,
            server: RESMON.into(),
        };
        assert_eq!(run("resmon --json"), Ok(Some(expected)));
        assert_eq!(run(""), Ok(None));
        assert_eq!(run("lint --help"), Ok(None));
    }

    #[test]
    fn mistakes_are_named() {
        for (line, why) in [
            ("bake", "no command `bake`"),
            ("new", "name of a resource is missing"),
            ("new Phone", "must start with"),
            ("new phone --template big", "basic, server, ui"),
            ("sign a.sixm", "-k <key file>"),
            ("sign a.sixm -k", "-k needs a value"),
            ("lint a b", "`b`"),
            ("lint --fix=1", "`--fix`"),
            ("pack -o a -o b", "twice"),
            ("kvp list", "delete <resource>"),
            ("resmon --server here", "127.0.0.1:30121"),
        ] {
            let error = run(line).expect_err(line);
            assert!(error.contains(why), "{line}: {error}");
        }
    }
}
