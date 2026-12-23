//! `sixm://` links: who opens them, and how one reaches a launcher that already runs (launcher.md
//! §9.3).
//!
//! A link is the text of a web page all the way. It is passed on as it came and parsed by whoever acts
//! on it, whatever the process before has checked.

use std::fs::{self, File};
use std::io::{self, Read};
use std::path::Path;

use crate::platform;

const SCHEME: &str = "sixm";
/// The file in the folder of SixM by which a second launcher speaks to the first. The folder belongs
/// to the user alone, so nobody else can put one there.
const FORWARD_FILE: &str = "link.txt";
/// No address is longer than this with its scheme (see [`crate::target`]).
const MAX_LINK: usize = 300;

/// Lets `program` open the links of this user. Needs no administrator, and changes nothing when it
/// already does. Only Windows has a place for it so far.
pub fn register(program: &Path) -> io::Result<()> {
    platform::register_links(SCHEME, &command(program))
}

/// Takes the links away again, unless another program has them by now.
pub fn unregister(program: &Path) -> io::Result<()> {
    platform::unregister_links(SCHEME, &command(program))
}

/// Windows puts the link where `%1` is. In quotes, so that it stays one argument.
fn command(program: &Path) -> String {
    format!("\"{}\" \"%1\"", program.display())
}

/// Hands `link` to the launcher whose data is in `folder`. An empty one only asks it to come forward.
pub fn forward(folder: &Path, link: &str) -> io::Result<()> {
    // Cut to size it could be the address of another server.
    let link = if link.len() > MAX_LINK {
        "sixm://"
    } else {
        link
    };
    let new = folder.join(format!("{FORWARD_FILE}.{}", std::process::id()));
    fs::write(&new, link)?;
    fs::rename(&new, folder.join(FORWARD_FILE))
}

/// Takes what another launcher has handed over, at most once.
pub fn receive(folder: &Path) -> Option<String> {
    let path = folder.join(FORWARD_FILE);
    let file = File::open(&path).ok()?;
    let mut bytes = Vec::new();
    let read = file.take(MAX_LINK as u64 + 1).read_to_end(&mut bytes);
    // Gone first: a link that comes back again and again would be worse than a lost one.
    fs::remove_file(&path).ok()?;
    read.ok()?;
    if bytes.len() > MAX_LINK {
        return None;
    }
    String::from_utf8(bytes).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folder(name: &str) -> std::path::PathBuf {
        let id = std::process::id();
        let folder = std::env::temp_dir().join(format!("sixm-links-{name}-{id}"));
        fs::create_dir_all(&folder).expect("a folder");
        folder
    }

    #[test]
    fn a_link_arrives_once() {
        let folder = folder("once");
        assert_eq!(receive(&folder), None);
        for link in ["sixm://play.example.net", "", "sixm://a\"b --apply-update"] {
            forward(&folder, link).expect("sent");
            assert_eq!(receive(&folder).as_deref(), Some(link));
            assert_eq!(receive(&folder), None);
        }
        forward(&folder, "sixm://one").expect("sent");
        forward(&folder, "sixm://two").expect("sent");
        assert_eq!(
            receive(&folder).as_deref(),
            Some("sixm://two"),
            "the newest"
        );
        assert_eq!(fs::read_dir(&folder).expect("a folder").count(), 0);
    }

    #[test]
    fn a_link_that_is_too_long_never_becomes_another_one() {
        let folder = folder("long");
        let long = format!("sixm://{}", "a".repeat(MAX_LINK));
        forward(&folder, &long).expect("sent");
        assert_eq!(receive(&folder).as_deref(), Some("sixm://"));
        // Not from us.
        fs::write(folder.join(FORWARD_FILE), long).expect("a file");
        assert_eq!(receive(&folder), None);
        assert!(!folder.join(FORWARD_FILE).exists());
    }

    #[test]
    fn the_link_is_one_argument_of_the_program() {
        let program = Path::new(r"C:\Program Files\SixM\sixm-launcher.exe");
        let expected = r#""C:\Program Files\SixM\sixm-launcher.exe" "%1""#;
        assert_eq!(command(program), expected);
    }
}
