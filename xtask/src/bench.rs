//! Criterion benchmark results compared against the committed baseline.
//!
//! Criterion writes the latest run to `<target>/criterion/**/new/estimates.json`.
//! This module reads the mean point estimate (nanoseconds) from each benchmark,
//! compares it with `benches/baseline/<target-triple>.json`, and fails when any
//! benchmark regresses by more than the configured threshold.

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, bail, ensure};
use serde_json::Value;

/// Default maximum allowed regression, in percent.
pub const DEFAULT_MAX_REGRESSION_PERCENT: f64 = 10.0;

const HELP: &str = "usage: cargo xtask bench [options]\n\n\
Compare criterion benchmark results against the stored baseline.\n\
The baseline is benches/baseline/<target-triple>.json; criterion writes\n\
its latest estimates under target/criterion.\n\n\
options:\n\
  --max-regression <PERCENT>  fail when a benchmark's mean point estimate grows by more\n\
                              than PERCENT over the baseline (default: 10 percent)\n\
  --update-baseline           write the current estimates to the baseline file\n\
  -h, --help                  print this help";

/// Small tolerance so a value exactly at the threshold is not marked as a
/// regression because of floating-point rounding in the percentage.
const THRESHOLD_EPSILON_PERCENT: f64 = 1e-9;

/// Options parsed from `cargo xtask bench ...`.
#[derive(Debug, Clone, PartialEq)]
pub struct Options {
    pub max_regression_percent: f64,
    pub update_baseline: bool,
    pub help: bool,
}

/// One benchmark compared against the stored baseline.
#[derive(Debug, Clone, PartialEq)]
pub struct BenchmarkComparison {
    pub benchmark: String,
    pub baseline_ns: f64,
    pub current_ns: f64,
    pub change_percent: f64,
    pub regressed: bool,
}

/// Result of comparing the current criterion estimates with a baseline.
#[derive(Debug, Clone, PartialEq)]
pub struct Report {
    pub compared: Vec<BenchmarkComparison>,
    pub new_benchmarks: Vec<String>,
    pub missing_benchmarks: Vec<String>,
    pub max_regression_percent: f64,
}

impl Report {
    pub fn regressions(&self) -> impl Iterator<Item = &BenchmarkComparison> {
        self.compared.iter().filter(|benchmark| benchmark.regressed)
    }

    pub fn has_regressions(&self) -> bool {
        self.regressions().next().is_some()
    }
}

/// Runs `cargo xtask bench` with the arguments after the `bench` subcommand.
pub fn run(args: &[String]) -> anyhow::Result<()> {
    let options = parse_args(args)?;
    if options.help {
        print_help();
        return Ok(());
    }

    let root = workspace_root();
    let target_triple = host_target_triple()?;
    let criterion_dir = criterion_directory(&root);
    let baseline_path = root
        .join("benches")
        .join("baseline")
        .join(format!("{target_triple}.json"));

    if options.update_baseline {
        let estimates = read_estimates(&criterion_dir)?;
        write_baseline(&baseline_path, &estimates)?;
        println!("target triple: {target_triple}");
        println!(
            "wrote {} benchmark(s) to {}",
            estimates.len(),
            display_relative(&root, &baseline_path)
        );
        return Ok(());
    }

    let baseline_label = display_relative(&root, &baseline_path);
    println!("target triple: {target_triple}");
    println!(
        "max regression: {}",
        format_percent(options.max_regression_percent)
    );
    println!("baseline: {baseline_label}");
    println!("criterion results: {}", criterion_dir.display());

    let estimates = read_estimates(&criterion_dir)?;
    ensure!(
        baseline_path.is_file(),
        "baseline not found at {baseline_label}; run `cargo xtask bench --update-baseline` \
         after `cargo bench --workspace`"
    );
    let baseline = read_baseline(&baseline_path)?;
    let report = compare(&estimates, &baseline, options.max_regression_percent);
    print_report(&report);

    if report.has_regressions() {
        let regressions = report
            .regressions()
            .map(|benchmark| {
                format!(
                    "{} ({:+.2}%, limit {})",
                    benchmark.benchmark,
                    benchmark.change_percent,
                    format_percent(report.max_regression_percent)
                )
            })
            .collect::<Vec<_>>()
            .join(", ");
        bail!(
            "{} benchmark(s) regressed by more than {}: {regressions}",
            report.regressions().count(),
            format_percent(report.max_regression_percent)
        );
    }

    Ok(())
}

