//! Servers: the addresses the user has been to, as the window shows them.

use sixm_layers::ConnectTarget;

use crate::config::Settings;
use crate::ui::Place;

/// A server for the window: without its port when that is the usual one, which is how a user types it.
pub fn place(target: &ConnectTarget, settings: &Settings) -> Place {
    let whole = target.to_string();
    let is_usual = target.port() == sixm_proto::DEFAULT_PORT;
    let (host, port) = whole.rsplit_once(':').unwrap_or((&whole, ""));
    Place {
        address: if is_usual { host } else { &whole }.into(),
        host: target.host().into(),
        port: if is_usual { "" } else { port }.into(),
        favorite: settings.is_favorite(target),
    }
}

/// The servers of a list in the settings. A user can write anything into the file; what is no address
/// is not shown, and stays there.
pub fn places(addresses: &[String], settings: &Settings) -> Vec<Place> {
    let targets = addresses.iter().filter_map(|it| it.parse().ok());
    targets.map(|it| place(&it, settings)).collect()
}

/// Every server the launcher knows: the newest visits first, then the favourites that are not among
/// them.
pub fn known(settings: &Settings) -> Vec<Place> {
    let mut all: Vec<ConnectTarget> = Vec::new();
    let addresses = settings.connect.recent.iter();
    for address in addresses.chain(&settings.favorites.servers) {
        if let Ok(target) = address.parse()
            && !all.contains(&target)
        {
            all.push(target);
        }
    }
    all.iter().map(|it| place(it, settings)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_server_looks_the_way_a_user_types_it() {
        let settings = Settings::default();
        for (address, shown, host, port) in [
            (
                "Play.example.net",
                "play.example.net",
                "play.example.net",
                "",
            ),
            (
                "play.example.net:30210",
                "play.example.net",
                "play.example.net",
                "",
            ),
            ("192.0.2.10:7", "192.0.2.10:7", "192.0.2.10", "7"),
            ("[2001:db8::7]:30210", "[2001:db8::7]", "2001:db8::7", ""),
            ("[2001:db8::7]:9", "[2001:db8::7]:9", "2001:db8::7", "9"),
        ] {
            let target: ConnectTarget = address.parse().expect("an address");
            let place = place(&target, &settings);
            assert_eq!(place.address, shown);
            assert_eq!((&*place.host, &*place.port), (host, port));
            assert_eq!(place.address.parse(), Ok(target), "it comes back whole");
        }
    }

    #[test]
    fn favourites_follow_the_visits_and_nothing_is_twice() {
        let mut settings = Settings::default();
        settings.visit(&"one".parse().expect("an address"));
        settings.visit(&"two:7".parse().expect("an address"));
        settings.favorites.servers = ["one:30210", "not an address", "three"]
            .map(str::to_owned)
            .to_vec();
        let known = known(&settings);
        let shown: Vec<_> = known.iter().map(|it| (&*it.address, it.favorite)).collect();
        assert_eq!(shown, [("two:7", false), ("one", true), ("three", true)]);
    }
}
