//! Public finality-authenticated automatic-reward evidence regressions.
//!
//! Fixed public fixture keys certify synthetic accounting statements here. These
//! tests qualify the independent verifier, not execution or a deployed network.
#![cfg(all(feature = "test-fixtures", feature = "transparent_api"))]

#[path = "support/automatic_reward_evidence.rs"]
mod fixture;

use fixture::*;
use iroha_crypto::Hash;
use iroha_data_model::{
    fee_evidence::*, sumeragi_finality::CertifiedResultScope, validation_fee_rewards::*,
};
use std::collections::BTreeMap;

fn entitlement(records: &mut [FeeEvidenceRecordV1]) -> &mut ValidationFeeRewardEntitlement {
    records
        .iter_mut()
        .find_map(|record| {
            if let FeeEvidencePayloadV1::RewardEntitlement(value) = &mut record.payload {
                Some(value)
            } else {
                None
            }
        })
        .unwrap()
}

/// Verify consecutive windows and return the heights whose accounting they established.
fn verify_chain(
    windows: &[FeeEvidenceWindowProofV1],
    anchor: &FeeEvidenceTrustAnchorV1,
) -> Result<Vec<u64>, String> {
    let mut chain = FeeEvidenceChainVerifierV1::new(anchor)?;
    let mut observed = Vec::new();
    for window in windows {
        chain.verify_window(window, |block, decision| {
            assert_eq!(block.finality.height(), decision.height());
            observed.push(decision.height());
            Ok(())
        })?;
        assert_eq!(
            chain.authenticated_height(),
            window.blocks.last().unwrap().finality.height()
        );
    }
    chain.finish()?;
    Ok(observed)
}

/// Every way to cut one window at its inner blocks, including the uncut window.
fn every_split(proof: &FeeEvidenceWindowProofV1) -> Vec<Vec<FeeEvidenceWindowProofV1>> {
    let inner = proof.blocks.len() - 2;
    (0..1_u32 << inner)
        .map(|cuts| {
            let boundaries = (0..inner)
                .filter(|index| (cuts >> index) & 1 == 1)
                .map(|index| index + 1)
                .collect::<Vec<_>>();
            split(proof, &boundaries)
        })
        .collect()
}

/// Require the same refusal from the single window and from every chain that joins it.
fn refusal(proof: &FeeEvidenceWindowProofV1, anchor: &FeeEvidenceTrustAnchorV1) -> String {
    let error = proof.verify(anchor).unwrap_err();
    for windows in every_split(proof) {
        assert_eq!(
            verify_chain(&windows, anchor).unwrap_err(),
            error,
            "{} windows",
            windows.len()
        );
    }
    error
}

#[test]
fn consecutive_windows_reach_the_conclusion_of_the_single_window() {
    let prefix = prefix();
    let binding = binding(&prefix.network_id());
    // The conversion, both exposure pages and the claims each fall into separate windows.
    for records in [vectors(&binding), two_page_vectors(&binding)] {
        let (proof, anchor) = prove(prefix.clone(), records);
        proof.verify(&anchor).unwrap();
        let chains = every_split(&proof);
        assert_eq!(
            chains.iter().map(Vec::len).collect::<Vec<_>>(),
            [1, 2, 2, 3]
        );
        for windows in chains {
            assert_eq!(verify_chain(&windows, &anchor).unwrap(), [17, 18, 19]);
        }
    }
}

