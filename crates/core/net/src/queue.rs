//! Bounded queues between the network tasks and the simulation thread (D16).
//!
//! The simulation side never blocks and never allocates: pushing to a full
//! queue drops the message and counts it, popping an empty one returns at once.
//! The network side may also wait for a message with [`Consumer::recv`].

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, SyncSender, TryRecvError, TrySendError, sync_channel};

use sixm_telemetry::metrics::Counter;
use tokio::sync::Notify;

/// Creates a queue of `capacity` messages, allocated up front. `dropped` counts
/// the messages a full queue loses.
///
/// # Panics
/// If `capacity` is zero: such a queue could never hold a message.
pub fn queue<T>(capacity: usize, dropped: Counter) -> (Producer<T>, Consumer<T>) {
    assert!(capacity > 0, "a queue needs room for one message");
    let (sender, receiver) = sync_channel(capacity);
    let shared = Arc::new(Shared {
        len: AtomicUsize::new(0),
        ready: Notify::new(),
    });
    let producer = Producer {
        sender,
        wake: WakeOnDrop(Arc::clone(&shared)),
        dropped,
    };
    let consumer = Consumer { receiver, shared };
    (producer, consumer)
}

struct Shared {
    /// Messages in the queue, plus those being pushed right now.
    len: AtomicUsize,
    ready: Notify,
}

/// Tells a waiting consumer to look again, because the producer is gone.
struct WakeOnDrop(Arc<Shared>);

impl Drop for WakeOnDrop {
    fn drop(&mut self) {
        self.0.ready.notify_one();
    }
}

/// Why a message could not be queued. It is given back.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PushError<T> {
    /// The queue is full.
    Full(T),
    /// The consumer is gone.
    Closed(T),
}

/// The sending end. Clones feed the same queue.
pub struct Producer<T> {
    // Dropped before `wake`, in field order: the consumer that wakes up must
    // already see the queue without this producer.
    sender: SyncSender<T>,
    wake: WakeOnDrop,
    dropped: Counter,
}

impl<T> Clone for Producer<T> {
    fn clone(&self) -> Self {
        Self {
            sender: self.sender.clone(),
            wake: WakeOnDrop(Arc::clone(&self.wake.0)),
            dropped: self.dropped,
        }
    }
}

impl<T> Producer<T> {
    /// Queues `message`, or drops and counts it when the queue is full. Returns
    /// `false` once the consumer is gone.
    pub fn push(&self, message: T) -> bool {
        match self.try_push(message) {
            Ok(()) => true,
            Err(PushError::Full(_)) => {
                self.dropped.add(1);
                true
            }
            Err(PushError::Closed(_)) => false,
        }
    }

    /// Queues `message`, or gives it back for a caller that must not lose it.
    pub fn try_push(&self, message: T) -> Result<(), PushError<T>> {
        let shared = &self.wake.0;
        // Counted first: the consumer may pop the message before `try_send` returns.
        shared.len.fetch_add(1, Ordering::Relaxed);
        let refused = match self.sender.try_send(message) {
            Ok(()) => {
                shared.ready.notify_one();
                return Ok(());
            }
            Err(TrySendError::Full(message)) => PushError::Full(message),
            Err(TrySendError::Disconnected(message)) => PushError::Closed(message),
        };
        shared.len.fetch_sub(1, Ordering::Relaxed);
        Err(refused)
    }
}

/// The receiving end.
pub struct Consumer<T> {
    receiver: Receiver<T>,
    shared: Arc<Shared>,
}

impl<T> Consumer<T> {
    /// Takes the oldest message, without waiting for one.
    pub fn pop(&mut self) -> Option<T> {
        self.try_pop().ok()
    }