fn parse_args(args: &[String]) -> anyhow::Result<Options> {
    let mut options = Options {
        max_regression_percent: DEFAULT_MAX_REGRESSION_PERCENT,
        update_baseline: false,
        help: false,
    };

    let mut iter = args.iter();
    while let Some(arg) = iter.next() {
        match arg.as_str() {
            "-h" | "--help" => options.help = true,
            "--update-baseline" => options.update_baseline = true,
            "--max-regression" => {
                let value = iter
                    .next()
                    .context("`--max-regression` needs a percentage value")?;
                options.max_regression_percent = parse_percent(value)?;
            }
            arg if arg.starts_with("--max-regression=") => {
                let value = arg
                    .strip_prefix("--max-regression=")
                    .context("`--max-regression` needs a percentage value")?;
                options.max_regression_percent = parse_percent(value)?;
            }
            other => bail!("unknown option `{other}`; run `cargo xtask bench --help`"),
        }
    }

    Ok(options)
}

fn parse_percent(value: &str) -> anyhow::Result<f64> {
    let percent: f64 = value
        .parse()
        .with_context(|| format!("`{value}` is not a valid percentage"))?;
    ensure!(
        percent.is_finite() && percent >= 0.0,
        "max regression must be a finite, non-negative percentage, got `{value}`"
    );
    Ok(percent)
}

fn print_help() {
    println!("{HELP}");
}

fn workspace_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("xtask lives directly inside the workspace root")
        .to_path_buf()
}

