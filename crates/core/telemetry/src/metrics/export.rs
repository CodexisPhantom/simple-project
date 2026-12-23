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

/// Render the snapshot as a console table with one row per metric and
/// p50/p95/p99 (plus max) columns for histograms, whose value is their count.
pub fn table(samples: &[Sample]) -> String {
    const HEADER: [&str; 8] = ["NAME", "KIND", "UNIT", "VALUE", "P50", "P95", "P99", "MAX"];
    /// Columns of text, before those of numbers.
    const TEXT_COLUMNS: usize = 3;

    let mut rows = vec![HEADER.map(str::to_owned)];
    rows.extend(samples.iter().map(|sample| {
        let (kind, value, rest) = match sample {
            Sample::Counter { value, .. } => ("counter", value.to_string(), None),
            Sample::Gauge { value, .. } => ("gauge", value.to_string(), None),
            Sample::Histogram { histogram, .. } => {
                let [p50, p95, p99] = [0.50, 0.95, 0.99].map(|q| histogram.percentile(q));
                let rest = [p50, p95, p99, histogram.max()];
                ("histogram", histogram.count().to_string(), Some(rest))
            }
        };
        let [p50, p95, p99, max] = rest.map_or([const { String::new() }; 4], |rest| {
            rest.map(|n| n.to_string())
        });
        let (name, unit) = (sample.name(), unit_for(sample.name()));
        let text = [name, kind, unit].map(str::to_owned);
        let [name, kind, unit] = text;
        [name, kind, unit, value, p50, p95, p99, max]
    }));

    let widths: [usize; HEADER.len()] =
        std::array::from_fn(|column| rows.iter().map(|row| row[column].len()).max().unwrap_or(0));
    let mut out = String::new();
    for row in &rows {
        let start = out.len();
        for (column, (cell, width)) in row.iter().zip(widths).enumerate() {
            let _ = if column < TEXT_COLUMNS {
                write!(out, "{cell:<width$}  ")
            } else {
                write!(out, "{cell:>width$}  ")
            };
        }
        out.truncate(start + out[start..].trim_end().len());
        out.push('\n');
    }
    out
}

/// Render the snapshot as one JSON object line (no trailing newline).
///
/// Counter and gauge keys are the registry names with a numeric value;
/// histogram keys hold an object with `count`, `sum`, `max`, `p50`, `p95` and
/// `p99`.
pub fn json_line(samples: &[Sample]) -> String {
    render_json(samples, false)
}

/// The same with `buckets` in each histogram, the count of each and then of what is above the last
/// bound. Who has two such lines can tell what was recorded in between.
pub fn json_line_with_buckets(samples: &[Sample]) -> String {
    render_json(samples, true)
}

fn render_json(samples: &[Sample], with_buckets: bool) -> String {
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
                    "{{\"count\":{},\"sum\":{},\"max\":{},\"p50\":{},\"p95\":{},\"p99\":{}",
                    histogram.count(),
                    histogram.sum(),
                    histogram.max(),
                    histogram.percentile(0.50),
                    histogram.percentile(0.95),
                    histogram.percentile(0.99),
                );
                if with_buckets {
                    let buckets = histogram.bucket_counts().iter();
                    let buckets: Vec<_> = buckets.map(u64::to_string).collect();
                    let _ = write!(out, ",\"buckets\":[{}]", buckets.join(","));
                }
                out.push('}');
            }
        }
    }
    out.push('}');
    out
}

/// Render the snapshot in the text format of Prometheus, version 0.0.4.
///
/// A name may end with its labels, like `denied_total{reason="full"}`.
pub fn prometheus(samples: &[Sample]) -> String {
    let mut out = String::new();
    let mut last = "";
    for sample in samples {
        let name = sample.name();
        let family = name.split_once('{').map_or(name, |(family, _)| family);
        if family != last {
            let kind = match sample {
                Sample::Counter { .. } => "counter",
                Sample::Gauge { .. } => "gauge",
                Sample::Histogram { .. } => "histogram",
            };
            let _ = writeln!(out, "# TYPE {family} {kind}");
            last = family;
        }
        let _ = match sample {
            Sample::Counter { value, .. } => writeln!(out, "{name} {value}"),
            Sample::Gauge { value, .. } => writeln!(out, "{name} {value}"),
            Sample::Histogram { histogram, .. } => {
                let mut until = 0;
                for (bound, count) in histogram.bounds().iter().zip(histogram.bucket_counts()) {
                    until += count;
                    let _ = writeln!(out, "{name}_bucket{{le=\"{bound}\"}} {until}");
                }
                let (sum, count) = (histogram.sum(), histogram.count());
                writeln!(
                    out,
                    "{name}_bucket{{le=\"+Inf\"}} {count}\n{name}_sum {sum}\n{name}_count {count}"
                )
            }
        };
    }
    out
}

