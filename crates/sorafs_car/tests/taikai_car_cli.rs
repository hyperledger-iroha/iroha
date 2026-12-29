//! CLI regressions for the SoraFS Taikai CAR bundler.

#![cfg(feature = "cli")]

use std::fs;

use assert_cmd::{Command, cargo::cargo_bin_cmd};
use iroha_data_model::taikai::TaikaiSegmentEnvelopeV1;
use tempfile::{TempDir, tempdir};

struct TaikaiFixture {
    _dir: TempDir,
    payload: std::path::PathBuf,
    car: std::path::PathBuf,
    envelope: std::path::PathBuf,
    indexes: std::path::PathBuf,
    ingest: std::path::PathBuf,
}

impl TaikaiFixture {
    fn new() -> Self {
        let dir = tempdir().expect("tempdir");
        let dir_path = dir.path().canonicalize().expect("canonical tempdir");
        let payload = dir_path.join("segment.m4s");
        fs::write(&payload, b"taikai-payload").expect("write payload");
        Self {
            _dir: dir,
            payload,
            car: dir_path.join("segment.car"),
            envelope: dir_path.join("segment.to"),
            indexes: dir_path.join("segment.indexes.json"),
            ingest: dir_path.join("segment.ingest.json"),
        }
    }

    fn command(&self) -> Command {
        let mut command: Command = cargo_bin_cmd!("taikai_car");
        command
            .arg("--payload")
            .arg(&self.payload)
            .arg("--car-out")
            .arg(&self.car)
            .arg("--envelope-out")
            .arg(&self.envelope)
            .arg("--indexes-out")
            .arg(&self.indexes)
            .arg("--ingest-metadata-out")
            .arg(&self.ingest);
        command
    }
}

#[test]
fn taikai_car_cli_generates_bundle() {
    let fixture = TaikaiFixture::new();
    let mut command = fixture.command();
    push_required_metadata_args(&mut command, None);
    command.assert().success();

    let car_bytes = fs::read(&fixture.car).expect("read car");
    assert!(!car_bytes.is_empty(), "car archive must contain payload");

    let envelope_bytes = fs::read(&fixture.envelope).expect("read envelope");
    let envelope: TaikaiSegmentEnvelopeV1 =
        norito::decode_from_bytes(&envelope_bytes).expect("decode envelope");
    assert_eq!(envelope.segment_sequence, 42);

    assert!(fixture.indexes.exists(), "indexes JSON should exist");
    assert!(fixture.ingest.exists(), "ingest metadata JSON should exist");
}

#[test]
fn taikai_car_cli_rejects_noncanonical_operator_inputs() {
    let cases = vec![
        ("--bitrate-kbps", "08000".to_string(), "leading zeros"),
        ("--bitrate-kbps", "0".to_string(), "greater than zero"),
        ("--segment-sequence", "+42".to_string(), "unsigned decimal"),
        (
            "--segment-start-pts",
            "03600000".to_string(),
            "leading zeros",
        ),
        ("--segment-duration", "0".to_string(), "greater than zero"),
        (
            "--wallclock-unix-ms",
            "1702560000000 ".to_string(),
            "whitespace",
        ),
        ("--ingest-latency-ms", "000".to_string(), "leading zeros"),
        ("--live-edge-drift-ms", "-00".to_string(), "leading zeros"),
        (
            "--manifest-hash",
            format!("0x{}", "11".repeat(32)),
            "0x prefix",
        ),
        ("--manifest-hash", "AA".repeat(32), "lowercase"),
        ("--storage-ticket", "00".repeat(32), "all zeros"),
    ];

    for (flag, bad_value, expected) in cases {
        let fixture = TaikaiFixture::new();
        let mut cmd = fixture.command();
        push_metadata_args(&mut cmd, (flag, bad_value.as_str()));

        let output = cmd.output().expect("run taikai_car");
        assert!(
            !output.status.success(),
            "case {flag}={bad_value:?} unexpectedly succeeded"
        );
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(
            stderr.contains(expected),
            "case {flag}={bad_value:?} stderr did not contain {expected:?}: {stderr}"
        );
        assert!(
            !fixture.car.exists() && !fixture.envelope.exists(),
            "case {flag}={bad_value:?} must fail before writing bundle outputs"
        );
    }
}

fn push_metadata_args(cmd: &mut Command, override_pair: (&str, &str)) {
    push_required_metadata_args(cmd, Some(override_pair));
    push_pair(cmd, "--ingest-latency-ms", "7", Some(override_pair));
    push_pair(cmd, "--live-edge-drift-ms", "-3", Some(override_pair));
}

fn push_required_metadata_args(cmd: &mut Command, override_pair: Option<(&str, &str)>) {
    push_pair(cmd, "--event-id", "demo-event", override_pair);
    push_pair(cmd, "--stream-id", "stage-a", override_pair);
    push_pair(cmd, "--rendition-id", "1080p", override_pair);
    push_pair(cmd, "--track-kind", "video", override_pair);
    push_pair(cmd, "--codec", "av1-main", override_pair);
    push_pair(cmd, "--bitrate-kbps", "8000", override_pair);
    push_pair(cmd, "--resolution", "1920x1080", override_pair);
    push_pair(cmd, "--segment-sequence", "42", override_pair);
    push_pair(cmd, "--segment-start-pts", "3600000", override_pair);
    push_pair(cmd, "--segment-duration", "2000000", override_pair);
    push_pair(cmd, "--wallclock-unix-ms", "1702560000000", override_pair);
    push_pair(cmd, "--manifest-hash", &"11".repeat(32), override_pair);
    push_pair(cmd, "--storage-ticket", &"22".repeat(32), override_pair);
}

fn push_pair(cmd: &mut Command, flag: &str, default: &str, override_pair: Option<(&str, &str)>) {
    let value = match override_pair {
        Some((override_flag, value)) if override_flag == flag => value,
        _ => default,
    };
    cmd.arg(flag).arg(value);
}
