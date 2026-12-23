//! The absolute limits of `benches/budgets.toml`, next to the relative one of the baseline.

use std::collections::BTreeMap;
use std::fmt;
use std::fs;
use std::path::Path;

use anyhow::{Context, bail, ensure};

/// What one benchmark may cost, in nanoseconds.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Budget {
    pub budget_ns: f64,
    /// The limit on a hosted runner that is slower than the machine the budget is for.
    pub runner_ns: Option<f64>,
}

impl Budget {
    fn limit_ns(&self, is_runner: bool) -> f64 {
        self.runner_ns
            .filter(|_| is_runner)
            .unwrap_or(self.budget_ns)
    }
}

/// One benchmark against its budget.
#[derive(Debug, Clone, PartialEq)]
pub struct BudgetCheck {
    pub benchmark: String,
    pub budget_ns: f64,
    pub limit_ns: f64,
    /// `None` when the benchmark was not run: renamed or removed without its budget.
    pub measured_ns: Option<f64>,
}

impl BudgetCheck {
    pub fn is_over(&self) -> bool {
        self.measured_ns.is_some_and(|ns| ns > self.limit_ns)
    }

    pub fn has_failed(&self) -> bool {
        self.is_over() || self.measured_ns.is_none()
    }
}

impl fmt::Display for BudgetCheck {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let Self {
            benchmark,
            budget_ns,
            limit_ns,
            measured_ns,
        } = self;
        let Some(measured_ns) = measured_ns else {
            return write!(f, "{benchmark}: has a budget and no result");
        };
        write!(
            f,
            "{benchmark}: {measured_ns:.2} ns of a budget of {budget_ns} ns"
        )?;
        if self.is_over() {
            write!(f, ", OVER BUDGET (limit {limit_ns} ns)")
        } else if measured_ns > budget_ns {
            write!(f, ", over budget but within the {limit_ns} ns of a runner")
        } else {
            Ok(())
        }
    }
}

/// Reads the budget file.
pub fn read(path: &Path) -> anyhow::Result<BTreeMap<String, Budget>> {
    let text = fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
    parse(&text).with_context(|| format!("in {}", path.display()))
}

fn parse(text: &str) -> anyhow::Result<BTreeMap<String, Budget>> {
    let table: toml::Table = text.parse().context("not a TOML file")?;
    ensure!(!table.is_empty(), "no benchmark has a budget");
    let mut budgets = BTreeMap::new();
    for (benchmark, entry) in table {
        let entry = entry
            .as_table()
            .with_context(|| format!("`{benchmark}` is not a table"))?;
        if let Some(key) = entry
            .keys()
            .find(|key| !matches!(key.as_str(), "budget_ns" | "runner_ns"))
        {
            bail!("`{benchmark}` has an unknown key `{key}`");
        }
        let number = |key: &str| -> anyhow::Result<Option<f64>> {
            let Some(value) = entry.get(key) else {
                return Ok(None);
            };
            let number = value
                .as_float()
                .or_else(|| value.as_integer().map(|whole| whole as f64));
            let positive = number.filter(|number| number.is_finite() && *number > 0.0);
            let context = || format!("`{key}` of `{benchmark}` is not a positive number");
            positive.with_context(context).map(Some)
        };
        let budget = Budget {
            budget_ns: number("budget_ns")?
                .with_context(|| format!("`{benchmark}` has no `budget_ns`"))?,
            runner_ns: number("runner_ns")?,
        };
        if let Some(runner_ns) = budget.runner_ns {
            ensure!(
                runner_ns > budget.budget_ns,
                "`runner_ns` of `{benchmark}` is not above its budget"
            );
        }
        budgets.insert(benchmark, budget);
    }
    Ok(budgets)
}

