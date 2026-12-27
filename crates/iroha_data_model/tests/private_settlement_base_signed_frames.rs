//! Canonical signed pool transactions at the data model 5 base (6232541283).
//!
//! These V1 frames use the committed account ID and its Ed25519 authority witness.
//! The activation and rotation bind the fixed restricted governance records in
//! Core's `private_settlement_snapshot_base_replay_tests.rs`. Their policy digests,
//! heights, pool and asset binding are independent of the transaction envelope.
//! The signing key is the public test fixture from `norito_chain_layout.rs`.
//!
//! Recapture only at a new series base with an intended transaction or instruction
//! layout change. Run the ignored `print_pool_transaction_frames` twice and require
//! identical output before replacing both binaries and the six hash pins. The
//! replay tests verify the signatures and the exact versioned bytes independently.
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
    "e5d77912791ca06a6acdd744b95671ee6724a3e4faea79870dc42ea97e72fd97";
const BASE_ROTATE_ENTRYPOINT_HASH: &str =
    "863e38799cbca0b375c90eb7d12df94ea1ef4b9e7a866d0dcd0180f58f4dc03b";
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

/// Reconstruct the signed frames from the same two restricted records as Core.
fn pool_transactions() -> [(SignedTransaction, Hash, Hash); 2] {
    use std::time::Duration;

    use iroha_crypto::{HashOf, KeyPair};
    use iroha_data_model::{
        NetworkId,
        account::AccountId,
        block::BlockHeader,
        nexus::{
            ATOMIC_PRIVATE_SETTLEMENT_VERSION_V1, PrivateSettlementPoolGovernanceBodyV1,
            PrivateSettlementPoolGovernanceLifecycleV1, PrivateSettlementPoolGovernanceV1,
            PrivateSettlementRouteV1, private_settlement_asset_binding_commitment_v1,
        },
        transaction::{FeePaymentIntent, signed::TransactionBuilder},
    };
    use iroha_model_base::topology::{DataSpaceId, LaneId};
    use iroha_primitives::time::TimeSource;

    let route = PrivateSettlementRouteV1 {
        dataspace_id: DataSpaceId::new(41),
        lane_id: LaneId::new(41),
        lane_incarnation: "290862985304AE5405874A56AD9F595928C7FE6322E2F5E78621434C536B7A7F"
            .parse()
            .expect("snapshot lane incarnation"),
    };
    let pool_id = PrivacyPoolIdV1::new([0x5A; 32]);
    let governance = |revision, activation_height, retirement_height, policy: &str| {
        let asset_definition_id = "4dwi9D5qkJDvfHE9bF4Rx3HkHj5g"
            .parse()
            .expect("snapshot asset");
        let asset_binding_salt = [0x5B; 32];
        let asset_binding_commitment = private_settlement_asset_binding_commitment_v1(
            route,
            pool_id,
            &asset_definition_id,
            asset_binding_salt,
        )
        .expect("bind the original asset");
        PrivateSettlementPoolGovernanceV1::new(PrivateSettlementPoolGovernanceBodyV1 {
            version: ATOMIC_PRIVATE_SETTLEMENT_VERSION_V1,
            route,
            pool_id,
            asset_definition_id,
            asset_binding_salt,
            asset_binding_commitment,
            audit_policy_digest: policy.parse().expect("snapshot policy digest"),
            audit_key_epoch: revision,
            lifecycle: PrivateSettlementPoolGovernanceLifecycleV1 {
                governance_revision: revision,
                activation_height,
                retirement_height,
            },
        })
        .expect("valid restricted governance record")
    };
    let first = governance(1, 5, Some(500), BASE_FIRST_AUDIT_POLICY_DIGEST);
    let second = governance(2, 500, None, BASE_SECOND_AUDIT_POLICY_DIGEST);
    let activation = ActivatePrivateSettlementPoolV1::from_restricted(
        &first,
        vec![PrivacyCommitmentV1::new([0xE1; 32])],
    )
    .expect("construct activation");
    let rotation =
        RotatePrivateSettlementPoolPolicyV1::from_restricted(first.governance_digest, &second)
            .expect("construct rotation");

    let signer = KeyPair::from_private_key(
        "802620CCF31D85E3B32A4BEA59987CE0C78E3B8E2DB93881468AB2435FE45D5C9DCD53"
            .parse()
            .expect("fixture key"),
    )
    .expect("Ed25519 signing pair");
    let network = NetworkId::from_genesis_hash(HashOf::<BlockHeader>::from_untyped_unchecked(
        Hash::new(b"bck26-lx base signed pool frames"),
    ));
    let sign = |time_ms, instruction: InstructionBox| {
        TransactionBuilder::new_with_time_source(
            network,
            AccountId::new(signer.public_key().clone()),
            &TimeSource::new_fixed(Duration::from_millis(time_ms)),
            FeePaymentIntent::authority(Vec::new(), None),
        )
        .with_instructions([instruction])
        .try_sign(signer.private_key())
        .expect("sign fixed pool transaction")
    };
    [
        (
            sign(1_765_000_000_000, activation.into()),
            first.body.audit_policy_digest,
            first.governance_digest,
        ),
        (
            sign(1_765_000_001_000, rotation.into()),
            second.body.audit_policy_digest,
            second.governance_digest,
        ),
    ]
}

#[test]
fn pool_transactions_reproduce_both_signed_frames() {
    let [(activate, _, _), (rotate, _, _)] = pool_transactions();
    assert_eq!(activate.encode_wire_v1().unwrap(), BASE_ACTIVATE_FRAME);
    assert_eq!(rotate.encode_wire_v1().unwrap(), BASE_ROTATE_FRAME);
}

/// Emit both versioned transactions and their pins for an intentional layout change.
#[test]
#[ignore = "maintenance capture of the signed pool transaction fixtures"]
fn print_pool_transaction_frames() {
    let names = [("ACTIVATE", "FIRST"), ("ROTATE", "SECOND")];
    for ((name, revision), (transaction, policy, governance)) in
        names.into_iter().zip(pool_transactions())
    {
        transaction.verify_signature().expect("fixture signature");
        println!(
            "{name}_FRAME={}",
            hex::encode(transaction.encode_wire_v1().unwrap())
        );
        println!(
            "{name}_ENTRYPOINT_HASH={}",
            hex32(Hash::from(transaction.hash_as_entrypoint()))
        );
        println!("{revision}_AUDIT_POLICY_DIGEST={}", hex32(policy));
        println!("{revision}_GOVERNANCE_DIGEST={}", hex32(governance));
    }
}
