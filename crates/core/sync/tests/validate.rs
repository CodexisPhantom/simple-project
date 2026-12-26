//! One test per row of networking.md §7.3, and what repeated rejections cost.

mod town;

use sixm_common::{ClientId, EntityId, Tick};
use sixm_proto::ControlMessage;
use sixm_proto::control::{Seat, TakebackReason};
use sixm_sync::{Limits, RejectReason, Update, Validator, Verdict, simulator};
use sixm_telemetry::metrics::{Counter, Registry, names};
use sixm_world::{MovementState, StateClaim};
use town::{ANA, BEN, CLEO, Town};

const TICK: f32 = 1.0 / 30.0;

/// A town whose updates are validated.
struct Checked {
    town: Town,
    validator: Validator,
    rejects: Counter,
}

impl Checked {
    fn new() -> Self {
        let rejects = Registry::new()
            .counter(names::SERVER_VALIDATION_REJECTS_TOTAL)
            .expect("new registry");
        let mut town = Town::new();
        town.now = Tick(100);
        let mut checked = Self {
            town,
            validator: Validator::new(Limits::default(), rejects),
            rejects,
        };
        for client in [ANA, BEN, CLEO] {
            let still = checked.step(client, 0.0);
            assert_eq!(checked.send(client, still), Verdict::Accept);
        }
        checked
    }

    fn send_at(
        &mut self,
        client: ClientId,
        entity: EntityId,
        claim: StateClaim,
        tick: Tick,
    ) -> Verdict {
        let update = Update {
            client,
            entity,
            claim,
            tick,
        };
        let town = &mut self.town;
        self.validator.receive(
            &mut town.world,
            &mut town.table,
            &update,
            town.now,
            &mut town.notices,
        )
    }

    /// The next tick, in which `client` sends the state of its ped.
    fn send(&mut self, client: ClientId, claim: StateClaim) -> Verdict {
        self.town.now += 1;
        let ped = self.town.ped(client);
        self.send_at(client, ped, claim, self.town.now)
    }

    /// The ped of `client`, `metres` farther.
    fn step(&self, client: ClientId, metres: f32) -> StateClaim {
        let [x, y, z] = self
            .town
            .world
            .position(self.town.ped(client))
            .expect("live");
        StateClaim {
            position: Some([x + metres, y, z]),
            ..StateClaim::default()
        }
    }

    fn turns_into(&mut self, client: ClientId, movement: MovementState) -> Verdict {
        self.send(client, becomes(movement))
    }
}

fn becomes(movement: MovementState) -> StateClaim {
    StateClaim {
        movement: Some(movement),
        ..StateClaim::default()
    }
}

#[test]
fn validate_checks_ownership() {
    let mut town = Checked::new();
    let (ped, before) = (town.town.ped(ANA), town.step(ANA, 0.0).position);
    let claim = town.step(ANA, 0.1);
    let now = town.town.now + 1;
    let verdict = town.send_at(BEN, ped, claim, now);
    assert_eq!(verdict, Verdict::Reject(RejectReason::NotOwner));
    assert_eq!(town.town.world.position(ped), before);
    assert_eq!(town.rejects.get(), 1);
}

#[test]
fn validate_checks_speed_per_kind_and_movement() {
    let mut town = Checked::new();
    assert_eq!(town.turns_into(ANA, MovementState::Sprint), Verdict::Accept);
    let mut run = |mps: f32| {
        let claim = town.step(ANA, mps * TICK);
        town.send(ANA, claim)
    };
    // 8 m/s, and up to 10.5 with the slack.
    assert_eq!(run(8.0), Verdict::Accept);
    assert_eq!(run(10.4), Verdict::Accept);
    assert_eq!(run(12.0), Verdict::Reject(RejectReason::Speed));
    let refusals = town.validator.refusals(ANA);
    assert!(
        refusals.starts_with("1 Speed; last Sprint at ") && refusals.ends_with(" in 1 ticks"),
        "{refusals}"
    );

    // Walking has its own limit, and stopping to sprint does not make the last stride illegal.
    let claim = StateClaim {
        movement: Some(MovementState::Walk),
        ..town.step(ANA, 8.0 * TICK)
    };
    assert_eq!(town.send(ANA, claim), Verdict::Accept);
    let claim = town.step(ANA, 8.0 * TICK);
    assert_eq!(town.send(ANA, claim), Verdict::Reject(RejectReason::Speed));

    let mut town = Checked::new();
    town.town.drive(BEN);
    let car = town.town.car;
    let mut drive = |mps: f32| {
        town.town.now += 1;
        let [x, y, z] = town.town.world.position(car).expect("live");
        let claim = StateClaim {
            position: Some([x, y + mps * TICK, z]),
            ..StateClaim::default()
        };
        town.send_at(BEN, car, claim, town.town.now)
    };
    assert_eq!(drive(60.0), Verdict::Accept);
    assert_eq!(drive(80.0), Verdict::Reject(RejectReason::Speed));
}

