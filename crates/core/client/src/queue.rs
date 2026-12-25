//! The queues between the network thread and the game thread (D16).
//!
//! Datagrams go through rings that lose the oldest when nobody takes them: a game that stood still
//! for a while wants the newest world, and not the one of a second ago. Neither end ever waits for
//! the other, and no datagram allocates after construction. Messages of the control stream are
//! never lost, since each builds on the ones before: they take memory for as long as they wait.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU64, AtomicUsize, Ordering, fence};

use sixm_net::queue::{Consumer, Producer, queue};
use sixm_proto::limits::MAX_CONTROL_BACKLOG;
use sixm_proto::{ControlMessage, MAX_DATAGRAM_PAYLOAD};
use sixm_telemetry::MonotonicUs;
use sixm_telemetry::metrics::Counter;
use tokio::sync::mpsc;

use crate::frame::{ClientFrame, Link};

/// Datagrams that wait for the game: at 20 snapshots of three datagrams and 30 echoes per second,
/// those of the last 0.7 s.
const RECEIVED: usize = 64;
/// State updates that wait for the network. There is one per tick.
const UPDATES: usize = 8;
/// Control messages for the server. Those from it may be as many as
/// [`MAX_CONTROL_BACKLOG`], for the join into a full server.
const MESSAGES: usize = 1024;
/// Control messages from the server that one frame handles. After a stall thousands may wait, and
/// one frame for all of them would be too long.
const MESSAGES_PER_FRAME: usize = 256;

const WORDS: usize = MAX_DATAGRAM_PAYLOAD.div_ceil(8);

/// Room for one datagram. It is copied word by word, so that both ends may be in it at once: the
/// one that reads then finds another turn afterwards, and throws away what it read.
struct Slot {
    /// `2n + 1` while the `n`th datagram is written, `2n + 2` from then on.
    turn: AtomicU64,
    at: AtomicI64,
    len: AtomicUsize,
    words: [AtomicU64; WORDS],
}

impl Slot {
    fn new() -> Self {
        Self {
            turn: AtomicU64::new(0),
            at: AtomicI64::new(0),
            len: AtomicUsize::new(0),
            words: [const { AtomicU64::new(0) }; WORDS],
        }
    }
}

struct Ring {
    slots: Box<[Slot]>,
    /// Datagrams that were begun.
    begun: AtomicU64,
}

impl Ring {
    fn slot(&self, number: u64) -> &Slot {
        &self.slots[(number % self.slots.len() as u64) as usize]
    }
}

/// Creates a ring for `capacity` datagrams. `dropped` counts those nobody took in time.
fn ring(capacity: usize, dropped: Counter) -> (Writer, Reader) {
    let ring = Arc::new(Ring {
        slots: (0..capacity).map(|_| Slot::new()).collect(),
        begun: AtomicU64::new(0),
    });
    let writer = Writer {
        ring: Arc::clone(&ring),
        next: 0,
    };
    let reader = Reader {
        ring,
        next: 0,
        dropped,
    };
    (writer, reader)
}

struct Writer {
    ring: Arc<Ring>,
    next: u64,
}

impl Writer {
    /// Writes over the oldest datagram when there is no room. `false` for one that is longer than
    /// any the protocol has.
    fn push(&mut self, at: MonotonicUs, datagram: &[u8]) -> bool {
        if datagram.len() > MAX_DATAGRAM_PAYLOAD {
            return false;
        }
        let slot = self.ring.slot(self.next);
        self.ring.begun.store(self.next + 1, Ordering::Relaxed);
        slot.turn.store(2 * self.next + 1, Ordering::Relaxed);
        // A reader that sees a word from below sees the turn from above, too.
        fence(Ordering::Release);
        slot.at.store(at.0, Ordering::Relaxed);
        slot.len.store(datagram.len(), Ordering::Relaxed);
        for (word, bytes) in slot.words.iter().zip(datagram.chunks(8)) {
            let mut whole = [0; 8];
            whole[..bytes.len()].copy_from_slice(bytes);
            word.store(u64::from_le_bytes(whole), Ordering::Relaxed);
        }
        slot.turn.store(2 * self.next + 2, Ordering::Release);
        self.next += 1;
        true
    }
}