fn criterion_directory(root: &Path) -> PathBuf {
    let target_dir = std::env::var_os("CARGO_TARGET_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| root.join("target"));
    target_dir.join("criterion")
}

fn host_target_triple() -> anyhow::Result<String> {
    let rustc = std::env::var_os("RUSTC").unwrap_or_else(|| OsString::from("rustc"));
    let output = Command::new(&rustc)
        .arg("-vV")
        .output()
        .with_context(|| format!("running `{} -vV`", rustc.to_string_lossy()))?;
    ensure!(
        output.status.success(),
        "`rustc -vV` failed: {}",
        String::from_utf8_lossy(&output.stderr).trim()
    );
    let stdout = String::from_utf8(output.stdout).context("`rustc -vV` output is not UTF-8")?;
    parse_host_triple(&stdout)
        .context("no `host:` line in `rustc -vV` output")
        .map(str::to_owned)
}

fn parse_host_triple(rustc_verbose_version: &str) -> Option<&str> {
    rustc_verbose_version.lines().find_map(|line| {
        line.strip_prefix("host: ")
            .map(str::trim)
            .filter(|host| !host.is_empty())
    })
}

/// Reads all criterion estimates under `criterion_dir`, keyed by benchmark full id.
fn read_estimates(criterion_dir: &Path) -> anyhow::Result<BTreeMap<String, f64>> {
    ensure!(
        criterion_dir.is_dir(),
        "criterion results directory not found at {}; run `cargo bench --workspace` first",
        criterion_dir.display()
    );

    let mut estimates = BTreeMap::new();
    collect_estimates(criterion_dir, criterion_dir, &mut estimates)?;
    ensure!(
        !estimates.is_empty(),
        "no criterion benchmark estimates found under {}; run `cargo bench --workspace` first",
        criterion_dir.display()
    );
    Ok(estimates)
}

fn collect_estimates(
    root: &Path,
    dir: &Path,
    estimates: &mut BTreeMap<String, f64>,
) -> anyhow::Result<()> {
    let mut entries = fs::read_dir(dir)
        .with_context(|| format!("reading criterion directory {}", dir.display()))?
        .collect::<Result<Vec<_>, _>>()
        .with_context(|| format!("reading criterion directory {}", dir.display()))?;
    entries.sort_by_key(|entry| entry.file_name());

    for entry in entries {
        let path = entry.path();
        if !path.is_dir() {
            continue;
        }
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if name == "new" {
            let estimates_path = path.join("estimates.json");
            if estimates_path.is_file() {
                let estimate = read_estimate(&estimates_path)?;
                let benchmark = benchmark_id(&path, root)?;
                ensure!(
                    estimates.insert(benchmark.clone(), estimate).is_none(),
                    "duplicate criterion benchmark id `{benchmark}` under {}",
                    root.display()
                );
            }
        } else if matches!(name.as_ref(), "base" | "report" | "change") {
            continue;
        } else {
            collect_estimates(root, &path, estimates)?;
        }
    }
    Ok(())
}

fn benchmark_id(new_dir: &Path, criterion_root: &Path) -> anyhow::Result<String> {
    let benchmark_json = new_dir.join("benchmark.json");
    if benchmark_json.is_file() {
        let metadata = read_json(&benchmark_json)?;
        if let Some(full_id) = metadata.get("full_id").and_then(Value::as_str) {
            return Ok(full_id.to_owned());
        }
    }

    let benchmark_dir = new_dir
        .parent()
        .with_context(|| format!("`new` directory has no parent: {}", new_dir.display()))?;
    let relative = benchmark_dir
        .strip_prefix(criterion_root)
        .with_context(|| {
            format!(
                "benchmark directory {} is outside criterion root {}",
                benchmark_dir.display(),
                criterion_root.display()
            )
        })?;
    let parts = relative
        .components()
        .map(|component| component.as_os_str().to_string_lossy())
        .collect::<Vec<_>>();
    Ok(parts.join("/"))
}

fn read_estimate(path: &Path) -> anyhow::Result<f64> {
    let value = read_json(path)?;
    let estimate = value
        .pointer("/mean/point_estimate")
        .and_then(Value::as_f64)
        .with_context(|| {
            format!(
                "`mean.point_estimate` missing from criterion estimates {}",
                path.display()
            )
        })?;
    ensure!(
        estimate.is_finite() && estimate > 0.0,
        "invalid mean point estimate {estimate} in {}",
        path.display()
    );
    Ok(estimate)
}

fn read_json(path: &Path) -> anyhow::Result<Value> {
    let bytes = fs::read(path).with_context(|| format!("reading {}", path.display()))?;
    serde_json::from_slice(&bytes).with_context(|| format!("parsing {}", path.display()))
}

fn read_baseline(path: &Path) -> anyhow::Result<BTreeMap<String, f64>> {
    let value = read_json(path)?;
    let object = value.as_object().with_context(|| {
        format!(
            "baseline {} must be a JSON object mapping benchmark ids to nanoseconds",
            path.display()
        )
    })?;

    let mut baseline = BTreeMap::new();
    for (benchmark, raw) in object {
        let nanoseconds = raw.as_f64().with_context(|| {
            format!(
                "baseline value for `{benchmark}` in {} must be a number of nanoseconds",
                path.display()
            )
        })?;
        ensure!(
            nanoseconds.is_finite() && nanoseconds > 0.0,
            "baseline value for `{benchmark}` in {} must be positive, got {nanoseconds}",
            path.display()
        );
        baseline.insert(benchmark.clone(), nanoseconds);
    }
    ensure!(
        !baseline.is_empty(),
        "baseline {} has no benchmarks",
        path.display()
    );
    Ok(baseline)
}

fn write_baseline(path: &Path, estimates: &BTreeMap<String, f64>) -> anyhow::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .with_context(|| format!("creating baseline directory {}", parent.display()))?;
    }

    let mut object = serde_json::Map::new();
    for (benchmark, nanoseconds) in estimates {
        let rounded = (nanoseconds * 10_000.0).round() / 10_000.0;
        object.insert(benchmark.clone(), Value::from(rounded));
    }
    let mut text = serde_json::to_string_pretty(&Value::Object(object))
        .context("serialising benchmark baseline")?;
    text.push('\n');
    fs::write(path, text).with_context(|| format!("writing baseline {}", path.display()))
}

fn compare(
    current: &BTreeMap<String, f64>,
    baseline: &BTreeMap<String, f64>,
    max_regression_percent: f64,
) -> Report {
    let mut compared = Vec::new();
    let mut new_benchmarks = Vec::new();

    for (benchmark, &current_ns) in current {
        let Some(&baseline_ns) = baseline.get(benchmark) else {
            new_benchmarks.push(benchmark.clone());
            continue;
        };
        let change_percent = (current_ns - baseline_ns) / baseline_ns * 100.0;
        let regressed = change_percent > max_regression_percent + THRESHOLD_EPSILON_PERCENT;
        compared.push(BenchmarkComparison {
            benchmark: benchmark.clone(),
            baseline_ns,
            current_ns,
            change_percent,
            regressed,
        });
    }

    let missing_benchmarks = baseline
        .keys()
        .filter(|benchmark| !current.contains_key(*benchmark))
        .cloned()
        .collect();

    Report {
        compared,
        new_benchmarks,
        missing_benchmarks,
        max_regression_percent,
    }
}

