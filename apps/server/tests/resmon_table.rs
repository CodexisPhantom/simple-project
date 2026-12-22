//! What each resource costs, as the operator of the real server sees it.

mod common;

use common::{Server, write};
use sixm_scripting::ResourceProfile;

#[test]
fn the_operator_sees_the_busiest_resource_first() {
    let mut server = Server::with("resmon", |folder| {
        write(folder, "idle", "", "");
        let script = "CreateThread(function()
            while true do for _ = 1, 20000 do end Wait(0) end
        end)";
        write(folder, "busy", "", script);
    });
    server.answers("ensure idle", "idle 1.0.0 started");
    server.answers("ensure busy", "busy 1.0.0 started");
    // Until its first tick it costs nothing, like the other one.
    let mut cost = 0.0;
    while cost == 0.0 {
        let lines = server.answers("resmon json", "\"busy\"");
        let busy = lines.lines().last().expect("a line");
        cost = ResourceProfile::parse(busy).expect(busy).cpu_ms_per_tick;
    }

    let table = server.answers("resmon", "idle");
    let mut lines = table.lines().map(|line| line.split_whitespace());
    let titles: Vec<_> = lines.next().expect("titles").collect();
    assert_eq!(titles[..3], ["resource", "cpu", "ms"]);
    let rows: Vec<Vec<_>> = lines.map(Iterator::collect).collect();
    let names: Vec<_> = rows.iter().map(|row| row[0]).collect();
    assert_eq!(names, ["busy", "idle"], "{table}");
    let cpu = |row: usize| rows[row][1].parse::<f64>().expect("a number");
    assert!(cpu(0) > cpu(1), "{table}");

    // The same for a program, one line per resource.
    let lines = server.answers("resmon json", "\"busy\"");
    for (line, name) in lines.lines().zip(["idle", "busy"]) {
        assert_eq!(ResourceProfile::parse(line).expect(line).resource, name);
    }
    server.answers("resmon please", "[json | watch [seconds]]");
}