/// Compares every budget with what was measured.
pub fn check(
    measured: &BTreeMap<String, f64>,
    budgets: &BTreeMap<String, Budget>,
    is_runner: bool,
) -> Vec<BudgetCheck> {
    budgets
        .iter()
        .map(|(benchmark, budget)| BudgetCheck {
            benchmark: benchmark.clone(),
            budget_ns: budget.budget_ns,
            limit_ns: budget.limit_ns(is_runner),
            measured_ns: measured.get(benchmark).copied(),
        })
        .collect()
}

/// Takes the second measurement of the benchmarks that were over their budget: one slow run on a
/// shared runner is noise, two are a finding.
pub fn confirm(checks: &mut [BudgetCheck], rerun: &BTreeMap<String, f64>) {
    for check in checks.iter_mut().filter(|check| check.is_over()) {
        if let Some(&again) = rerun.get(&check.benchmark) {
            check.measured_ns = check.measured_ns.map(|first| first.min(again));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Budget, check, confirm, parse, read};
    use std::collections::BTreeMap;
    use std::path::Path;

    fn measured(entries: &[(&str, f64)]) -> BTreeMap<String, f64> {
        let owned = entries.iter().map(|(name, ns)| ((*name).to_owned(), *ns));
        owned.collect()
    }

    const TWO: &str =
        "[fast]\nbudget_ns = 100\n[\"group/slow\"]\nbudget_ns = 100.5\nrunner_ns = 300";

    #[test]
    fn a_budget_file_is_read() {
        let budgets = parse(TWO).expect("valid");
        let slow = Budget {
            budget_ns: 100.5,
            runner_ns: Some(300.0),
        };
        assert_eq!(budgets.len(), 2);
        assert_eq!(budgets["group/slow"], slow);
        for (text, complaint) in [
            ("", "no benchmark"),
            ("fast = 100", "not a table"),
            ("[fast]", "no `budget_ns`"),
            ("[fast]\nbudget_ns = 0", "positive"),
            ("[fast]\nbudget_ns = \"1\"", "positive"),
            ("[fast]\nbudget_ns = 1\nbudget_us = 1", "unknown key"),
            ("[fast]\nbudget_ns = 9\nrunner_ns = 9", "above its budget"),
        ] {
            let error = parse(text).expect_err(text).to_string();
            assert!(error.contains(complaint), "{text}: {error}");
        }
    }

    #[test]
    fn the_file_of_this_repository_is_valid() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"));
        read(&root.join("../benches/budgets.toml")).expect("valid");
    }

    #[test]
    fn over_budget_and_missing_fail() {
        let budgets = parse(TWO).expect("valid");
        let failed = |measured, is_runner| -> Vec<String> {
            check(measured, &budgets, is_runner)
                .iter()
                .filter(|check| check.has_failed())
                .map(ToString::to_string)
                .collect()
        };
        let at_limit = measured(&[("fast", 100.0), ("group/slow", 100.5), ("free", 1e9)]);
        assert!(failed(&at_limit, false).is_empty());

        let slow = measured(&[("fast", 200.0), ("group/slow", 250.0)]);
        let over_fast = "fast: 200.00 ns of a budget of 100 ns, OVER BUDGET (limit 100 ns)";
        assert_eq!(failed(&slow, false).len(), 2);
        assert_eq!(failed(&slow, true), [over_fast], "a runner has more room");

        let one = measured(&[("fast", 1.0)]);
        assert_eq!(
            failed(&one, true),
            ["group/slow: has a budget and no result"]
        );
    }

    #[test]
    fn a_budget_must_be_exceeded_twice() {
        let budgets = parse(TWO).expect("valid");
        let first = measured(&[("fast", 200.0), ("group/slow", 1.0)]);
        for (again, fails) in [(90.0, false), (150.0, true)] {
            let mut checks = check(&first, &budgets, false);
            confirm(&mut checks, &measured(&[("fast", again)]));
            assert_eq!(checks[0].has_failed(), fails, "{again}");
        }
        // No second result: the first one counts.
        let mut checks = check(&first, &budgets, false);
        confirm(&mut checks, &BTreeMap::new());
        assert!(checks[0].has_failed());
    }
}
