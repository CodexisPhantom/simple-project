//! What the game does to a player who arrives, on the rules of the real server.

#[allow(dead_code, reason = "shared with the tests of seats")]
mod street;

use street::{SEATS, Street};

/// Where the ground is not loaded, or off a roof.
#[test]
fn a_long_fall_breaks_no_rule() {
    let mut street = Street::new(1, 1, SEATS);
    street.players[0].game.fall(true);
    street.ticks(150);
    street.players[0].game.fall(false);
    street.ticks(30);
    assert_eq!(street.rejects.get(), 0);
    let ped = street.players[0].own();
    assert!(street.at(ped)[2] < -100.0, "{:?}", street.at(ped));
}
