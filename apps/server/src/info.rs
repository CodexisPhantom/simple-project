//! `GET /info.json`: what the server says of itself to anybody, on the TCP port with the number of
//! its UDP port. A web page may read it too.

use std::io;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use sixm_security::services::ServerInfo;
use sixm_security::services::info::INFO_PATH;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::Semaphore;

/// Answers at a time. More of them wait, and neither the game nor its players notice.
const ANSWERS: usize = 64;
/// How long one may take.
const PATIENCE: Duration = Duration::from_secs(5);
/// Longest request. A browser sends less than a tenth of it.
const MAX_REQUEST: usize = 8 * 1024;
/// The wait after a connection that could not be taken, such as when there are too many files open.
const PAUSE: Duration = Duration::from_millis(100);

/// Answers on `address`, forever.
pub async fn serve(
    address: SocketAddr,
    info: impl Fn() -> ServerInfo + Send + Sync + 'static,
) -> io::Result<()> {
    let listener = TcpListener::bind(address).await?;
    tracing::info!(%address, "GET {INFO_PATH} says what this server is");
    let (info, places) = (Arc::new(info), Arc::new(Semaphore::new(ANSWERS)));
    loop {
        let place = Arc::clone(&places).acquire_owned().await;
        let place = place.map_err(io::Error::other)?;
        let Ok((stream, _)) = listener.accept().await else {
            tokio::time::sleep(PAUSE).await;
            continue;
        };
        let info = Arc::clone(&info);
        tokio::spawn(async move {
            // Whoever is slow or gone gets nothing.
            let _ = tokio::time::timeout(PATIENCE, answer(stream, &*info)).await;
            drop(place);
        });
    }
}

async fn answer(mut stream: TcpStream, info: &impl Fn() -> ServerInfo) -> io::Result<()> {
    let mut request = Vec::with_capacity(1024);
    let mut searched = 0;
    while !has_end(&request, searched) {
        searched = request.len();
        if request.len() > MAX_REQUEST || stream.read_buf(&mut request).await? == 0 {
            return Ok(());
        }
    }
    let line = request.split(|&byte| byte == b'\r').next();
    let line = String::from_utf8_lossy(line.unwrap_or_default());
    let mut words = line.split(' ');
    let (method, target) = (words.next(), words.next().unwrap_or_default());
    let path = target.split('?').next();
    let (status, body) = match (method, path) {
        (Some("GET"), Some(INFO_PATH)) => ("200 OK", serde_json::to_string(&info())?),
        (Some("GET"), _) => ("404 Not Found", "{}".to_owned()),
        _ => ("405 Method Not Allowed", "{}".to_owned()),
    };
    let answer = format!(
        "HTTP/1.1 {status}\r\ncontent-type: application/json\r\ncontent-length: {}\r\n\
         access-control-allow-origin: *\r\nallow: GET\r\ncache-control: no-store\r\n\
         x-content-type-options: nosniff\r\nconnection: close\r\n\r\n{body}",
        body.len()
    );
    stream.write_all(answer.as_bytes()).await?;
    stream.shutdown().await
}

/// Whether the empty line that ends a request is in it. Only what is new is searched, since a
/// stranger may send one byte at a time.
fn has_end(request: &[u8], searched: usize) -> bool {
    // The end may begin in what was searched before.
    let new = &request[searched.saturating_sub(3)..];
    new.windows(4).any(|end| end == b"\r\n\r\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_request_that_comes_byte_by_byte_is_searched_once() {
        let request = b"GET /info.json HTTP/1.1\r\n\r\n";
        for read in 0..request.len() {
            assert!(!has_end(&request[..read], read.saturating_sub(1)));
        }
        assert!(has_end(request, request.len() - 1));
        // An end that was there before the last read is not looked for again.
        assert!(!has_end(b"\r\n\r\nand more", 8));
    }
}
