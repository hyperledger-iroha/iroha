//! Synthetic signing keys and public archived proof fixtures. No live credentials.
use super::*;
use crate::{
    NetworkId,
    sumeragi_finality::taira_history::{TairaOriginV1, tests::proof},
};
use iroha_crypto::KeyPair;

fn block(tag: u8) -> HashOf<BlockHeader> {
    HashOf::from_untyped_unchecked(Hash::prehashed([tag; 32]))
}

fn evidence() -> TairaMigrationEvidenceV1 {
    TairaMigrationEvidenceV1 {
        source_snapshot: [1; 32],
        published_source: [2; 32],
        monetary_rows: [3; 32],
        external_index: [4; 32],
        external_receipts: [5; 32],
        all_index: [6; 32],
        all_receipts: [7; 32],
        obligations: [8; 32],
        authorization: [9; 32],
        release: [10; 32],
        target_snapshot: [11; 32],
        published_target: [12; 32],
    }
}

fn plan() -> (TairaMigrationPlanV1, [KeyPair; 4]) {
    let keys =
        std::array::from_fn(|i| KeyPair::from_seed(vec![i as u8 + 10; 32], Algorithm::BlsNormal));
    let boundary = TairaEncodingBoundaryV1 {
        network: NetworkId::from_genesis_hash(HashOf::from_untyped_unchecked(Hash::prehashed(
            TAIRA_NETWORK_ID_V1,
        ))),
        foundation_height: FOUNDATION_HEIGHT,
        foundation_block: foundation(),
        last_archived: FOUNDATION_HEIGHT + 5,
        archived_block: block(11),
        archived_result: [12; 32],
        current_block: block(13),
        current_result: [14; 32],
    };
    (
        TairaMigrationPlanV1 {
            boundary,
            source_consensus: [15; 32],
            source_execution_world: [16; 32],
            source_state: [17; 32],
            committee: keys.each_ref().map(|key| key.public_key().clone()),
            evidence: evidence(),
        },
        keys,
    )
}

#[test]
fn taira_migration_requires_every_authentic_slot_and_canonical_bytes() {
    let (plan, keys) = plan();
    let bytes = plan.signing_bytes().unwrap();
    let signatures = keys
        .each_ref()
        .map(|pair| Signature::new(pair.private_key(), &bytes));
    let cert = plan.assemble(signatures.clone()).unwrap();
    let encoded = cert.to_bytes().unwrap();
    assert_eq!(
        TairaMigrationCertificateV1::verify_bytes(&encoded, &plan).unwrap(),
        cert
    );
    for i in 0..4 {
        let mut changed = signatures.clone();
        changed[i] = changed[(i + 1) % 4].clone();
        assert_eq!(plan.assemble(changed), Err(MigrationError::Signatures));
    }
    let mut swapped = signatures.clone();
    swapped.swap(0, 3);
    assert_eq!(plan.assemble(swapped), Err(MigrationError::Signatures));
    let unscoped = norito::encode_canonical(&plan).unwrap();
    assert_eq!(
        plan.assemble(
            keys.each_ref()
                .map(|k| Signature::new(k.private_key(), &unscoped))
        ),
        Err(MigrationError::Signatures)
    );
    let mut trailing = encoded.clone();
    trailing.push(0);
    for malformed in [
        &encoded[..encoded.len() - 1],
        &trailing[..],
        &[1; MAX_CERTIFICATE + 1][..],
    ] {
        assert!(TairaMigrationCertificateV1::verify_bytes(malformed, &plan).is_err());
    }
}

#[test]
fn taira_migration_binds_every_inventory_digest_and_exact_original_chain() {
    let (plan, keys) = plan();
    let bytes = plan.signing_bytes().unwrap();
    let signatures = keys
        .each_ref()
        .map(|pair| Signature::new(pair.private_key(), &bytes));
    let encoded = plan
        .assemble(signatures.clone())
        .unwrap()
        .to_bytes()
        .unwrap();
    let check = |mutated: TairaMigrationPlanV1| {
        assert!(TairaMigrationCertificateV1::verify_bytes(&encoded, &mutated).is_err());
        assert!(mutated.assemble(signatures.clone()).is_err());
    };
    macro_rules! mutate {
        ($($field:ident).+) => {{let mut altered=plan.clone();altered.$($field).+[0]^=1;check(altered);}};
    }
    mutate!(source_state);
    mutate!(source_execution_world);
    mutate!(source_consensus);
    mutate!(boundary.archived_result);
    mutate!(boundary.current_result);
    mutate!(evidence.source_snapshot);
    mutate!(evidence.published_source);
    mutate!(evidence.monetary_rows);
    mutate!(evidence.external_index);
    mutate!(evidence.external_receipts);
    mutate!(evidence.all_index);
    mutate!(evidence.all_receipts);
    mutate!(evidence.obligations);
    mutate!(evidence.authorization);
    mutate!(evidence.release);
    mutate!(evidence.target_snapshot);
    mutate!(evidence.published_target);
    let mut stale = plan.clone();
    stale.boundary.last_archived += 1;
    check(stale);
    let mut wrong = plan.clone();
    wrong.boundary.foundation_block = block(17);
    check(wrong);
    let mut wrong = plan.clone();
    wrong.boundary.network = NetworkId::from_genesis_hash(block(19));
    check(wrong);
    let mut other = plan.clone();
    other.committee.swap(1, 2);
    check(other);
    let mut repeated = plan.clone();
    repeated.committee[0] = repeated.committee[1].clone();
    assert_eq!(repeated.signing_bytes(), Err(MigrationError::Signatures));
}

#[test]
#[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
fn taira_migration_rejects_early_source_and_archive_only_recovery() {
    let origin = TairaOriginV1::authenticate(&proof(1)).unwrap();
    let history = origin.into_history();
    let mut advanced = history.clone();
    let anchor = advanced.advance_with_source_anchor(&proof(2)).unwrap();
    assert_eq!(
        TairaMigrationPlanV1::prepare(&anchor, block(7), [1; 32], evidence()),
        Err(MigrationError::Source)
    );
    assert!(
        TairaMigrationPlanV1::prepare_handoff(
            &history,
            &proof(2),
            &proof(3),
            &proof(3),
            evidence(),
        )
        .is_err()
    );
    assert_eq!(history.tip().0, 1);
    assert!(
        TairaMigrationCertificateV1::verify_handoff(
            &[],
            &history,
            &proof(2),
            &proof(3),
            &proof(3),
            evidence()
        )
        .is_err()
    );
    assert_eq!(history.tip().0, 1);
}
