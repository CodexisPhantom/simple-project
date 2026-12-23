//! Services that listen on this machine and know what a test tells them.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;

/// One request: `head` has the first line and the headers in lower case.
pub struct Asked {
    pub path: String,
    pub head: String,
    /// Empty for a zip.
    pub body: String,
    pub is_zip: bool,
}

/// Goes away with this value.
pub struct Services {
    pub address: String,
    /// The first words of every request, such as `POST /v1/sessions`.
    pub asked: Arc<Mutex<Vec<String>>>,
    is_gone: Arc<AtomicBool>,
}

impl Services {
    /// `answer` gives the status and the body for each request.
    pub fn new(mut answer: impl FnMut(&Asked) -> (u16, Vec<u8>) + Send + 'static) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("a port");
        let address = format!("http://{}", listener.local_addr().expect("an address"));
        let is_gone = Arc::new(AtomicBool::new(false));
        let is_over = Arc::clone(&is_gone);
        let asked = Arc::new(Mutex::new(Vec::new()));
        let heard = Arc::clone(&asked);
        thread::spawn(move || {
            for stream in listener.incoming() {
                if is_over.load(Ordering::SeqCst) {
                    return;
                }
                let mut stream = stream.expect("a launcher");
                let request = read(&stream);
                let method = request.head.split(' ').next().unwrap_or_default();
                let line = format!("{} {}", method.to_uppercase(), request.path);
                heard.lock().expect("the requests").push(line);
                let (status, body) = answer(&request);
                let head = format!(
                    "HTTP/1.1 {status} x\r\ncontent-length: {}\r\nconnection: close\r\n\r\n",
                    body.len()
                );
                let answer = [head.as_bytes(), &body].concat();
                stream.write_all(&answer).expect("sent");
            }
        });
        Self {
            address,
            asked,
            is_gone,
        }
    }

    pub fn stop(&self) {
        self.is_gone.store(true, Ordering::SeqCst);
        // It waits for a connection, and this one is the last.
        let _ = TcpStream::connect(self.address.trim_start_matches("http://"));
    }
}

impl Drop for Services {
    fn drop(&mut self) {
        self.stop();
    }
}

fn read(stream: &TcpStream) -> Asked {
    let mut reader = BufReader::new(stream);
    let mut head = String::new();
    while !head.ends_with("\r\n\r\n") {
        let read = reader.read_line(&mut head).expect("a line");
        assert_ne!(read, 0, "a whole request");
    }
    let path = head.split(' ').nth(1).expect("a path").to_owned();
    let head = head.to_lowercase();
    let length = head.split("content-length: ").nth(1);
    let length = length.map_or(0, |it| it.lines().next().unwrap().parse().unwrap());
    let mut body = vec![0; length];
    reader.read_exact(&mut body).expect("a body");
    Asked {
        path,
        head,
        is_zip: body.starts_with(b"PK"),
        body: String::from_utf8(body).unwrap_or_default(),
    }
}
