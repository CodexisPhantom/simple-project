//! One frame of a client: its steps, its queues, and what it does when the server has the own ped
//! somewhere else (architecture.md, "One client frame").

mod scene;

use std::sync::Arc;
use std::sync::atomic::{AtomicI64, Ordering};

use scene::{NOWHERE, TICK_US, ped};
use sixm_client_core::{ClientFrame, FrameStats, GameEnd, Held, NetEnd, Outgoing, queues};
use sixm_common::{EntityId, Tick};
use sixm_game_api::fake::{Controls, FakeGame};
use sixm_game_api::{Game, Heading, ModelKey, Player};
use sixm_proto::control::EntityKind;
use sixm_proto::{
    Baseline, ControlMessage, EchoEncoder, EchoHeader, HandleTable, MAX_DATAGRAM_PAYLOAD, PedState,
    Record, SnapshotEncoder, SnapshotHeader, SnapshotSeq, StateUpdateDecoder, Welcome,
};
use sixm_telemetry::metrics::{Counter, Registry};
use sixm_telemetry::{Clock, MonotonicUs, VirtualClock};

/// The updates take this many ticks to the server and back.
const ROUND_TRIP: usize = 4;

/// A stopwatch that shows 10 µs more each time.
struct Counting(AtomicI64);

impl Clock for Counting {
    fn monotonic_us(&self) -> MonotonicUs {
        MonotonicUs(self.0.fetch_add(10, Ordering::Relaxed))
    }

    fn unix_ms(&self) -> i64 {
        0
    }
}

/// A client, and a server that believes what it says.
struct Play {
    clock: Arc<VirtualClock>,
    game: FakeGame,
    frame: ClientFrame,
    net: NetEnd,
    queues: GameEnd,
    dropped: Counter,
    handles: HandleTable,
    own: EntityId,
    tick: u32,
    /// The updates on their way, with their input tick and position.
    sent: Vec<(Tick, [f32; 3])>,
}

impl Play {
    fn new() -> Self {
        let clock = Arc::new(VirtualClock::new(0, 0));
        let welcome = Welcome {
            session: 1,
            server_tick: 0,
            tick_hz: 30,
            snapshot_hz: 20,
            n_ped: 64,
            n_vehicle: 16,
            interp_delay_ms: 100,
            datagram_cap: MAX_DATAGRAM_PAYLOAD as u16,
            routing_bucket: 0,
        };
        let dropped = Registry::new().counter("dropped").expect("new registry");
        let (net, queues) = queues(dropped);
        let mut play = Self {
            game: FakeGame::new(Arc::clone(&clock) as _, ModelKey(7), NOWHERE),
            frame: ClientFrame::new(
                &welcome,
                Arc::clone(&clock) as _,
                Arc::new(Counting(AtomicI64::new(0))),
            ),
            clock,
            net,
            queues,
            dropped,
            handles: HandleTable::new(),
            own: EntityId::new(9, 1).expect("an id"),
            tick: 0,
            sent: Vec::new(),
        };
        play.announce(play.own);
        play
    }

    fn announce(&mut self, entity: EntityId) {
        self.handles.handle_for(entity).expect("room");
        let message = ControlMessage::EntitySpawned {
            entity: entity.bits(),
            kind: EntityKind::Ped,
            model: 7,
        };
        assert!(self.net.message(self.clock.monotonic_us(), message));
    }

    /// The server has the own ped at `position` in this tick, from the update of `input`.
    fn echo(&mut self, input: Tick, position: [f32; 3]) {
        let header = EchoHeader {
            tick: Tick(self.tick),
            ack_snapshot_seq: SnapshotSeq(0),
            ack_input_seq: input.0 as u16,
        };
        let mut buffer = [0; MAX_DATAGRAM_PAYLOAD];
        let mut out = EchoEncoder::new(&mut buffer, &header).expect("room");
        let handle = self.handles.lookup(self.own).expect("announced");
        let state = PedState {
            position,
            ..ped(0.0)
        };
        out.write_ped(handle, &state, None).expect("a ped");
        let datagram = out.finish().expect("a datagram");
        self.net.datagram(self.clock.monotonic_us(), datagram);
    }

