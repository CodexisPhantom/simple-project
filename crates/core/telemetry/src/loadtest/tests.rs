use super::*;
use crate::metrics::{BYTES_PER_S_BOUNDS, PER_STEP_BOUNDS_US, SERVER_TICK_BOUNDS_US};
use crate::metrics::{Histogram, Registry, Sample};

/// A server and its bots that a test moves second by second.
struct World {
    registry: Registry,
    at: Duration,
    tick_us: Histogram,
    client: Histogram,
    steps: [Histogram; steps::NAMES.len()],
    players: u32,
    joined: u32,
    lost: u32,
    rx_bytes: u64,
    ticks: u64,
}

impl World {
    fn new() -> Self {
        let registry = Registry::new();
        Self {
            at: Duration::ZERO,
            tick_us: registry
                .histogram("sixm_server_tick_duration_us", SERVER_TICK_BOUNDS_US)
                .expect("new"),
            client: registry
                .histogram("sixm_server_client_tx_bytes_per_s", BYTES_PER_S_BOUNDS)
                .expect("new"),
            steps: steps::NAMES.map(|name| {
                let new = registry.histogram(name, PER_STEP_BOUNDS_US);
                new.expect("new")
            }),
            registry,
            players: 0,
            joined: 0,
            lost: 0,
            rx_bytes: 0,
            ticks: 0,
        }
    }

    fn snapshot(&self, name: &str) -> HistogramSnapshot {
        let mut samples = Vec::new();
        self.registry.snapshot(&mut samples);
        let found = samples.iter().find_map(|sample| match sample {
            Sample::Histogram {
                name: it,
                histogram,
            } if *it == name => Some(*histogram),
            _ => None,
        });
        found.expect("registered")
    }

    /// One second in which every tick took `tick_us` and every client got `bytes`.
    fn second(&mut self, tick_us: u64, bytes: u64) -> Look {
        self.at += Duration::from_secs(1);
        for _ in 0..30 {
            self.tick_us.record(tick_us);
            // Two thirds in the last step of a tick, the rest in the first.
            self.steps[7].record(tick_us - tick_us / 3);
            self.steps[0].record(tick_us / 3);
        }
        for _ in 0..self.players {
            self.client.record(bytes);
        }
        self.rx_bytes += bytes * u64::from(self.players);
        self.ticks += 30 * u64::from(self.players);
        let usage = |cpu_ms: u32| Usage {
            cpu: self.at / 1000 * cpu_ms,
            rss_mb: 100,
        };
        Look {
            at: self.at,
            server: Server {
                players: self.players.into(),
                tick_us: self.snapshot("sixm_server_tick_duration_us"),
                script_us: self.snapshot("sixm_server_tick_duration_us"),
                client_bytes_per_s: self.snapshot("sixm_server_client_tx_bytes_per_s"),
                tx_bytes_per_s: bytes * u64::from(self.players),
                overruns: 0,
                records_dropped: 0,
                steps: steps::NAMES.map(|name| self.snapshot(name)),
            },
            server_os: Some(usage(500)),
            bots: Bots {
                joined: self.joined,
                lost: self.lost,
                rx_bytes: self.rx_bytes,
                ticks: self.ticks,
                os: Some(usage(2000)),
            },
        }
    }

    /// Lets `bots` in, which the server is busy with, and settles.
    fn join(&mut self, run: &mut StepUp) {
        (self.players, self.joined) = (run.asked(), run.asked());
        // Joining costs a lot, and is in no step.
        assert_eq!(run.look(&self.second(30_000, 60_000)), Next::Look);
        assert_eq!(run.look(&self.second(30_000, 60_000)), Next::Look);
    }

    /// Looks until the step is over.
    fn step(&mut self, run: &mut StepUp, tick_us: u64) -> Next {
        loop {
            let next = run.look(&self.second(tick_us, 5000));
            if next != Next::Look {
                return next;
            }
        }
    }
}

fn plan(step: u64, break_after: u64) -> Plan {
    Plan {
        start: 8,
        add: 8,
        max: 24,
        step: Duration::from_secs(step),
        settle: Duration::from_secs(1),
        join: Duration::from_secs(10),
        break_after: Duration::from_secs(break_after),
        ceilings: Ceilings::default(),
    }
}

