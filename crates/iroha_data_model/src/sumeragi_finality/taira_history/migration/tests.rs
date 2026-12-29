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
        target_context: [25; 32],
        successor_block: block(21),
        successor_result: [22; 32],
        reservations_count: 87,
        reservations_sha256: [24; 32],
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
    mutate!(evidence.target_context);
    mutate!(evidence.successor_result);
    mutate!(evidence.reservations_sha256);
    let mut fewer = plan.clone();
    fewer.evidence.reservations_count -= 1;
    check(fewer);
    let mut stale = plan.clone();
    stale.boundary.last_archived += 1;
    check(stale);
    let hashes: [fn(&mut TairaMigrationPlanV1) -> &mut HashOf<BlockHeader>; 3] = [
        |plan| &mut plan.boundary.archived_block,
        |plan| &mut plan.boundary.current_block,
        |plan| &mut plan.evidence.successor_block,
    ];
    for hash in hashes {
        let mut wrong = plan.clone();
        *hash(&mut wrong) = block(18);
        check(wrong);
    }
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

/// The four signatures cover the hash of A+1. Another A+1 is a valid statement of its own, and
/// the signatures over this one do not verify for it.
#[test]
fn an_a_plus_1_of_another_run_is_not_covered_by_the_signatures() {
    let (plan, keys) = plan();
    let bytes = plan.signing_bytes().unwrap();
    let signatures = keys
        .each_ref()
        .map(|pair| Signature::new(pair.private_key(), &bytes));
    plan.assemble(signatures.clone()).unwrap();
    for (hash, result) in [(block(20), [14; 32]), (block(13), [20; 32])] {
        let mut other = plan.clone();
        other.boundary.current_block = hash;
        other.boundary.current_result = result;
        let message = other.signing_bytes().unwrap();
        assert_ne!(message, bytes);
        for (key, signature) in keys.iter().zip(&signatures) {
            signature.verify(key.public_key(), &bytes).unwrap();
            assert!(signature.verify(key.public_key(), &message).is_err());
        }
        assert_eq!(
            other.assemble(signatures.clone()),
            Err(MigrationError::Signatures)
        );
    }
}

/// Two runs can certify different blocks A+2 over the same A+1. Both have the same parent and
/// the same parent root, so only the signed hash and result tell them apart.
#[test]
fn an_a_plus_2_of_another_run_differs_from_the_signed_facts() {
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
    let own = plan.evidence;
    own.check_successor(block(21), [22; 32]).unwrap();
    for (hash, result) in [(block(23), [22; 32]), (block(21), [23; 32])] {
        assert_eq!(
            own.check_successor(hash, result),
            Err(MigrationError::Successor)
        );
        // A seat that holds the other block derives another plan. The four signatures over
        // this one do not cover it.
        let mut other = plan.clone();
        other.evidence.successor_block = hash;
        other.evidence.successor_result = result;
        assert_ne!(other.signing_bytes().unwrap(), bytes);
        assert_eq!(
            TairaMigrationCertificateV1::verify_bytes(&encoded, &other),
            Err(MigrationError::Evidence)
        );
        assert_eq!(
            other.assemble(signatures.clone()),
            Err(MigrationError::Signatures)
        );
    }
    // A+2 is a block of its own.
    for hash in [
        plan.boundary.foundation_block,
        plan.boundary.archived_block,
        plan.boundary.current_block,
    ] {
        let mut same = plan.clone();
        same.evidence.successor_block = hash;
        assert_eq!(same.signing_bytes(), Err(MigrationError::Evidence));
    }
    let mut empty = plan.clone();
    empty.evidence.successor_result = [0; 32];
    assert_eq!(empty.signing_bytes(), Err(MigrationError::Evidence));
}

/// The restore of every node compares its table with this pair. An empty one never passes.
#[test]
fn a_statement_without_the_reserved_multisig_names_is_refused() {
    let (plan, _) = plan();
    let mut none = plan.clone();
    none.evidence.reservations_count = 0;
    assert_eq!(none.signing_bytes(), Err(MigrationError::Evidence));
    let mut empty = plan;
    empty.evidence.reservations_sha256 = [0; 32];
    assert_eq!(empty.signing_bytes(), Err(MigrationError::Evidence));
}