    fn snapshot(&mut self, seq: u16, entity: EntityId) {
        let header = SnapshotHeader {
            tick: Tick(self.tick),
            seq: SnapshotSeq(seq),
            baseline: None,
            part: 0,
            is_last: true,
        };
        let mut buffer = [0; MAX_DATAGRAM_PAYLOAD];
        let mut out = SnapshotEncoder::new(&mut buffer, &header).expect("room");
        let handle = self.handles.lookup(entity).expect("announced");
        out.write_ped(handle, &ped(1.0), None).expect("a ped");
        let datagram = out.finish().expect("a datagram");
        self.net.datagram(self.clock.monotonic_us(), datagram);
    }

    /// One tick later: `echo` changes where the server has the ped, then a frame.
    fn tick(&mut self, moved: [f32; 3]) -> FrameStats {
        self.clock.advance(TICK_US);
        self.tick += 1;
        if self.sent.len() >= ROUND_TRIP {
            let (input, position) = self.sent[self.sent.len() - ROUND_TRIP];
            self.echo(input, std::array::from_fn(|it| position[it] + moved[it]));
        } else {
            self.echo(Tick(0), [0.0; 3]);
        }
        self.frame()
    }

    fn frame(&mut self) -> FrameStats {
        self.game.advance();
        let game: &dyn Game = &self.game;
        let held = Held::default();
        let stats = self.frame.advance(Some(game), &held, &mut self.queues);
        let mut buffer = [0; MAX_DATAGRAM_PAYLOAD];
        while let Some(Outgoing::Update(len)) = self.net.try_next(&mut buffer) {
            let mut update = StateUpdateDecoder::new(&buffer[..len]).expect("an update");
            let input = update.header().input.tick;
            let Ok(Some(Record::Ped(_, state))) = update.next(|_| Some(Baseline::Ped(None))) else {
                panic!("no ped");
            };
            self.sent.push((input, state.position));
        }
        stats
    }

    /// One tick later, with the server keeping the ped at `at` whatever it is told. Gives whether
    /// the ped was corrected.
    fn tick_at(&mut self, at: [f32; 3]) -> bool {
        self.clock.advance(TICK_US);
        self.tick += 1;
        let sent = self.sent.len().checked_sub(ROUND_TRIP);
        let input = sent.map_or(Tick(0), |it| self.sent[it].0);
        self.echo(input, at);
        self.frame().corrected_m.is_some()
    }

    /// The same for `seconds`, in which nothing may be corrected.
    fn wait_at(&mut self, at: [f32; 3], seconds: u32) {
        for _ in 0..seconds * 30 {
            assert!(!self.tick_at(at), "no second correction");
        }
    }

    /// The server has the ped at `at`, far away: ticks until it is moved there.
    fn arrive_at(&mut self, at: [f32; 3]) {
        let was_moved = (0..10).any(|_| self.tick_at(at));
        assert!(was_moved, "moved there");
        assert_eq!(self.position(), at);
        assert!(self.game.is_frozen());
    }

    fn position(&self) -> [f32; 3] {
        let at = self.game.state().expect("a player").position;
        [at.x, at.y, at.z]
    }
}

const STILL: [f32; 3] = [0.0; 3];

#[test]
fn update_at_30hz() {
    let mut play = Play::new();
    let other = EntityId::new(3, 1).expect("an id");
    play.announce(other);
    for _ in 0..10 {
        play.tick(STILL);
    }
    play.sent.clear();
    let mut stats = Vec::new();
    // Two frames per tick, and a snapshot in each tick but one.
    for seq in 1..=30_u16 {
        play.clock.advance(TICK_US / 2);
        stats.push(play.frame());
        play.clock.advance(TICK_US - TICK_US / 2);
        play.tick += 1;
        if seq != 25 {
            play.snapshot(seq, other);
        }
        play.game.advance();
        let held = Held {
            move_axis: [0.5, -0.5],
            buttons: 3,
        };
        let game: &dyn Game = &play.game;
        stats.push(play.frame.advance(Some(game), &held, &mut play.queues));
    }
    assert_eq!(stats.len(), 60);
    let ticks: Vec<_> = stats.iter().filter_map(|stats| stats.sent).collect();
    for pair in ticks.windows(2) {
        assert_eq!(pair[1].0, pair[0].0 + 1, "one per tick");
    }
    let last = ticks.last().expect("updates").0;
    assert!(last.abs_diff(play.tick) <= 1, "{last} at {}", play.tick);
    // The last of them: what the player holds, and which of the last 8 snapshots came.
    let mut buffer = [0; MAX_DATAGRAM_PAYLOAD];
    let mut last = None;
    while let Some(Outgoing::Update(len)) = play.net.try_next(&mut buffer) {
        last = Some(
            *StateUpdateDecoder::new(&buffer[..len])
                .expect("an update")
                .header(),
        );
    }
    let last = last.expect("updates");
    assert_eq!(Some(&last.input.tick), ticks.last());
    assert_eq!(last.input.buttons, 3);
    assert!((last.input.move_axis[0] - 0.5).abs() < 0.01);
    assert_eq!(last.ack.newest, SnapshotSeq(30));
    let is_acked = |seq| last.ack.contains(SnapshotSeq(seq));
    assert!(is_acked(23) && is_acked(24) && is_acked(29) && !is_acked(25));
}

