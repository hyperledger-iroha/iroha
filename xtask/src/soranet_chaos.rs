use crate::JsonTarget;
use eyre::{Context, Result, eyre};
use norito::json::{Map, Value};
use std::{
    collections::BTreeMap,
    fs::{self, File},
    io::{BufRead, BufReader, Write},
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};
use time::OffsetDateTime;
const DEFAULT_PREFIX: &str = "203.0.113.0/24";
const DEFAULT_TRUSTLESS_SERVICE: &str = "soranet-trustless-verifier.service";
const DEFAULT_RESOLVER_SERVICE: &str = "soradns-resolver.service";
const DEFAULT_HOLD_SECONDS: u64 = 120;
/// A resolver is missed sooner than the other services.
const RESOLVER_HOLD_SECONDS: u64 = 90;
struct Scenario {
    id: &'static str,
    title: &'static str,
    description: &'static str,
    detection: &'static [&'static str],
    success: &'static [&'static str],
}
const SCENARIOS: &[Scenario] = &[
    Scenario {
        id: "prefix-withdrawal",
        title: "BGP prefix withdrawal",
        description: "Withdraw a customer prefix from one PoP to validate alerting and rollout playbooks.",
        detection: &[
            "BGP session/route alerts fire (gameday dashboard) and adoption smoke tests fail fast.",
            "`soranet_gw_*` error-rate/latency panels show the expected spike for the withdrawn prefix.",
        ],
        success: &[
            "Prefix is restored and gateway health returns under the SLO within the drill window.",
            "Drill log captures alert ids, detection time, and remediation owner.",
        ],
    },
    Scenario {
        id: "trustless-verifier-failure",
        title: "Trustless verifier outage",
        description: "Stop the trustless verifier to force gateway fallbacks and test GAR evidence capture.",
        detection: &[
            "Verifier health probes fail and moderation/proof-required fetches surface fallbacks.",
            "Honey/audit probes fail with explicit proof errors before cache serve-stale kicks in.",
        ],
        success: &[
            "Verifier service restarts cleanly, backlog drains, and alerts auto-resolve.",
            "GAR evidence and drill log record the outage window and recovery time.",
        ],
    },
    Scenario {
        id: "resolver-brownout",
        title: "Resolver brownout",
        description: "Throttle a SoraDNS resolver to validate DNS latency/timeout alerts and gateway failover.",
        detection: &[
            "Resolver latency/error budget alerts fire and client smoke tests time out.",
            "Gateway header audit reveals fallback cache headers while the resolver is degraded.",
        ],
        success: &[
            "Resolver latency returns under SLO, cache hit-rate stabilises, and alerts clear.",
            "Drill log captures observed impact and remediation steps for the brownout.",
        ],
    },
];
#[derive(Clone, Debug)]
pub struct ChaosKitOptions {
    pub output_dir: PathBuf,
    pub pop_label: String,
    pub gateway_host: String,
    pub resolver_host: String,
    pub quarter_label: Option<String>,
    pub now: Option<SystemTime>,
}
#[derive(Clone, Debug)]
pub struct ChaosKitOutcome {
    pub plan_json: PathBuf,
    pub plan_markdown: PathBuf,
    pub log_path: PathBuf,
    pub scripts: Vec<PathBuf>,
}
#[derive(Clone, Debug)]
pub struct ChaosReportOptions {
    pub log_path: PathBuf,
    pub output: JsonTarget,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChaosScenarioSummary {
    pub id: String,
    pub injects: usize,
    pub detects: usize,
    pub recovers: usize,
    pub detection_ms: Option<u64>,
    pub recovery_ms: Option<u64>,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChaosSummary {
    pub generated_unix_ms: u64,
    pub log_path: PathBuf,
    pub scenarios: Vec<ChaosScenarioSummary>,
    pub max_detection_ms: Option<u64>,
    pub max_recovery_ms: Option<u64>,
}
impl ChaosSummary {
    pub fn to_value(&self) -> Value {
        let scenario_values = self
            .scenarios
            .iter()
            .map(|summary| {
                value_object([
                    ("id", Value::from(summary.id.clone())),
                    ("injects", Value::from(summary.injects as u64)),
                    ("detects", Value::from(summary.detects as u64)),
                    ("recovers", Value::from(summary.recovers as u64)),
                    (
                        "detection_ms",
                        summary.detection_ms.map(Value::from).unwrap_or(Value::Null),
                    ),
                    (
                        "recovery_ms",
                        summary.recovery_ms.map(Value::from).unwrap_or(Value::Null),
                    ),
                ])
            })
            .collect();
        value_object([
            ("generated_unix_ms", Value::from(self.generated_unix_ms)),
            ("log_path", Value::from(self.log_path.display().to_string())),
            ("scenarios", Value::Array(scenario_values)),
            (
                "max_detection_ms",
                self.max_detection_ms
                    .map(Value::from)
                    .unwrap_or(Value::Null),
            ),
            (
                "max_recovery_ms",
                self.max_recovery_ms.map(Value::from).unwrap_or(Value::Null),
            ),
        ])
    }
}
pub fn write_chaos_kit(options: ChaosKitOptions) -> Result<ChaosKitOutcome> {
    fs::create_dir_all(&options.output_dir).context("create chaos kit output directory")?;
    let now = options.now.unwrap_or_else(SystemTime::now);
    let quarter_label = options
        .quarter_label
        .clone()
        .unwrap_or_else(|| derive_quarter(now));
    let generated_ms = system_time_to_ms(now);
    let log_path = options.output_dir.join("chaos_events.ndjson");
    File::create(&log_path).context("create chaos log stub")?;
    let scenarios = build_scenarios(&options);
    let plan = value_object([
        ("generated_unix_ms", Value::from(generated_ms)),
        ("quarter", Value::from(quarter_label.clone())),
        (
            "targets",
            value_object([
                ("pop", Value::from(options.pop_label.clone())),
                ("gateway", Value::from(options.gateway_host.clone())),
                ("resolver", Value::from(options.resolver_host.clone())),
            ]),
        ),
        ("log_path", Value::from("chaos_events.ndjson")),
        ("scenarios", Value::Array(scenarios.clone())),
    ]);
    let plan_json = options.output_dir.join("plan.json");
    write_json_file(&plan_json, &plan)?;
    let plan_markdown = options.output_dir.join("plan.md");
    let plan_text = build_plan_markdown(&quarter_label, &options, &scenarios);
    fs::write(&plan_markdown, plan_text).context("write chaos plan markdown")?;
    let scripts = write_scripts(&options)?;
    Ok(ChaosKitOutcome {
        plan_json,
        plan_markdown,
        log_path,
        scripts,
    })
}
pub fn summarize_log(options: ChaosReportOptions) -> Result<ChaosSummary> {
    let events = read_events(&options.log_path)?;
    let mut per_scenario: BTreeMap<String, Vec<ChaosEvent>> = BTreeMap::new();
    for scenario in SCENARIOS {
        per_scenario.insert(scenario.id.to_string(), Vec::new());
    }
    for event in events {
        per_scenario
            .entry(event.scenario.clone())
            .or_default()
            .push(event);
    }
    let mut summaries = Vec::new();
    let mut max_detection = None;
    let mut max_recovery = None;
    for (id, mut events) in per_scenario {
        events.sort_by_key(|event| event.ts_ms);
        let injects = events.iter().filter(|e| e.action == "inject").count();
        let detects = events.iter().filter(|e| e.action == "detect").count();
        let recovers = events.iter().filter(|e| e.action == "recover").count();
        let detection_ms = first_latency(&events, "inject", "detect");
        let recovery_ms = first_latency(&events, "inject", "recover");
        if let Some(value) = detection_ms {
            max_detection = Some(max_detection.unwrap_or(value).max(value));
        }
        if let Some(value) = recovery_ms {
            max_recovery = Some(max_recovery.unwrap_or(value).max(value));
        }
        summaries.push(ChaosScenarioSummary {
            id,
            injects,
            detects,
            recovers,
            detection_ms,
            recovery_ms,
        });
    }
    let summary = ChaosSummary {
        generated_unix_ms: system_time_to_ms(SystemTime::now()),
        log_path: options.log_path.clone(),
        scenarios: summaries,
        max_detection_ms: max_detection,
        max_recovery_ms: max_recovery,
    };
    write_json_target(options.output, &summary.to_value())?;
    Ok(summary)
}
struct ChaosEvent {
    ts_ms: u64,
    scenario: String,
    action: String,
}
fn build_scenarios(options: &ChaosKitOptions) -> Vec<Value> {
    SCENARIOS
        .iter()
        .map(|scenario| {
            let target = match scenario.id {
                "prefix-withdrawal" => options.pop_label.clone(),
                "trustless-verifier-failure" => options.gateway_host.clone(),
                "resolver-brownout" => options.resolver_host.clone(),
                _ => String::new(),
            };
            value_object([
                ("id", Value::from(scenario.id)),
                ("title", Value::from(scenario.title)),
                ("target", Value::from(target)),
                ("script", Value::from(script_name(scenario.id))),
                ("description", Value::from(scenario.description)),
                (
                    "detection",
                    Value::Array(
                        scenario
                            .detection
                            .iter()
                            .map(|line| Value::from(line.to_string()))
                            .collect(),
                    ),
                ),
                (
                    "success",
                    Value::Array(
                        scenario
                            .success
                            .iter()
                            .map(|line| Value::from(line.to_string()))
                            .collect(),
                    ),
                ),
            ])
        })
        .collect()
}
fn build_plan_markdown(
    quarter_label: &str,
    options: &ChaosKitOptions,
    scenarios: &[Value],
) -> String {
    let mut text = String::new();
    text.push_str(&format!(
        "# SoraNet Chaos GameDay ({quarter_label})\n\
\n\
This bundle exercises prefix withdrawal, trustless verifier failure, and resolver brownout drills\n\
for the SoraGlobal Gateway CDN. Generated with `cargo xtask soranet-chaos-kit`, it includes\n\
scripts, a shared event log, and a summary template so SRE can replay the drills quarterly\n\
without hand-editing files.\n\
\n\
- Pop: `{}`\n- Gateway host: `{}`\n- Resolver host: `{}`\n- Event log: `chaos_events.ndjson`\n\
\n\
## How to run a scenario\n\
1. Run from this directory with working SSH access to the target hosts.\n\
2. Run a scenario script with `APPLY=1` to perform the fault injection:\n\
   - `APPLY=1 CHAOS_HOLD_SECONDS=120 ./scripts/prefix_withdrawal.sh`\n\
   - `APPLY=1 ./scripts/trustless_verifier_failure.sh`\n\
   - `APPLY=1 CHAOS_HOLD_SECONDS=90 ./scripts/resolver_brownout.sh`\n\
   Without `APPLY=1` a script only shows its commands. It ends the fault itself, also when it is\n\
   interrupted, and says so if that fails.\n\
3. Capture detection/recovery timestamps with `./scripts/log_event.sh <scenario> detect|recover \"note\"`.\n\
4. Generate a summary: `cargo xtask soranet-chaos-report --log chaos_events.ndjson --out chaos_summary.json`.\n\
\n\
## Scenarios\n",
        options.pop_label, options.gateway_host, options.resolver_host
    ));
    for scenario in scenarios {
        let Some(id) = scenario.get("id").and_then(Value::as_str) else {
            continue;
        };
        let title = scenario
            .get("title")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let description = scenario
            .get("description")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let script = scenario
            .get("script")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let detection = scenario
            .get("detection")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        let success = scenario
            .get("success")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        text.push_str(&format!(
            "### {title} (`{id}`)\n\n{description}\n\n- Script: `scripts/{script}`\n- Detection signals:\n"
        ));
        for line in detection {
            if let Some(value) = line.as_str() {
                text.push_str(&format!("  - {value}\n"));
            }
        }
        text.push_str("- Success criteria:\n");
        for line in success {
            if let Some(value) = line.as_str() {
                text.push_str(&format!("  - {value}\n"));
            }
        }
        text.push('\n');
    }
    text
}
fn write_scripts(options: &ChaosKitOptions) -> Result<Vec<PathBuf>> {
    let scripts_dir = options.output_dir.join("scripts");
    fs::create_dir_all(&scripts_dir).context("create chaos scripts directory")?;
    let mut scripts = Vec::new();
    for drill in drills(options) {
        let path = scripts_dir.join(script_name(drill.scenario));
        write_script(&path, &drill.script())?;
        scripts.push(path);
    }
    let logger_script = scripts_dir.join("log_event.sh");
    write_script(&logger_script, LOG_EVENT_SCRIPT)?;
    scripts.push(logger_script);
    Ok(scripts)
}
/// A fault on one host, and the command that ends it.
struct Drill {
    scenario: &'static str,
    /// Shell assignments with the names that the operator can override.
    settings: String,
    /// Shell variable with the host of the fault.
    host: &'static str,
    hold_seconds: u64,
    inject: &'static str,
    restore: &'static str,
}
impl Drill {
    /// The script ends the fault however it ends itself, unless it is killed. It does not record a
    /// detection, because only a person knows whether an alert has fired.
    fn script(&self) -> String {
        let Self {
            scenario,
            settings,
            host,
            hold_seconds,
            inject,
            restore,
        } = self;
        format!(
            r#"#!/usr/bin/env bash
set -euo pipefail

SCENARIO="{scenario}"
{settings}
TARGET="${host}"
SSH_BIN="${{CHAOS_SSH:-ssh}}"
HOLD_SECONDS="${{CHAOS_HOLD_SECONDS:-{hold_seconds}}}"
INJECT="{inject}"
RESTORE="{restore}"
LOG_EVENT="$(cd "$(dirname "$0")" && pwd)/log_event.sh"

if [[ "${{APPLY:-0}}" != "1" ]]; then
  echo "[soranet-chaos] Dry run: nothing changes and nothing is recorded. APPLY=1 runs this on $TARGET:"
  echo "  $INJECT"
  echo "and after $HOLD_SECONDS seconds:"
  echo "  $RESTORE"
  exit 0
fi

pause=""
restore() {{
  trap - EXIT
  trap '' INT TERM HUP PIPE
  # Without its terminal the script cannot write any more, but it has to end the fault.
  set +e
  if [[ -n "$pause" ]]; then kill "$pause" 2>/dev/null; fi
  for _ in 1 2 3; do
    echo "[soranet-chaos] Ending the fault on $TARGET"
    if $SSH_BIN "$TARGET" "$RESTORE"; then
      "$LOG_EVENT" "$SCENARIO" restore "$RESTORE"
      echo "[soranet-chaos] When the service is healthy again, run: $LOG_EVENT $SCENARIO recover"
      return
    fi
    sleep "${{CHAOS_RETRY_SECONDS:-5}}"
  done
  echo "[soranet-chaos] THE FAULT IS STILL THERE. Run this on $TARGET: $RESTORE" >&2
  exit 1
}}
trap restore EXIT
trap 'exit 129' HUP
trap 'exit 130' INT
trap 'exit 143' TERM

"$LOG_EVENT" "$SCENARIO" inject "$INJECT"
$SSH_BIN "$TARGET" "$INJECT"
echo "[soranet-chaos] The fault lasts $HOLD_SECONDS seconds. When an alert fires, run: $LOG_EVENT $SCENARIO detect"
# A signal ends `wait` at once, but not a command in the foreground.
sleep "$HOLD_SECONDS" &
pause=$!
wait "$pause"
pause=""
"#
        )
    }
}
/// The drills by the name of their scenario.
fn drills(options: &ChaosKitOptions) -> [Drill; 3] {
    let ChaosKitOptions {
        pop_label,
        gateway_host,
        resolver_host,
        ..
    } = options;
    [
        Drill {
            scenario: "prefix-withdrawal",
            settings: format!(
                r#"POP_LABEL="${{POP_LABEL:-{pop_label}}}"
PREFIX="${{CHAOS_PREFIX:-{DEFAULT_PREFIX}}}"
BGP_AS="${{CHAOS_BGP_AS:-64512}}""#
            ),
            host: "POP_LABEL",
            hold_seconds: DEFAULT_HOLD_SECONDS,
            inject: "sudo vtysh -c 'configure terminal' -c 'router bgp $BGP_AS' -c 'no network $PREFIX'",
            restore: "sudo vtysh -c 'configure terminal' -c 'router bgp $BGP_AS' -c 'network $PREFIX'",
        },
        Drill {
            scenario: "trustless-verifier-failure",
            settings: format!(
                r#"GATEWAY_HOST="${{CHAOS_GATEWAY_HOST:-{gateway_host}}}"
SERVICE="${{CHAOS_VERIFIER_SERVICE:-{DEFAULT_TRUSTLESS_SERVICE}}}""#
            ),
            host: "GATEWAY_HOST",
            hold_seconds: DEFAULT_HOLD_SECONDS,
            inject: "sudo systemctl stop $SERVICE",
            restore: "sudo systemctl start $SERVICE",
        },
        Drill {
            scenario: "resolver-brownout",
            settings: format!(
                r#"RESOLVER_HOST="${{CHAOS_RESOLVER_HOST:-{resolver_host}}}"
SERVICE="${{CHAOS_RESOLVER_SERVICE:-{DEFAULT_RESOLVER_SERVICE}}}""#
            ),
            host: "RESOLVER_HOST",
            hold_seconds: RESOLVER_HOLD_SECONDS,
            inject: "sudo systemctl stop $SERVICE",
            restore: "sudo systemctl start $SERVICE",
        },
    ]
}
/// The log is beside the folder of the scripts, wherever they are called from.
const LOG_EVENT_SCRIPT: &str = r#"#!/usr/bin/env bash
set -euo pipefail

if [[ $# -lt 2 ]]; then
  echo "usage: $0 <scenario> <action> [note]" 1>&2
  exit 1
fi

SCENARIO="$1"
ACTION="$2"
shift 2
# The log is JSON, and these characters would need an escape.
NOTE="$(printf '%s' "$*" | tr '"\\\n\t' "'/  ")"

LOG_PATH="${CHAOS_LOG:-$(cd "$(dirname "$0")/.." && pwd)/chaos_events.ndjson}"
ts_ms=$(( $(date +%s) * 1000 ))
printf '{"ts_ms":%s,"scenario":"%s","action":"%s","note":"%s"}\n' "$ts_ms" "$SCENARIO" "$ACTION" "$NOTE" >> "$LOG_PATH"
echo "[soranet-chaos] recorded $ACTION for $SCENARIO -> $LOG_PATH"
"#;
fn write_script(path: &Path, contents: &str) -> Result<()> {
    let mut file =
        File::create(path).with_context(|| format!("create script {}", path.display()))?;
    file.write_all(contents.as_bytes())
        .with_context(|| format!("write script {}", path.display()))?;
    let perms = fs::Permissions::from_mode(0o750);
    fs::set_permissions(path, perms)
        .with_context(|| format!("set permissions on {}", path.display()))?;
    Ok(())
}
fn script_name(id: &str) -> String {
    match id {
        "prefix-withdrawal" => "prefix_withdrawal.sh".to_string(),
        "trustless-verifier-failure" => "trustless_verifier_failure.sh".to_string(),
        "resolver-brownout" => "resolver_brownout.sh".to_string(),
        other => format!("{other}.sh"),
    }
}
fn derive_quarter(now: SystemTime) -> String {
    let datetime = OffsetDateTime::from(now);
    let quarter = (datetime.month() as u8 - 1) / 3 + 1;
    format!("{}-Q{}", datetime.year(), quarter)
}
fn system_time_to_ms(time: SystemTime) -> u64 {
    time.duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis()
        .try_into()
        .unwrap_or(u64::MAX)
}
fn read_events(log_path: &Path) -> Result<Vec<ChaosEvent>> {
    let file = File::open(log_path).with_context(|| format!("open log {}", log_path.display()))?;
    let reader = BufReader::new(file);
    let mut events = Vec::new();
    for line in reader.lines() {
        let line = line?;
        if line.trim().is_empty() {
            continue;
        }
        let value: Value =
            norito::json::from_str(&line).with_context(|| format!("parse log line `{line}`"))?;
        let event = ChaosEvent {
            ts_ms: value
                .get("ts_ms")
                .and_then(Value::as_u64)
                .ok_or_else(|| eyre!("missing ts_ms in log entry"))?,
            scenario: value
                .get("scenario")
                .and_then(Value::as_str)
                .ok_or_else(|| eyre!("missing scenario in log entry"))?
                .to_string(),
            action: value
                .get("action")
                .and_then(Value::as_str)
                .ok_or_else(|| eyre!("missing action in log entry"))?
                .to_string(),
        };
        events.push(event);
    }
    Ok(events)
}
fn first_latency(events: &[ChaosEvent], start: &str, end: &str) -> Option<u64> {
    // A repeated drill replaces the earlier one.
    let start_ts = events.iter().rfind(|event| event.action == start)?.ts_ms;
    let end_ts = events
        .iter()
        .find(|event| event.action == end && event.ts_ms >= start_ts)?
        .ts_ms;
    end_ts.checked_sub(start_ts)
}
fn write_json_file(path: &Path, value: &Value) -> Result<()> {
    let mut file = File::create(path).with_context(|| format!("create {}", path.display()))?;
    norito::json::to_writer_pretty(&mut file, value)?;
    file.write_all(b"\n")?;
    Ok(())
}
fn write_json_target(target: JsonTarget, value: &Value) -> Result<()> {
    let text = norito::json::to_string_pretty(value)? + "\n";
    match target {
        JsonTarget::Stdout => {
            print!("{text}");
        }
        JsonTarget::File(path) => {
            if let Some(parent) = path.parent() {
                fs::create_dir_all(parent)?;
            }
            fs::write(path, text)?;
        }
    }
    Ok(())
}
fn value_object<I, K>(entries: I) -> Value
where
    I: IntoIterator<Item = (K, Value)>,
    K: Into<String>,
{
    let mut map = Map::new();
    for (key, value) in entries {
        map.insert(key.into(), value);
    }
    Value::Object(map)
}