#[test]
fn consecutive_windows_refuse_a_gap_an_overlap_and_a_changed_order() {
    let prefix = prefix();
    let binding = binding(&prefix.network_id());
    let (proof, anchor) = prove(prefix, vectors(&binding));
    let window = |blocks: std::ops::RangeInclusive<usize>| FeeEvidenceWindowProofV1 {
        version: 1,
        blocks: proof.blocks[blocks].to_vec(),
    };
    for (windows, expected) in [
        (
            vec![window(0..=1), window(2..=3)],
            "opens at block 18 and leaves a gap after block 17",
        ),
        (
            vec![window(0..=2), window(1..=3)],
            "opens at block 17 and overlaps blocks up to 18",
        ),
        (
            vec![window(0..=1), window(0..=1), window(1..=3)],
            "opens at block 16 and overlaps blocks up to 17",
        ),
        (
            vec![window(1..=3), window(0..=1)],
            "opens at block 17 and leaves a gap after block 16",
        ),
        (
            vec![window(0..=1), window(1..=1), window(1..=3)],
            "incomplete or unbounded",
        ),
        (
            vec![window(0..=1), window(1..=2)],
            "ends at block 18 before its independently pinned closing",
        ),
        (vec![], "ends at block 16 before its independently pinned"),
    ] {
        let error = verify_chain(&windows, &anchor).unwrap_err();
        assert!(error.contains(expected), "{expected}: {error}");
    }
    // Blocks inside one window cannot be reordered or omitted either.
    let mut swapped = split(&proof, &[1]);
    swapped[1].blocks.swap(1, 2);
    let mut omitted = split(&proof, &[1]);
    omitted[1].blocks.remove(1);
    for windows in [swapped, omitted] {
        let error = verify_chain(&windows, &anchor).unwrap_err();
        assert!(error.contains("native finality certificate"), "{error}");
    }
}

#[test]
fn consecutive_windows_refuse_a_foreign_network() {
    let prefix = prefix();
    let foreign = foreign_prefix(15);
    assert_ne!(prefix.network_id(), foreign.network_id());
    let records = |network: &iroha_data_model::NetworkId| vectors(&binding(network));
    let (proof, anchor) = prove(prefix.clone(), records(&prefix.network_id()));
    let (other, other_anchor) = prove(foreign.clone(), records(&foreign.network_id()));
    let ours = split(&proof, &[1]);
    let theirs = split(&other, &[1]);
    verify_chain(&theirs, &other_anchor).unwrap();
    for (windows, boundary) in [(vec![ours[0].clone(), theirs[1].clone()], 17), (theirs, 16)] {
        let error = verify_chain(&windows, &anchor).unwrap_err();
        assert!(
            error.contains(&format!("opens on a different block {boundary}")),
            "{error}"
        );
    }
}

#[test]
fn consecutive_windows_refuse_a_substituted_anchor() {
    let prefix = prefix();
    let binding = binding(&prefix.network_id());
    let (proof, anchor) = prove(prefix, vectors(&binding));
    let windows = split(&proof, &[1]);
    let (_, later) = advance_opening(&proof, &anchor);
    let foreign = foreign_prefix(15);
    let foreign_records = vectors(&fixture::binding(&foreign.network_id()));
    let (_, foreign) = prove(foreign, foreign_records);
    assert_ne!(anchor.network_id, foreign.network_id);
    // Another network's checkpoint cannot be relabelled with the expected network.
    let mut relabelled = foreign.clone();
    relabelled.network_id = anchor.network_id;
    assert!(verify_chain(&windows, &relabelled).is_err());
    let mut other_closing = anchor.clone();
    other_closing.closing_block_hash = proof.blocks[2].header().hash();
    let mut early_closing = anchor.clone();
    early_closing.closing_height = 18;
    early_closing.closing_block_hash = proof.blocks[2].header().hash();
    let mut late_closing = anchor.clone();
    late_closing.closing_height = 20;
    for (substituted, expected) in [
        (foreign, "opens on a different block 16"),
        (later, "opens at block 16 and overlaps blocks up to 17"),
        (other_closing, "differ from independent trust"),
        (early_closing, "extends past its independently pinned"),
        (late_closing, "ends at block 19 before its independently"),
    ] {
        let error = verify_chain(&windows, &substituted).unwrap_err();
        assert!(error.contains(expected), "{expected}: {error}");
    }
}

