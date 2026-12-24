//! `sv_max_threads` is how many coroutines a resource of the server may have alive.

mod common;

use common::{Server, write};

#[test]
fn sv_max_threads_reaches_the_scripts() {
    let server = Server::with("script-limits", |folder| {
        let script = "local made = 0
            for _ = 1, 100 do
                if not pcall(CreateThread, function() Wait(1000) end) then break end
                made += 1
            end
            print('made ' .. made)";
        write(folder, "races", "", script);
        let cfg = folder.join("server.cfg");
        std::fs::write(cfg, "sv_max_threads 8\nensure races\n").expect("server.cfg");
    });
    // The file itself is one of the eight while it runs.
    server.logs("made 7");
}