struct Reader {
    ring: Arc<Ring>,
    next: u64,
    dropped: Counter,
}

impl Reader {
    /// Copies the oldest datagram that is still there into `buffer`, and gives when it arrived and
    /// how long it is.
    fn pop(&mut self, buffer: &mut [u8; MAX_DATAGRAM_PAYLOAD]) -> Option<(MonotonicUs, usize)> {
        // After the first jump the writer has to come round once more for each further attempt.
        for _ in 0..4 {
            let slot = self.ring.slot(self.next);
            let turn = slot.turn.load(Ordering::Acquire);
            if turn < 2 * self.next + 2 {
                return None;
            }
            if turn == 2 * self.next + 2 {
                let at = MonotonicUs(slot.at.load(Ordering::Relaxed));
                let len = slot.len.load(Ordering::Relaxed).min(MAX_DATAGRAM_PAYLOAD);
                for (bytes, word) in buffer[..len].chunks_mut(8).zip(&slot.words) {
                    let whole = word.load(Ordering::Relaxed).to_le_bytes();
                    bytes.copy_from_slice(&whole[..bytes.len()]);
                }
                fence(Ordering::Acquire);
                if slot.turn.load(Ordering::Relaxed) == turn {
                    self.next += 1;
                    return Some((at, len));
                }
            }
            // The writer was here again: what is as old as this is gone.
            let here = slot.turn.load(Ordering::Relaxed).div_ceil(2);
            let begun = self.ring.begun.load(Ordering::Relaxed).max(here);
            let oldest = begun - self.ring.slots.len() as u64;
            self.dropped.add(oldest - self.next);
            self.next = oldest;
        }
        None
    }
}

/// Creates the queues of one session. `dropped` counts the datagrams that were lost in them.
pub fn queues(dropped: Counter) -> (NetEnd, GameEnd) {
    let (received_in, received) = ring(RECEIVED, dropped);
    let (updates_in, updates) = ring(UPDATES, dropped);
    let (heard_in, heard) = mpsc::channel(MAX_CONTROL_BACKLOG);
    let (said_in, said) = queue(MESSAGES, dropped);
    let (ring_bell, bell) = queue(1, dropped);
    let lost = Arc::new(AtomicBool::new(false));
    let net = NetEnd {
        lost: Arc::clone(&lost),
        received: received_in,
        heard: heard_in,
        updates,
        said,
        bell,
    };
    let game = GameEnd {
        lost,
        received,
        heard,
        updates: updates_in,
        said: said_in,
        bell: ring_bell,
        buffer: [0; MAX_DATAGRAM_PAYLOAD],
    };
    (net, game)
}

/// What the game thread has for the server.
#[derive(Debug, PartialEq)]
pub enum Outgoing {
    /// A state update of this length, in the buffer.
    Update(usize),
    /// A message for the control stream.
    Message(ControlMessage),
}

/// The end of the network thread.
pub struct NetEnd {
    received: Writer,
    heard: mpsc::Sender<(MonotonicUs, ControlMessage)>,
    updates: Reader,
    said: Consumer<ControlMessage>,
    bell: Consumer<()>,
    lost: Arc<AtomicBool>,
}

impl NetEnd {
    /// Hands over a datagram that arrived at `at`. `false` when it is too long to be one of ours.
    pub fn datagram(&mut self, at: MonotonicUs, datagram: &[u8]) -> bool {
        self.received.push(at, datagram)
    }

    /// Hands over a control message that arrived at `at`. `false` when it cannot: the game is gone,
    /// or it stood still for so long that the session has to end, since the next message would
    /// build on this one.
    #[must_use]
    pub fn message(&mut self, at: MonotonicUs, message: ControlMessage) -> bool {
        self.heard.try_send((at, message)).is_ok()
    }

    /// Whether a message of the game for the server was lost, so the session has to end.
    pub fn is_lost(&self) -> bool {
        self.lost.load(Ordering::Relaxed)
    }

