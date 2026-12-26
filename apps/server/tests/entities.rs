//! A script of the real server makes a vehicle, the players see it, and it goes with the resource.

mod common;

use common::client::Client;
use common::{Server, write};
use sixm_proto::ControlMessage;
use sixm_proto::control::EntityKind;

const CARS: &str = r#"
capabilities = ["game.spawn", "game.read", "players.read"]

[[commands]]
name = "who"
"#;
const CARS_SERVER: &str = r#"local at = vector.create(3, 0, 0)
local car = CreateVehicle({ model = "sultan", at = at, heading = 90 })
print(`made at {GetEntityCoords(car)}, heading {GetEntityHeading(car)}`)
print(pcall(CreateVehicle, { model = "a_boat_of_mine", at = at, heading = 0 }))
RegisterCommand("who", function()
    for _, player in GetPlayers() do
        local ped = GetPlayerPed(player)
        print(`player at {GetEntityCoords(ped)} in {GetPlayerVehicle(player) or "no car"}`)
        print(pcall(DeleteEntity, ped))
    end
end)"#;

/// The vehicle the server tells `client` of.
async fn vehicle(client: &mut Client) -> u32 {
    loop {
        if let ControlMessage::EntitySpawned {
            entity,
            kind: EntityKind::Vehicle,
            ..
        } = client.hear().await
        {
            return entity;
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_car_a_script_made_is_seen_by_all_and_goes_with_it() {
    let mut server = Server::with("entities", |folder| {
        write(folder, "cars", CARS, CARS_SERVER);
        // Where the test can name where the players appear.
        let lines = "[net]\nspawn_position = [0.0, 0.0, 0.0]\n[resources]\nstart = [\"cars\"]\n\
                     [capabilities.cars]\ngrant = [\"game.spawn\"]\n";
        std::fs::write(folder.join(common::CONFIG), lines).expect("server.toml");
    });
    server.logs("made at 3, 0, 0, heading 90");
    server.logs("`a_boat_of_mine` is not a model the server may create");
    let mut ann = Client::join(&server.address(), "ann").await;
    let mut bob = Client::join(&server.address(), "bob").await;
    let car = vehicle(&mut ann).await;
    assert_eq!(vehicle(&mut bob).await, car);

    server.type_line("who");
    server.logs("player at 0, 0, 0 in no car");
    server.logs("a resource removes only what it made");

    server.type_line("stop cars");
    for client in [&mut ann, &mut bob] {
        while client.hear().await != (ControlMessage::EntityExit { entity: car }) {}
    }
}
