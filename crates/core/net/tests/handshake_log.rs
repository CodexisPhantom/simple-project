//! What a refusal leaves in the log.
//!
//! A program of its own: a test beside it could register the log line while this one installs its
//! subscriber, and then the line would stay off.

mod server;

use std::io::{self, Write};
use std::sync::{Arc, Mutex};

use server::{Server, hello};
use sixm_net::NetConfig;
use sixm_proto::{Hello, ProtocolVersion};

#[derive(Clone, Default)]
struct Log(Arc<Mutex<Vec<u8>>>);

impl Write for Log {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0.lock().expect("log").extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// networking.md §11: the player and the operator read the same sentence.
#[tokio::test]
async fn a_version_mismatch_is_logged_with_the_text_the_client_gets() {
    let log = Log::default();
    let writer = log.clone();
    let subscriber = tracing_subscriber::fmt()
        .with_ansi(false)
        .with_writer(move || writer.clone())
        .finish();
    // The test runtime is single-threaded, so the server's side runs under this guard too.
    let _guard = tracing::subscriber::set_default(subscriber);

    let mut server = Server::start(NetConfig::default()).await;
    let stale = Hello {
        protocol: ProtocolVersion { major: 0, minor: 2 },
        ..hello("stale")
    };
    let (reject, ..) = server.refused(&stale).await;
    assert_eq!(
        reject.message,
        "SixM protocol mismatch: server speaks 0.1 (bitcode 0.6), \
         this client speaks 0.2 (bitcode 0.6).\n\
         Update the client with the SixM Launcher. Server limit: 8."
    );

    let logged = String::from_utf8(log.0.lock().expect("log").clone()).expect("UTF-8");
    let warning = &logged[logged.find("WARN").expect("one warning")..];
    for field in [
        "SixM protocol mismatch: server speaks 0.1 (bitcode 0.6), this client speaks 0.2",
        "session=0",
        "peer=127.0.0.1:",
        "server_protocol=0.1",
        "client_protocol=0.2",
    ] {
        assert!(warning.contains(field), "missing `{field}` in: {warning}");
    }
}