#[test]
fn echo_reconciliation() {
    let mut play = Play::new();
    for _ in 0..20 {
        assert_eq!(play.tick(STILL).corrected_m, None);
    }
    // Refused, or moved: from now on the server has it 0.4 m away.
    let stats = play.tick([0.4, 0.0, 0.0]);
    let corrected = stats.corrected_m.expect("in the frame it arrives");
    assert!((corrected - 0.4).abs() < 0.01, "{corrected}");
    assert!((play.position()[0] - 0.4).abs() < 0.01);
    // The echoes of the updates from before still have the difference. They ask for nothing new.
    let mut corrections = 0;
    for _ in 1..ROUND_TRIP {
        corrections += u32::from(play.tick([0.4, 0.0, 0.0]).corrected_m.is_some());
    }
    for _ in 0..20 {
        corrections += u32::from(play.tick(STILL).corrected_m.is_some());
    }
    assert_eq!(corrections, 0, "exactly one");
    let [x, y, _] = play.position();
    assert!((x - 0.4).abs() < 0.01 && y == 0.0, "no offset is left: {x}");
}

/// The ped is ahead of what the echo knows by the round trip, and that is no difference.
#[test]
fn a_ped_that_runs_is_not_corrected() {
    let mut play = Play::new();
    play.game.steer(Controls {
        move_axis: [0.0, 1.0],
        heading: Heading(0.0),
    });
    for _ in 0..60 {
        assert_eq!(play.tick(STILL).corrected_m, None);
    }
    let before = play.position()[1];
    assert!(before > 10.0, "{before}");
    // The correction is by the difference, and not back to where the echo has it.
    assert!(play.tick([0.0, -1.0, 0.0]).corrected_m.is_some());
    let step = 7.0 * TICK_US as f32 / 1e6;
    let off = play.position()[1] - (before + step - 1.0);
    assert!(off.abs() < 0.02, "{off}");
}

#[test]
fn a_game_that_stood_still_goes_on_with_the_newest_datagrams() {
    let mut play = Play::new();
    for _ in 0..10 {
        play.tick(STILL);
    }
    // Three seconds without a frame.
    let (input, position) = *play.sent.last().expect("updates");
    for _ in 0..90 {
        play.clock.advance(TICK_US);
        play.tick += 1;
        play.echo(input, position);
    }
    assert_eq!(play.dropped.get(), 0, "nobody has looked");
    let stats = play.frame();
    assert_eq!((stats.datagrams, stats.unreadable), (64, 0));
    assert_eq!(play.dropped.get(), 26, "the oldest");
    let own = play.frame.session().replica().get(play.own);
    let (tick, _) = own.and_then(|known| known.state).expect("known");
    assert_eq!(tick, Tick(play.tick));
}

#[test]
fn the_sky_of_the_game_is_that_of_the_server() {
    let mut play = Play::new();
    let say = |play: &mut Play, version, minute_of_day, weather| {
        let message = ControlMessage::Environment {
            version,
            minute_of_day,
            weather,
        };
        assert!(play.net.message(play.clock.monotonic_us(), message));
    };
    let sky = |play: &Play| (play.game.sky().minute_of_day, play.game.sky().weather);
    play.tick(STILL);
    assert_eq!(sky(&play), (None, None), "the server said nothing yet");
    say(&mut play, 1, 600, 3);
    play.frame();
    assert_eq!(sky(&play), (Some(600), Some(3)));

    // A minute of the game per second, however the frames come. The heartbeat waits for a frame.
    play.clock.advance(2_500_000);
    play.frame();
    assert_eq!(sky(&play), (Some(602), Some(3)));
    say(&mut play, 2, 700, 4);
    play.clock.advance(3_000_000);
    play.frame();
    assert_eq!(sky(&play), (Some(703), Some(4)));
    say(&mut play, 2, 5, 5);
    play.frame();
    assert_eq!(sky(&play), (Some(703), Some(4)), "not newer");
}