    /// What the game wants to send, if there is something. Messages go first.
    pub fn try_next(&mut self, buffer: &mut [u8; MAX_DATAGRAM_PAYLOAD]) -> Option<Outgoing> {
        let message = self.said.pop().map(Outgoing::Message);
        message.or_else(|| {
            self.updates
                .pop(buffer)
                .map(|(_, len)| Outgoing::Update(len))
        })
    }

    /// Waits until the game wants to send something. `None` once it is gone.
    ///
    /// # Cancel safety
    /// Dropping the future loses nothing.
    pub async fn next(&mut self, buffer: &mut [u8; MAX_DATAGRAM_PAYLOAD]) -> Option<Outgoing> {
        loop {
            if let Some(outgoing) = self.try_next(buffer) {
                return Some(outgoing);
            }
            self.bell.recv().await?;
        }
    }
}

/// The end of the game thread.
pub struct GameEnd {
    received: Reader,
    heard: mpsc::Receiver<(MonotonicUs, ControlMessage)>,
    updates: Writer,
    said: Producer<ControlMessage>,
    /// Full when the network thread does not know yet that there is something. That is enough.
    bell: Producer<()>,
    buffer: [u8; MAX_DATAGRAM_PAYLOAD],
    lost: Arc<AtomicBool>,
}

impl GameEnd {
    /// Whether the network is done with the session.
    pub fn is_over(&self) -> bool {
        self.heard.is_closed()
    }
}

impl GameEnd {
    /// [`Link::deliver`], with every message also given to `hear`, after the frame had it.
    pub(crate) fn deliver_to(
        &mut self,
        frame: &mut ClientFrame,
        hear: &mut dyn FnMut(&ControlMessage),
    ) {
        // First what announces entities, then the datagrams that name them.
        let waiting = self.heard.len();
        for _ in 0..waiting.min(MESSAGES_PER_FRAME) {
            let Ok((at, message)) = self.heard.try_recv() else {
                break;
            };
            frame.on_control(&message, at);
            hear(&message);
        }
        // While messages wait, datagrams wait too: one may name an entity that one of those
        // messages announces.
        if waiting > MESSAGES_PER_FRAME {
            return;
        }
        // What arrives meanwhile stays for the next frame.
        for _ in 0..RECEIVED {
            let Some((at, len)) = self.received.pop(&mut self.buffer) else {
                break;
            };
            frame.on_datagram(&self.buffer[..len], at);
        }
    }
}

impl Link for GameEnd {
    fn deliver(&mut self, frame: &mut ClientFrame) {
        self.deliver_to(frame, &mut |_| {});
    }

    fn send_update(&mut self, now: MonotonicUs, update: &[u8]) {
        self.updates.push(now, update);
        let _ = self.bell.try_push(());
    }

    fn send_message(&mut self, message: ControlMessage) {
        if self.said.try_push(message).is_err() {
            tracing::error!("a message to the server is lost");
            self.lost.store(true, Ordering::Relaxed);
        }
        let _ = self.bell.try_push(());
    }
}

#[cfg(test)]
mod tests {
    use sixm_telemetry::metrics::Registry;

    use super::*;

    fn counter() -> Counter {
        Registry::new().counter("dropped").expect("new registry")
    }

    /// Takes everything, and gives the first byte of each.
    fn drain(reader: &mut Reader) -> Vec<u8> {
        let mut buffer = [0; MAX_DATAGRAM_PAYLOAD];
        std::iter::from_fn(|| reader.pop(&mut buffer).map(|_| buffer[0])).collect()
    }

    #[test]
    fn queue_full_drops_oldest() {
        let dropped = counter();
        let (mut writer, mut reader) = ring(4, dropped);
        assert_eq!(drain(&mut reader), [0_u8; 0]);
        for number in 0..3 {
            assert!(writer.push(MonotonicUs(0), &[number]));
        }
        assert_eq!(drain(&mut reader), [0, 1, 2]);
        assert_eq!(dropped.get(), 0);
        // Nobody takes them: the writer goes on, and the last four stay.
        for number in 3..13 {
            assert!(writer.push(MonotonicUs(0), &[number]));
        }
        assert_eq!(drain(&mut reader), [9, 10, 11, 12]);
        assert_eq!(dropped.get(), 6);
        assert!(writer.push(MonotonicUs(0), &[13]));
        assert_eq!(drain(&mut reader), [13]);
        assert_eq!(dropped.get(), 6);
    }

