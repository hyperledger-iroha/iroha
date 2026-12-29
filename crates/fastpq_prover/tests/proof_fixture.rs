//! Golden V1 proof fixture parity; regeneration gated by `FASTPQ_UPDATE_FIXTURES`.

use std::{fs, path::PathBuf};

use fastpq_prover::{ExecutionMode, Prover};
use norito::core::to_bytes;

mod common;
#[path = "common/v1_fixture.rs"]
mod v1_fixture;
use common::fixture_update_requested;
use v1_fixture::v1_fixture_batch;

fn fixture_path(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(name)
}

#[test]
fn golden_v1_proof_matches_fixture() {
    let path = fixture_path("v1_balanced_1k.bin");
    if fixture_update_requested() {
        let prover =
            Prover::canonical_with_execution_mode("fastpq-lane-balanced", ExecutionMode::Cpu)
                .unwrap();
        let batch = v1_fixture_batch(1_000);
        let proof = prover.prove(&batch).expect("generate proof for fixture");
        let reencoded = to_bytes(&proof).expect("encode regenerated proof");
        fs::write(&path, &reencoded).expect("write regenerated fixture");
        return;
    }

    let bytes = fs::read(&path).expect("read proof fixture");
    let prover =
        Prover::canonical_with_execution_mode("fastpq-lane-balanced", ExecutionMode::Cpu).unwrap();
    let batch = v1_fixture_batch(1_000);
    let proof = prover.prove(&batch).expect("produce proof for comparison");
    let reencoded = to_bytes(&proof).expect("encode proof for comparison");
    assert_eq!(
        reencoded, bytes,
        "golden proof fixture drifted; regenerate with FASTPQ_UPDATE_FIXTURES=1"
    );
}