/// Lost updates leave more time for the same way.
#[test]
fn validate_checks_speed_over_the_time_since_the_last_update() {
    let mut town = Checked::new();
    town.turns_into(ANA, MovementState::Sprint);
    town.town.now += 9;
    let claim = town.step(ANA, 8.0 * 10.0 * TICK);
    assert_eq!(town.send(ANA, claim), Verdict::Accept);
}

/// The server stood still and judged nobody meanwhile, so the owner still has its ped.
#[test]
fn a_pause_of_the_server_is_no_offence_of_a_player() {
    let mut town = Checked::new();
    town.turns_into(ANA, MovementState::Sprint);
    town.town.now += 59;
    let too_far = town.step(ANA, 8.0 * 90.0 * TICK);
    assert_eq!(
        town.send(ANA, too_far),
        Verdict::Reject(RejectReason::Teleport)
    );
    let claim = town.step(ANA, 8.0 * 60.0 * TICK);
    assert_eq!(town.send(ANA, claim), Verdict::Accept);
}

/// While the server had it, it stood still: that time is no head start for who gets it back.
#[test]
fn the_time_without_an_owner_explains_no_distance() {
    let mut town = Checked::new();
    town.turns_into(ANA, MovementState::Sprint);
    let ped = town.town.ped(ANA);
    town.town.ticks(16, &[]);
    assert_eq!(simulator(&town.town.world, ped), None, "silent");
    let still = town.step(ANA, 0.0);
    while simulator(&town.town.world, ped).is_none() {
        assert_eq!(town.send(ANA, still), Verdict::Drop);
        town.town.ticks(1, &[]);
    }
    let claim = town.step(ANA, 8.0 * 30.0 * TICK);
    assert_eq!(
        town.send(ANA, claim),
        Verdict::Reject(RejectReason::Teleport)
    );
}

#[test]
fn validate_checks_teleport() {
    let mut town = Checked::new();
    let claim = town.step(ANA, 30.0);
    let before = town.step(ANA, 0.0).position;
    assert_eq!(
        town.send(ANA, claim),
        Verdict::Reject(RejectReason::Teleport)
    );
    // Rejected means not corrected and not taken away.
    let ped = town.town.ped(ANA);
    assert_eq!(town.town.world.position(ped), before);
    assert_eq!(simulator(&town.town.world, ped), Some(ANA));
    let claim = town.step(ANA, 0.05);
    assert_eq!(town.send(ANA, claim), Verdict::Accept);
}

#[test]
fn validate_checks_state_changes() {
    let illegal = Verdict::Reject(RejectReason::StateChange);
    let mut town = Checked::new();
    assert_eq!(town.turns_into(ANA, MovementState::InVehicle), illegal);
    town.town.request(ANA, Seat::Driver);
    town.town.tick();
    let accept = Verdict::Accept;
    assert_eq!(town.turns_into(ANA, MovementState::InVehicle), accept);
    // The updates it sent before it learnt that it was taken out are not a violation.
    let car = town.town.car;
    town.town
        .table
        .release_seat(&mut town.town.world, ANA, car, Seat::Driver);
    assert_eq!(town.turns_into(ANA, MovementState::InVehicle), accept);
    assert_eq!(town.turns_into(ANA, MovementState::Idle), accept);
    assert_eq!(town.turns_into(ANA, MovementState::InVehicle), illegal);

    assert_eq!(town.turns_into(BEN, MovementState::Dead), accept);
    assert_eq!(town.turns_into(BEN, MovementState::Sprint), illegal);
    // By now an update that said idle may have been lost, so this cannot be held against it.
    assert_eq!(town.turns_into(BEN, MovementState::Sprint), accept);
}