    #[test]
    fn a_datagram_of_any_length_arrives_whole() {
        let (mut writer, mut reader) = ring(2, counter());
        let mut buffer = [0; MAX_DATAGRAM_PAYLOAD];
        let bytes: Vec<u8> = (0..=MAX_DATAGRAM_PAYLOAD).map(|it| it as u8).collect();
        for len in [0, 1, 7, 8, 9, 100, MAX_DATAGRAM_PAYLOAD] {
            let at = MonotonicUs(len as i64);
            assert!(writer.push(at, &bytes[..len]));
            assert_eq!(reader.pop(&mut buffer), Some((at, len)));
            assert_eq!(buffer[..len], bytes[..len]);
        }
        assert!(!writer.push(MonotonicUs(0), &bytes));
        assert_eq!(reader.pop(&mut buffer), None);
    }

    /// Both ends in the same slots all the time: what is read is never a mix of two datagrams.
    #[test]
    fn two_threads_never_see_half_a_datagram() {
        const SENT: u64 = 200_000;
        let dropped = counter();
        let (mut writer, mut reader) = ring(2, dropped);
        let writing = std::thread::spawn(move || {
            let mut datagram = [0; 64];
            for number in 1..=SENT {
                for word in datagram.chunks_mut(8) {
                    word.copy_from_slice(&number.to_le_bytes());
                }
                writer.push(MonotonicUs(number as i64), &datagram);
            }
        });
        let (mut last, mut read) = (0, 0);
        let mut buffer = [0; MAX_DATAGRAM_PAYLOAD];
        while last < SENT {
            let Some((at, len)) = reader.pop(&mut buffer) else {
                std::hint::spin_loop();
                continue;
            };
            let number = at.0 as u64;
            assert!(number > last, "{number} after {last}");
            assert_eq!(len, 64);
            for word in buffer[..len].chunks(8) {
                assert_eq!(word, number.to_le_bytes(), "of {number}");
            }
            (last, read) = (number, read + 1);
        }
        writing.join().expect("no panic");
        assert_eq!(read + dropped.get(), SENT);
    }

    #[test]
    fn the_join_into_a_full_server_waits_for_the_game() {
        let (mut net, _game) = queues(counter());
        let message = ControlMessage::SpawnFailed { entity: 3 };
        for _ in 0..MAX_CONTROL_BACKLOG {
            assert!(net.message(MonotonicUs(0), message.clone()));
        }
        assert!(
            !net.message(MonotonicUs(0), message),
            "it stood still too long"
        );
    }

    #[test]
    fn a_message_of_the_game_that_does_not_fit_is_not_forgotten() {
        let (net, mut game) = queues(counter());
        for _ in 0..MESSAGES {
            game.send_message(ControlMessage::SpawnFailed { entity: 3 });
        }
        assert!(!net.is_lost() && !game.is_over());
        game.send_message(ControlMessage::SpawnFailed { entity: 4 });
        assert!(net.is_lost());
        drop(net);
        assert!(game.is_over());
    }

    #[test]
    fn the_network_hears_of_what_the_game_sends() {
        let (mut net, mut game) = queues(counter());
        let mut buffer = [0; MAX_DATAGRAM_PAYLOAD];
        assert_eq!(net.try_next(&mut buffer), None);
        let runtime = tokio::runtime::Builder::new_current_thread().build();
        let runtime = runtime.expect("a runtime");
        let message = ControlMessage::SpawnFailed { entity: 3 };
        let sent = message.clone();
        let playing = std::thread::spawn(move || {
            game.send_update(MonotonicUs(0), &[1, 2]);
            game.send_message(sent);
        });
        runtime.block_on(async {
            let mut seen = Vec::new();
            while let Some(outgoing) = net.next(&mut buffer).await {
                seen.push(outgoing);
            }
            assert_eq!(seen.len(), 2);
            assert!(seen.contains(&Outgoing::Update(2)));
            assert!(seen.contains(&Outgoing::Message(message)));
        });
        playing.join().expect("no panic");
    }
}
