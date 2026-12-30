#![deny(warnings)]
//! Summarise Sumeragi `NPoS` baseline runs by ingesting JSON summaries emitted by
//! the performance integration helper. The tool scans an artifact directory
//! (either passed as the first CLI argument or via `SUMERAGI_BASELINE_ARTIFACT_DIR`),
//! groups runs per scenario, and renders a Markdown report containing aggregated
//! throughput, signed cadence, queue, and view-change measurements alongside
//! per-run details.
use build_support::report::{
    ReportError, Result, read_summary, require_f64, require_object, require_string, require_u64,
    summary_paths,
};
use norito::json::{Map, Value, native::Number};
use std::{
    collections::{BTreeMap, BTreeSet},
    fmt::{self, Write as _},
    io::{self, Write},
    path::{Path, PathBuf},
    process::ExitCode,
};

fn main() -> ExitCode {
    match emit_report(io::stdout().lock()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("sumeragi-baseline-report: {err}");
            ExitCode::FAILURE
        }
    }
}
fn emit_report(mut writer: impl Write) -> Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if matches!(args.first().map(String::as_str), Some("--help" | "-h")) {
        writer.write_all(USAGE.as_bytes())?;
        return Ok(());
    }
    run_with_args(&mut writer, &args)
}
fn run_with_args(writer: &mut impl Write, args: &[String]) -> Result<()> {
    let root = match args {
        [] => {
            let env = std::env::var("SUMERAGI_BASELINE_ARTIFACT_DIR").map_err(|_| {
                ReportError::Input(
                    "provide an artifact directory argument or set SUMERAGI_BASELINE_ARTIFACT_DIR"
                        .into(),
                )
            })?;
            PathBuf::from(env)
        }
        [dir] => PathBuf::from(dir),
        _ => {
            return Err(ReportError::Input(
                "expected at most one argument (artifact directory)".into(),
            ));
        }
    };
    let report = generate_report(&root)?;
    writer.write_all(report.as_bytes())?;
    Ok(())
}
fn generate_report(root: &Path) -> Result<String> {
    let mut grouped: BTreeMap<String, Vec<ScenarioSample>> = BTreeMap::new();
    for path in summary_paths(root)? {
        let sample = ScenarioSample::from_path(path)?;
        grouped
            .entry(sample.scenario.clone())
            .or_default()
            .push(sample);
    }
    let mut output = String::new();
    writeln!(output, "# Sumeragi NPoS Baseline Report")?;
    writeln!(
        output,
        "\nProcessed {} summary file(s) from `{}`.",
        grouped.values().map(Vec::len).sum::<usize>(),
        root.display()
    )?;
    writeln!(output, "\n## Summary\n")?;
    writeln!(
        output,
        "| Scenario | Runs | Peers | Block cadence (ms) | Blocks sampled (median) | Throughput (median blk/s) | Observed block (median ms) |"
    )?;
    writeln!(output, "| --- | --- | --- | --- | --- | --- | --- |")?;
    let mut summaries = Vec::with_capacity(grouped.len());
    for (scenario, runs) in &grouped {
        let summary = ScenarioSummary::from_runs(scenario, runs)?;
        writeln!(
            output,
            "| {scenario} | {runs} | {peers} | {cadence_ms:.0} | {blocks_median:.0} | {throughput_median:.2} | {observed_block_median:.0} |",
            runs = summary.runs,
            peers = summary.peers,
            cadence_ms = summary.block_cadence_ms,
            blocks_median = summary.blocks_sampled.median,
            throughput_median = summary.throughput.median,
            observed_block_median = summary.observed_block_time.median,
        )?;
        summaries.push((summary, runs));
    }
    for (summary, runs) in summaries {
        summary.render_detail(&mut output, runs)?;
    }
    Ok(output)
}
#[derive(Debug, Clone)]
struct SampleStats {
    _samples: u64,
    _min: f64,
    max: f64,
    _mean: f64,
    median: f64,
}
impl SampleStats {
    fn from_object(map: &Map, path: &Path) -> Result<Self> {
        Ok(Self {
            _samples: require_u64(map, "samples", path)?,
            _min: require_f64(map, "min", path)?,
            max: require_f64(map, "max", path)?,
            _mean: require_f64(map, "mean", path)?,
            median: require_f64(map, "median", path)?,
        })
    }
}
#[derive(Debug, Clone)]
struct ScenarioSample {
    scenario: String,
    source: PathBuf,
    peers: u64,
    block_cadence_ms: f64,
    blocks_sampled: u64,
    elapsed_ms: f64,
    throughput_blocks_per_sec: f64,
    observed_block_time_ms: f64,
    telemetry_samples: u64,
    final_height_total: u64,
    final_height_non_empty: u64,
    environment: BTreeMap<String, String>,
    queue_stats: BTreeMap<String, SampleStats>,
    view_change_installs: Option<SampleStats>,
    status_view_changes: Option<f64>,
}
impl ScenarioSample {
    fn from_path(path: PathBuf) -> Result<Self> {
        let root = &read_summary(&path)?;
        let scenario = require_string(root, "scenario", &path)?;
        let network = require_object(root, "network", &path)?;
        let peers = require_u64(network, "peers", &path)?;
        let timing = require_object(root, "timing", &path)?;
        let block_cadence_ms = require_f64(timing, "block_cadence_ms", &path)?;
        let blocks_sampled = require_u64(timing, "blocks_sampled", &path)?;
        let elapsed_ms = require_f64(timing, "elapsed_ms", &path)?;
        let throughput_blocks_per_sec = require_f64(timing, "throughput_blocks_per_sec", &path)?;
        let observed_block_time_ms = require_f64(timing, "observed_block_time_ms", &path)?;
        let mut queue_stats = BTreeMap::new();
        if let Some(queue) = root.get("queue").and_then(Value::as_object) {
            for (key, value) in queue {
                if let Some(obj) = value.as_object() {
                    queue_stats.insert(key.clone(), SampleStats::from_object(obj, &path)?);
                }
            }
        }
        let view_root = root.get("view_changes").and_then(Value::as_object);
        let view_change_installs = view_root
            .and_then(|map| map.get("install_total"))
            .and_then(Value::as_object)
            .map(|obj| SampleStats::from_object(obj, &path))
            .transpose()?;
        let status_view_changes = view_root
            .and_then(|map| map.get("status_view_changes"))
            .and_then(Value::as_object)
            .and_then(|obj| obj.get("value"))
            .and_then(Value::as_f64);
        let telemetry_samples = require_u64(root, "telemetry_samples", &path)?;
        let final_height = require_object(root, "final_height", &path)?;
        let final_height_total = require_u64(final_height, "total", &path)?;
        let final_height_non_empty = require_u64(final_height, "non_empty", &path)?;
        let environment = root
            .get("environment")
            .and_then(Value::as_object)
            .map(|env_map| {
                env_map
                    .iter()
                    .filter_map(|(key, value)| match value {
                        Value::String(text) => Some((key.clone(), text.clone())),
                        Value::Number(number) => Some((key.clone(), number_to_string(number))),
                        Value::Bool(flag) => Some((key.clone(), flag.to_string())),
                        _ => None,
                    })
                    .collect::<BTreeMap<_, _>>()
            })
            .unwrap_or_default();
        Ok(Self {
            scenario,
            source: path,
            peers,
            block_cadence_ms,
            blocks_sampled,
            elapsed_ms,
            throughput_blocks_per_sec,
            observed_block_time_ms,
            telemetry_samples,
            final_height_total,
            final_height_non_empty,
            environment,
            queue_stats,
            view_change_installs,
            status_view_changes,
        })
    }
}
#[derive(Debug, Clone)]
struct StatsSummary {
    min: f64,
    max: f64,
    _mean: f64,
    median: f64,
}
impl StatsSummary {
    fn from_values(values: &[f64], label: &str) -> Result<Self> {
        if values.is_empty() {
            return Err(ReportError::Aggregate(format!(
                "no samples available for {label}"
            )));
        }
        let mut sorted = values.to_vec();
        sorted.sort_by(|a, b| a.partial_cmp(b).expect("no NaN values"));
        let len = sorted.len();
        let median = if len.is_multiple_of(2) {
            f64::midpoint(sorted[len / 2 - 1], sorted[len / 2])
        } else {
            sorted[len / 2]
        };
        let count = u32::try_from(len).map_err(|_| {
            ReportError::Aggregate(format!("too many samples to aggregate for {label}"))
        })?;
        let sum: f64 = values.iter().sum();
        Ok(Self {
            min: sorted.first().copied().unwrap_or(0.0),
            max: sorted.last().copied().unwrap_or(0.0),
            _mean: sum / f64::from(count),
            median,
        })
    }
}
struct ScenarioSummary {
    runs: usize,
    peers: u64,
    block_cadence_ms: f64,
    blocks_sampled: StatsSummary,
    throughput: StatsSummary,
    observed_block_time: StatsSummary,
}
impl ScenarioSummary {
    fn from_runs(scenario: &str, runs: &[ScenarioSample]) -> Result<Self> {
        if runs.is_empty() {
            return Err(ReportError::Aggregate(format!(
                "no runs for scenario {scenario}"
            )));
        }
        let mut peers_set = BTreeSet::new();
        let mut block_cadence_values = Vec::new();
        let mut blocks_sampled_vals = Vec::new();
        let mut throughput_vals = Vec::new();
        let mut observed_block_vals = Vec::new();
        for run in runs {
            peers_set.insert(run.peers);
            if block_cadence_values
                .iter()
                .all(|value| !approx_equal(*value, run.block_cadence_ms))
            {
                block_cadence_values.push(run.block_cadence_ms);
            }
            blocks_sampled_vals.push(u64_to_f64(run.blocks_sampled, "blocks_sampled")?);
            throughput_vals.push(run.throughput_blocks_per_sec);
            observed_block_vals.push(run.observed_block_time_ms);
        }
        if peers_set.len() != 1 {
            return Err(ReportError::Inconsistent {
                scenario: scenario.into(),
                detail: format!("inconsistent peer counts: {peers_set:?}"),
            });
        }
        if block_cadence_values.len() != 1 {
            return Err(ReportError::Inconsistent {
                scenario: scenario.into(),
                detail: format!("inconsistent block_cadence_ms values: {block_cadence_values:?}"),
            });
        }
        Ok(Self {
            runs: runs.len(),
            peers: *peers_set.iter().next().unwrap(),
            block_cadence_ms: block_cadence_values[0],
            blocks_sampled: StatsSummary::from_values(&blocks_sampled_vals, "blocks_sampled")?,
            throughput: StatsSummary::from_values(&throughput_vals, "throughput")?,
            observed_block_time: StatsSummary::from_values(
                &observed_block_vals,
                "observed_block_time_ms",
            )?,
        })
    }
    fn render_detail(&self, writer: &mut impl fmt::Write, runs: &[ScenarioSample]) -> Result<()> {
        let Some(first_run) = runs.first() else {
            return Err(ReportError::Aggregate(
                "cannot render scenario detail without runs".into(),
            ));
        };
        self.render_overview_section(writer, first_run)?;
        Self::render_runs_table(writer, runs)?;
        Self::render_environment_section(writer, first_run)?;
        Self::render_queue_metrics(writer, first_run)?;
        Self::render_view_change_section(writer, first_run)?;
        Ok(())
    }
    fn render_overview_section(
        &self,
        writer: &mut impl fmt::Write,
        first_run: &ScenarioSample,
    ) -> Result<()> {
        writeln!(writer, "\n### {}\n", first_run.scenario)?;
        writeln!(writer, "- runs: {}", self.runs)?;
        writeln!(writer, "- peers: {}", self.peers)?;
        writeln!(writer, "- block cadence: {:.0} ms", self.block_cadence_ms)?;
        writeln!(
            writer,
            "- throughput (median): {:.2} blocks/s (min {:.2}, max {:.2})",
            self.throughput.median, self.throughput.min, self.throughput.max
        )?;
        writeln!(
            writer,
            "- observed block time (median): {:.0} ms",
            self.observed_block_time.median
        )?;
        Ok(())
    }
    fn render_runs_table(writer: &mut impl fmt::Write, runs: &[ScenarioSample]) -> Result<()> {
        writeln!(
            writer,
            "\n| Run | Source | Blocks sampled | Elapsed (s) | Throughput (blk/s) | Observed block (ms) | Telemetry samples | Final height | View changes |"
        )?;
        writeln!(
            writer,
            "| --- | --- | --- | --- | --- | --- | --- | --- | --- |"
        )?;
        for (idx, run) in runs.iter().enumerate() {
            let elapsed_s = run.elapsed_ms / 1_000.0;
            let view_changes = run
                .status_view_changes
                .map_or_else(|| "n/a".to_string(), |v| format!("{v:.0}"));
            writeln!(
                writer,
                "| {} | {} | {} | {:.2} | {:.2} | {:.0} | {} | {}/{} | {} |",
                idx + 1,
                run.source
                    .file_name()
                    .and_then(|f| f.to_str())
                    .unwrap_or("<unknown>"),
                run.blocks_sampled,
                elapsed_s,
                run.throughput_blocks_per_sec,
                run.observed_block_time_ms,
                run.telemetry_samples,
                run.final_height_non_empty,
                run.final_height_total,
                view_changes,
            )?;
        }
        Ok(())
    }
    fn render_environment_section(
        writer: &mut impl fmt::Write,
        first_run: &ScenarioSample,
    ) -> Result<()> {
        if first_run.environment.is_empty() {
            return Ok(());
        }
        let env = &first_run.environment;
        let os_label = env.get("os").map_or("n/a", String::as_str);
        let arch_label = env.get("arch").map_or("n/a", String::as_str);
        let family_label = env.get("family").map_or("n/a", String::as_str);
        writeln!(
            writer,
            "\nEnvironment: OS {os_label}, arch {arch_label}, family {family_label}."
        )?;
        if let Some(model) = env.get("hardware_model") {
            writeln!(writer, "- Hardware model: {model}")?;
        }
        if let Some(cpu) = env
            .get("cpu_topology")
            .or_else(|| env.get("cpu_cores_total"))
            .or_else(|| env.get("logical_cpus"))
        {
            writeln!(writer, "- CPU topology: {cpu}")?;
        }
        if let Some(memory) = env.get("memory").or_else(|| env.get("memory_gb")) {
            writeln!(writer, "- Memory: {memory}")?;
        }
        if let Some(hostname) = env.get("hostname") {
            writeln!(writer, "- Hostname: {hostname}")?;
        }
        if let Some(version) = env.get("system_version") {
            writeln!(writer, "- System version: {version}")?;
        }
        Ok(())
    }
    fn render_queue_metrics(
        writer: &mut impl fmt::Write,
        first_run: &ScenarioSample,
    ) -> Result<()> {
        if first_run.queue_stats.is_empty() {
            return Ok(());
        }
        writeln!(writer, "\nQueue metrics:")?;
        for (key, stats) in &first_run.queue_stats {
            writeln!(
                writer,
                "- {key}: median {:.2}, max {:.2}",
                stats.median, stats.max
            )?;
        }
        Ok(())
    }
    fn render_view_change_section(
        writer: &mut impl fmt::Write,
        first_run: &ScenarioSample,
    ) -> Result<()> {
        if let Some(installs) = &first_run.view_change_installs {
            writeln!(
                writer,
                "\nView-change installs: median {:.0}, max {:.0}",
                installs.median, installs.max
            )?;
        }
        Ok(())
    }
}
const USAGE: &str = "Usage: sumeragi_baseline_report [ARTIFACT_DIR]\n\n\
Generate a Markdown report from Sumeragi NPoS baseline summaries.\n\
Pass the directory containing *.summary.json artifacts as the first argument,\n\
or set SUMERAGI_BASELINE_ARTIFACT_DIR. Use --help to display this message.\n";
fn approx_equal(lhs: f64, rhs: f64) -> bool {
    const TOLERANCE: f64 = 1.0e-9;
    (lhs - rhs).abs() <= TOLERANCE
}
fn number_to_string(number: &Number) -> String {
    match number {
        Number::I64(value) => value.to_string(),
        Number::U64(value) => value.to_string(),
        Number::U128(value) => value.to_string(),
        Number::F64(value) => {
            let mut rendered = format!("{value}");
            if rendered.contains('.') {
                while rendered.ends_with('0') {
                    rendered.pop();
                }
                if rendered.ends_with('.') {
                    rendered.pop();
                }
            }
            rendered
        }
    }
}
fn u64_to_f64(value: u64, label: &str) -> Result<f64> {
    const MAX_SAFE_INTEGER: u64 = 9_007_199_254_740_992; // 2^53
    if value > MAX_SAFE_INTEGER {
        return Err(ReportError::Aggregate(format!(
            "{label} value {value} exceeds f64 precision limits"
        )));
    }
    #[allow(clippy::cast_precision_loss)]
    Ok(value as f64)
}
