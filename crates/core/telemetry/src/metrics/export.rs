//! Renderers for a metrics snapshot (observability.md §5.4).
//!
//! All three renderers are pure functions of `&[Sample]` so the log line (this
//! issue), the server console table/JSON (M3) and `sixm-bot`'s
//! `metrics.jsonl` (M3) share one implementation.

use std::fmt::Write as _;

use super::{Sample, registry::METRIC_TABLE};

/// Render the `event="metrics"` log line of observability.md §5.4 item 1.
///
/// The line starts with `event="metrics"`, carries every metric as a
/// space-separated `name=value` field (histograms as `name_p50`, `name_p95`,
/// `name_p99`, `name_max`, `name_count`), and has no trailing newline.
pub fn log_line(samples: &[Sample]) -> String {
    let mut out = String::from("event=\"metrics\"");
    for sample in samples {
        match sample {
            Sample::Counter { name, value } => {
                let _ = write!(out, " {name}={value}");
            }
            Sample::Gauge { name, value } => {
                let _ = write!(out, " {name}={value}");
            }
            Sample::Histogram { name, histogram } => {
                let _ = write!(
                    out,
                    " {name}_p50={} {name}_p95={} {name}_p99={} {name}_max={} {name}_count={}",
                    histogram.percentile(0.50),
                    histogram.percentile(0.95),
                    histogram.percentile(0.99),
                    histogram.max(),
                    histogram.count(),
                );
            }
        }
    }
    out
}

/// Render the snapshot as a plain tab-separated console table with one row per
/// metric and p50/p95/p99 (plus max) columns for histograms.
pub fn table(samples: &[Sample]) -> String {
    let mut out = String::from("NAME\tKIND\tUNIT\tVALUE\tP50\tP95\tP99\tMAX\n");
    for sample in samples {
        let unit = unit_for(sample.name());
        match sample {
            Sample::Counter { name, value } => {
                let _ = writeln!(out, "{name}\tcounter\t{unit}\t{value}\t-\t-\t-\t-");
            }
            Sample::Gauge { name, value } => {
                let _ = writeln!(out, "{name}\tgauge\t{unit}\t{value}\t-\t-\t-\t-");
            }
            Sample::Histogram { name, histogram } => {
                let _ = writeln!(
                    out,
                    "{name}\thistogram\t{unit}\t{}\t{}\t{}\t{}\t{}",
                    histogram.count(),
                    histogram.percentile(0.50),
                    histogram.percentile(0.95),
                    histogram.percentile(0.99),
                    histogram.max(),
                );
            }
        }
    }
    out
}

/// Render the snapshot as one JSON object line (no trailing newline).
///
/// Counter and gauge keys are the registry names with a numeric value;
/// histogram keys hold an object with `count`, `sum`, `max`, `p50`, `p95` and
/// `p99`.
pub fn json_line(samples: &[Sample]) -> String {
    let mut out = String::from("{");
    for (index, sample) in samples.iter().enumerate() {
        if index > 0 {
            out.push(',');
        }
        out.push('"');
        escape_json(sample.name(), &mut out);
        out.push_str("\":");
        match sample {
            Sample::Counter { value, .. } => {
                let _ = write!(out, "{value}");
            }
            Sample::Gauge { value, .. } => {
                let _ = write!(out, "{value}");
            }
            Sample::Histogram { histogram, .. } => {
                let _ = write!(
                    out,
                    "{{\"count\":{},\"sum\":{},\"max\":{},\"p50\":{},\"p95\":{},\"p99\":{}}}",
                    histogram.count(),
                    histogram.sum(),
                    histogram.max(),
                    histogram.percentile(0.50),
                    histogram.percentile(0.95),
                    histogram.percentile(0.99),
                );
            }
        }
    }
    out.push('}');
    out
}

fn unit_for(name: &str) -> &'static str {
    METRIC_TABLE
        .iter()
        .find(|spec| spec.name == name)
        .map_or("-", |spec| spec.unit)
}

fn escape_json(input: &str, out: &mut String) {
    for character in input.chars() {
        match character {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            control if control.is_control() => {
                let _ = write!(out, "\\u{:04x}", u32::from(control));
            }
            character => out.push(character),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{json_line, log_line, table};
    use crate::metrics::registry::{Registry, names};
    use crate::metrics::{PER_FRAME_BOUNDS_US, Sample};

    fn sample_snapshot() -> Vec<Sample> {
        let registry = Registry::new();
        let counter = registry
            .counter(names::CLIENT_LOG_LINES_DROPPED_TOTAL)
            .expect("register counter");
        counter.add(3);
        let gauge = registry
            .gauge(names::CLIENT_RAM_PRIVATE_MB)
            .expect("register gauge");
        gauge.set(-5);
        let histogram = registry
            .histogram(names::CLIENT_FRAME_COST_US, PER_FRAME_BOUNDS_US)
            .expect("register histogram");
        histogram.record(100);
        histogram.record(300);

        let mut samples = Vec::new();
        registry.snapshot(&mut samples);
        samples
    }

    #[test]
    fn log_line_shape() {
        let samples = sample_snapshot();
        let line = log_line(&samples);

        assert!(line.starts_with("event=\"metrics\""));
        assert_eq!(line.matches("event=\"metrics\"").count(), 1);
        assert!(!line.contains('\n'));
        assert!(!line.contains('\r'));
        assert!(line.contains("sixm_client_log_lines_dropped_total=3"));
        assert!(line.contains("sixm_client_ram_private_mb=-5"));
        assert!(line.contains("sixm_client_frame_cost_us_p50=100"));
        assert!(line.contains("sixm_client_frame_cost_us_p95=500"));
        assert!(line.contains("sixm_client_frame_cost_us_p99=500"));
        assert!(line.contains("sixm_client_frame_cost_us_max=300"));
        assert!(line.contains("sixm_client_frame_cost_us_count=2"));
        for sample in &samples {
            assert!(
                line.contains(sample.name()),
                "missing field for {}",
                sample.name()
            );
        }
    }

    #[test]
    fn table_has_header_and_one_row_per_metric() {
        let samples = sample_snapshot();
        let rendered = table(&samples);
        let lines: Vec<&str> = rendered.lines().collect();
        assert_eq!(lines[0], "NAME\tKIND\tUNIT\tVALUE\tP50\tP95\tP99\tMAX");
        assert_eq!(lines.len(), samples.len() + 1);
        assert!(
            lines[1].contains("sixm_client_frame_cost_us\thistogram\tus\t2\t100\t500\t500\t300")
        );
        assert!(lines[2].contains("sixm_client_log_lines_dropped_total\tcounter\tlines\t3"));
        assert!(lines[3].contains("sixm_client_ram_private_mb\tgauge\tMiB\t-5"));
    }

    #[test]
    fn json_line_is_one_compact_object() {
        let samples = sample_snapshot();
        let line = json_line(&samples);
        assert_eq!(
            line,
            "{\"sixm_client_frame_cost_us\":{\"count\":2,\"sum\":400,\"max\":300,\
             \"p50\":100,\"p95\":500,\"p99\":500},\
             \"sixm_client_log_lines_dropped_total\":3,\
             \"sixm_client_ram_private_mb\":-5}"
        );
        assert!(!line.contains('\n'));
    }
}
