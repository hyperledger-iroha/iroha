//! Offline regression for the two adjacent large Taira account-history carriers.

use super::validate_network_carrier;
use crate::{
    state::CanonicalHistoryReadBudget,
    sumeragi::certified_chain::{AdmittedCommittedBlock, CommittedBlock},
};
use iroha_allocation::{AllocationBudget, ChargedBuffer};
use iroha_config::parameters::defaults::torii;
use iroha_data_model::{
    block::{SharedSignedBlock, consensus::SumeragiRootScope},
    sumeragi_finality::{EpochValidationScope, MeasuredBlockWire, SumeragiFinalityProof},
};
use norito::core::{DecodeBudgetContext, MAX_VALUE_NESTING_DEPTH, reserve_decode_allocation};
use sha2::{Digest, Sha256};
use std::path::PathBuf;

/// Replay previously verified public proofs one request per height. Pin the successor
/// as a test fixture, then check the native parent hash, result and Iroha header links.
/// This tests the physical reader and projection budget without opening a node store.
#[test]
#[ignore = "set IROHA_TEST_TAIRA_PROOFS to a verified public export containing proof-3602 through proof-3604"]
fn taira_account_history_frames() {
    let directory =
        PathBuf::from(std::env::var_os("IROHA_TEST_TAIRA_PROOFS").expect("public proof directory"));
    // Torii's original 48 MB pre-body envelope. Eight request representations,
    // request decode and response metadata retain ten of the fifteen phases.
    let available =
        usize::try_from(48_000_000 - torii::QUERY_FANOUT_FIXED_OVERHEAD_BYTES_V1).unwrap();
    let phase = available / usize::try_from(torii::QUERY_FANOUT_PREBODY_UNITS_V1).unwrap();
    let allocation = available - 10 * phase;
    let mut child: Option<CommittedBlock> = None;
    for (height, inputs) in [(3604_u64, 1), (3603, 6), (3602, 9)] {
        let path = directory.join(format!("proof-{height}"));
        let metadata = path.symlink_metadata().unwrap();
        assert!(metadata.is_file() && metadata.len() <= 2 * 1024 * 1024);
        let bytes = std::fs::read(path).unwrap();
        if height == 3604 {
            assert_eq!(
                hex::encode(Sha256::digest(&bytes)),
                "c28501b313da8a28616b5263e28acff8826b55aefb7515e1215e0bbdfd08e5d5"
            );
        }
        // The export wraps the original storage frame. Only the frame is a
        // history read, so decode the transport envelope before admission.
        let proof: SumeragiFinalityProof = norito::decode_canonical_with_limits(
            &bytes,
            norito::canonical_decode_limits(bytes.len()),
        )
        .unwrap();
        assert_eq!(proof.height(), height);
        let frames = AllocationBudget::new(phase);
        let decoder = DecodeBudgetContext::new(norito::DecodeLimits::new(
            phase,
            phase,
            allocation,
            allocation,
            MAX_VALUE_NESTING_DEPTH,
        ));
        let budget = CanonicalHistoryReadBudget::new(frames.clone(), decoder.clone());
        let receipt = budget.with(|| {
            // Match Kura's inline source charge and release the raw buffer before
            // admitting the original execution receipt, just like a cold read.
            let shell = SharedSignedBlock::reserve(&frames).unwrap();
            let length = proof.block_wire.len();
            reserve_decode_allocation(length).unwrap();
            let mut source = ChargedBuffer::new(length, &frames).unwrap();
            source.append(&proof.block_wire).unwrap();
            let frame = MeasuredBlockWire::decode(shell, source.as_slice())
                .unwrap_or_else(|error| panic!("Taira block {height} source: {error:?}"));
            drop(source);
            let receipt = AdmittedCommittedBlock::read(
                frame,
                height,
                SumeragiRootScope::Global,
                &mut EpochValidationScope::new(),
                &frames,
            )
            .unwrap_or_else(|error| panic!("Taira block {height} execution: {error:?}"))
            .into_owned();
            assert_eq!(receipt.block_hash(), proof.block_header.hash());
            assert_eq!(validate_network_carrier(receipt.block()).unwrap(), inputs);
            for index in 0..inputs {
                assert!(
                    receipt
                        .block()
                        .network_entrypoint_at(index as usize)
                        .is_some()
                );
                assert!(receipt.block().network_execution_output_at(index).is_some());
            }
            receipt
        });
        if let Some(successor) = child.take() {
            assert!(successor.extends(&receipt), "broken Taira link at {height}");
        }
        eprintln!(
            "Taira block {height}, {inputs} inputs, {} wire bytes, {} of {allocation} decoder bytes",
            proof.block_wire.len(),
            decoder.consumed_allocated_bytes()
        );
        child = Some(receipt);
    }
}
