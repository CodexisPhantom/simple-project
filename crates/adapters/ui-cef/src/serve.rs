//! What a request of a page gets: the rules of ui.md §2, without a type of CEF.
//!
//! Everything that is not listed here is refused. Which files a page declares is not known here: the
//! client, which holds the package, checks that (ui.md §8).

use sixm_ui::is_valid_resource_name;

/// The end of the host of every page.
const HOST_END: &str = ".sixm";
/// Before the name of a callback.
const CALLBACK: &str = "__callback/";

/// What a URL asks for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Target<'a> {
    /// `data:`, `blob:` and `about:blank`: Chromium loads them itself and nothing leaves the machine.
    Pass,
    /// Anything else that is not the origin of a page. It is ended before a socket is opened.
    Abort,
    /// A URL of an origin of ours with a path that no file can have.
    NotFound,
    /// A file of `resource`. `app` is the host page's own.
    File {
        /// The resource, from the host.
        resource: &'a str,
        /// The path in its package.
        path: String,
    },
    /// What a page asks its script, `POST` only (ui.md §6).
    Callback {
        /// The resource, from the host.
        resource: &'a str,
        /// The callback it names. Not yet checked.
        name: String,
    },
}

/// Reads `url`. Chromium hands it over in its canonical form; this does not rely on that.
pub fn target(url: &str) -> Target<'_> {
    if url.starts_with("data:") || url.starts_with("blob:") || url == "about:blank" {
        return Target::Pass;
    }
    // Scheme and host are written one way only, so a user, a port or an odd spelling is refused.
    let Some((host, rest)) = url
        .strip_prefix("https://")
        .and_then(|it| it.split_once('/'))
    else {
        return Target::Abort;
    };
    let Some(resource) = host
        .strip_suffix(HOST_END)
        .filter(|it| *it == "app" || is_valid_resource_name(it))
    else {
        return Target::Abort;
    };
    let path = rest.split(['?', '#']).next().unwrap_or_default();
    let Some(path) = decode(path) else {
        return Target::NotFound;
    };
    match path.strip_prefix(CALLBACK) {
        Some(name) => Target::Callback {
            resource,
            name: name.to_owned(),
        },
        None => Target::File { resource, path },
    }
}

/// What a request of a document gets. `asker` is the origin or a URL of the document that asks, as
/// the browser process knows it, and empty or `null` for none.
///
/// A document loads from its own origin only. The one other way: the host page loads the page of a
/// resource into a frame, which is a navigation.
pub fn decide<'a>(url: &'a str, asker: &str, is_navigation: bool) -> Target<'a> {
    let target = target(url);
    let (resource, is_file) = match &target {
        Target::File { resource, .. } => (*resource, true),
        Target::Callback { resource, .. } => (*resource, false),
        Target::Pass | Target::Abort | Target::NotFound => return target,
    };
    let host = asker
        .strip_prefix("https://")
        .and_then(|it| it.split('/').next());
    let asks = host.and_then(|it| it.strip_suffix(HOST_END));
    let is_own = asks == Some(resource);
    let is_frame = is_navigation && is_file && asks == Some("app") && resource != "app";
    // The browser's own load of the host page.
    let is_start = is_navigation && is_file && resource == "app" && matches!(asker, "" | "null");
    if is_own || is_frame || is_start {
        target
    } else {
        Target::Abort
    }
}

/// The URL of the host page.
pub const HOST_URL: &str = "https://app.sixm/host.html";

/// Whether a frame that shows `current` may go to `url`. The top frame shows the host page and
/// nothing else. The frame of a resource stays in its origin. What a new frame may load is
/// [`decide`]'s rule.
pub fn may_navigate(current: &str, url: &str, is_top: bool) -> bool {
    if is_top {
        return url == HOST_URL;
    }
    let Target::File { resource, .. } = target(url) else {
        return false;
    };
    if resource == "app" {
        return false;
    }
    let is_new = current.is_empty() || current == "about:blank";
    is_new || matches!(target(current), Target::File { resource: shown, .. } if shown == resource)
}

/// The URL of a file of a resource: [`target`] gives back `resource` and `path`.
pub fn url(resource: &str, path: &str) -> String {
    let mut url = format!("https://{resource}{HOST_END}/");
    for byte in path.bytes() {
        if byte.is_ascii_alphanumeric() || b"-._~/".contains(&byte) {
            url.push(char::from(byte));
        } else {
            url.push('%');
            for digit in [byte >> 4, byte & 0xf] {
                url.extend(char::from_digit(u32::from(digit), 16));
            }
        }
    }
    url
}

/// The path of a file from the path of a URL: percent escapes resolved, and `None` for everything
/// that could name something outside a package or one file in two ways.
fn decode(path: &str) -> Option<String> {
    let mut out = Vec::with_capacity(path.len());
    let mut bytes = path.bytes();
    while let Some(byte) = bytes.next() {
        let byte = if byte == b'%' {
            let digit = |it: Option<u8>| char::from(it?).to_digit(16);
            let decoded = u8::try_from(digit(bytes.next())? * 16 + digit(bytes.next())?).ok()?;
            // A separator that was hidden from whoever resolved the dot segments.
            if decoded == b'/' {
                return None;
            }
            decoded
        } else {
            byte
        };
        out.push(byte);
    }
    let out = String::from_utf8(out).ok()?;
    let is_plain = !out.contains(['\\', ':', '\0'])
        && out
            .split('/')
            .all(|it| !it.is_empty() && it != "." && it != "..");
    is_plain.then_some(out)
}

/// The `Content-Type` of a file, after its extension.
pub fn content_type(path: &str) -> &'static str {
    let extension = path.rsplit_once('.').map_or("", |(_, it)| it);
    match extension.to_ascii_lowercase().as_str() {
        "html" => "text/html",
        "css" => "text/css",
        "js" | "mjs" => "text/javascript",
        "json" => "application/json",
        "wasm" => "application/wasm",
        "png" => "image/png",
        "jpg" => "image/jpeg",
        "svg" => "image/svg+xml",
        "woff2" => "font/woff2",
        _ => "application/octet-stream",
    }
}

/// The `Cache-Control` of every answer. A URL does not name the version of its package, so nothing
/// that is kept under it may outlive the answer: not over a restart of the resource, not on another
/// server with a resource of the same name. The bytes are in memory anyway.
pub const CACHE_CONTROL: &str = "no-store";

/// The `Content-Security-Policy` of every answer to a resource (ui.md §2). Its own origin only:
/// `connect-src 'self'` is what its callbacks need, and it opens no socket.
pub const PAGE_POLICY: &str = "default-src 'none'; script-src 'self'; \
     style-src 'self' 'unsafe-inline'; img-src 'self' data:; connect-src 'self'";
/// That of the host page, which holds the frames of the resources and nothing else. Where a frame goes
/// is for [`may_navigate`]: what a policy stops loses its page to an error page of Chromium.
pub const HOST_POLICY: &str =
    "default-src 'none'; script-src 'self'; style-src 'unsafe-inline'; frame-src * data: blob:";