#[test]
fn consecutive_windows_refuse_a_changed_accounting_state_at_their_boundary() {
    let prefix = prefix();
    let binding = binding(&prefix.network_id());
    let original = vectors(&binding);
    // The same block 17 with another genuinely certified result: one more unit in the pool.
    let mut donated = original.clone();
    for record in donated[1..].iter_mut().flatten() {
        if let FeeEvidencePayloadV1::RewardCustody(custody) = &mut record.payload {
            custody.reward_pool_xor_minor += 1;
        }
    }
    let (proof, anchor) = prove(prefix.clone(), original);
    let (other, other_anchor) = prove(prefix, donated);
    let ours = split(&proof, &[1]);
    let theirs = split(&other, &[1]);
    verify_chain(&ours, &anchor).unwrap();
    verify_chain(&theirs, &other_anchor).unwrap();
    assert_eq!(
        proof.blocks[1].header().hash(),
        other.blocks[1].header().hash()
    );
    assert_ne!(proof.blocks[1].evidence, other.blocks[1].evidence);
    let (first, last) = (&ours[0], &theirs[1]);
    for pins in [&anchor, &other_anchor] {
        let error = verify_chain(&[first.clone(), last.clone()], pins).unwrap_err();
        assert!(error.contains("differs from its opening state"), "{error}");
    }

    // The original certificate does not carry another corpus, registry or policy opening.
    let mut corpus = ours[1].clone();
    corpus.blocks[0].evidence = other.blocks[1].evidence.clone();
    let mut registry = ours[1].clone();
    registry.blocks[0].registry = None;
    let mut policy = ours[1].clone();
    policy.blocks[0].policy_witness = proof.blocks[2].policy_witness.clone();
    for changed in [corpus, registry, policy] {
        assert_eq!(
            verify_chain(&[first.clone(), changed], &anchor).unwrap_err(),
            "native fee receipt or Parliament registry proof mismatch"
        );
    }
}

#[test]
fn a_refused_window_or_observation_ends_the_chain() {
    let prefix = prefix();
    let binding = binding(&prefix.network_id());
    let (proof, anchor) = prove(prefix, vectors(&binding));
    let windows = split(&proof, &[1]);
    let already = "native fee evidence chain has already refused a window";

    let mut chain = FeeEvidenceChainVerifierV1::new(&anchor).unwrap();
    assert_eq!(chain.authenticated_height(), 16);
    assert!(!chain.reached_closing());
    chain.verify_window(&windows[0], |_, _| Ok(())).unwrap();
    assert!(!chain.reached_closing());
    chain.verify_window(&windows[1], |_, _| Ok(())).unwrap();
    assert!(chain.reached_closing());
    chain.finish().unwrap();

    let mut chain = FeeEvidenceChainVerifierV1::new(&anchor).unwrap();
    let mut unsupported = windows[0].clone();
    unsupported.version = 2;
    assert!(chain.verify_window(&unsupported, |_, _| Ok(())).is_err());
    assert_eq!(
        chain.verify_window(&windows[0], |_, _| Ok(())).unwrap_err(),
        already
    );
    assert_eq!(chain.finish().unwrap_err(), already);

    let mut chain = FeeEvidenceChainVerifierV1::new(&anchor).unwrap();
    assert_eq!(
        chain
            .verify_window(&proof, |block, _| {
                if block.finality.height() == 19 {
                    return Err("refused observation".into());
                }
                Ok(())
            })
            .unwrap_err(),
        "refused observation"
    );
    assert!(!chain.reached_closing());
    assert_eq!(chain.finish().unwrap_err(), already);
}

#[test]
fn fee_evidence_checked_verification_preserves_decode_refusal_and_exact_retry() {
    let fixture = prefix();
    let scope = CertifiedResultScope::from(fixture.verifier().root_scope());
    let (window, _) = prove(fixture, vec![Vec::new()]);
    let block = &window.blocks[0];
    let root = block
        .finality
        .decode_checked(scope)
        .unwrap()
        .execution()
        .ordinary_writes_root;
    let original = block.evidence.clone();
    let snapshot = original.snapshot_witness.commitment().unwrap();
    let limits = norito::DecodeLimits::new(usize::MAX, 0, usize::MAX, usize::MAX, usize::MAX);
    norito::with_decode_limits_scope(limits, || {
        let expected =
            norito::decode_canonical::<FeeEvidenceSnapshotV1>(&original.snapshot_witness.value)
                .unwrap_err();
        let actual = block.evidence.verify_checked(root).unwrap_err();
        assert!(norito::core::decode_error_matches_active_limits(&expected));
        assert!(norito::core::decode_error_matches_active_limits(&actual));
        assert_eq!(
            actual.decode_resource_error(),
            expected.decode_resource_error()
        );
    });
    assert_eq!(block.evidence, original);
    assert_eq!(block.evidence.verify_checked(root).unwrap(), Some(snapshot));
    assert!(block.evidence.verify(root));
    assert_eq!(
        block
            .evidence
            .verify_checked(Hash::new(b"other-root"))
            .unwrap(),
        None
    );

    let mut omitted = original.clone();
    omitted.records.clear();
    assert_eq!(omitted.verify_checked(root).unwrap(), None);
    let mut wrong_path = original.clone();
    wrong_path.snapshot_witness.siblings[0] = Hash::new(b"other-sibling");
    assert_eq!(wrong_path.verify_checked(root).unwrap(), None);
    let mut malformed = original;
    malformed.snapshot_witness.value = b"malformed snapshot".to_vec();
    let error = malformed.verify_checked(root).unwrap_err();
    assert!(error.decode_resource_error().is_none());
}

