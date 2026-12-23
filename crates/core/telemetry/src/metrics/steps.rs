//! What each step of the server tick costs, for the `perf` command (observability.md §5.3).

use std::fmt::Write;

use super::{HistogramSnapshot, Sample, names};

/// The names of the steps are what is between these.
const PREFIX: &str = "sixm_server_step_";
const SUFFIX: &str = "_us";

/// The histograms of the steps, in the order in which a tick takes them.
pub const NAMES: [&str; 8] = [
    names::SERVER_STEP_RECEIVE_US,
    names::SERVER_STEP_SESSIONS_US,
    names::SERVER_STEP_SCRIPTS_US,
    names::SERVER_STEP_OWNERSHIP_US,
    names::SERVER_STEP_INTEREST_US,
    names::SERVER_STEP_MESSAGES_US,
    names::SERVER_STEP_SNAPSHOTS_US,
    names::SERVER_STEP_REST_US,
];

/// One step, over a number of ticks.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct StepCost {
    /// The part of its metric name that says which one it is.
    pub step: &'static str,
    /// Its median, as the bound of a bucket.
    pub p50_us: u64,
    /// The 99th percentile, as the bound of a bucket.
    pub p99_us: u64,
    /// Its mean, exact.
    pub mean_us: f64,
    /// Its part of the time of all steps, from 0 to 1.
    pub share: f64,
}

/// The steps in `now`, the most expensive first, without what `before` had already.
pub fn costs(now: &[Sample], before: &[Sample]) -> Vec<StepCost> {
    let steps: Vec<_> = now
        .iter()
        .filter_map(|sample| {
            let (step, now) = step_of(sample)?;
            let same = before.iter().filter_map(step_of);
            let earlier = same.into_iter().find(|(other, _)| *other == step);
            Some((step, earlier.map_or(*now, |(_, it)| now.since(it))))
        })
        .collect();
    let all: u64 = steps.iter().map(|(_, it)| it.sum()).sum();
    let part = |part: u64, whole: u64| match whole {
        0 => 0.0,
        _ => part as f64 / whole as f64,
    };
    let mut costs: Vec<_> = steps
        .iter()
        .map(|(step, it)| StepCost {
            step,
            p50_us: it.percentile(0.50),
            p99_us: it.percentile(0.99),
            mean_us: part(it.sum(), it.count()),
            share: part(it.sum(), all),
        })
        .collect();
    costs.sort_by(|a, b| b.share.total_cmp(&a.share));
    costs
}

fn step_of(sample: &Sample) -> Option<(&'static str, &HistogramSnapshot)> {
    let Sample::Histogram { name, histogram } = sample else {
        return None;
    };
    let step = name.strip_prefix(PREFIX)?.strip_suffix(SUFFIX)?;
    Some((step, histogram))
}

/// A row per step, for the operator.
pub fn table(costs: &[StepCost]) -> String {
    let mut out = format!(
        "{:<10} {:>8} {:>8} {:>10} {:>7}\n",
        "STEP", "P50 us", "P99 us", "MEAN us", "SHARE"
    );
    for cost in costs {
        let StepCost {
            step,
            p50_us,
            p99_us,
            mean_us,
            share,
        } = cost;
        let share = share * 100.0;
        let _ = writeln!(
            out,
            "{step:<10} {p50_us:>8} {p99_us:>8} {mean_us:>10.1} {share:>6.1}%"
        );
    }
    out
}

/// One JSON object with an object per step, in the same order.
pub fn json_line(costs: &[StepCost]) -> String {
    let steps: Vec<_> = costs
        .iter()
        .map(|cost| {
            format!(
                "\"{}\":{{\"p50_us\":{},\"p99_us\":{},\"mean_us\":{:.1},\"share\":{:.4}}}",
                cost.step, cost.p50_us, cost.p99_us, cost.mean_us, cost.share
            )
        })
        .collect();
    format!("{{{}}}", steps.join(","))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::metrics::{PER_STEP_BOUNDS_US, Registry};

    #[test]
    fn steps_are_ordered_by_their_share() {
        let registry = Registry::new();
        let step = |name| registry.histogram(name, PER_STEP_BOUNDS_US).expect("new");
        let (receive, interest) = (
            step(names::SERVER_STEP_RECEIVE_US),
            step(names::SERVER_STEP_INTEREST_US),
        );
        // Not a step.
        step(names::SERVER_TICK_US).record(9_000);
        let (mut before, mut now) = (Vec::new(), Vec::new());
        receive.record(9_000);
        registry.snapshot(&mut before);
        for us in [20, 30, 40] {
            receive.record(us);
            interest.record(3 * us);
        }
        registry.snapshot(&mut now);

        let costs = costs(&now, &before);
        let expected = [
            StepCost {
                step: "interest",
                p50_us: 100,
                p99_us: 250,
                mean_us: 90.0,
                share: 0.75,
            },
            StepCost {
                step: "receive",
                p50_us: 50,
                p99_us: 50,
                mean_us: 30.0,
                share: 0.25,
            },
        ];
        assert_eq!(costs, expected);
        assert_eq!(
            table(&costs),
            "STEP         P50 us   P99 us    MEAN us   SHARE\n\
             interest        100      250       90.0   75.0%\n\
             receive          50       50       30.0   25.0%\n"
        );
        assert_eq!(
            json_line(&costs[1..]),
            "{\"receive\":{\"p50_us\":50,\"p99_us\":50,\"mean_us\":30.0,\"share\":0.2500}}"
        );
    }

    #[test]
    fn without_a_tick_there_is_no_share() {
        let registry = Registry::new();
        let name = names::SERVER_STEP_REST_US;
        registry.histogram(name, PER_STEP_BOUNDS_US).expect("new");
        let mut now = Vec::new();
        registry.snapshot(&mut now);
        let [cost] = costs(&now, &[])[..] else {
            panic!("one step");
        };
        assert_eq!((cost.p50_us, cost.mean_us, cost.share), (0, 0.0, 0.0));
    }
}