/// A replayed or late update is not a violation, whoever sends it.
#[test]
fn validate_checks_monotonic_tick() {
    let mut town = Checked::new();
    let (ped, claim) = (town.town.ped(ANA), town.step(ANA, 0.05));
    let last = town.town.world.last_update_tick(ped).expect("live");
    for tick in [last, last - 1] {
        assert_eq!(town.send_at(ANA, ped, claim, tick), Verdict::Drop);
    }
    town.town.now += 40;
    let now = town.town.now;
    assert_eq!(town.send_at(ANA, ped, claim, now - 16), Verdict::Drop);
    assert_eq!(town.send_at(ANA, ped, claim, now - 15), Verdict::Accept);
    assert_eq!(town.rejects.get(), 0);

    let gone = town.town.ped(CLEO);
    town.town.world.despawn(gone);
    assert_eq!(town.send_at(CLEO, gone, claim, now), Verdict::Drop);
}

#[test]
fn validate_checks_future_tick() {
    let mut town = Checked::new();
    let (ped, claim, now) = (town.town.ped(ANA), town.step(ANA, 0.0), town.town.now);
    let verdict = town.send_at(ANA, ped, claim, now + 31);
    assert_eq!(verdict, Verdict::Reject(RejectReason::Future));
    assert_eq!(town.send_at(ANA, ped, claim, now + 30), Verdict::Accept);
}

#[test]
fn validate_checks_field_range() {
    let mut town = Checked::new();
    let out = Verdict::Reject(RejectReason::Range);
    for x in [50_000.0, f32::NAN, f32::INFINITY] {
        let claim = StateClaim {
            position: Some([x, 0.0, 0.0]),
            ..StateClaim::default()
        };
        assert_eq!(town.send(ANA, claim), out, "{x}");
        town.town.now += 30;
    }
    let claim = StateClaim {
        speed: Some(f32::NAN),
        ..StateClaim::default()
    };
    assert_eq!(town.send(ANA, claim), out);
}

/// Health is cosmetic: every value is fine (ADR-0030).
#[test]
fn validate_checks_accept_any_health() {
    let mut town = Checked::new();
    for health in [0, 255, 1] {
        let claim = StateClaim {
            health: Some(health),
            ..StateClaim::default()
        };
        assert_eq!(town.send(ANA, claim), Verdict::Accept);
    }
}

#[test]
fn a_passenger_is_where_its_vehicle_is() {
    let mut town = Checked::new();
    town.town.request(ANA, Seat::Driver);
    town.town.tick();
    let ped = town.town.ped(ANA);
    let seat = town.town.world.position(ped);
    let claim = StateClaim {
        movement: Some(MovementState::InVehicle),
        ..town.step(ANA, 500.0)
    };
    assert_eq!(town.send(ANA, claim), Verdict::Accept);
    assert_eq!(town.town.world.position(ped), seat);
}

/// It gets out beside the vehicle, which no walk explains. That is good for once, and not for far.
#[test]
fn a_ped_that_leaves_its_seat_may_step_out() {
    for (metres, verdict) in [
        (2.5, Verdict::Accept),
        (3.5, Verdict::Reject(RejectReason::Teleport)),
    ] {
        let mut town = Checked::new();
        town.town.request(ANA, Seat::Driver);
        town.town.tick();
        let sits = town.step(ANA, 0.0);
        assert_eq!(town.send(ANA, sits), Verdict::Accept);
        let car = town.town.car;
        town.town
            .table
            .release_seat(&mut town.town.world, ANA, car, Seat::Driver);
        let out = town.step(ANA, metres);
        assert_eq!(town.send(ANA, out), verdict, "{metres} m");
        if verdict == Verdict::Accept {
            let again = town.step(ANA, metres);
            assert_ne!(town.send(ANA, again), Verdict::Accept);
        }
    }
}