#[test]
fn certified_automatic_rewards_verify_delayed_funding_sources_and_recovered_claims() {
    let prefix = prefix();
    let binding = binding(&prefix.network_id());
    let validator = account(2);
    let archive_key = validation_fee_exposure_archive_key(&binding, 123, &validator, 0).unwrap();
    assert_eq!(
        archive_key,
        validation_fee_reward_state_key(
            &binding,
            &format!(
                "ExposureArchive/{:020}/{}/{:020}",
                123,
                hex::encode(Hash::new(validator.to_string().as_bytes()).as_ref()),
                0,
            )
        )
        .unwrap()
    );
    for changed_key in [
        validation_fee_exposure_archive_key(&binding, 124, &validator, 0).unwrap(),
        validation_fee_exposure_archive_key(&binding, 123, &account(3), 0).unwrap(),
        validation_fee_exposure_archive_key(&binding, 123, &validator, 1).unwrap(),
    ] {
        assert_ne!(
            validation_fee_exposure_archive_witness_key(&archive_key),
            validation_fee_exposure_archive_witness_key(&changed_key)
        );
    }
    let (proof, anchor) = prove(prefix, vectors(&binding));
    proof
        .verify(&anchor)
        .expect("funded 20/30/50 entitlements and recovered withdrawal conserve every unit");
    let bytes = norito::to_bytes(&proof).unwrap();
    let decoded: FeeEvidenceWindowProofV1 = norito::decode_from_bytes(&bytes).unwrap();
    assert_eq!(decoded, proof);
    decoded.verify(&anchor).unwrap();
    // A separately pinned opening can begin after gross conversion but before
    // automatic accrual, and observes the same remaining allocation only once.
    let (remaining, later_anchor) = advance_opening(&proof, &anchor);
    remaining.verify(&later_anchor).unwrap();
}

#[test]
fn reward_records_bind_receipt_numbers_and_bound_custody_heights() {
    let binding = binding(&prefix().network_id());
    let records = vectors(&binding);
    for (index, leaf, wrong_leaf) in [
        (1usize, "Attempt/17", "Attempt/18"),
        (3, "Claim/1", "Claim/01"),
        (3, "Claim/1", "Claim/2"),
    ] {
        let key = validation_fee_reward_state_key(&binding, leaf).unwrap();
        let mut receipt = records[index]
            .iter()
            .find(|r| r.key == key)
            .unwrap()
            .clone();
        assert!(receipt.is_valid());
        receipt.key = validation_fee_reward_state_key(&binding, wrong_leaf).unwrap();
        assert!(!receipt.is_valid(), "{wrong_leaf}");
    }
    for (service, attempt, valid) in [(16, 17, true), (17, 17, false), (16, 18, false)] {
        let mut record = records[1][0].clone();
        let FeeEvidencePayloadV1::RewardCustody(custody) = &mut record.payload else {
            unreachable!()
        };
        custody.state.service_height = service;
        custody.state.last_attempt_height = attempt;
        assert_eq!(record.is_valid(), valid);
    }
}

#[test]
fn certified_reward_records_require_their_governed_custody_path() {
    let prefix = prefix();
    let binding = binding(&prefix.network_id());
    let mut foreign = binding.clone();
    foreign.reward_pool_account_id = account(9);
    let original = vectors(&binding);
    let period = original[1]
        .iter()
        .find_map(|r| match &r.payload {
            FeeEvidencePayloadV1::RewardService(s) => Some(s.earning_period_start_ms),
            _ => None,
        })
        .unwrap();
    let service = format!("Service/{period:020}");
    for (index, leaf) in [
        (1usize, "Attempt/17"),
        (3, "Claim/1"),
        (1, service.as_str()),
    ] {
        let mut records = original.clone();
        let key = validation_fee_reward_state_key(&binding, leaf).unwrap();
        let row = records[index].iter_mut().find(|r| r.key == key).unwrap();
        // Keep the valid service too, so the allocation still has a matching source.
        let retained_service = (leaf == service.as_str()).then(|| row.clone());
        row.key = validation_fee_reward_state_key(&foreign, leaf).unwrap();
        records[index].extend(retained_service);
        // Keep the native suffix and re-certify the entire modified corpus.
        let (proof, anchor) = prove(prefix.clone(), records);
        let error = proof.verify(&anchor).unwrap_err();
        assert!(error.contains("native reward key"), "{leaf}: {error}");
    }
}

