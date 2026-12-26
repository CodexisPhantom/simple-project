//! What the game and the browser in `sixm-ui-helper` say to each other, and how it is framed.
//!
//! A frame is the two lengths, then a header of JSON, then raw bytes: a message of a page or a piece
//! of a file. Both lengths are checked before anything of them is read, so neither side can make the
//! other one allocate more than [`MAX_HEADER`] and [`MAX_BODY`]. A header of a kind that is not
//! listed here ends the connection, like everything else that does not fit.

use std::io::{self, Read, Write};

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use sixm_ui::UiInput;

/// The version of this conversation. The helper comes with the browser bundle and the client does
/// not, so the two can differ: then the bundle has to be repaired.
///
/// It is part of the version of the bundle, `<CEF>+<this>` (ui.md §8), so a player gets a new one when
/// it changes. Raise it also when a changed helper has to reach players who already have this CEF,
/// as for a security fix.
pub const PROTOCOL: u32 = 4;
/// The most bytes of a header.
pub const MAX_HEADER: usize = 16 * 1024;
/// The most bytes after a header. A larger file goes in pieces.
pub const MAX_BODY: usize = 1024 * 1024;

/// The `detail` of [`FromHelper::Failed`] for page 0 when a restricted token restricts nothing, so
/// that there are no pages ([`sandbox`](crate::sandbox)).
pub const NO_SANDBOX: &str = "sandbox_not_enforced";
/// The same on Linux, where the sandbox stands on user namespaces: a program of a user may make none
/// here.
pub const NO_USER_NAMESPACES: &str = "user_namespaces_forbidden";

/// What the client says.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum ToHelper {
    /// The first frame: how to start the browser and its host page.
    Start {
        /// [`PROTOCOL`] of the client.
        protocol: u32,
        /// CEF's `cef_log_severity_t`, after the log level of the client.
        log_severity: u8,
        /// Most paints in a second.
        max_fps: u32,
        /// The LUID of the game's graphics adapter, `HighPart` in the upper half. The browser draws
        /// on it, or the game cannot open its textures. 0: whichever the system takes, for a test
        /// without a game.
        adapter: u64,
    },
    /// Loads the page of a resource.
    Create {
        /// The page.
        page: u32,
        /// Its resource, the host of its URL.
        resource: String,
        /// The file of the page in the package.
        path: String,
        /// Whether nothing of it is cached.
        dev: bool,
    },
    /// Removes a page.
    Destroy {
        /// The page.
        page: u32,
    },
    /// Shows or hides a page, in CSS pixels.
    Show {
        /// The page.
        page: u32,
        /// Whether it is seen.
        visible: bool,
        /// Left edge.
        x: f32,
        /// Top edge.
        y: f32,
        /// Width.
        width: f32,
        /// Height.
        height: f32,
        /// What is above what.
        z: u8,
    },
    /// The body is a message of the script for its page.
    Send {
        /// The page.
        page: u32,
    },
    /// The body answers what the page asked with [`FromHelper::Callback`].
    Reply {
        /// The page.
        page: u32,
        /// The number of its question.
        request: u32,
    },
    /// The client is done with a texture: the game no longer reads it, so the helper may paint
    /// into it again, or, for one that it named with [`FromHelper::Dropped`], the client has its
    /// copy of the handle and the helper may close its own. A number the helper does not know, or
    /// one that is free already, is nothing (ui.md §3).
    Release {
        /// The number of the texture.
        texture: u64,
    },
    /// Gives a page the keyboard and the mouse.
    Focus {
        /// The page. 0: none.
        page: u32,
    },
    /// What the player did, for the page that has the focus.
    Input {
        /// The page.
        page: u32,
        /// In CSS pixels of the page.
        input: UiInput,
    },
    /// Most paints in a second from now on.
    FrameRate {
        /// Paints.
        fps: u32,
    },
    /// The picture has another size.
    Resize {
        /// Width in CSS pixels.
        width: f32,
        /// Height in CSS pixels.
        height: f32,
        /// Device scale factor.
        scale: f32,
    },
    /// The body is a piece of the file that [`FromHelper::File`] asked for.
    File {
        /// The number of the question.
        request: u32,
        /// Whether the package of the page has such a file.
        found: bool,
        /// Whether another piece follows.
        more: bool,
    },
}

/// What the helper says. None of it is believed before it is checked.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum FromHelper {
    /// The first frame.
    Hello {
        /// [`PROTOCOL`] of the helper.
        protocol: u32,
    },
    /// It still works. Twice a second.
    Alive,
    /// A page has loaded. Page 0 is the host page.
    Loaded {
        /// The page.
        page: u32,
    },
    /// A page cannot be shown. Page 0: there is no browser.
    Failed {
        /// The page.
        page: u32,
        /// Why, for the log.
        detail: String,
    },
    /// The renderer of a page is gone.
    Crashed {
        /// The page.
        page: u32,
    },
    /// The page that has the focus answers: its renderer's main thread took a message of the helper
    /// and answered it, which script of a page cannot do in its place.
    Renewed {
        /// The page.
        page: u32,
    },
    /// A line for the client's log: what a page wrote to its console, or what it was refused.
    Log {
        /// The line.
        text: String,
    },
    /// The browser wants a file of the package of a page.
    File {
        /// A number for the answer.
        request: u32,
        /// The page.
        page: u32,
        /// The path below the origin of the page, without the first `/`.
        path: String,
    },
    /// A page posted the body to `/__callback/<name>`.
    Callback {
        /// A number for the answer.
        request: u32,
        /// The page.
        page: u32,
        /// The callback it names.
        name: String,
    },
    /// The whole view is in a texture of the helper's, and the GPU is done writing it.
    Painted {
        /// The helper's number of the texture. It keeps it as long as it keeps the texture.
        texture: u64,
        /// Its shared NT handle in the helper's process.
        handle: u32,
        /// Counts the pictures.
        number: u32,
        /// How many [`ToHelper::Show`] and [`ToHelper::Resize`] the helper had handled when it
        /// painted this.
        after: u32,
    },
    /// The helper paints into this texture no more: the view has another size.
    Dropped {
        /// Its number.
        texture: u64,
    },
    /// CEF painted on the CPU, which is not shown (ui.md §3).
    CpuPaint {
        /// The page.
        page: u32,
    },
}

