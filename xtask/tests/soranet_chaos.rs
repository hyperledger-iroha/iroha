use assert_cmd::cargo::cargo_bin_cmd;
use norito::json::{self, Value};
use std::fs;
use tempfile::tempdir;
#[test]
fn soranet_chaos_kit_and_report_round_trip() {
    let temp = tempdir().expect("tempdir");
    let kit_dir = temp.path().join("kit");
    let log_path = kit_dir.join("chaos_events.ndjson");
    let summary_path = temp.path().join("summary.json");
    let mut kit_cmd = cargo_bin_cmd!("xtask");
    let kit_output = kit_cmd
        .args([
            "soranet-chaos-kit",
            "--out",
            kit_dir.to_str().expect("utf8"),
            "--pop",
            "pop-a",
            "--gateway",
            "gw-a",
            "--resolver",
            "resolver-a",
            "--quarter",
            "2027-Q2",
            "--now",
            "1700000000",
        ])
        .env("CARGO_NET_OFFLINE", "true")
        .output()
        .expect("run soranet-chaos-kit");
    assert!(
        kit_output.status.success(),
        "chaos kit command failed: {kit_output:?}"
    );
    let plan_json = kit_dir.join("plan.json");
    let plan_md = kit_dir.join("plan.md");
    assert!(plan_json.exists(), "plan.json missing");
    assert!(plan_md.exists(), "plan.md missing");
    let plan: Value = json::from_reader(fs::File::open(&plan_json).expect("open plan.json"))
        .expect("decode plan");
    assert_eq!(
        Some("2027-Q2"),
        plan.get("quarter").and_then(Value::as_str),
        "quarter label must match"
    );
    let Some(Value::Object(targets)) = plan.get("targets") else {
        panic!("targets missing");
    };
    assert_eq!(
        Some("pop-a"),
        targets.get("pop").and_then(Value::as_str),
        "pop label must match"
    );
    assert!(kit_dir.join("scripts/prefix_withdrawal.sh").exists());
    assert!(
        kit_dir
            .join("scripts/trustless_verifier_failure.sh")
            .exists()
    );
    assert!(kit_dir.join("scripts/resolver_brownout.sh").exists());
    assert!(kit_dir.join("scripts/log_event.sh").exists());
    assert!(log_path.exists(), "log file stub missing");
    let log_entries = [
        r#"{"ts_ms":1000,"scenario":"prefix-withdrawal","action":"inject"}"#,
        r#"{"ts_ms":1300,"scenario":"prefix-withdrawal","action":"detect"}"#,
        r#"{"ts_ms":1700,"scenario":"prefix-withdrawal","action":"recover"}"#,
        r#"{"ts_ms":2000,"scenario":"trustless-verifier-failure","action":"inject"}"#,
        r#"{"ts_ms":2600,"scenario":"trustless-verifier-failure","action":"recover"}"#,
        r#"{"ts_ms":3000,"scenario":"resolver-brownout","action":"inject"}"#,
        r#"{"ts_ms":3400,"scenario":"resolver-brownout","action":"detect"}"#,
    ]
    .join("\n");
    fs::write(&log_path, format!("{log_entries}\n")).expect("write log");
    let mut report_cmd = cargo_bin_cmd!("xtask");
    let report_output = report_cmd
        .args([
            "soranet-chaos-report",
            "--log",
            log_path.to_str().expect("utf8"),
            "--out",
            summary_path.to_str().expect("utf8"),
        ])
        .env("CARGO_NET_OFFLINE", "true")
        .output()
        .expect("run soranet-chaos-report");
    assert!(
        report_output.status.success(),
        "chaos report command failed: {report_output:?}"
    );
    let summary: Value = json::from_reader(fs::File::open(&summary_path).expect("open summary"))
        .expect("decode summary");
    let scenarios = summary
        .get("scenarios")
        .and_then(Value::as_array)
        .cloned()
        .expect("scenarios array");
    let prefix_summary = scenarios
        .iter()
        .find(|entry| entry.get("id").and_then(Value::as_str) == Some("prefix-withdrawal"))
        .cloned()
        .expect("prefix summary");
    assert_eq!(
        Some(300),
        prefix_summary.get("detection_ms").and_then(Value::as_u64),
        "prefix detection delta"
    );
    assert_eq!(
        Some(700),
        prefix_summary.get("recovery_ms").and_then(Value::as_u64),
        "prefix recovery delta"
    );
}

