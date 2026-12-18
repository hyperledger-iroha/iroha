//! Public Taira decisions from the offline adoption exporter.
use super::*;
use crate::sumeragi_finality::pq::{SumeragiPqVerifierV1, TAIRA_CHAIN_ID_V1};

fn proof(height: u64) -> SumeragiFinalityProof {
    let bytes: &[u8] = match height {
        1 => include_bytes!("../../../../../fixtures/sumeragi/taira-adoption/1.norito"),
        2 => include_bytes!("../../../../../fixtures/sumeragi/taira-adoption/2.norito"),
        3 => include_bytes!("../../../../../fixtures/sumeragi/taira-adoption/3.norito"),
        31 => include_bytes!("../../../../../fixtures/sumeragi/taira-adoption/31.norito"),
        _ => unreachable!(),
    };
    norito::decode_canonical_with_limits(bytes, norito::canonical_decode_limits(bytes.len()))
        .unwrap()
}

#[test]
fn pinned_original_verifies_signer_configuration_and_rejects_gaps() {
    let first = proof(1);
    let origin = TairaOriginV1::authenticate(&first).unwrap();
    assert_eq!(origin.proposal().len(), 89625);
    assert_eq!(origin.initial_epoch().mode, ConsensusMode::Npos);
    assert_eq!(
        origin.signing_policy().unwrap().allowed_algorithms(),
        &[
            Algorithm::Ed25519,
            Algorithm::Secp256k1,
            Algorithm::BlsNormal
        ]
    );
    let fee = origin.fee_policy().unwrap();
    assert_eq!(
        fee.fee_sink_account_id,
        fee.sponsor_vault_custody_account_id
    );
    assert_eq!(fee.per_gas_unit_fee.to_string(), "0.00005");
    origin.config_fingerprint().unwrap();
    let mut history = origin.into_history();
    let initial = history.tip();
    assert!(history.advance(&proof(3)).is_err());
    assert!(history.advance(&first).is_err());
    let mut changed = proof(2);
    same_archived_execution(&changed, &changed.block_wire).unwrap();
    assert!(same_archived_execution(&changed, &proof(3).block_wire).is_err());
    changed.committee.swap(0, 1);
    assert!(history.advance(&changed).is_err());
    let mut corrupt = proof(2);
    *corrupt.block_wire.last_mut().unwrap() ^= 1;
    assert!(history.advance(&corrupt).is_err());
    assert_eq!(history.tip(), initial);
    assert_eq!(
        history.advance_with_commitment(&proof(2)).unwrap().height,
        2
    );
    history.advance(&proof(3)).unwrap();
    assert_eq!(history.tip().0, 3);
}

#[test]
fn archive_never_yields_a_stock_authorization() {
    let first = proof(1);
    let mut roster = first.committee.clone();
    let keys: Vec<_> = (1_u8..=4)
        .map(|seed| {
            iroha_crypto::KeyPair::try_from_seed(vec![seed; 32], Algorithm::MlDsa)
                .unwrap()
                .public_key()
                .clone()
        })
        .collect();
    let network = NetworkId::from_genesis_hash(first.block_header.hash());
    let create = |members| {
        SumeragiPqVerifierV1::new_taira_archive(
            &first,
            network,
            TAIRA_CHAIN_ID_V1,
            members,
            28800,
            [1; 32],
            keys.clone(),
        )
    };
    roster.swap(1, 2);
    assert!(create(roster).is_err());
    let mut verifier = create(first.committee.clone()).unwrap();
    let second = proof(2);
    assert!(verifier.verify_taira_archive_step(&second).is_err());
    verifier.verify_genesis(&first).unwrap();
    assert!(verifier.verify_genesis(&first).is_err());
    assert!(verifier.verify(&second, None, &[]).is_err());
    assert!(verifier.verify(&second, Some(&keys), &[]).is_err());
    assert!(verifier.challenge(&second, None).is_err());
    verifier.verify_taira_archive_step(&second).unwrap();
    assert_eq!(verifier.authenticated_height(), Some(2));
    assert!(verifier.taira_archive_decision().is_some());
    assert!(verifier.tip_digest().is_none());
    assert!(verifier.verify_retained_tip(&second).is_err());
    assert!(verifier.require_taira_mldsa_execution().is_err());
    assert!(verifier.require_native_mldsa_without_bls_beacon().is_err());
    assert!(verifier.uses_taira_archive(28799));
    assert!(!verifier.uses_taira_archive(28800));
}

#[test]
fn restored_lane_proposal_matches_its_actual_commit_only() {
    let merged = proof(31);
    let mut image = Image::read(&merged).unwrap();
    let projection = image.merged.take().expect("original merged payload");
    assert!(image.check(&merged).is_err());
    image.merged = Some(projection);
    let (decision, _, _) = image.check(&merged).unwrap();
    assert_eq!(decision.block_hash, merged.block_header.hash());
    let mut history = TairaOriginV1::authenticate(&proof(1))
        .unwrap()
        .into_history();
    assert!(history.advance(&merged).is_err());
}