#[test]
fn three_good_steps_give_three_rows_without_what_joining_cost() {
    let (mut world, mut run) = (World::new(), StepUp::new(plan(4, 30)));
    for expected in [Next::Join(16), Next::Join(24), Next::Stop] {
        world.join(&mut run);
        assert_eq!(world.step(&mut run, 900), expected);
    }
    assert_eq!(run.broke(), None);
    assert_eq!(run.last_good(), Some(24));
    let players: Vec<_> = run.rows().iter().map(|row| (row.asked, row.good)).collect();
    assert_eq!(players, [(8, true), (16, true), (24, true)]);

    let figures = run.rows()[2].figures.expect("measured");
    assert_eq!(figures.ticks, 120);
    assert_eq!(
        (
            figures.tick_p50_us,
            figures.tick_p99_us,
            figures.tick_max_us
        ),
        (1000, 1000, 1000)
    );
    assert!((figures.tick_mean_us - 900.0).abs() < 0.1);
    assert!((figures.cpu_us_per_player_per_tick - 37.5).abs() < 0.1);
    assert_eq!(figures.client_p99_bytes_per_s, 6000);
    assert!((figures.client_mean_bytes_per_s - 5000.0).abs() < 0.1);
    assert!((figures.bots_rx_bytes_per_s - 5000.0).abs() < 0.1);
    assert!((figures.server_tx_bytes_per_s - 120_000.0).abs() < 0.1);
    assert!((figures.server_cpu_cores.expect("told") - 0.5).abs() < 0.01);
    assert!((figures.bots_cpu_cores.expect("told") - 2.0).abs() < 0.01);
    assert!((figures.bots_ticks_per_s - 30.0).abs() < 0.1);

    // Of this step alone: the 30 000 µs of the ticks in which bots joined are in none of them.
    let costs = &run.rows()[2].tick_steps;
    let first: Vec<_> = costs
        .iter()
        .take(2)
        .map(|it| (it.step, it.mean_us))
        .collect();
    assert_eq!(first, [("rest", 600.0), ("receive", 300.0)]);
    assert_eq!(costs.len(), 8);

    let table = run.table();
    assert_eq!(table.lines().count(), 5, "{table}");
    let json = run.summary(&[("profile", Fact::Text("a \"box\"".to_owned()))]);
    assert!(
        json.starts_with("{\"schema\":1,\"profile\":\"a \\\"box\\\"\","),
        "{json}"
    );
    for part in [
        "\"players\":24,\"joined\":24,\"stayed\":24,\"server_players\":24,\"good\":true",
        "\"tick_p99_us\":1000",
        "\"tick_steps_pct_of_tick\":100.0,\"tick_steps\":{\"rest\":{\"p50_us\":",
        "\"last_good_players\":24,\"broke\":null}",
    ] {
        assert!(json.contains(part), "no {part} in {json}");
    }
}

#[test]
fn thirty_broken_seconds_end_the_run_and_twenty_nine_do_not() {
    // A step of 29 s that is all over the budget, then a good one.
    let (mut world, mut run) = (World::new(), StepUp::new(plan(29, 30)));
    world.join(&mut run);
    assert_eq!(world.step(&mut run, 20_000), Next::Join(16));
    assert_eq!(run.broke(), None);
    let first = &run.rows()[0];
    assert_eq!(
        (first.good, &first.over[..]),
        (false, &[Budget::TickP99][..])
    );
    assert_eq!(
        run.last_good(),
        None,
        "a step over a budget is not a result"
    );

    // The same, one second longer.
    let (mut world, mut run) = (World::new(), StepUp::new(plan(40, 30)));
    world.join(&mut run);
    assert_eq!(world.step(&mut run, 900), Next::Join(16));
    world.join(&mut run);
    assert_eq!(world.step(&mut run, 20_000), Next::Stop);
    assert_eq!(run.broke(), Some((Broke::Budget(Budget::TickP99), 2)));
    assert_eq!(run.last_good(), Some(8));
    let figures = run.rows()[1].figures.expect("measured");
    assert_eq!(figures.measured, Duration::from_secs(30));
    assert!(
        run.summary(&[])
            .contains("\"broke\":{\"what\":\"tick p99\",\"step\":2}")
    );
}

#[test]
fn a_break_counts_over_the_steps() {
    let (mut world, mut run) = (World::new(), StepUp::new(plan(4, 6)));
    world.join(&mut run);
    assert_eq!(world.step(&mut run, 20_000), Next::Join(16));
    world.join(&mut run);
    assert_eq!(world.step(&mut run, 20_000), Next::Stop);
    assert_eq!(run.broke(), Some((Broke::Budget(Budget::TickP99), 2)));
    assert_eq!(run.rows()[1].figures.expect("measured").ticks, 60);
}

