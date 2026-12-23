//! The operator's console: commands typed on the standard input of a process.
//!
//! A command is a name, a line of help and a closure, so that the crate that owns what a command
//! shows also owns the command. This module has [`metrics`] (observability.md §5.4 item 3).

use std::io::{self, BufRead, Write};
use std::ops::RangeInclusive;
use std::sync::mpsc::{Receiver, RecvTimeoutError, SyncSender, sync_channel};
use std::thread;
use std::time::Duration;

use crate::metrics::{MetricsReader, export, steps};

/// Lines that may wait for a command to end. Beyond that, reading waits too.
const PENDING_LINES: usize = 16;
/// Seconds between two prints of `metrics watch`.
const WATCH_SECONDS: RangeInclusive<u64> = 1..=3600;
/// What `metrics watch` uses without a number.
const DEFAULT_WATCH_SECONDS: u64 = 1;

type Run = dyn FnMut(&[&str], &mut Session<'_>) -> io::Result<()> + Send;
type Otherwise = dyn FnMut(&str, &mut Session<'_>) -> io::Result<bool> + Send;

struct Command {
    name: &'static str,
    help: String,
    run: Box<Run>,
}

/// The commands of a process.
#[derive(Default)]
pub struct Console {
    commands: Vec<Command>,
    otherwise: Option<Box<Otherwise>>,
}

/// What a running command has: a place to print, and a way to know that it should stop.
pub struct Session<'a> {
    out: &'a mut dyn Write,
    lines: &'a Receiver<String>,
}

impl Session<'_> {
    /// Prints `text` and ends the line if it does not.
    pub fn print(&mut self, text: &str) -> io::Result<()> {
        let end = if text.ends_with('\n') { "" } else { "\n" };
        write!(self.out, "{text}{end}")?;
        self.out.flush()
    }

    /// Waits for `period`, and returns whether the operator pressed Enter meanwhile.
    ///
    /// The end of the input counts as Enter: nobody is left to press it.
    pub fn wait(&mut self, period: Duration) -> bool {
        !matches!(
            self.lines.recv_timeout(period),
            Err(RecvTimeoutError::Timeout)
        )
    }
}

impl Console {
    /// Adds a command. `help` starts with its arguments, if it takes some.
    #[must_use]
    pub fn command(
        self,
        name: &'static str,
        help: &'static str,
        run: impl FnMut(&[&str], &mut Session<'_>) -> io::Result<()> + Send + 'static,
    ) -> Self {
        self.add(name, help.to_owned(), Box::new(run))
    }

    fn add(mut self, name: &'static str, help: String, run: Box<Run>) -> Self {
        debug_assert!(self.commands.iter().all(|command| command.name != name));
        self.commands.push(Command { name, help, run });
        self
    }

    /// Adds a command that prints what `show` returns: as a table, the same every few seconds, or as
    /// JSON.
    #[must_use]
    pub fn numbers(
        self,
        name: &'static str,
        help: &'static str,
        mut show: impl FnMut(Form) -> String + Send + 'static,
    ) -> Self {
        let run = move |arguments: &[&str], session: &mut Session<'_>| {
            let period = match arguments {
                [] => None,
                ["json"] => return session.print(&show(Form::Json)),
                ["watch"] => Some(DEFAULT_WATCH_SECONDS),
                ["watch", seconds] => match seconds.parse() {
                    Ok(seconds) if WATCH_SECONDS.contains(&seconds) => Some(seconds),
                    _ => {
                        let (first, last) = (WATCH_SECONDS.start(), WATCH_SECONDS.end());
                        return session.print(&format!("seconds go from {first} to {last}"));
                    }
                },
                _ => return session.print(&format!("{name} {SHOW_HELP}{help}")),
            };
            loop {
                session.print(&show(Form::Table))?;
                match period {
                    Some(seconds) if !session.wait(Duration::from_secs(seconds)) => {}
                    _ => return Ok(()),
                }
            }
        };
        self.add(name, format!("{SHOW_HELP}{help}"), Box::new(run))
    }