/// Farther than an idle ped gets since its last update, but not a teleport.
fn jump(town: &mut Checked, client: ClientId) -> Verdict {
    let last = town.town.world.last_update_tick(town.town.ped(client));
    let elapsed = town.town.now.0 + 1 - last.expect("live").0;
    let claim = town.step(client, 4.25 * elapsed as f32 * TICK + 0.2);
    town.send(client, claim)
}

#[test]
fn third_violation_freezes() {
    let mut town = Checked::new();
    let ped = town.town.ped(ANA);
    let speeding = Verdict::Reject(RejectReason::Speed);
    assert_eq!(jump(&mut town, ANA), speeding);
    assert_eq!(jump(&mut town, ANA), speeding);
    assert_eq!(town.town.world.violations(ped), Some(2));
    town.town.now += 27;
    assert_eq!(
        jump(&mut town, ANA),
        Verdict::Takeback(TakebackReason::Speed)
    );
    assert_eq!(simulator(&town.town.world, ped), None);
    let told = town.town.notices.pop().expect("a notice");
    assert_eq!(told.client, ANA);
    assert_eq!(
        told.message,
        ControlMessage::OwnershipRevoked {
            entity: ped.bits(),
            reason: TakebackReason::Speed,
        }
    );

    // What it sends until it learns that is dropped, and it can earn the ped back.
    for _ in 0..61 {
        let claim = town.step(ANA, 0.0);
        assert_eq!(town.send(ANA, claim), Verdict::Drop);
        let (table, world) = (&mut town.town.table, &mut town.town.world);
        table.tick(world, town.town.now, &mut town.town.notices);
    }
    assert_eq!(simulator(&town.town.world, ped), Some(ANA));
    let claim = town.step(ANA, 0.05);
    assert_eq!(town.send(ANA, claim), Verdict::Accept);
    assert_eq!(town.rejects.get(), 3);
}

/// Violations have to come within 30 ticks to add up.
#[test]
fn spread_violations_do_not_freeze() {
    let mut town = Checked::new();
    for _ in 0..8 {
        assert_eq!(jump(&mut town, ANA), Verdict::Reject(RejectReason::Speed));
        town.town.now += 13;
        let still = town.step(ANA, 0.0);
        assert_eq!(town.send(ANA, still), Verdict::Accept);
    }
}

#[test]
fn a_respawn_is_a_legal_teleport_once() {
    let mut town = Checked::new();
    let far = |town: &Checked, movement| StateClaim {
        movement: Some(movement),
        ..town.step(ANA, 900.0)
    };
    let teleport = Verdict::Reject(RejectReason::Teleport);
    // In the update that says so.
    town.turns_into(ANA, MovementState::Dead);
    let claim = far(&town, MovementState::Idle);
    assert_eq!(town.send(ANA, claim), Verdict::Accept);
    assert_eq!(town.send(ANA, far(&town, MovementState::Idle)), teleport);

    // Up to two seconds later.
    town.turns_into(ANA, MovementState::Dead);
    town.turns_into(ANA, MovementState::Idle);
    town.town.now += 50;
    let claim = far(&town, MovementState::Walk);
    assert_eq!(town.send(ANA, claim), Verdict::Accept);
    town.town.now += 30;
    assert_eq!(town.send(ANA, far(&town, MovementState::Idle)), teleport);

    // Not after them.
    town.turns_into(ANA, MovementState::Dead);
    town.turns_into(ANA, MovementState::Idle);
    town.town.now += 60;
    assert_eq!(town.send(ANA, far(&town, MovementState::Idle)), teleport);
}

/// BEN tries to move the ped of ANA.
fn meddle(town: &mut Checked) -> Verdict {
    let (ped, claim) = (town.town.ped(ANA), town.step(ANA, 0.1));
    town.town.now += 1;
    town.send_at(BEN, ped, claim, town.town.now)
}