fn unit_for(name: &str) -> &'static str {
    METRIC_TABLE
        .iter()
        .find(|spec| spec.name == name)
        .map_or("-", |spec| spec.unit)
}

pub(crate) fn escape_json(input: &str, out: &mut String) {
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
    use super::{json_line, json_line_with_buckets, log_line, prometheus, table};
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
        assert_eq!(lines.len(), samples.len() + 1);
        let cells: Vec<Vec<&str>> = lines
            .iter()
            .map(|line| line.split_whitespace().collect())
            .collect();
        assert_eq!(cells[0].join(" "), "NAME KIND UNIT VALUE P50 P95 P99 MAX");
        assert_eq!(
            cells[1].join(" "),
            "sixm_client_frame_cost_us histogram us 2 100 500 500 300"
        );
        assert_eq!(
            cells[2].join(" "),
            "sixm_client_log_lines_dropped_total counter lines 3"
        );
        assert_eq!(
            cells[3].join(" "),
            "sixm_client_ram_private_mb gauge MiB -5"
        );

        // The columns line up: text on the left, numbers on the right.
        let kind = lines[0].find("KIND").expect("a header");
        assert!(lines[1..].iter().all(|line| !line[kind..].starts_with(' ')));
        let value = lines[0].find("VALUE").expect("a header") + "VALUE".len();
        assert_eq!(&lines[2][value - 2..], " 3");
        assert_eq!(&lines[3][value - 2..], "-5");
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
        let with = json_line_with_buckets(&samples);
        let buckets = "\"p99\":500,\"buckets\":[0,1,0,1,0,0,0,0,0,0]}";
        assert!(with.contains(buckets), "{with}");
        assert_eq!(with.replace(",\"buckets\":[0,1,0,1,0,0,0,0,0,0]", ""), line);
    }

    #[test]
    fn prometheus_counts_buckets_from_the_first() {
        let registry = Registry::new();
        for (name, value) in names::SERVICES_TICKETS_REFUSED_TOTAL.into_iter().zip(1..3) {
            registry.counter(name).expect("a counter").add(value);
        }
        let mut samples = sample_snapshot();
        let mut more = Vec::new();
        registry.snapshot(&mut more);
        samples.append(&mut more);
        let text = prometheus(&samples);
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(
            lines[..5],
            [
                "# TYPE sixm_client_frame_cost_us histogram",
                "sixm_client_frame_cost_us_bucket{le=\"50\"} 0",
                "sixm_client_frame_cost_us_bucket{le=\"100\"} 1",
                "sixm_client_frame_cost_us_bucket{le=\"250\"} 1",
                "sixm_client_frame_cost_us_bucket{le=\"500\"} 2",
            ]
        );
        let rest = text
            .split_once("le=\"5000\"} 2\n")
            .expect("the last bound")
            .1;
        assert_eq!(
            rest,
            "sixm_client_frame_cost_us_bucket{le=\"+Inf\"} 2\n\
             sixm_client_frame_cost_us_sum 400\n\
             sixm_client_frame_cost_us_count 2\n\
             # TYPE sixm_client_log_lines_dropped_total counter\n\
             sixm_client_log_lines_dropped_total 3\n\
             # TYPE sixm_client_ram_private_mb gauge\n\
             sixm_client_ram_private_mb -5\n\
             # TYPE sixm_services_tickets_refused_total counter\n\
             sixm_services_tickets_refused_total{reason=\"invalid_token\"} 1\n\
             sixm_services_tickets_refused_total{reason=\"email_not_verified\"} 2\n"
        );
    }
}