/// The evidence and the statement in an earlier layout, before they named A+2 and the reserved
/// multisig names, under the given names in the frame.
macro_rules! earlier {
    ($evidence:ident = $evidence_name:tt, $plan:ident = $plan_name:tt) => {
        #[derive(Debug, Clone, norito::Encode, norito::Decode, norito::NoritoSchema)]
        #[norito_schema(name = $evidence_name)]
        struct $evidence {
            source_snapshot: [u8; 32],
            published_source: [u8; 32],
            monetary_rows: [u8; 32],
            external_index: [u8; 32],
            external_receipts: [u8; 32],
            all_index: [u8; 32],
            all_receipts: [u8; 32],
            obligations: [u8; 32],
            authorization: [u8; 32],
            release: [u8; 32],
            target_snapshot: [u8; 32],
            published_target: [u8; 32],
        }

        #[derive(Debug, Clone, norito::Encode, norito::Decode, norito::NoritoSchema)]
        #[norito_schema(name = $plan_name)]
        struct $plan {
            boundary: TairaEncodingBoundaryV1,
            source_consensus: [u8; 32],
            source_execution_world: [u8; 32],
            source_state: [u8; 32],
            committee: [PublicKey; 4],
            evidence: $evidence,
        }

        impl From<&TairaMigrationPlanV1> for $plan {
            fn from(plan: &TairaMigrationPlanV1) -> Self {
                Self {
                    boundary: plan.boundary,
                    source_consensus: plan.source_consensus,
                    source_execution_world: plan.source_execution_world,
                    source_state: plan.source_state,
                    committee: plan.committee.clone(),
                    evidence: $evidence {
                        source_snapshot: plan.evidence.source_snapshot,
                        published_source: plan.evidence.published_source,
                        monetary_rows: plan.evidence.monetary_rows,
                        external_index: plan.evidence.external_index,
                        external_receipts: plan.evidence.external_receipts,
                        all_index: plan.evidence.all_index,
                        all_receipts: plan.evidence.all_receipts,
                        obligations: plan.evidence.obligations,
                        authorization: plan.evidence.authorization,
                        release: plan.evidence.release,
                        target_snapshot: plan.evidence.target_snapshot,
                        published_target: plan.evidence.published_target,
                    },
                }
            }
        }
    };
}

earlier!(
    EarlierEvidence = "iroha_data_model::sumeragi_finality::TairaMigrationEvidenceV1",
    EarlierPlan = "iroha_data_model::sumeragi_finality::TairaMigrationPlanV1"
);
earlier!(
    EarlierEvidenceNewName = "iroha_data_model::sumeragi_finality::TairaCutEvidenceV1",
    EarlierPlanNewName = "iroha_data_model::sumeragi_finality::TairaCutStatementV1"
);

/// The layout changed, so the names in the frame changed. Each of the two alone already keeps
/// the bytes of one layout from being read as the other.
#[test]
fn a_statement_in_the_earlier_layout_is_never_read_as_this_one() {
    fn opens<T>(frame: &[u8]) -> bool
    where
        T: norito::NoritoSerialize + for<'de> norito::NoritoDeserialize<'de>,
    {
        let limits = norito::canonical_decode_limits(frame.len());
        norito::decode_canonical_with_limits::<T>(frame, limits).is_ok()
    }
    let (plan, _) = plan();
    let present = norito::encode_canonical(&plan).unwrap();
    let old_name = norito::encode_canonical(&EarlierPlan::from(&plan)).unwrap();
    let new_name = norito::encode_canonical(&EarlierPlanNewName::from(&plan)).unwrap();
    // Each reader opens its own bytes, so a refusal below has only the reason that it tests.
    assert!(opens::<TairaMigrationPlanV1>(&present));
    assert!(opens::<EarlierPlan>(&old_name));
    assert!(opens::<EarlierPlanNewName>(&new_name));
    for earlier in [&old_name, &new_name] {
        assert!(!opens::<TairaMigrationPlanV1>(earlier));
        let mut message = DOMAIN.to_vec();
        message.extend_from_slice(TAIRA_CHAIN_ID_V1.as_bytes());
        message.extend_from_slice(earlier);
        assert_eq!(
            TairaMigrationPlanV1::from_signing_bytes(&message),
            Err(MigrationError::Encoding)
        );
    }
    assert!(!opens::<EarlierPlan>(&present));
    assert!(!opens::<EarlierPlanNewName>(&present));
}

#[test]
fn a_statement_is_read_back_only_from_its_exact_bytes() {
    let (plan, _) = plan();
    let bytes = plan.signing_bytes().unwrap();
    let read = TairaMigrationPlanV1::from_signing_bytes(&bytes).unwrap();
    assert_eq!(read, plan);
    assert_eq!(read.boundary(), &plan.boundary);
    assert_eq!(read.committee(), &plan.committee);
    assert_eq!(read.evidence(), &plan.evidence);
    assert_eq!(read.source_commitments(), [[15; 32], [16; 32], [17; 32]]);
    let frame = norito::encode_canonical(&plan).unwrap();
    let mut other_domain = bytes.clone();
    other_domain[0] ^= 1;
    let mut other_chain = bytes.clone();
    other_chain[DOMAIN.len()] ^= 1;
    for bad in [
        frame,
        other_domain,
        other_chain,
        [bytes.as_slice(), &[0]].concat(),
        bytes[..bytes.len() - 1].to_vec(),
        DOMAIN.to_vec(),
        Vec::new(),
    ] {
        assert_eq!(
            TairaMigrationPlanV1::from_signing_bytes(&bad),
            Err(MigrationError::Encoding)
        );
    }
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
