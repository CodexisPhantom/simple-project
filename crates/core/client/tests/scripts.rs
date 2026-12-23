//! The scripts of a client, in a game that is not there.

mod crowd;

use std::sync::Arc;

use crowd::Crowd;
use sixm_client_core::{ClientMetrics, ClientScripts};
use sixm_game_api::fake::{FakeGame, POOL};
use sixm_game_api::{EntityKind, Game, Heading, ModelKey, Player, Vec3, VehicleRequest, World};
use sixm_resources::Manifest;
use sixm_scripting::{Config, Script, TickReport};
use sixm_security::{Capability, CapabilitySet, Grant, ResourceId};
use sixm_telemetry::metrics::{Registry, Sample, names};
use sixm_telemetry::{SystemClock, VirtualClock};

/// What every script here starts with.
const TOOLS: &str = "
    said = {}
    function say(what) said[#said + 1] = tostring(what) end
    function told() return table.concat(said, ', ') end
";

struct Player1 {
    clock: Arc<VirtualClock>,
    game: Arc<FakeGame>,
    scripts: ClientScripts,
}

impl Player1 {
    fn new() -> Self {
        let clock = Arc::new(VirtualClock::new(0, 0));
        let at = Vec3 {
            z: 30.0,
            ..Vec3::default()
        };
        let game = FakeGame::new(Arc::clone(&clock) as _, ModelKey(7), at);
        let game = Arc::new(game);
        Self {
            scripts: scripts(&clock, &game),
            clock,
            game,
        }
    }

    fn start(&mut self, name: &str, source: &str) -> ResourceId {
        start(&mut self.scripts, name, source)
    }

    fn frame(&mut self) -> TickReport {
        self.clock.advance(16_667);
        self.game.advance();
        self.scripts.tick(None)
    }

    fn frames(&mut self, count: usize) {
        for _ in 0..count {
            self.frame();
        }
    }

    fn told(&mut self, resource: ResourceId) -> String {
        told(&mut self.scripts, resource)
    }
}

fn scripts(clock: &Arc<VirtualClock>, game: &Arc<FakeGame>) -> ClientScripts {
    ClientScripts::new(
        Config::default(),
        Arc::clone(clock) as _,
        Arc::clone(game) as _,
    )
}

fn start(scripts: &mut ClientScripts, name: &str, source: &str) -> ResourceId {
    let text = format!("manifest_version = 1\nname = \"{name}\"\nversion = \"1.0.0\"\n");
    let manifest = Manifest::parse(&text).expect("a manifest");
    let granted = [
        Capability::GameRead,
        Capability::GameWrite,
        Capability::GameSpawn,
    ];
    let granted = CapabilitySet::from_iter(granted.map(Grant::Capability));
    let file = |file, source| Script { file, source };
    let files = [file("tools.lua", TOOLS), file("main.lua", source)];
    let started = scripts.host().start(&manifest, granted, &files);
    started.expect("it starts")
}

/// What a resource said so far. An error in a script fails the test.
fn told(scripts: &mut ClientScripts, resource: ResourceId) -> String {
    let host = scripts.host();
    let errors: Vec<_> = host.take_errors().iter().map(ToString::to_string).collect();
    assert!(errors.is_empty(), "{errors:?}");
    let vm = host.vm(resource).expect("it runs");
    vm.lua().load("return told()").eval().expect("text")
}

#[test]
fn a_ped_comes_moves_and_goes_three_times() {
    let mut player = Player1::new();
    let id = player.start(
        "walker",
        "CreateThread(function()
            for run = 1, 3 do
                local at = GetPlayerPosition()
                local ped = CreatePed({ model = 9, at = at, heading = 90 })
                assert(GetEntityHeading(ped) == 90)
                SetEntityHeading(ped, 45)
                for step = 1, 10 do
                    SetEntityCoords(ped, at + vector.create(step, 0, 0))
                    Wait(0)
                end
                SetEntityHealth(ped, 50)
                say(`{GetEntityCoords(ped)} {GetEntityHeading(ped)} {GetEntityHealth(ped)}`)
                assert(GetEntityVelocity(ped) == vector.zero)
                DeleteEntity(ped)
                local is_there, why = pcall(GetEntityCoords, ped)
                assert(not is_there and string.find(why, 'not-found: there is no entity', 1, true), why)
            end
            say('done')
        end)",
    );
    player.frames(50);
    let one = "10, 0, 30 45 50";
    assert_eq!(player.told(id), format!("{one}, {one}, {one}, done"));
    assert_eq!(player.game.entity_count(), 1, "the player is left");
}

#[test]
fn whoever_makes_something_goes_on_once_when_it_is_there() {
    let mut player = Player1::new();
    let id = player.start(
        "garage",
        "for number = 1, 5 do
            CreateThread(function()
                local at = vector.create(number, 0, 0)
                local car = CreateVehicle({ model = 9, at = at, heading = 0 })
                assert(GetEntityCoords(car) == at)
                say(number)
            end)
        end",
    );
    let mut said = Vec::new();
    for _ in 0..12 {
        let before = player.game.entity_count();
        player.frame();
        said.push(player.told(id));
        assert!(player.game.entity_count() <= before + 2, "two at a time");
    }
    said.dedup();
    // Those of one frame go on in the order they were asked for.
    assert_eq!(said, ["", "1, 2", "1, 2, 3, 4", "1, 2, 3, 4, 5"]);
    assert_eq!(player.game.entity_count(), 6);
    assert_eq!(player.frame().threads_resumed, 0);
}