/// Create a kit with a program in the place of `ssh` that writes down its commands, and that
/// refuses the second one, which is the first attempt to end the fault.
fn kit_with_a_recorded_host() -> (tempfile::TempDir, std::process::Command) {
    let temp = tempdir().expect("tempdir");
    let kit = temp.path().join("kit");
    let status = cargo_bin_cmd!("xtask")
        .args(["soranet-chaos-kit", "--pop", "pop-a", "--out"])
        .arg(&kit)
        .status()
        .expect("run soranet-chaos-kit");
    assert!(status.success());
    let ssh = temp.path().join("ssh");
    let stub = "#!/bin/sh\necho \"$*\" >> \"$0.log\"\n[ \"$(wc -l < \"$0.log\")\" -ne 2 ]\n";
    fs::write(&ssh, stub).expect("stub");
    let executable = std::os::unix::fs::PermissionsExt::from_mode(0o700);
    fs::set_permissions(&ssh, executable).expect("stub mode");
    let mut drill = std::process::Command::new(kit.join("scripts/prefix_withdrawal.sh"));
    drill
        .env("CHAOS_SSH", &ssh)
        .env("CHAOS_HOLD_SECONDS", "600")
        .env("CHAOS_RETRY_SECONDS", "0")
        .env_remove("CHAOS_LOG")
        .env_remove("APPLY");
    (temp, drill)
}

#[test]
fn a_dry_run_changes_nothing_and_records_nothing() {
    let (temp, mut drill) = kit_with_a_recorded_host();
    let output = drill.output().expect("run the drill");
    assert!(output.status.success(), "{output:?}");
    let shown = String::from_utf8_lossy(&output.stdout);
    assert!(shown.contains("'no network 203.0.113.0/24'"), "{shown}");
    assert!(!temp.path().join("ssh.log").exists());
    let log = fs::read_to_string(temp.path().join("kit/chaos_events.ndjson")).expect("log");
    assert_eq!(log, "");
}

/// Otherwise the prefix would stay withdrawn.
#[test]
fn an_interrupted_drill_ends_its_fault_and_reports_no_detection() {
    let (temp, mut drill) = kit_with_a_recorded_host();
    let mut running = drill.env("APPLY", "1").spawn().expect("start the drill");
    let commands = temp.path().join("ssh.log");
    let started = std::time::Instant::now();
    while !fs::read_to_string(&commands).is_ok_and(|text| text.ends_with('\n')) {
        assert!(started.elapsed().as_secs() < 60, "no fault");
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    let signalled = std::process::Command::new("kill")
        .args(["-TERM", &running.id().to_string()])
        .status()
        .expect("signal the drill");
    assert!(signalled.success());
    let status = running.wait().expect("end of the drill");
    assert_eq!(status.code(), Some(143));

    let commands = fs::read_to_string(&commands).expect("commands");
    let commands: Vec<_> = commands.lines().collect();
    assert_eq!(commands.len(), 3, "{commands:?}");
    assert!(commands[0].starts_with("pop-a ") && commands[0].contains("'no network "));
    for restore in &commands[1..] {
        assert!(restore.contains("-c 'network 203.0.113.0/24'"), "{restore}");
    }
    let log = fs::read_to_string(temp.path().join("kit/chaos_events.ndjson")).expect("log");
    let actions: Vec<_> = log
        .lines()
        .map(|line| {
            let event: Value = json::from_str(line).expect("event");
            event["action"].as_str().expect("action").to_owned()
        })
        .collect();
    assert_eq!(
        actions,
        ["inject", "restore"],
        "only a person sees an alert"
    );
}