#[test]
fn a_look_without_a_bandwidth_sample_does_not_end_a_break() {
    let mut plan = plan(10, 3);
    plan.ceilings.client_bytes_per_s = 1000;
    let (mut world, mut run) = (World::new(), StepUp::new(plan));
    world.join(&mut run);
    let first = world.second(900, 5000);
    assert_eq!(run.look(&first), Next::Look);
    // The server has counted nothing new in the next two.
    let mut quiet = || {
        let mut look = world.second(900, 5000);
        look.server.client_bytes_per_s = first.server.client_bytes_per_s;
        look
    };
    assert_eq!(run.look(&quiet()), Next::Look);
    assert_eq!(run.look(&quiet()), Next::Stop);
    assert_eq!(
        run.broke(),
        Some((Broke::Budget(Budget::ClientBandwidth), 1))
    );
}

#[test]
fn a_ceiling_below_what_is_sent_names_the_bandwidth() {
    let mut plan = plan(4, 2);
    plan.ceilings.client_bytes_per_s = 0;
    let (mut world, mut run) = (World::new(), StepUp::new(plan));
    world.join(&mut run);
    assert_eq!(world.step(&mut run, 900), Next::Stop);
    assert_eq!(
        run.broke(),
        Some((Broke::Budget(Budget::ClientBandwidth), 1))
    );
}

#[test]
fn a_step_without_all_its_bots_is_never_good() {
    // One is refused.
    let (mut world, mut run) = (World::new(), StepUp::new(plan(4, 30)));
    (world.players, world.joined, world.lost) = (7, 7, 1);
    assert_eq!(run.look(&world.second(900, 5000)), Next::Stop);
    assert_eq!(run.broke(), Some((Broke::Bots, 1)));
    let row = &run.rows()[0];
    assert_eq!(
        (row.asked, row.joined, row.stayed, row.good),
        (8, 7, 6, false)
    );
    assert!(row.figures.is_none());
    assert!(run.summary(&[]).contains("\"tick_p99_us\":null"));

    // One never comes.
    let (mut world, mut run) = (World::new(), StepUp::new(plan(4, 30)));
    (world.players, world.joined) = (7, 7);
    for _ in 0..11 {
        assert_eq!(run.look(&world.second(900, 5000)), Next::Look);
    }
    assert_eq!(run.look(&world.second(900, 5000)), Next::Stop);
    assert_eq!(run.broke(), Some((Broke::Bots, 1)));

    // One is dropped while the step is measured.
    let (mut world, mut run) = (World::new(), StepUp::new(plan(4, 30)));
    world.join(&mut run);
    assert_eq!(run.look(&world.second(900, 5000)), Next::Look);
    (world.players, world.lost) = (7, 1);
    assert_eq!(run.look(&world.second(900, 5000)), Next::Stop);
    assert_eq!(run.broke(), Some((Broke::Bots, 1)));
    assert!(!run.rows()[0].good);
    assert_eq!(run.last_good(), None);
}

#[test]
fn what_the_system_says_of_a_process_is_read() {
    let usage = |cpu_ms, rss_mb| {
        Some(Usage {
            cpu: Duration::from_millis(cpu_ms),
            rss_mb,
        })
    };
    assert_eq!(usage_of_ps("  20480   1:02.50\n"), usage(62_500, 20));
    assert_eq!(usage_of_ps("2048 01:02:03"), usage(3_723_000, 2));
    assert_eq!(usage_of_ps("2048 1-00:00:01"), usage(86_401_000, 2));
    assert_eq!(usage_of_ps(""), None);
    let line = "\"sixm-bot.exe\",\"42\",\"Console\",\"1\",\"20,480 K\",\"Running\",\"a\\b\",\
                \"0:01:05\",\"N/A\"\r\n";
    assert_eq!(usage_of_tasklist(line), usage(65_000, 20));
    assert_eq!(usage_of_tasklist("INFO: No tasks are running."), None);
    assert_eq!(
        cpu_of_cpuinfo("processor\t: 0\nmodel name\t: A CPU @ 3 GHz\n").as_deref(),
        Some("A CPU @ 3 GHz")
    );
    assert_eq!(ram_mb_of_meminfo("MemTotal:  2048 kB\n"), Some(2));
}