#[test]
fn disconnect_threshold() {
    let rejected = Verdict::Reject(RejectReason::NotOwner);
    let mut town = Checked::new();
    for _ in 0..19 {
        assert_eq!(meddle(&mut town), rejected);
    }
    // The first of them is a minute old when the 20th comes.
    town.town.now += 60 * 30 - 19;
    assert_eq!(meddle(&mut town), rejected);

    let mut town = Checked::new();
    for _ in 0..19 {
        assert_eq!(meddle(&mut town), rejected);
    }
    town.town.now += 60 * 30 - 20;
    assert_eq!(meddle(&mut town), Verdict::Disconnect);
    assert_eq!(town.rejects.get(), 20);
    assert_eq!(town.validator.refusals(BEN), "20 NotOwner");

    // Whoever gets the id next starts anew.
    town.validator.forget(BEN);
    assert_eq!(meddle(&mut town), rejected);
}

/// The last updates of a driver who gets out arrive after the car has a new one.
#[test]
fn a_handover_costs_no_violation() {
    let mut town = Checked::new();
    let car = town.town.car;
    let still = StateClaim::default();
    town.town.drive(BEN);
    town.town.now += 1;
    assert_eq!(
        town.send_at(BEN, car, still, town.town.now),
        Verdict::Accept
    );

    town.town
        .table
        .release_seat(&mut town.town.world, BEN, car, Seat::Driver);
    town.town.now += 1;
    assert_eq!(town.send_at(BEN, car, still, town.town.now), Verdict::Drop);
    town.town.drive(CLEO);
    town.town.now += 1;
    assert_eq!(
        town.send_at(CLEO, car, still, town.town.now),
        Verdict::Accept
    );
    town.town.now += 1;
    assert_eq!(town.send_at(BEN, car, still, town.town.now), Verdict::Drop);
    assert_eq!(town.rejects.get(), 0);

    town.town.now += 15;
    let late = town.send_at(BEN, car, still, town.town.now);
    assert_eq!(late, Verdict::Reject(RejectReason::NotOwner));
}

/// 30 minutes of an honest client on a bad connection: 5 % of its updates are lost, and it walks,
/// sprints, jumps, falls, dies and respawns after a second or more.
#[test]
fn an_honest_client_is_never_rejected() {
    let mut town = Checked::new();
    let mut random = 0x2545_f491_u32;
    let mut next = |bound: u32| {
        random ^= random << 13;
        random ^= random >> 17;
        random ^= random << 5;
        random % bound
    };
    let mut state = MovementState::Idle;
    let mut at = town.step(ANA, 0.0).position.expect("a position");
    let (mut sent, mut held) = (0, 0_u32);
    for _ in 0..30 * 60 * 30 {
        held += 1;
        if next(20) == 0 && (state != MovementState::Dead || held > 30) {
            let before = state;
            state = match (state, next(8)) {
                (MovementState::Dead, _) => {
                    // The game moves it to a hospital.
                    at = [next(4_000) as f32, next(4_000) as f32, 30.0];
                    MovementState::Idle
                }
                (_, 0) => MovementState::Dead,
                (_, 1) => MovementState::Walk,
                (_, 2) => MovementState::Fall,
                (_, 3) => MovementState::Jump,
                (_, 4) => MovementState::Idle,
                _ => MovementState::Sprint,
            };
            if state != before {
                held = 0;
            }
        }
        let speed = match state {
            MovementState::Idle | MovementState::Dead => 0.0,
            MovementState::Walk => 3.0,
            MovementState::Fall => (held as f32 * TICK * 9.8).min(50.0),
            _ => 8.0,
        };
        at[next(2) as usize] += speed * TICK;
        let claim = StateClaim {
            position: Some(at),
            movement: Some(state),
            ..StateClaim::default()
        };
        if next(20) == 0 {
            town.town.now += 1;
            continue;
        }
        sent += 1;
        assert_eq!(town.send(ANA, claim), Verdict::Accept, "{state:?} {at:?}");
    }
    assert!(sent > 50_000, "{sent}");
}
