//! A client of the real server that reads and writes the control stream, and holds nothing back.

use std::sync::Arc;
use std::time::Duration;

use sixm_net::handshake::{JoinError, join};
use sixm_net::{
    CertificateVerifier, Closed, ConnectionLike, NetConfig, QuinnConnection, QuinnTransport,
    Stream, StreamReader, StreamWriter, Transport,
};
use sixm_proto::limits::MAX_CONTROL_FRAME;
use sixm_proto::{
    ControlMessage, Hello, PINNED_BITCODE_WIRE, PROTOCOL, Welcome, alpn, read_control,
};

/// Longer than anything takes that a test waits for.
const PATIENCE: Duration = Duration::from_secs(10);

/// The server sends one per second whatever happens, so a wait for anything else would never end.
const HEARTBEATS: u32 = 20;

struct AnyCertificate;

impl CertificateVerifier for AnyCertificate {
    fn verify(&self, _: &[u8]) -> Result<(), String> {
        Ok(())
    }
}

pub struct Client {
    pub session: u32,
    pub welcome: Welcome,
    conn: QuinnConnection,
    stream: Stream,
    /// The heartbeats since it heard anything else.
    heartbeats: u32,
}

impl Client {
    pub async fn join(address: &str, name: &str) -> Self {
        let joined = Self::greet(address, Some(name), None).await;
        joined.expect("joined")
    }

    /// Joins with a name or a ticket, or hears why not.
    pub async fn greet(
        address: &str,
        name: Option<&str>,
        ticket: Option<Vec<u8>>,
    ) -> Result<Self, JoinError> {
        let transport = QuinnTransport::client(NetConfig::default(), Arc::new(AnyCertificate));
        let address = address.parse().expect("an address");
        let conn = transport.expect("client").connect(address, alpn()).await;
        let conn = conn.expect("connect");
        let hello = Hello {
            protocol: PROTOCOL,
            bitcode: PINNED_BITCODE_WIRE,
            client_version: 1,
            game_build_timestamp: 0,
            game_build_hash: 0,
            dev_name: name.map(str::to_owned),
            ticket,
        };
        let joined = join(&conn, &hello, PATIENCE).await?;
        Ok(Self {
            session: joined.welcome.session,
            welcome: joined.welcome,
            conn,
            stream: joined.stream,
            heartbeats: 0,
        })
    }

    /// The connection, for what goes besides the control stream.
    pub fn connection(&self) -> QuinnConnection {
        self.conn.clone()
    }

    /// The connection and both directions of the control stream, each for a task of its own.
    pub fn split(self) -> (QuinnConnection, StreamReader, StreamWriter) {
        let (reader, writer) = self.stream.split();
        (self.conn, reader, writer)
    }

    pub async fn hear(&mut self) -> ControlMessage {
        let mut frame = [0; MAX_CONTROL_FRAME];
        let read = tokio::time::timeout(PATIENCE, self.stream.read_frame(&mut frame));
        let len = read.await.expect("a message in time").expect("read");
        let message = read_control(&frame[..len]).expect("control message");
        self.heartbeats = match message {
            ControlMessage::TimeSync { .. } => self.heartbeats + 1,
            _ => 0,
        };
        let is_news = self.heartbeats < HEARTBEATS;
        assert!(
            is_news,
            "nothing but heartbeats: what is waited for never comes"
        );
        message
    }

    /// The id the server gave to the resource `name`, once it says so.
    pub async fn resource(&mut self, name: &str) -> u32 {
        loop {
            match self.hear().await {
                ControlMessage::ResourceStarted { resource, name: it } if it == name => {
                    return resource;
                }
                _ => {}
            }
        }
    }

    pub async fn send(&mut self, message: &ControlMessage) {
        self.stream.write_control(message).await.expect("sent");
    }

    /// The code and the reason the server ends the session with.
    pub async fn ended(&self) -> (u32, String) {
        let closed = tokio::time::timeout(PATIENCE, self.conn.closed()).await;
        match closed.expect("the server ends it") {
            Closed::ByPeer { code, reason } => (code.try_into().expect("a code"), reason),
            other => panic!("{other:?}"),
        }
    }
}
