//! 100 threads of two resources at 30 Hz for one second.

mod common;

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use common::roomy;
use sixm_resources::ResourceName;
use sixm_scripting::api::*;
use sixm_scripting::{LuaHost, Script};
use sixm_security::capability::{Capability, CapabilitySet, Grant};
use sixm_telemetry::VirtualClock;

const TICK_US: i64 = 33_333;

/// The threads that ran in the current tick.
#[derive(Default)]
struct Ran(Mutex<Vec<(String, i64)>>);

impl Events for Ran {
    fn trigger_client_event(
        &self,
        _: &Caller,
        event: &str,
        _: Option<PlayerId>,
        payload: Payload,
    ) -> HostResult<Receipt> {
        let [(_, Scalar::Int(wait))] = payload.fields[..] else {
            panic!("{payload:?}");
        };
        self.0.lock().expect("ran").push((event.to_owned(), wait));
        Ok(Receipt {
            accepted: 0,
            refused: 0,
        })
    }
}
impl Commands for Ran {}
impl Convars for Ran {}
impl Entities for Ran {}
impl Exports for Ran {}
impl Kvp for Ran {}
impl Players for Ran {}
impl Resources for Ran {}
impl ServerEntities for Ran {}
impl StateBags for Ran {}

fn may_say() -> CapabilitySet {
    CapabilitySet::from_iter([Grant::Capability(Capability::NetTrigger)])
}

#[test]
fn a_hundred_threads_keep_their_order_and_deadlines() {
    let clock = Arc::new(VirtualClock::new(0, 0));
    let ran = Arc::new(Ran::default());
    let mut host = LuaHost::server(roomy(), clock.clone(), ran.clone());
    for name in ["a", "b"] {
        // Waits from 0 to 147 ms, none of them a number of ticks.
        let source = format!(
            "for index = 1, 50 do
                CreateThread(function()
                    local wait = (index * 7) % 50 * 3
                    while true do
                        TriggerClientEvent(string.format('{name}%02d', index), nil, {{ wait = wait }})
                        Wait(wait)
                    end
                end)
            end"
        );
        let file = "server/main.lua";
        let name = ResourceName::parse(name).expect("name");
        let source = &source;
        let started = host.start(&name, may_say(), &[Script { file, source }]);
        started.expect("resource");
    }

    // When each thread is due: it waits from the tick it ran in.
    let mut due: BTreeMap<String, i64> = BTreeMap::new();
    for tick in 1..=30 {
        clock.advance(TICK_US);
        let now = tick * TICK_US;
        let report = host.tick();
        let ran = std::mem::take(&mut *ran.0.lock().expect("ran"));
        assert_eq!(report.threads_resumed as usize, ran.len());
        assert_eq!((report.threads_killed, report.shortfall), (0, None));

        let mut names: Vec<&String> = ran.iter().map(|(name, _)| name).collect();
        // `a01` was made before `b01`, so the names are the order of ties.
        let places = names.iter().map(|name| (due.get(*name), *name));
        assert!(places.is_sorted(), "tick {tick}: {names:?}");
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), ran.len(), "one ran twice in tick {tick}");
        if tick == 1 {
            assert_eq!(ran.len(), 100);
        }
        for (name, wait) in &ran {
            if let Some(due) = due.get(name) {
                let late = now - due;
                assert!((0..TICK_US).contains(&late), "{name} is {late} µs late");
            }
            due.insert(name.clone(), now + (wait * 1000).max(1));
        }
        let missed = due.iter().filter(|(_, due)| **due <= now);
        assert_eq!(missed.count(), 0, "tick {tick}");
    }
}