#[test]
fn certified_claim_time_must_match_even_at_the_opening_checkpoint() {
    let prefix = prefix();
    let binding = binding(&prefix.network_id());
    let mut records = vectors(&binding);
    let mut closing = records[3]
        .iter()
        .find(|row| matches!(row.payload, FeeEvidencePayloadV1::RewardCustody(_)))
        .unwrap()
        .clone();
    closing.recorded_at_height += 1;
    records.push(vec![closing]);
    let claim = records[3]
        .iter_mut()
        .find_map(|row| match &mut row.payload {
            FeeEvidencePayloadV1::RewardClaim(claim) => Some(claim),
            _ => None,
        })
        .unwrap();
    claim.claimed_at_ms -= 1;
    let (mut proof, mut anchor) = prove(prefix, records);
    let expected = "funded claim time differs from its certified block";
    assert_eq!(proof.verify(&anchor).unwrap_err(), expected);
    // The opening checkpoint already reflects these withdrawals. Repinning
    // skips their balance effects but must still validate the receipts.
    while proof.blocks.len() > 2 {
        (proof, anchor) = advance_opening(&proof, &anchor);
    }
    assert_eq!(proof.verify(&anchor).unwrap_err(), expected);
}

#[test]
fn certified_reward_pages_follow_archive_predecessors_across_checkpoints() {
    let prefix = prefix();
    let binding = binding(&prefix.network_id());
    let records = two_page_vectors(&binding);
    let (proof, anchor) = prove(prefix.clone(), records.clone());
    proof.verify(&anchor).unwrap();
    let (suffix, later) = advance_opening(&proof, &anchor);
    suffix.verify(&later).unwrap();
    let (tail, checkpoint) = advance_opening(&suffix, &later);
    tail.verify(&checkpoint).unwrap();

    // Both pages still independently match their service and award amounts.
    // Swapping them contradicts the order of the native archive cursor.
    let mut reversed = records;
    let (before, last) = reversed.split_at_mut(3);
    for row in &mut before[2] {
        if !matches!(
            row.payload,
            FeeEvidencePayloadV1::RewardExposure(_) | FeeEvidencePayloadV1::RewardEntitlement(_)
        ) {
            continue;
        }
        let other = last[0]
            .iter_mut()
            .find(|r| std::mem::discriminant(&r.payload) == std::mem::discriminant(&row.payload))
            .unwrap();
        std::mem::swap(&mut row.payload, &mut other.payload);
        std::mem::swap(&mut row.key, &mut other.key);
        for record in [row, other] {
            if let FeeEvidencePayloadV1::RewardEntitlement(e) = &mut record.payload {
                e.recorded_at_height = record.recorded_at_height;
            }
        }
    }
    let (invalid, anchor) = prove(prefix, reversed);
    assert!(refusal(&invalid, &anchor).contains("exposure page gap"));
}

