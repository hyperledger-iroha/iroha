//! Signed private-settlement pool frames frozen at the series base replay unchanged.
//!
//! The two fixtures are the canonical fixed-V1 `SignedTransaction` wire of one
//! `ActivatePrivateSettlementPoolV1` and one `RotatePrivateSettlementPoolPolicyV1`
//! transaction for the governed pool of the core snapshot replay
//! (`private_settlement_snapshot_base_replay_tests.rs`). They were captured at base commit
//! 89748a4b0c (and identically at 5178ae6f84) by the temporary printer patch
//! `dm-printer.patch`, sha256 2d5f7dd97df10480264081d61cef997d841bf4190f535d39744004109cc4f50d, which was never committed. The printer ran
//! twice at the base with byte-identical output. It built both instructions through their
//! public constructors from fixed restricted governance records. No input used live
//! entropy. Auditor keys came from fixed seeds and fixed public bytes. The signer is the
//! Ed25519 pair of `norito_chain_layout.rs` (RFC 8032 signatures are deterministic). The
//! creation times were 1_765_000_000_000 ms and 1_765_000_001_000 ms, and the network
//! identity was `Hash::new(b"bck26-lx base signed pool frames")`. The expected values
//! below are the base values, never values rebuilt at this revision: the audit policy
//! digests were computed by base code over the base policy layout.
//!
//! Recapture rule: do not regenerate these bytes at a later revision. Recapture them with
//! the saved printer at a new series base only if the zero-drift layout control shows an
//! instruction or transaction layout change at that base.
use iroha_crypto::Hash;
use iroha_data_model::{
    isi::{
        InstructionBox, instruction_wire_id,
        private_settlement::{
            ActivatePrivateSettlementPoolV1, RotatePrivateSettlementPoolPolicyV1,
        },
    },
    privacy::{PrivacyCommitmentV1, PrivacyPoolIdV1},
    transaction::{Executable, SignedTransaction},
};
use iroha_version::codec::DecodeVersioned;

const BASE_ACTIVATE_FRAME: &[u8] =
    include_bytes!("fixtures/private_settlement_activate_pool_v1_signed_transaction.bin");
const BASE_ROTATE_FRAME: &[u8] =
    include_bytes!("fixtures/private_settlement_rotate_pool_policy_v1_signed_transaction.bin");
const BASE_ACTIVATE_ENTRYPOINT_HASH: &str =
    "ead5548a83db7e2749a92ec9241a26ef6020fd0979bb90e91ad4d656560ecfc1";
const BASE_ROTATE_ENTRYPOINT_HASH: &str =
    "2051fe8eb6a1c0549275a39bcf8de18cc4fc83c3cb66fd1594717969866a6beb";
const BASE_FIRST_AUDIT_POLICY_DIGEST: &str =
    "192ee3eee3256c80820a4145b130132473ba831c14fd1e04a09045998c8cdba9";
const BASE_FIRST_GOVERNANCE_DIGEST: &str =
    "cf344d868e32f0b9b053938a706a4dc5005230f88f5b7c9c4b1a8d2f03479825";
const BASE_SECOND_AUDIT_POLICY_DIGEST: &str =
    "9d06c9a491f1a8fe2b9000acc43dd6f91a9aae7bb06e07e1a2d11740c49a2da3";
const BASE_SECOND_GOVERNANCE_DIGEST: &str =
    "1876733d3268561ecdde293f74add84888b59eac4165561cc9073b022ac8f515";

fn hex32(hash: Hash) -> String {
    hex::encode(<[u8; 32]>::from(hash))
}

/// Decode, verify and re-encode one base frame; return its single instruction.
fn replay_base_frame(frame: &[u8], wire_id: &str, entrypoint_hash: &str) -> InstructionBox {
    let transaction =
        SignedTransaction::decode_all_versioned(frame).expect("the base frame decodes");
    transaction
        .verify_signature()
        .expect("the base signature verifies");
    assert_eq!(
        hex32(Hash::from(transaction.hash_as_entrypoint())),
        entrypoint_hash,
        "the base transaction identity is unchanged"
    );
    assert_eq!(
        transaction.encode_wire_v1().expect("canonical V1 wire"),
        frame,
        "the base frame re-encodes byte for byte"
    );
    let Executable::Instructions(instructions) = transaction.instructions() else {
        panic!("the base frame carries native instructions");
    };
    assert_eq!(instructions.len(), 1, "one instruction per base frame");
    assert_eq!(instruction_wire_id(&instructions[0]), Some(wire_id));
    instructions[0].clone()
}

#[test]
fn activate_pool_v1_base_frame_replays() {
    let instruction = replay_base_frame(
        BASE_ACTIVATE_FRAME,
        ActivatePrivateSettlementPoolV1::WIRE_ID,
        BASE_ACTIVATE_ENTRYPOINT_HASH,
    );
    let activation = instruction
        .as_any()
        .downcast_ref::<ActivatePrivateSettlementPoolV1>()
        .expect("the base frame carries a pool activation");
    activation
        .validate()
        .expect("the base activation validates");
    assert_eq!(activation.route().dataspace_id.as_u64(), 41);
    assert_eq!(*activation.pool_id(), PrivacyPoolIdV1::new([0x5A; 32]));
    assert_eq!(activation.lifecycle().governance_revision, 1);
    assert_eq!(
        hex32(*activation.audit_policy_digest()),
        BASE_FIRST_AUDIT_POLICY_DIGEST
    );
    assert_eq!(
        hex32(*activation.governance_digest()),
        BASE_FIRST_GOVERNANCE_DIGEST
    );
    assert_eq!(
        activation.initial_commitments(),
        &vec![PrivacyCommitmentV1::new([0xE1; 32])]
    );
}

#[test]
fn rotate_pool_policy_v1_base_frame_replays() {
    let instruction = replay_base_frame(
        BASE_ROTATE_FRAME,
        RotatePrivateSettlementPoolPolicyV1::WIRE_ID,
        BASE_ROTATE_ENTRYPOINT_HASH,
    );
    let rotation = instruction
        .as_any()
        .downcast_ref::<RotatePrivateSettlementPoolPolicyV1>()
        .expect("the base frame carries a pool policy rotation");
    rotation.validate().expect("the base rotation validates");
    assert_eq!(*rotation.pool_id(), PrivacyPoolIdV1::new([0x5A; 32]));
    assert_eq!(rotation.lifecycle().governance_revision, 2);
    assert_eq!(
        hex32(*rotation.expected_governance_digest()),
        BASE_FIRST_GOVERNANCE_DIGEST
    );
    assert_eq!(
        hex32(*rotation.audit_policy_digest()),
        BASE_SECOND_AUDIT_POLICY_DIGEST
    );
    assert_eq!(
        hex32(*rotation.governance_digest()),
        BASE_SECOND_GOVERNANCE_DIGEST
    );
}