/// Writes one frame.
pub fn write(to: &mut impl Write, header: &impl Serialize, body: &[u8]) -> io::Result<()> {
    to.write_all(&frame(header, body)?)?;
    to.flush()
}

/// One frame as its bytes. A header or a body that is too long is an error.
pub fn frame(header: &impl Serialize, body: &[u8]) -> io::Result<Vec<u8>> {
    let header = serde_json::to_vec(header).map_err(io::Error::other)?;
    if header.len() > MAX_HEADER || body.len() > MAX_BODY {
        return Err(invalid("a frame is too long to send"));
    }
    let mut frame = Vec::with_capacity(8 + header.len() + body.len());
    // Both fit, they were checked above.
    frame.extend((header.len() as u32).to_le_bytes());
    frame.extend((body.len() as u32).to_le_bytes());
    frame.extend(header);
    frame.extend(body);
    Ok(frame)
}

/// Reads one frame. Any error ends the conversation: what follows cannot be found again.
pub fn read<M: DeserializeOwned>(from: &mut impl Read) -> io::Result<(M, Vec<u8>)> {
    let mut start = [0; 8];
    from.read_exact(&mut start)?;
    let [a, b, c, d, e, f, g, h] = start;
    let header = u32::from_le_bytes([a, b, c, d]) as usize;
    let body = u32::from_le_bytes([e, f, g, h]) as usize;
    if header > MAX_HEADER || body > MAX_BODY {
        return Err(invalid("a frame claims to be too long"));
    }
    let mut bytes = vec![0; header];
    from.read_exact(&mut bytes)?;
    let header = serde_json::from_slice(&bytes).map_err(|_| invalid("a header makes no sense"))?;
    let mut bytes = vec![0; body];
    from.read_exact(&mut bytes)?;
    Ok((header, bytes))
}

fn invalid(why: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, why)
}

#[cfg(test)]
mod tests {
    use std::io::ErrorKind;

    use super::{FromHelper, MAX_BODY, MAX_HEADER, read, write};

    fn refused(bytes: &[u8]) -> ErrorKind {
        read::<FromHelper>(&mut &*bytes).unwrap_err().kind()
    }

    fn frame(header: &[u8], body: &[u8]) -> Vec<u8> {
        let mut out = (header.len() as u32).to_le_bytes().to_vec();
        out.extend((body.len() as u32).to_le_bytes());
        out.extend(header);
        out.extend(body);
        out
    }

    #[test]
    fn a_frame_comes_out_as_it_went_in() {
        let message = FromHelper::Callback {
            request: 3,
            page: 1,
            name: "close".to_owned(),
        };
        let mut bytes = Vec::new();
        write(&mut bytes, &message, b"{}").unwrap();
        write(&mut bytes, &FromHelper::Alive, b"").unwrap();
        let mut rest = bytes.as_slice();
        assert_eq!(read(&mut rest).unwrap(), (message, b"{}".to_vec()));
        assert_eq!(read(&mut rest).unwrap(), (FromHelper::Alive, Vec::new()));
        assert!(rest.is_empty());
    }

    #[test]
    fn a_claimed_length_is_checked_before_anything_is_read() {
        for (header, body) in [
            (MAX_HEADER + 1, 0),
            (0, MAX_BODY + 1),
            (u32::MAX as usize, 0),
        ] {
            let mut bytes = (header as u32).to_le_bytes().to_vec();
            bytes.extend((body as u32).to_le_bytes());
            // Nothing follows: reading it would end in `UnexpectedEof`.
            assert_eq!(refused(&bytes), ErrorKind::InvalidData, "{header} {body}");
        }
    }

    #[test]
    fn what_is_no_header_ends_it() {
        assert_eq!(
            refused(&frame(b"{\"Shutdown\":{}}", b"")),
            ErrorKind::InvalidData
        );
        assert_eq!(
            refused(&frame(b"{\"Loaded\":{\"page\":-1}}", b"")),
            ErrorKind::InvalidData
        );
        assert_eq!(refused(&frame(b"not json", b"")), ErrorKind::InvalidData);
        assert_eq!(refused(&frame(b"{}", b"")), ErrorKind::InvalidData);
        assert_eq!(refused(b"\x01\0"), ErrorKind::UnexpectedEof);
    }

    #[test]
    fn too_much_is_not_sent() {
        let body = vec![0; MAX_BODY + 1];
        assert!(write(&mut Vec::new(), &FromHelper::Alive, &body).is_err());
    }
}
