//! The report, in the Test Anything Protocol: a line per test, which CI systems read.

use std::fmt::Write as _;
use std::io::{self, Write};

use sixm_scripting::ScriptError;

use crate::Summary;

/// Why a test failed.
#[derive(Debug)]
pub struct Failure {
    message: String,
    /// The file and the line.
    at: Option<String>,
    trace: String,
}

impl Failure {
    pub fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            at: None,
            trace: String::new(),
        }
    }
}

impl From<ScriptError> for Failure {
    fn from(error: ScriptError) -> Self {
        Self {
            at: (!error.file.is_empty()).then(|| format!("{}:{}", error.file, error.line)),
            message: error.message,
            trace: error.trace,
        }
    }
}

pub struct Report<'a> {
    out: &'a mut dyn Write,
    summary: Summary,
}

impl<'a> Report<'a> {
    pub fn new(out: &'a mut dyn Write) -> io::Result<Self> {
        writeln!(out, "TAP version 14")?;
        let summary = Summary::default();
        Ok(Self { out, summary })
    }

    /// Adds a test of `file`.
    pub fn test(&mut self, file: &str, name: &str, failure: Option<&Failure>) -> io::Result<()> {
        self.summary.tests += 1;
        let number = self.summary.tests;
        let name = description(file, name);
        let Some(failure) = failure else {
            return writeln!(self.out, "ok {number} - {name}");
        };
        self.summary.failed += 1;
        writeln!(self.out, "not ok {number} - {name}\n{}", details(failure))
    }

    pub fn end(self, checks: u32) -> io::Result<Summary> {
        let summary = Summary {
            checks,
            ..self.summary
        };
        let Summary { tests, failed, .. } = summary;
        writeln!(self.out, "1..{tests}")?;
        writeln!(
            self.out,
            "# {tests} tests, {failed} failed, {checks} checks"
        )?;
        self.out.flush()?;
        Ok(summary)
    }
}

/// On one line, and without a `#`, after which a reader expects a directive.
fn description(file: &str, name: &str) -> String {
    let mut text = format!("{file}: ");
    for letter in name.chars() {
        match letter {
            '\\' | '#' => text.extend(['\\', letter]),
            letter if letter.is_control() => text.push(' '),
            letter => text.push(letter),
        }
    }
    text
}

/// A block of YAML, where a string of JSON is one too.
fn details(failure: &Failure) -> String {
    let quoted = |text: &str| serde_json::Value::from(text).to_string();
    let mut text = format!("  ---\n  message: {}\n", quoted(&failure.message));
    if let Some(at) = &failure.at {
        let _ = writeln!(text, "  at: {}", quoted(at));
    }
    if !failure.trace.is_empty() {
        text.push_str("  trace:\n");
        for call in failure.trace.lines() {
            let _ = writeln!(text, "    - {}", quoted(call));
        }
    }
    text + "  ..."
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_cannot_break_the_report() {
        let mut out = Vec::new();
        let mut report = Report::new(&mut out).expect("a report");
        let name = "is \\ or # TODO\nnot ok 7";
        report
            .test("tests/a_spec.lua", name, None)
            .expect("written");
        let failure = Failure::new("two\nlines: \"quoted\"");
        report
            .test("tests/a_spec.lua", "b", Some(&failure))
            .expect("written");
        let summary = report.end(3).expect("written");
        assert_eq!((summary.tests, summary.failed), (2, 1));
        let text = String::from_utf8(out).expect("text");
        let expected = "TAP version 14\n\
            ok 1 - tests/a_spec.lua: is \\\\ or \\# TODO not ok 7\n\
            not ok 2 - tests/a_spec.lua: b\n  ---\n  \
            message: \"two\\nlines: \\\"quoted\\\"\"\n  ...\n\
            1..2\n# 2 tests, 1 failed, 3 checks\n";
        assert_eq!(text, expected);
    }
}