fn print_report(report: &Report) {
    for benchmark in &report.compared {
        let status = if benchmark.regressed {
            "REGRESSED"
        } else {
            "ok"
        };
        println!(
            "{}: {:.2} ns -> {:.2} ns ({:+.2}%) {status}",
            benchmark.benchmark,
            benchmark.baseline_ns,
            benchmark.current_ns,
            benchmark.change_percent
        );
    }
    for benchmark in &report.new_benchmarks {
        println!("{benchmark}: no baseline entry (new benchmark)");
    }
    for benchmark in &report.missing_benchmarks {
        println!("{benchmark}: baseline entry not found in current results");
    }
    println!(
        "compared {} benchmark(s), max regression {}: {} regressed",
        report.compared.len(),
        format_percent(report.max_regression_percent),
        report.regressions().count()
    );
}

fn format_percent(value: f64) -> String {
    if value.fract() == 0.0 {
        format!("{value:.0}%")
    } else {
        format!("{value:.2}%")
    }
}

fn display_relative(root: &Path, path: &Path) -> String {
    let relative = path.strip_prefix(root).unwrap_or(path);
    relative
        .components()
        .map(|component| component.as_os_str().to_string_lossy())
        .collect::<Vec<_>>()
        .join("/")
}

#[cfg(test)]
mod tests {
    use super::{
        DEFAULT_MAX_REGRESSION_PERCENT, HELP, Options, compare, parse_args, parse_host_triple,
        read_baseline, read_estimates, write_baseline,
    };
    use std::collections::BTreeMap;
    use std::fs;
    use std::path::{Path, PathBuf};
    use std::time::{SystemTime, UNIX_EPOCH};

    struct TempDir {
        path: PathBuf,
    }

    impl TempDir {
        fn new(name: &str) -> Self {
            let unique = format!(
                "sixm-xtask-bench-{name}-{}-{}",
                std::process::id(),
                SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .expect("clock after epoch")
                    .as_nanos()
            );
            let path = std::env::temp_dir().join(unique);
            fs::create_dir_all(&path).expect("create temp dir");
            Self { path }
        }

