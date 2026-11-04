//! New accounting codec and commitment checks; no execution or monetary authority fixture.
use super::*;
use crate::account::{MultisigMember, MultisigPolicy};
use iroha_crypto::{Algorithm, KeyPair};
fn snapshot() -> InstitutionalFeeEvidenceSnapshotV1 {
    let payer = AccountId::new_multisig(
        MultisigPolicy::new(
            2,
            [1, 2]
                .into_iter()
                .map(|n| {
                    MultisigMember::new(
                        KeyPair::from_seed(vec![n; 32], Algorithm::Ed25519)
                            .public_key()
                            .clone(),
                        1,
                    )
                    .unwrap()
                })
                .collect(),
        )
        .unwrap(),
    );
    let network =
        NetworkId::from_genesis_hash(HashOf::from_untyped_unchecked(Hash::new(b"codec-only")));
    let selector = InstitutionalFeeWindowPolicyV1 {
        schema_version: 1,
        network_id: network,
        max_approval_window_ms: 86_400_000,
        institutional_multisig_accounts: vec![payer],
    };
    InstitutionalFeeEvidenceSnapshotV1 {
        version: 1,
        network_id: network,
        root_scope: RootScopeV1::Universal,
        evaluated_height: 2,
        evaluated_timestamp_ms: 1000,
        selection_id: SelectionId([3; 32]),
        services_profile_id: DefinitionId([4; 32]),
        protocol_definition_id: protocol_descriptor_v1().unwrap().id().unwrap(),
        implementation_definition_id: DefinitionId([5; 32]),
        bindings: ["approve", "cancel", "propose"]
            .into_iter()
            .map(|verb| BindingV1 {
                wire_id: format!("iroha.institutional_fee.{verb}_payment.v1"),
                interface: DefinitionId([9; 32]),
                implementation: DefinitionId([5; 32]),
            })
            .collect(),
        selector_definition_id: selector_descriptor_v1(&selector).unwrap().id().unwrap(),
        selector,
        execution_expectation_hash: Hash::new(b"closure"),
        account_heads: vec![],
        records_root: empty_root(),
        records_count: 0,
    }
}
#[test]
fn accounting_snapshot_codec_and_explicit_zero_are_exact() {
    let mut original = snapshot();
    original.bind_records(&[]).unwrap();
    let bytes = norito::encode_canonical(&original).unwrap();
    assert_eq!(
        norito::decode_canonical::<InstitutionalFeeEvidenceSnapshotV1>(&bytes).unwrap(),
        original
    );
    let json = norito::json::to_json(&original).unwrap();
    assert_eq!(
        norito::json::from_str::<InstitutionalFeeEvidenceSnapshotV1>(&json).unwrap(),
        original
    );
    let unknown = json.replacen('{', "{\"operator_complete\":true,", 1);
    assert!(norito::json::from_str::<InstitutionalFeeEvidenceSnapshotV1>(&unknown).is_err());
    // Named Vec fields are mandatory in the native JSON derive; absence is not zero.
    let mut missing_heads = norito::json::to_value(&original).unwrap();
    missing_heads
        .as_object_mut()
        .unwrap()
        .remove("account_heads");
    assert!(norito::json::from_value::<InstitutionalFeeEvidenceSnapshotV1>(missing_heads).is_err());
    let mut missing_bindings = norito::json::to_value(&original).unwrap();
    missing_bindings.as_object_mut().unwrap().remove("bindings");
    assert!(
        norito::json::from_value::<InstitutionalFeeEvidenceSnapshotV1>(missing_bindings).is_err()
    );
    let mut wrong_zero = original.clone();
    wrong_zero.records_root = Hash::new(b"not-empty");
    assert!(wrong_zero.validate().is_err());
    let mut foreign = original.clone();
    foreign.selector.network_id =
        NetworkId::from_genesis_hash(HashOf::from_untyped_unchecked(Hash::new(b"foreign")));
    assert!(foreign.validate().is_err());
    let mut absent = InstitutionalFeeEvidenceWitnessProofV1 {
        key: vec![],
        value: bytes,
        siblings: vec![],
    };
    assert!(absent.commitment().is_err());
    absent.key = INSTITUTIONAL_ACCOUNTING_WITNESS_KEY_V1.to_vec();
    absent.siblings = vec![Hash::new([]); 255];
    assert!(absent.commitment().is_err());
    absent.siblings.push(Hash::new([]));
    assert_eq!(absent.commitment().unwrap(), original);
    let proof = InstitutionalFeeEvidenceBlockProofV1 {
        snapshot_witness: absent,
        records: vec![],
    };
    let mut missing_records = norito::json::to_value(&proof).unwrap();
    missing_records.as_object_mut().unwrap().remove("records");
    assert!(
        norito::json::from_value::<InstitutionalFeeEvidenceBlockProofV1>(missing_records).is_err()
    );
}
#[test]
fn separate_window_wire_roundtrip_does_not_alias_v1() {
    // An empty corpus is useful only to exercise the new wire framing; it is not a valid window.
    let original = FeeEvidenceWindowProofV2 {
        version: 2,
        base: FeeEvidenceWindowProofV1 {
            version: 1,
            blocks: vec![],
        },
        institutional: vec![],
    };
    let bytes = norito::encode_canonical(&original).unwrap();
    assert_eq!(
        norito::decode_canonical::<FeeEvidenceWindowProofV2>(&bytes).unwrap(),
        original
    );
    assert!(norito::decode_canonical::<FeeEvidenceWindowProofV1>(&bytes).is_err());
}
