//! The histograms of one interval, where the registry has them since the start (observability.md §5.4).

use super::Sample;

/// Turns snapshots of a registry into what was recorded since the one before.
#[derive(Debug, Default)]
pub struct Window {
    earlier: Vec<Sample>,
}

impl Window {
    /// Leaves in the histograms of `samples` what came since the last call, or everything the first
    /// time. Counters and gauges stay as they are.
    pub fn roll(&mut self, samples: &mut [Sample]) {
        let now = samples.to_vec();
        for sample in &mut *samples {
            let earlier = self.earlier.iter().find(|it| it.name() == sample.name());
            if let Sample::Histogram { histogram, .. } = sample
                && let Some(Sample::Histogram { histogram: old, .. }) = earlier
            {
                *histogram = histogram.since(old);
            }
        }
        self.earlier = now;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::metrics::{Registry, export};

    #[test]
    fn a_line_has_only_the_histograms_of_its_own_interval() {
        let registry = Registry::new();
        let cost = registry.histogram("cost_us", &[10, 100]).expect("new");
        let calls = registry.counter("calls_total").expect("new");
        let mut window = Window::default();
        let mut line = || {
            let mut samples = Vec::new();
            registry.snapshot(&mut samples);
            window.roll(&mut samples);
            export::log_line(&samples)
        };
        cost.record(5_000);
        calls.add(2);
        let first = line();
        assert!(first.contains("calls_total=2"), "{first}");
        assert!(
            first.contains("cost_us_max=5000 cost_us_count=1"),
            "{first}"
        );
        cost.record(7);
        cost.record(40);
        calls.add(1);
        let second = line();
        assert!(second.contains("calls_total=3"), "{second}");
        assert!(second.contains("cost_us_p50=10 "), "{second}");
        assert!(
            second.contains("cost_us_p99=100 cost_us_max=100 cost_us_count=2"),
            "{second}"
        );
        let nothing = line();
        assert!(
            nothing.contains("cost_us_p99=0 cost_us_max=0 cost_us_count=0"),
            "{nothing}"
        );
    }
}