    /// Takes the messages that are queued now. What arrives meanwhile stays for
    /// the next call, so a fast producer cannot hold the consumer here.
    pub fn drain(&mut self) -> impl Iterator<Item = T> + '_ {
        (0..self.len()).map_while(|_| self.pop())
    }

    /// Waits for a message. `None` once every producer is gone and the queue is
    /// empty.
    ///
    /// # Cancel safety
    /// Dropping the future loses no message.
    pub async fn recv(&mut self) -> Option<T> {
        loop {
            match self.try_pop() {
                Ok(message) => return Some(message),
                Err(TryRecvError::Disconnected) => return None,
                // `notify_one` leaves a permit when nobody waits, so a push
                // between the check above and this line is not missed.
                Err(TryRecvError::Empty) => self.shared.ready.notified().await,
            }
        }
    }

    /// Number of messages waiting.
    pub fn len(&self) -> usize {
        self.shared.len.load(Ordering::Relaxed)
    }

    /// Whether no message is waiting.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    fn try_pop(&self) -> Result<T, TryRecvError> {
        let message = self.receiver.try_recv()?;
        self.shared.len.fetch_sub(1, Ordering::Relaxed);
        Ok(message)
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use sixm_telemetry::metrics::{Counter, Registry};

    use super::{PushError, queue};

    fn counter() -> Counter {
        Registry::new().counter("dropped").expect("new registry")
    }

    #[test]
    fn a_full_queue_drops_the_newest_message_and_counts_it() {
        let dropped = counter();
        let (producer, mut consumer) = queue(2, dropped);
        for message in 0..5 {
            assert!(producer.push(message), "the consumer is alive");
        }
        assert_eq!(dropped.get(), 3);
        assert_eq!(consumer.len(), 2);
        assert_eq!(producer.try_push(9), Err(PushError::Full(9)));
        assert_eq!(dropped.get(), 3, "the caller kept that one");
        assert_eq!(consumer.drain().collect::<Vec<_>>(), [0, 1]);
        assert!(consumer.is_empty());
        assert!(producer.push(5));
        assert_eq!(consumer.pop(), Some(5));
    }

    #[test]
    fn an_empty_queue_returns_at_once() {
        let (producer, mut consumer) = queue::<u32>(4, counter());
        assert_eq!(consumer.pop(), None);
        assert_eq!(consumer.drain().count(), 0);
        drop(producer);
        assert_eq!(consumer.pop(), None);
    }

    #[test]
    fn the_producer_never_waits_for_a_sleeping_consumer() {
        const MESSAGES: u64 = 100_000;
        let dropped = counter();
        let (producer, mut consumer) = queue(64, dropped);
        let consumer = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_secs(2));
            consumer.drain().count()
        });
        let started = Instant::now();
        for message in 0..MESSAGES {
            assert!(producer.push(message));
        }
        assert!(started.elapsed() < Duration::from_secs(1), "it waited");
        assert_eq!(consumer.join().expect("consumer"), 64);
        assert_eq!(dropped.get(), MESSAGES - 64);
    }

    #[test]
    fn a_drain_ends_while_the_producer_goes_on() {
        let (producer, mut consumer) = queue(8, counter());
        producer.push(0);
        let mut drained = 0;
        for message in consumer.drain() {
            producer.push(message + 1);
            drained += 1;
        }
        assert_eq!(drained, 1);
        assert_eq!(consumer.pop(), Some(1));
    }

    #[test]
    fn a_push_without_a_consumer_says_so() {
        let dropped = counter();
        let (producer, consumer) = queue(1, dropped);
        drop(consumer);
        assert!(!producer.push(1));
        assert_eq!(producer.try_push(1), Err(PushError::Closed(1)));
        assert_eq!(dropped.get(), 0);
    }

    #[tokio::test]
    async fn recv_waits_for_messages_from_a_thread_then_for_the_end() {
        let (producer, mut consumer) = queue(256, counter());
        let other = producer.clone();
        let threads = [producer, other].map(|producer| {
            std::thread::spawn(move || {
                for message in 0..100 {
                    producer.push(message);
                    if message % 10 == 0 {
                        std::thread::sleep(Duration::from_millis(1));
                    }
                }
            })
        });
        let received = async {
            let mut sum = 0;
            while let Some(message) = consumer.recv().await {
                sum += message;
            }
            sum
        };
        let sum = tokio::time::timeout(Duration::from_secs(5), received).await;
        assert_eq!(sum, Ok(2 * 4950));
        for thread in threads {
            thread.join().expect("producer");
        }
    }
}