    /// Gives a line with another first word to `run`, which returns whether it knew the word.
    #[must_use]
    pub fn otherwise(
        mut self,
        run: impl FnMut(&str, &mut Session<'_>) -> io::Result<bool> + Send + 'static,
    ) -> Self {
        self.otherwise = Some(Box::new(run));
        self
    }

    /// Runs the commands read from `input` on threads of their own, until it ends.
    ///
    /// The threads are not joined: the one that reads cannot be woken while it waits for a line.
    /// They hold nothing that has to be closed when the process ends.
    pub fn spawn(
        mut self,
        input: impl BufRead + Send + 'static,
        mut out: impl Write + Send + 'static,
    ) -> io::Result<()> {
        let (sender, lines) = sync_channel(PENDING_LINES);
        thread::Builder::new()
            .name("sixm-console".to_owned())
            .spawn(move || self.run(&lines, &mut out))?;
        thread::Builder::new()
            .name("sixm-console-in".to_owned())
            .spawn(move || read_lines(input, &sender))?;
        Ok(())
    }

    /// Runs commands until the input ends or the output is closed.
    fn run(&mut self, lines: &Receiver<String>, out: &mut dyn Write) {
        let mut session = Session { out, lines };
        while let Ok(line) = session.lines.recv() {
            if self.execute(&line, &mut session).is_err() {
                return;
            }
        }
    }

    fn execute(&mut self, line: &str, session: &mut Session<'_>) -> io::Result<()> {
        let mut words = line.split_whitespace();
        let Some(name) = words.next() else {
            return Ok(());
        };
        let arguments: Vec<_> = words.collect();
        if let Some(command) = self.commands.iter_mut().find(|known| known.name == name) {
            return (command.run)(&arguments, session);
        }
        if let Some(otherwise) = &mut self.otherwise
            && otherwise(line, session)?
        {
            return Ok(());
        }
        session.print(&self.usage())
    }

    fn usage(&self) -> String {
        let commands = self.commands.iter();
        let lines = commands.map(|command| format!("\n  {} {}", command.name, command.help));
        format!(
            "unknown command; the commands are:{}",
            lines.collect::<String>()
        )
    }
}

/// Sends the lines of `input` until it ends or the console is gone.
fn read_lines(input: impl BufRead, lines: &SyncSender<String>) {
    for line in input.lines() {
        match line {
            Ok(line) => {
                if lines.send(line).is_err() {
                    return;
                }
            }
            // A line that is not UTF-8 is no command, but the next one may be.
            Err(error) if error.kind() == io::ErrorKind::InvalidData => {}
            Err(_) => return,
        }
    }
}

/// How a command that shows numbers is asked for them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Form {
    /// For the operator.
    Table,
    /// For a program: JSON, a record per line.
    Json,
}

const SHOW_HELP: &str = "[json | watch [seconds]]: ";

/// Adds the `metrics` command: a table, the same table every few seconds, or one line of JSON. And
/// `buckets`, the line of JSON a program reads to tell what happened between two of them.
#[must_use]
pub fn metrics(console: Console, metrics: MetricsReader) -> Console {
    let (mut samples, reader) = (Vec::new(), metrics.clone());
    let console = console.command(
        "buckets",
        "every number on one line of JSON, with the buckets of the histograms",
        move |_, session| {
            let mut samples = Vec::new();
            reader.snapshot(&mut samples);
            session.print(&export::json_line_with_buckets(&samples))
        },
    );
    let help = "what this process measures; Enter ends watch";
    console.numbers("metrics", help, move |form| {
        metrics.snapshot(&mut samples);
        match form {
            Form::Table => export::table(&samples),
            Form::Json => export::json_line(&samples),
        }
    })
}