#[test]
fn a_spawn_that_fails_is_an_error_at_its_line() {
    let mut player = Player1::new();
    let world = player.game.world();
    for _ in 1..POOL {
        let (model, position, heading) = (ModelKey(9), Vec3::default(), Heading(0.0));
        let request = VehicleRequest {
            model,
            position,
            heading,
        };
        world.spawn_vehicle(request).expect("room");
    }
    player.scripts.allow_only([ModelKey(9)]);
    let id = player.start(
        "unlucky",
        "local function try(...)
            local is_done, why = pcall(...)
            say(is_done or why)
        end
        local at = vector.zero
        -- Nothing can wait here.
        try(CreatePed, { model = 9, at = at, heading = 0 })
        CreateThread(function()
            try(CreatePed, { model = 9, at = at, heading = 0 })
            try(function() CreatePed({ model = 8, at = at, heading = 0 }) end)
            try(function() CreatePed({ model = 9, at = at, heading = 0 / 0 }) end)
            try(DeleteEntity, GetPlayerPed())
            try(SetPedIntoVehicle, GetPlayerPed(), GetPlayerPed(), 9)
            try(InvokeNative, 1, {})
        end)",
    );
    player.frames(5);
    let told = player.told(id);
    for part in [
        "invalid-argument: Wait works in a thread only",
        "game-unavailable: not ready: room in the entity pool",
        "unlucky/main.lua:10: not-found: request.model: this game has no 0x0000000000000008",
        "invalid-argument: request.heading: expected finite numbers",
        "is not of a script of this client",
        "seat: expected 0 to 3, got 9",
        "capability-denied: `game.native`",
    ] {
        assert!(told.contains(part), "{part}: {told}");
    }
}

#[test]
fn what_a_resource_made_goes_with_it() {
    let mut player = Player1::new();
    let source = "for number = 1, 5 do
        CreateThread(function()
            CreatePed({ model = 9, at = vector.zero, heading = 0 })
        end)
    end";
    let (one, other) = (player.start("one", source), player.start("other", source));
    // Some are there, some are on their way, and some are in line.
    player.frames(4);
    assert!((2..11).contains(&player.game.entity_count()));
    assert!(player.scripts.host().stop(one));
    player.frames(20);
    assert_eq!(player.game.entity_count(), 6);
    assert!(player.scripts.host().stop(other));
    player.frames(2);
    assert_eq!(player.game.entity_count(), 1);
}

#[test]
fn a_frame_has_one_tick() {
    let mut player = Player1::new();
    let registry = Registry::new();
    let metrics = ClientMetrics::register(&registry).expect("a new registry");
    player.scripts.count_into(metrics);
    player.start(
        "busy",
        "CreateThread(function() while true do Wait(0) end end)",
    );
    for _ in 0..3 {
        assert_eq!(player.frame().threads_resumed, 1);
        // The thread of the game comes by again, later in the same frame.
        player.clock.advance(1_000);
        assert_eq!(player.scripts.tick(None), TickReport::default());
    }
    let mut samples = Vec::new();
    registry.snapshot(&mut samples);
    let measured = samples.iter().find_map(|sample| match sample {
        Sample::Histogram { name, histogram } if *name == names::CLIENT_SCRIPT_CPU_US => {
            Some(histogram.count())
        }
        _ => None,
    });
    assert_eq!(measured, Some(3));
}

#[test]
fn a_script_knows_the_entities_of_the_server_by_their_ids() {
    let mut crowd = Crowd::new(Arc::new(SystemClock));
    let mut scripts = scripts(&crowd.clock, &crowd.game);
    let [own, ped, car, unknown] = [0, 1, 80, 81].map(|index| crowd::id(index).bits());
    let source = format!(
        "CreateThread(function()
            assert(GetPlayerPed() == {own} and GetPlayerVehicle() == nil)
            assert(GetEntityCoords({own}) == GetPlayerPosition())
            assert(GetEntityCoords({ped}).y == 1 and GetEntityCoords({car}).y == 80)
            assert(not pcall(GetEntityCoords, {unknown}) and not pcall(DeleteEntity, {ped}))
            -- Local ids are none of these.
            local mine = CreateVehicle({{ model = 7, at = vector.zero, heading = 0 }})
            for index = 0, 81 do assert(mine % 2 ^ 20 ~= index) end
            SetPedIntoVehicle({own}, mine, 1)
            assert(GetPlayerVehicle() == mine)
            say('done')
        end)"
    );
    let id = start(&mut scripts, "map", &source);
    for _ in 0..6 {
        crowd.arrive();
        crowd.frame();
        scripts.tick(Some(&crowd.frame));
    }
    assert_eq!(told(&mut scripts, id), "done");
    let (vehicle, _) = crowd.game.in_vehicle().expect("a ped").expect("a seat");
    assert_eq!(crowd.game.entity(vehicle), Some(EntityKind::Vehicle));
}