#[test]
fn each_step_is_measured() {
    let mut play = Play::new();
    let stats = play.tick(STILL);
    assert_eq!((stats.inbound_us, stats.local_us), (10, 10));
    // The writes are timed inside the step that shows the others, which is two looks more.
    assert_eq!((stats.remote_us, stats.outbound_us), (30, 10));
    assert_eq!(stats.moves.write_us, 10);
    assert_eq!(stats.cost_us(), 60);
    assert_eq!(stats.datagrams, 1);
}

const AWAY: [f32; 3] = [1000.0, 0.0, 5.0];
const FARTHER: [f32; 3] = [-800.0, 300.0, 8.0];

/// A player who has walked a bit, whose game has not loaded the ground anywhere else.
fn settled() -> Play {
    let mut play = Play::new();
    for _ in 0..10 {
        play.tick(STILL);
    }
    play.game.load_ground(false);
    play
}

#[test]
fn a_far_move_holds_the_ped_until_the_ground_stays_loaded() {
    let mut play = settled();
    play.arrive_at(AWAY);
    // The player pushes the stick, the ped stays, and the server hears that it is there.
    play.game.steer(Controls {
        move_axis: [0.0, 1.0],
        heading: Heading(0.0),
    });
    play.sent.clear();
    play.wait_at(AWAY, 5);
    assert!(play.game.is_frozen() && play.position() == AWAY);
    assert!(play.sent.iter().all(|&(_, at)| at == AWAY));
    let asked = play.game.ground_asked().expect("asked for");
    assert_eq!([asked.x, asked.y, asked.z], AWAY);

    // The stick is let go, or the free ped would walk off the place the server keeps it at.
    play.game.steer(Controls {
        move_axis: [0.0; 2],
        heading: Heading(0.0),
    });
    // Loaded, gone again, and loaded: only two seconds without a break count.
    play.game.load_ground(true);
    play.wait_at(AWAY, 1);
    play.game.load_ground(false);
    play.wait_at(AWAY, 1);
    play.game.load_ground(true);
    play.wait_at(AWAY, 1);
    assert!(play.game.is_frozen(), "one second is not enough");
    play.wait_at(AWAY, 2);
    assert!(!play.game.is_frozen());
}

#[test]
fn nobody_is_held_longer_than_thirty_seconds() {
    let mut play = settled();
    play.arrive_at(AWAY);
    play.wait_at(AWAY, 29);
    assert!(play.game.is_frozen());
    play.wait_at(AWAY, 2);
    assert!(!play.game.is_frozen());
}

#[test]
fn a_second_far_move_during_a_hold_holds_at_the_new_place() {
    let mut play = settled();
    play.arrive_at(AWAY);
    play.wait_at(AWAY, 20);
    play.arrive_at(FARTHER);
    // With its own thirty seconds.
    play.wait_at(FARTHER, 20);
    assert!(play.game.is_frozen() && play.position() == FARTHER);
    play.game.load_ground(true);
    play.wait_at(FARTHER, 3);
    assert!(!play.game.is_frozen());
}

#[test]
fn a_held_ped_that_something_else_moves_is_put_back() {
    let mut play = settled();
    play.arrive_at(AWAY);
    // As the scene of the game after a save loads.
    let ped = play.game.player().and_then(|it| it.ped()).expect("a ped");
    let ped = play.game.world().ped(ped).expect("there");
    ped.set_position(NOWHERE).expect("moved");
    play.game.load_ground(true);
    play.wait_at(AWAY, 1);
    assert_eq!(play.position(), AWAY);
    assert!(play.game.is_frozen(), "the ground counts from the way back");
}

#[test]
fn a_near_correction_holds_nothing() {
    let mut play = settled();
    assert!((0..10).any(|_| play.tick_at([20.0, 0.0, 0.0])));
    assert!(!play.game.is_frozen());
}

#[test]
fn a_session_that_ends_lets_the_ped_go() {
    let mut play = settled();
    play.arrive_at(AWAY);
    play.frame.let_go(&play.game);
    assert!(!play.game.is_frozen());
}
