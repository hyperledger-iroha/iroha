//! Empty lane state built from one ordinary, funded execution witness.
use super::model;
use iroha_allocation::AllocationBudget;
use iroha_crypto::Hash;
use model::{
    NetworkId,
    block::consensus::{ExecKv, ExecWitness},
    sumeragi_finality::{
        NativeLaneStateProof, SUMERAGI_LANE_STATE_WITNESS_KEY, SumeragiLaneStateCommitment,
    },
    sumeragi_lanes::SumeragiLaneState,
};

pub(in super::super) fn build(network: NetworkId, height: u64) -> (NativeLaneStateProof, Hash) {
    let commitment =
        SumeragiLaneStateCommitment::from_state(network, height, &SumeragiLaneState::default())
            .expect("valid empty context fixture");
    let witness = ExecWitness {
        writes: vec![ExecKv {
            key: SUMERAGI_LANE_STATE_WITNESS_KEY.to_vec(),
            value: norito::encode_canonical(&commitment).expect("fixed fixture commitment"),
        }],
        ..ExecWitness::default()
    };
    let budget = AllocationBudget::new(
        NativeLaneStateProof::scratch_bytes(witness.writes.len()).expect("single fixture write"),
    );
    let proof =
        NativeLaneStateProof::from_witness(&witness, &budget).expect("actual funded fixture path");
    let root = proof.computed_root().expect("valid fixture commitment");
    (proof, root)
}