#[test]
fn certified_claim_then_refill_preserves_full_width_reserve() {
    let prefix = prefix();
    let binding = binding(&prefix.network_id());
    let mut records = vectors(&binding);
    records.truncate(2);
    for record in &mut records[0] {
        if let FeeEvidencePayloadV1::RewardCustody(custody) = &mut record.payload {
            custody.state.reserved_xor = u128::MAX;
            custody.state.next_allocation = 1;
            custody.reward_pool_xor_minor = u128::MAX;
        }
    }
    for record in &mut records[1] {
        match &mut record.payload {
            FeeEvidencePayloadV1::RewardCustody(custody) => {
                custody.state.reserved_xor = u128::MAX;
                custody.state.next_allocation = 2;
                custody.state.next_claim = 1;
                custody.reward_pool_xor_minor = u128::MAX;
            }
            FeeEvidencePayloadV1::RewardAllocation(allocation) => {
                allocation.sequence = 1;
                allocation.xor_minor = u128::MAX;
                allocation.gross_shares = BTreeMap::from([(account(1), u128::MAX)]);
                record.key = validation_fee_reward_state_key(&binding, "Allocation/1").unwrap();
            }
            _ => (),
        }
    }
    // The trusted opening owns the previously earned balance. Its claim runs
    // before the scheduled replacement funding in the same authenticated block.
    records[1].push(record(
        17,
        validation_fee_reward_state_key(&binding, "Claim/0").unwrap(),
        FeeEvidencePayloadV1::RewardClaim(ValidationFeeRewardClaim {
            beneficiary_id: account(1),
            beneficiary_revision: 0,
            sequence: 0,
            account_id: account(1),
            xor_minor: u128::MAX,
            claimed_at_height: 17,
            claimed_at_ms: NOW + 1,
            lifecycle_seal: binding.lifecycle_seal().unwrap(),
        }),
    ));
    records[1].push(alias(&binding, 17, 1, 1));
    let mut owner = revision(&binding, 17, 1, 1, None, 0);
    if let FeeEvidencePayloadV1::RewardBeneficiaryRevision(revision) = &mut owner.payload {
        revision.authorized_at_height = 16;
    }
    records[1].push(owner);
    let (proof, anchor) = prove(prefix.clone(), records.clone());
    proof
        .verify(&anchor)
        .expect("claim then refill never exceeds the live u128 reserve bound");
    for record in &mut records[1] {
        if let FeeEvidencePayloadV1::RewardCustody(custody) = &mut record.payload {
            custody.state.reserved_xor -= 1;
            custody.reward_pool_xor_minor -= 1;
        }
    }
    let (invalid, anchor) = prove(prefix, records);
    assert!(
        invalid
            .verify(&anchor)
            .unwrap_err()
            .contains("complete-window conservation")
    );
}

#[test]
fn certified_automatic_rewards_reject_reassigned_missing_or_replayed_sources() {
    let prefix = prefix();
    let binding = binding(&prefix.network_id());
    let original = vectors(&binding);
    let reject = |records, expected: &str| {
        let (proof, anchor) = prove(prefix.clone(), records);
        let error = refusal(&proof, &anchor);
        assert!(
            error.contains(expected),
            "expected {expected:?}, got {error:?}"
        );
    };
    let mut changed = original.clone();
    entitlement(&mut changed[2]).shares.insert(account(1), 21);
    entitlement(&mut changed[2]).shares.insert(account(2), 29);
    reject(changed, "differs from funded historical exposure");
    let mut missing = original.clone();
    missing[2].retain(|record| !matches!(record.payload, FeeEvidencePayloadV1::RewardExposure(_)));
    reject(missing, "no historical exposure source");
    let mut missing = original.clone();
    missing[2].retain(|record| {
        !matches!(
            record.payload,
            FeeEvidencePayloadV1::RewardAllocationSource(_)
        )
    });
    reject(missing, "no funded allocation source");
    let mut wrong_owner = original.clone();
    entitlement(&mut wrong_owner[2])
        .beneficiaries
        .insert(account(2), account(3));
    reject(wrong_owner, "differs from authenticated alias source");
    let mut changed_source = original.clone();
    for record in &mut changed_source[2] {
        if let FeeEvidencePayloadV1::RewardAllocationSource(source) = &mut record.payload {
            source.converted_at_ms -= 1;
        }
    }
    reject(
        changed_source,
        "immutable fee record is replayed or changed",
    );
    let mut overspent = original.clone();
    for record in &mut overspent[3] {
        if let FeeEvidencePayloadV1::RewardClaim(claim) = &mut record.payload {
            if claim.beneficiary_id == account(2) {
                claim.xor_minor = 31;
            } else if claim.beneficiary_id == account(3) {
                claim.xor_minor = 49;
            }
        }
    }
    reject(overspent, "claim exceeds automatic entitlement");
    let mut double_funded = original.clone();
    for record in &mut double_funded[2] {
        if let FeeEvidencePayloadV1::RewardCustody(custody) = &mut record.payload {
            custody.state.reserved_xor = 200;
            custody.reward_pool_xor_minor = 200;
        }
    }
    reject(double_funded, "complete-window conservation");
    let mut gap = original.clone();
    for record in &mut gap[2] {
        match &mut record.payload {
            FeeEvidencePayloadV1::RewardExposure(page) => {
                page.page_index = 1;
                record.key = validation_fee_exposure_page_key(
                    &binding,
                    page.earning_period_start_ms,
                    &page.validator,
                    1,
                )
                .unwrap();
            }
            FeeEvidencePayloadV1::RewardEntitlement(entitlement) => {
                entitlement.page_index = 1;
                record.key =
                    validation_fee_entitlement_key(&binding, 0, &entitlement.validator, 1).unwrap();
            }
            _ => (),
        }
    }
    reject(gap, "replay or exposure page gap");
    let mut replay = original.clone();
    let mut repeated = original[2].clone();
    for record in &mut repeated {
        record.recorded_at_height = 20;
        match &mut record.payload {
            FeeEvidencePayloadV1::RewardEntitlement(entitlement) => {
                entitlement.recorded_at_height = 20;
            }
            FeeEvidencePayloadV1::RewardCustody(custody) => {
                custody.state.reserved_xor = 0;
                custody.state.next_claim = 3;
                custody.reward_pool_xor_minor = 0;
            }
            _ => (),
        }
    }
    replay.push(repeated);
    reject(replay, "immutable fee record is replayed or changed");
    let mut recovery = original.clone();
    for record in &mut recovery[3] {
        if let FeeEvidencePayloadV1::RewardBeneficiaryRevision(revision) = &mut record.payload
            && revision.revision == 1
        {
            revision.previous_account_id = Some(account(3));
        }
    }
    reject(recovery, "changes the original owner lineage");
}