/// Adds the `perf` command: what each step of the tick costs, and which part of the tick that is. It
/// counts from the last look on, so `watch` shows the last seconds.
#[must_use]
pub fn perf(console: Console, metrics: MetricsReader) -> Console {
    let (mut samples, mut before) = (Vec::new(), Vec::new());
    let help = "what each step of a tick cost since the last look; Enter ends watch";
    console.numbers("perf", help, move |form| {
        metrics.snapshot(&mut samples);
        let costs = steps::costs(&samples, &before);
        std::mem::swap(&mut samples, &mut before);
        match form {
            Form::Table => steps::table(&costs),
            Form::Json => steps::json_line(&costs),
        }
    })
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc::{Sender, channel};
    use std::sync::{Arc, Mutex};
    use std::time::Instant;

    use super::*;
    use crate::metrics::{Counter, PER_STEP_BOUNDS_US, Registry, registry::names};

    /// Output that a test can read while the console writes.
    #[derive(Clone, Default)]
    struct Screen(Arc<Mutex<Vec<u8>>>);

    impl Write for Screen {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(bytes);
            Ok(bytes.len())
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    impl Screen {
        fn text(&self) -> String {
            String::from_utf8(self.0.lock().unwrap().clone()).unwrap()
        }
    }

    fn server() -> (Registry, Counter, Console) {
        let registry = Registry::new();
        let overruns = registry
            .counter(names::SERVER_TICK_OVERRUNS_TOTAL)
            .expect("a new name");
        let console = metrics(Console::default(), registry.reader());
        (registry, overruns, console)
    }

    /// Everything the commands print when the operator types `input` and leaves.
    fn typed(mut console: Console, input: &[u8]) -> String {
        let screen = Screen::default();
        let (sender, lines) = sync_channel(64);
        read_lines(input, &sender);
        drop(sender);
        console.run(&lines, &mut screen.clone());
        screen.text()
    }

    #[test]
    fn metrics_prints_the_table() {
        let (registry, overruns, console) = server();
        overruns.add(3);
        let mut samples = Vec::new();
        registry.snapshot(&mut samples);
        assert_eq!(typed(console, b"metrics\n"), export::table(&samples));
    }

    #[test]
    fn metrics_json_prints_one_line_each_time() {
        let (_registry, overruns, console) = server();
        overruns.add(3);
        let line = format!("{{\"{}\":3}}\n", names::SERVER_TICK_OVERRUNS_TOTAL);
        assert_eq!(
            typed(console, b"metrics json\nmetrics json\n"),
            line.repeat(2)
        );
    }

    #[test]
    fn perf_counts_from_the_last_look_on() {
        let registry = Registry::new();
        let scripts = registry
            .histogram(names::SERVER_STEP_SCRIPTS_US, PER_STEP_BOUNDS_US)
            .expect("a new name");
        let mut console = perf(Console::default(), registry.reader());
        let screen = Screen::default();
        let mut look = || {
            let (sender, lines) = sync_channel(1);
            sender.send("perf json".to_owned()).unwrap();
            drop(sender);
            console.run(&lines, &mut screen.clone());
            screen.text().lines().last().unwrap().to_owned()
        };
        scripts.record(300);
        assert!(look().contains("\"mean_us\":300.0"));
        scripts.record(100);
        assert!(look().contains("\"mean_us\":100.0"));
    }

    #[test]
    fn an_unknown_command_prints_the_commands_and_an_empty_line_nothing() {
        let (.., console) = server();
        let text = typed(console, b"\n   \nstop now\n");
        assert!(text.starts_with("unknown command"), "{text}");
        assert!(
            text.contains(&format!("\n  metrics {SHOW_HELP}what this")),
            "{text}"
        );
        assert_eq!(text.matches("unknown").count(), 1, "{text}");
    }

    #[test]
    fn a_wrong_argument_or_a_line_that_is_not_utf8_leaves_the_console_running() {
        let (.., console) = server();
        let text = typed(
            console,
            b"metrics jsn\nmetrics watch 0\nmetrics watch 1 2\n\xff\xfe\nmetrics json\n",
        );
        let lines: Vec<_> = text.lines().collect();
        assert_eq!(lines.len(), 4, "{text}");
        assert!(lines[0].starts_with("metrics ["), "{text}");
        assert_eq!(lines[1], "seconds go from 1 to 3600");
        assert!(lines[2].starts_with("metrics ["), "{text}");
        assert!(lines[3].starts_with('{'), "{text}");
    }

    #[test]
    fn a_command_added_by_another_crate_gets_its_arguments() {
        let console = Console::default().command("say", "<words>", |words, session| {
            session.print(&words.join("+"))
        });
        assert_eq!(typed(console, b"  say  a   b \n"), "a+b\n");
    }

    #[test]
    fn a_line_with_another_word_goes_on_as_it_was_typed() {
        let console = Console::default()
            .command("say", "<words>", |_, session| session.print("said"))
            .otherwise(|line, session| {
                let is_known = line.starts_with("phone");
                if is_known {
                    session.print(line)?;
                }
                Ok(is_known)
            });
        let text = typed(console, b"say x\nphone  dial \"a  b\"\nchat\n");
        assert!(
            text.starts_with("said\nphone  dial \"a  b\"\nunknown command"),
            "{text}"
        );
    }

    fn watch(console: Console) -> (Sender<String>, Screen, thread::JoinHandle<()>) {
        let mut console = console;
        let screen = Screen::default();
        let (sender, lines) = channel();
        let mut out = screen.clone();
        let running = thread::spawn(move || console.run(&lines, &mut out));
        sender.send("metrics watch 1".to_owned()).unwrap();
        (sender, screen, running)
    }

    fn tables(screen: &Screen) -> usize {
        screen.text().matches("NAME").count()
    }

    #[test]
    fn watch_prints_again_each_second_until_enter() {
        let (_registry, overruns, console) = server();
        let (sender, screen, running) = watch(console);
        let started = Instant::now();
        while tables(&screen) < 3 {
            assert!(started.elapsed() < Duration::from_secs(30), "no output");
            overruns.add(1);
            thread::sleep(Duration::from_millis(10));
        }
        assert!(started.elapsed() >= Duration::from_millis(1900));

        // The next command runs, so watch ended, and so does the console with its input.
        sender.send(String::new()).unwrap();
        sender.send("metrics json".to_owned()).unwrap();
        drop(sender);
        running.join().unwrap();
        assert!(screen.text().trim_end().ends_with('}'), "{}", screen.text());
    }

    #[test]
    fn watch_ends_with_the_input() {
        let (.., console) = server();
        let (sender, screen, running) = watch(console);
        drop(sender);
        running.join().unwrap();
        assert_eq!(tables(&screen), 1);
    }

    #[test]
    fn the_console_cannot_change_what_it_shows() {
        let (registry, overruns, _) = server();
        let reader = registry.reader();
        let mut samples = Vec::new();
        reader.snapshot(&mut samples);
        samples.clear();
        overruns.add(2);
        reader.snapshot(&mut samples);
        assert_eq!(overruns.get(), 2);
        assert_eq!(samples.len(), 1);

        // A metric registered after the reader was made is there too.
        registry.gauge(names::SERVER_PLAYERS).unwrap();
        reader.snapshot(&mut samples);
        assert_eq!(samples.len(), 2);
    }
}
