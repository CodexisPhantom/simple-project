//! The console of the real server, through its standard input and output.

mod common;

use sixm_telemetry::metrics::names;

use common::Server;

#[test]
fn metrics_shows_the_ticks_of_a_running_server() {
    let mut server = Server::start("console");

    server.type_line("metrics json");
    let first = server.read_line();
    let first: serde_json::Value = serde_json::from_str(&first).expect("one JSON object");
    let ticks = |metrics: &serde_json::Value| metrics[names::SERVER_TICK_US]["count"].as_u64();
    let before = ticks(&first).expect("a tick histogram");

    server.type_line("metrics watch 1");
    let mut headers = 0;
    let mut rows = 0;
    while headers < 3 {
        let line = server.read_line();
        headers += usize::from(line.starts_with("NAME"));
        rows += usize::from(line.starts_with(names::SERVER_TICK_US));
    }
    assert_eq!(rows, 2, "one row in each table");

    server.type_line("");
    server.type_line("dial 112");
    server.type_line("metrics json");
    let mut usage = 0;
    let last = loop {
        let line = server.read_line();
        usage += usize::from(line.starts_with("unknown command"));
        if line.starts_with('{') {
            break line;
        }
    };
    assert_eq!(usage, 1);
    let last: serde_json::Value = serde_json::from_str(&last).expect("one JSON object");
    // Two seconds went by, at 30 ticks per second. A loaded machine may skip some.
    let ran = ticks(&last).expect("a tick histogram") - before;
    assert!(ran >= 30, "{ran} ticks");
}

#[test]
fn a_server_without_input_keeps_running() {
    let mut server = Server::start("no-input");
    server.type_line("metrics watch 1");
    // Closes the pipe, as a service manager without a terminal does.
    server.close_input();
    std::thread::sleep(std::time::Duration::from_millis(1500));
    let state = server.process.try_wait().expect("its state");
    assert!(state.is_none(), "{state:?}");
}