#[test]
fn certified_fee_history_preserves_enactments_and_exact_compaction_source() {
    let prefix = prefix();
    let original = binding(&prefix.network_id());
    let mut amended = original.clone();
    amended.code_hash[0] ^= 1;
    let initial = registry(&original, 15);
    let mut revision = registry(&amended, 17).payout_policies.entries.remove(0);
    revision.revision = 2;
    let mut enacted = initial.clone();
    enacted.payout_policies.entries.push(revision);
    let compacted = enacted.compacted_suffix(18, NOW, 18).unwrap().unwrap();
    let certify = |registries: [iroha_data_model::validation_fee::ValidationFeePolicyRegistryV1;
                       4]| {
        let history = registries.into_iter().enumerate().map(|(index, registry)| {
            let height = 16 + index as u64;
            let selected = registry
                .payout_policies
                .effective_entry_at_height(height)
                .unwrap();
            let record = custody(&selected.payout_binding, height, Default::default());
            (NOW + index as u64, registry, vec![record])
        });
        let (window, anchor) = prove_history(prefix.clone(), history, |chain, header| {
            chain.block_with_submitted_work(header)
        });
        window.verify(&anchor)
    };
    certify([
        initial.clone(),
        enacted.clone(),
        enacted.clone(),
        compacted.clone(),
    ])
    .unwrap();
    let mut wrong_source = compacted.clone();
    wrong_source.history.as_mut().unwrap().registry_hash[0] ^= 1;
    let error = certify([
        initial.clone(),
        enacted.clone(),
        enacted.clone(),
        wrong_source,
    ])
    .unwrap_err();
    assert!(
        error.contains("compaction differs from its parent"),
        "{error}"
    );
    let mut simultaneous = compacted.clone();
    let mut next_binding = amended.clone();
    next_binding.code_hash[1] ^= 1;
    let mut next = registry(&next_binding, 19)
        .payout_policies
        .entries
        .remove(0);
    next.revision = 3;
    simultaneous.payout_policies.entries.push(next);
    let error = certify([
        initial.clone(),
        enacted.clone(),
        enacted.clone(),
        simultaneous,
    ])
    .unwrap_err();
    assert!(
        error.contains("compaction differs from its parent"),
        "{error}"
    );
    let replaced = registry(&amended, 15);
    let error = certify([
        initial.clone(),
        replaced.clone(),
        replaced.clone(),
        replaced,
    ])
    .unwrap_err();
    assert!(error.contains("rewrote an enacted revision"), "{error}");
    let error = certify([initial.clone(), initial, enacted, compacted]).unwrap_err();
    assert!(error.contains("first certified block"), "{error}");
}