        fn path(&self) -> &Path {
            &self.path
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.path);
        }
    }

    fn strings(args: &[&str]) -> Vec<String> {
        args.iter().map(|arg| (*arg).to_owned()).collect()
    }

    #[test]
    fn parse_args_defaults_to_ten_percent() {
        let options = parse_args(&[]).expect("parse defaults");
        assert_eq!(
            options,
            Options {
                max_regression_percent: DEFAULT_MAX_REGRESSION_PERCENT,
                update_baseline: false,
                help: false,
            }
        );
    }

    #[test]
    fn parse_args_accepts_max_regression_zero() {
        let options = parse_args(&strings(&["--max-regression", "0"])).expect("parse threshold");
        assert_eq!(options.max_regression_percent, 0.0);
    }

    #[test]
    fn parse_args_accepts_max_regression_equals_form() {
        let options =
            parse_args(&strings(&["--max-regression=15.5"])).expect("parse threshold with equals");
        assert_eq!(options.max_regression_percent, 15.5);
    }

    #[test]
    fn parse_args_accepts_update_baseline_and_help() {
        let options = parse_args(&strings(&["--update-baseline", "--help"])).expect("parse flags");
        assert!(options.update_baseline);
        assert!(options.help);
    }

    #[test]
    fn parse_args_rejects_negative_threshold() {
        let error = parse_args(&strings(&["--max-regression", "-1"])).expect_err("reject negative");
        assert!(error.to_string().contains("non-negative"), "{error}");
    }

    #[test]
    fn parse_args_rejects_unknown_option() {
        let error = parse_args(&strings(&["--does-not-exist"])).expect_err("reject unknown");
        assert!(error.to_string().contains("unknown option"), "{error}");
    }

    #[test]
    fn help_text_documents_threshold_and_ten_percent_default() {
        assert!(HELP.contains("--max-regression"));
        assert!(HELP.contains("default: 10 percent"));
    }

    #[test]
    fn parse_host_triple_extracts_host_line() {
        let output = "rustc 1.100.1\nbinary: rustc\nhost: x86_64-pc-windows-msvc\n";
        assert_eq!(parse_host_triple(output), Some("x86_64-pc-windows-msvc"));
    }

    #[test]
    fn regression_over_threshold_is_flagged() {
        let current = BTreeMap::from([("bench".to_owned(), 115.0)]);
        let baseline = BTreeMap::from([("bench".to_owned(), 100.0)]);
        let report = compare(&current, &baseline, 10.0);
        assert_eq!(report.compared.len(), 1);
        assert!(report.compared[0].regressed);
        assert!((report.compared[0].change_percent - 15.0).abs() < 1e-9);
        assert!(report.has_regressions());
    }

    #[test]
    fn increase_at_threshold_passes() {
        let current = BTreeMap::from([("bench".to_owned(), 110.0)]);
        let baseline = BTreeMap::from([("bench".to_owned(), 100.0)]);
        let report = compare(&current, &baseline, 10.0);
        assert!(!report.compared[0].regressed);
        assert!(!report.has_regressions());
    }

    #[test]
    fn threshold_zero_flags_any_increase() {
        let current = BTreeMap::from([("bench".to_owned(), 100.01)]);
        let baseline = BTreeMap::from([("bench".to_owned(), 100.0)]);
        let report = compare(&current, &baseline, 0.0);
        assert!(report.compared[0].regressed);
    }

    #[test]
    fn threshold_zero_allows_equal_and_faster() {
        let current = BTreeMap::from([("equal".to_owned(), 100.0), ("faster".to_owned(), 99.0)]);
        let baseline = BTreeMap::from([("equal".to_owned(), 100.0), ("faster".to_owned(), 100.0)]);
        let report = compare(&current, &baseline, 0.0);
        assert!(!report.has_regressions());
    }

    #[test]
    fn new_benchmark_is_reported_without_failing() {
        let current = BTreeMap::from([("new/bench".to_owned(), 10.0)]);
        let baseline = BTreeMap::new();
        let report = compare(&current, &baseline, 10.0);
        assert_eq!(report.new_benchmarks, vec!["new/bench".to_owned()]);
        assert!(report.compared.is_empty());
        assert!(!report.has_regressions());
    }

    #[test]
    fn baseline_entry_missing_from_current_is_reported() {
        let current = BTreeMap::new();
        let baseline = BTreeMap::from([("removed/bench".to_owned(), 10.0)]);
        let report = compare(&current, &baseline, 10.0);
        assert_eq!(report.missing_benchmarks, vec!["removed/bench".to_owned()]);
    }

    #[test]
    fn read_estimates_reads_new_estimates_and_ignores_old_dirs() {
        let temp = TempDir::new("estimates");
        let criterion = temp.path().join("criterion");
        let bench = criterion.join("metrics_record").join("counter_add");
        let new = bench.join("new");
        fs::create_dir_all(&new).expect("create new dir");
        fs::write(
            new.join("benchmark.json"),
            r#"{"full_id":"metrics_record/counter/add"}"#,
        )
        .expect("write benchmark.json");
        fs::write(
            new.join("estimates.json"),
            r#"{"mean":{"point_estimate":10.5}}"#,
        )
        .expect("write estimates.json");
        let base = bench.join("base");
        fs::create_dir_all(&base).expect("create base dir");
        fs::write(
            base.join("estimates.json"),
            r#"{"mean":{"point_estimate":99.0}}"#,
        )
        .expect("write base estimates.json");

        let estimates = read_estimates(&criterion).expect("read estimates");
        assert_eq!(estimates.len(), 1);
        assert_eq!(estimates["metrics_record/counter/add"], 10.5);
    }

    #[test]
    fn write_and_read_baseline_round_trip() {
        let temp = TempDir::new("baseline");
        let path = temp
            .path()
            .join("benches")
            .join("baseline")
            .join("triple.json");
        let estimates = BTreeMap::from([
            ("metrics_record/counter/add".to_owned(), 10.12345),
            ("metrics_record/histogram/record".to_owned(), 34.5),
        ]);
        write_baseline(&path, &estimates).expect("write baseline");
        let baseline = read_baseline(&path).expect("read baseline");
        assert_eq!(baseline["metrics_record/counter/add"], 10.1235);
        assert_eq!(baseline["metrics_record/histogram/record"], 34.5);
    }
}
