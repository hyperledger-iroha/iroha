//! Regression fixtures for FASTPQ V1 backend artifacts captured from transition batches.

use std::fs;

use fastpq_prover::{ExecutionMode, Prover};
use iroha_crypto::Hash;
use norito::core::to_bytes;

mod common;
#[path = "common/v1_fixture.rs"]
mod v1_fixture;
use common::fixture_update_requested;
use v1_fixture::v1_fixture_batch;

#[test]
fn v1_artifact_balanced_1k_matches_fixture() {
    let update = fixture_update_requested();
    let prover = Prover::canonical_with_execution_mode("fastpq-lane-balanced", ExecutionMode::Cpu)
        .expect("prover");
    let batch = v1_fixture_batch(1_000);
    let proof = prover.prove(&batch).expect("proof");
    let expected = include_bytes!("fixtures/v1_balanced_1k.bin");
    let encoded = to_bytes(&proof).expect("encode proof");
    if expected.is_empty() {
        assert!(
            update,
            "v1_balanced_1k.bin is empty; regeneration requires FASTPQ_UPDATE_FIXTURES=1"
        );
        println!("generating v1_balanced_1k.bin ({} bytes)", encoded.len());
        fs::write("tests/fixtures/v1_balanced_1k.bin", &encoded).expect("write fixture");
        panic!("wrote v1_balanced_1k.bin fixture; re-run tests");
    }
    if update {
        fs::write("tests/fixtures/v1_balanced_1k.bin", &encoded).expect("write fixture");
        return;
    }
    assert_fixture_bytes("v1_balanced_1k.bin", &encoded, expected);
}

#[cfg(feature = "fastpq-gpu")]
#[test]
fn v1_artifact_balanced_cpu_gpu_parity() {
    if !matches!(ExecutionMode::Auto.resolve(), ExecutionMode::Gpu) {
        eprintln!("skipping cpu/gpu parity test; gpu backend unavailable");
        return;
    }
    let expected = include_bytes!("fixtures/v1_balanced_1k.bin");
    let batch = v1_fixture_batch(1_000);
    let cpu = Prover::canonical_with_execution_mode("fastpq-lane-balanced", ExecutionMode::Cpu)
        .expect("cpu prover");
    let gpu = Prover::canonical_with_execution_mode("fastpq-lane-balanced", ExecutionMode::Gpu)
        .expect("gpu prover");
    let cpu_proof = cpu.prove(&batch).expect("cpu proof");
    let gpu_proof = gpu.prove(&batch).expect("gpu proof");
    let cpu_encoded = to_bytes(&cpu_proof).expect("encode cpu proof");
    let gpu_encoded = to_bytes(&gpu_proof).expect("encode gpu proof");
    assert_eq!(
        cpu_encoded.as_slice(),
        expected,
        "cpu proof should match canonical V1 fixture"
    );
    assert_eq!(
        gpu_encoded.as_slice(),
        expected,
        "gpu proof should match canonical V1 fixture"
    );
    assert_eq!(cpu_encoded, gpu_encoded, "V1 cpu/gpu proofs must match");
}

#[test]
fn v1_artifact_balanced_5k_matches_fixture() {
    let update = fixture_update_requested();
    let prover = Prover::canonical_with_execution_mode("fastpq-lane-balanced", ExecutionMode::Cpu)
        .expect("prover");
    let batch = v1_fixture_batch(5_000);
    let proof = prover.prove(&batch).expect("proof");
    let expected = include_bytes!("fixtures/v1_balanced_5k.bin");
    let encoded = to_bytes(&proof).expect("encode proof");
    if expected.is_empty() {
        assert!(
            update,
            "v1_balanced_5k.bin is empty; regeneration requires FASTPQ_UPDATE_FIXTURES=1"
        );
        println!("generating v1_balanced_5k.bin ({} bytes)", encoded.len());
        fs::write("tests/fixtures/v1_balanced_5k.bin", &encoded).expect("write fixture");
        panic!("wrote v1_balanced_5k.bin fixture; re-run tests");
    }
    if update {
        fs::write("tests/fixtures/v1_balanced_5k.bin", &encoded).expect("write fixture");
        return;
    }
    assert_fixture_bytes("v1_balanced_5k.bin", &encoded, expected);
}

fn assert_fixture_bytes(name: &str, actual: &[u8], expected: &[u8]) {
    assert!(
        actual == expected,
        "{name} fixture mismatch: actual_len={} expected_len={} actual_hash={} expected_hash={}",
        actual.len(),
        expected.len(),
        Hash::new(actual),
        Hash::new(expected)
    );
}
