//! Net events with the resource `echo` of the server, at the limit and over it (scripting.md §10.1).
//! The package is in `apps/bot/tests/echo`.

use std::time::Duration;

use sixm_proto::ControlMessage;
use sixm_security::{
    Direction, EventDeclaration, EventSchema, Field, FieldType, IntKind, IntRange, Limits, Value,
};

use crate::scenario::cheat::Cheat;

const RESOURCE: &str = "echo";
/// The index of `echo:ping` in the manifest.
const PING: u32 = 0;
/// What a server takes of one client per second, and at once.
pub const RATE: u32 = 64;
const BURST: u32 = 128;
/// Events per tick of one that floods: 300 per second.
const FLOOD: usize = 10;
/// No table begins like this.
const GARBAGE: [u8; 9] = [0xFF; 9];

/// What one bot says to `echo` in one session.
#[derive(Clone, Debug)]
pub struct Talker {
    cheat: Option<Cheat>,
    /// Events a second of one that does not cheat.
    rate: u32,
    ping: EventSchema,
    /// The id the server gave to `echo`, and when the first event went there.
    resource: Option<u32>,
    since: Option<Duration>,
    /// The number of the next event, which is also how many are gone.
    next: u32,
}

impl Talker {
    pub fn new(cheat: Option<Cheat>) -> Self {
        let number = Field::required("number", FieldType::Int(IntRange::full(IntKind::U32)));
        let ping = EventDeclaration::new("echo:ping", Direction::ClientToServer, vec![number]);
        Self {
            cheat,
            rate: RATE,
            ping: EventSchema::declare(ping, &Limits::default()).expect("one field"),
            resource: None,
            since: None,
            next: 0,
        }
    }

    /// Sends `rate` events a second instead of all it may.
    pub fn at_rate(self, rate: u32) -> Self {
        Self { rate, ..self }
    }

    /// Looks for `echo` in what the server says. True for an event.
    pub fn hears(&mut self, message: &ControlMessage) -> bool {
        match message {
            ControlMessage::ResourceStarted { resource, name } if name == RESOURCE => {
                self.resource = Some(*resource);
            }
            ControlMessage::ResourceStopped { resource } if self.resource == Some(*resource) => {
                self.resource = None;
            }
            ControlMessage::NetEvent { resource, .. } => return self.resource == Some(*resource),
            _ => {}
        }
        false
    }

    /// What it sends in the tick `elapsed` after the start.
    pub fn says(&mut self, elapsed: Duration) -> Vec<ControlMessage> {
        let Some(resource) = self.resource else {
            return Vec::new();
        };
        let since = *self.since.get_or_insert(elapsed);
        let count = match self.cheat {
            Some(Cheat::EventFlood) => FLOOD,
            Some(Cheat::EventFuzz) => 1,
            _ => {
                let due = (elapsed - since).as_secs_f64() * f64::from(self.rate);
                // After a pause of the machine it is not all sent at once.
                self.next = self.next.max((due as u32).saturating_sub(BURST / 2));
                (due as u32 - self.next) as usize
            }
        };
        let events = (0..count).map(|_| {
            let number = Value::Int(self.next.into());
            self.next += 1;
            let payload = match self.cheat {
                Some(Cheat::EventFuzz) => GARBAGE.to_vec(),
                _ => {
                    let ping = self.ping.encode(&[("number", number)]);
                    ping.expect("it fits").as_bytes().to_vec()
                }
            };
            ControlMessage::NetEvent {
                resource,
                event: PING,
                payload,
            }
        });
        events.collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sent(cheat: Option<Cheat>, ticks: impl IntoIterator<Item = u32>) -> Vec<usize> {
        let mut talker = Talker::new(cheat);
        assert_eq!(talker.says(Duration::ZERO), [], "echo is not there");
        assert!(!talker.hears(&ControlMessage::ResourceStarted {
            resource: 4,
            name: RESOURCE.to_owned(),
        }));
        let at = |tick: u32| Duration::from_secs(1) * tick / 30;
        let ticks = ticks.into_iter();
        ticks.map(|tick| talker.says(at(tick)).len()).collect()
    }

    #[test]
    fn it_keeps_to_the_limit_unless_it_cheats() {
        let ten_seconds = sent(None, 0..=300);
        assert_eq!(ten_seconds.iter().sum::<usize>(), 640);
        assert!(ten_seconds.iter().all(|events| *events <= 3));
        assert_eq!(sent(None, [0, 300]), [0, 64], "after a pause");
        assert_eq!(sent(Some(Cheat::EventFlood), 0..3), [10, 10, 10]);
        assert_eq!(sent(Some(Cheat::EventFuzz), 0..3), [1, 1, 1]);
    }
}
