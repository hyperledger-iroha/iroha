//! Offline committee authentication across boundaries in the native finality journal.

use super::*;
use crate::sumeragi::native_journal::NativeJournalCursor;

fn attempt(status: &ValidatorCommitteeStatusV1) -> [u8; 32] {
    status
        .selected
        .as_ref()
        .unwrap()
        .transition
        .preparation
        .transition_id()
        .unwrap()
}

fn page(blocks: &[NativeFinalityArtifact]) -> Vec<u8> {
    norito::encode_canonical(&NativeFinalityJournal {
        blocks: blocks.to_vec(),
    })
    .unwrap()
}

/// Move the prefix through each inclusive height to an external page. Only the suffix
/// remains in the evidence, but the caller's wire limit covers the entire history.
fn split(journal: &mut NativeFinalityJournal, ends: &[usize]) -> (Vec<Vec<u8>>, usize) {
    let mut start = 0;
    let mut pages = Vec::new();
    for &end in ends {
        pages.push(page(&journal.blocks[start..end]));
        start = end;
    }
    journal.blocks = journal.blocks.split_off(start);
    let total = pages.iter().map(Vec::len).sum::<usize>()
        + norito::encode_canonical(journal).unwrap().len();
    (pages, total)
}

fn selection(
    evidence: &ValidatorCommitteeSelectionEvidenceV1,
    pages: &[Vec<u8>],
    max_bytes: usize,
    limits: NativeFinalityLimits,
    pool: &AllocationBudget,
) -> Result<(VerifiedValidatorCommitteeSelectionV1, NativeJournalCursor), NativeJournalError> {
    verify_paged_validator_committee_selection_evidence_v1(
        evidence,
        &chain_id(),
        evidence.status.network_id,
        2,
        attempt(&evidence.status),
        limits,
        pool,
        CommitteeHistoryPagesV1 {
            pages: pages.iter().cloned().map(Ok),
            max_bytes,
            max_blocks: limits.block_count,
        },
    )
}

#[test]
fn selection_and_authenticated_tip_are_independent_of_page_boundaries() {
    let full = selection_evidence_fixture();
    let pool = AllocationBudget::new(limits().allocated_bytes);
    let network = full.status.network_id;
    let limits = NativeFinalityLimits {
        block_count: 14,
        ..limits()
    };
    let expected = verify_validator_committee_selection_evidence_v1(
        &full,
        &chain_id(),
        network,
        2,
        attempt(&full.status),
        limits,
        &pool,
    )
    .unwrap();
    let latest = full.status.latest_finality.decode_block(limits).unwrap();
    let result =
        result_of_preimage(latest.commit_certificate().unwrap().result_preimage()).unwrap();

    // H1 requires its successor to bind the genesis result. H10 is the selecting boundary.
    for ends in [&[1][..], &[9], &[1, 9, 10, 13]] {
        let mut evidence = full.clone();
        let (pages, total) = split(&mut evidence.finality_journal, ends);
        let mut bounded = limits;
        if ends.last() == Some(&13) {
            // No single journal of this size can hold the entire history. Every
            // page and the evidence envelope must still fit its own wire limit.
            let envelope = norito::encode_canonical(&evidence).unwrap().len();
            bounded.journal_bytes = pages.iter().map(Vec::len).fold(envelope, usize::max);
            bounded.block_bytes = full
                .finality_journal
                .blocks
                .iter()
                .map(|block| block.block_wire.len())
                .max()
                .unwrap();
            assert!(bounded.journal_bytes < total);
        }
        let (selected, cursor) = selection(&evidence, &pages, total, bounded, &pool).unwrap();
        assert_eq!(selected.preparation(), expected.preparation());
        assert_eq!(
            selected.incumbent_authority(),
            expected.incumbent_authority()
        );
        assert_eq!(selected.incumbent_beacon(), expected.incumbent_beacon());
        assert_eq!(selected.observed_height(), expected.observed_height());
        assert!(cursor.allocation_budget().same_pool(&pool));
        assert_eq!(cursor.network_id(), network);
        assert_eq!(cursor.chain_id(), &chain_id());
        let tip = cursor.tip().unwrap();
        assert_eq!(tip.height(), 14);
        assert_eq!(tip.block_hash(), latest.hash());
        assert_eq!(tip.result(), result);
        assert!(
            cursor.journal_height(1).is_err(),
            "H14 exhausted the cumulative block count"
        );
        drop(cursor);
        assert_eq!(pool.reserved_bytes(), 0);
    }
}

#[test]
fn paged_count_limits_apply_to_both_selection_and_following_phases() {
    let mut evidence = selection_evidence_fixture();
    let pool = AllocationBudget::new(limits().allocated_bytes);
    let (pages, total) = split(&mut evidence.finality_journal, &[1, 2, 10]);
    // A caller may fund a longer total walk while keeping a much smaller
    // per-page count. Neither ceiling can substitute for the other.
    let capped = |block_count, max_blocks| {
        verify_paged_validator_committee_selection_evidence_v1(
            &evidence,
            &chain_id(),
            evidence.status.network_id,
            2,
            attempt(&evidence.status),
            NativeFinalityLimits {
                block_count,
                ..limits()
            },
            &pool,
            CommitteeHistoryPagesV1 {
                pages: pages.iter().cloned().map(Ok),
                max_bytes: total,
                max_blocks,
            },
        )
    };
    assert!(capped(7, 17).is_err()); // H3 through H10 require eight slots.
    assert!(capped(8, 13).is_err());
    let (_, clock) = capped(8, 17).unwrap();
    assert_eq!(clock.journal_height(3).unwrap(), 17);
    assert!(clock.journal_height(4).is_err());
    drop(clock);
}

#[test]
fn paged_decoder_rejects_one_byte_less_than_cumulative_work() {
    let mut evidence = selection_evidence_fixture();
    let pool = AllocationBudget::new(limits().allocated_bytes);
    let (pages, total) = split(&mut evidence.finality_journal, &[1, 2, 10]);
    // Replaying an identical selection with one byte less than the measured
    // cumulative decode work must fail even when every page fits individually.
    let (verified, usage) = norito::core::with_decode_limits_measured(
        norito::DecodeLimits::new(usize::MAX, usize::MAX, usize::MAX, usize::MAX, 128),
        || selection(&evidence, &pages, total, limits(), &pool),
    );
    drop(verified.unwrap());
    let exact = NativeFinalityLimits {
        allocated_bytes: usage.total_allocated_bytes(),
        ..limits()
    };
    drop(selection(&evidence, &pages, total, exact, &pool).unwrap());
    let short = NativeFinalityLimits {
        allocated_bytes: exact.allocated_bytes - 1,
        ..exact
    };
    assert!(selection(&evidence, &pages, total, short, &pool).is_err());
    assert_eq!(pool.reserved_bytes(), 0);
}

#[test]
fn selection_requires_canonical_contiguous_pages_and_aggregate_limits() {
    let mut evidence = selection_evidence_fixture();
    let pool = AllocationBudget::new(limits().allocated_bytes);
    let cap = limits().journal_bytes;
    // Even a valid self-contained proof must not silently fall back from the paged API.
    assert!(selection(&evidence, &[], cap, limits(), &pool).is_err());
    let (pages, total) = split(&mut evidence.finality_journal, &[1, 2, 10]);
    let reject = |source: &[Vec<u8>]| {
        assert!(selection(&evidence, source, cap, limits(), &pool).is_err());
        assert_eq!(pool.reserved_bytes(), 0);
    };
    reject(&pages[1..]); // Missing genesis.
    let mut gap = pages.clone();
    gap.remove(1);
    reject(&gap);
    let mut reversed = pages.clone();
    reversed.swap(1, 2);
    reject(&reversed);
    let mut repeated = pages.clone();
    repeated.insert(2, pages[1].clone());
    reject(&repeated);
    let mut trailing = pages.clone();
    trailing[1].push(0);
    reject(&trailing);
    let mut empty = pages.clone();
    empty.insert(1, page(&[]));
    reject(&empty);

    assert!(selection(&evidence, &pages, total - 1, limits(), &pool).is_err());
    let short = NativeFinalityLimits {
        block_count: 13,
        ..limits()
    };
    assert!(selection(&evidence, &pages, total, short, &pool).is_err());
    let mut no_suffix = evidence.clone();
    let mut all = pages.clone();
    all.push(page(&no_suffix.finality_journal.blocks));
    no_suffix.finality_journal.blocks.clear();
    assert!(selection(&no_suffix, &all, cap, limits(), &pool).is_err());
}

#[test]
fn interrupted_or_unfunded_history_releases_the_walk_before_retry() {
    let mut evidence = selection_evidence_fixture();
    let pool = AllocationBudget::new(limits().allocated_bytes);
    let (pages, total) = split(&mut evidence.finality_journal, &[1, 2, 10]);
    // An interrupted source retains its original typed failure and releases the prefix.
    let interrupted = [Ok(pages[0].clone()), Err(NativeJournalError::SourcePool)];
    assert!(matches!(
        verify_paged_validator_committee_selection_evidence_v1(
            &evidence,
            &chain_id(),
            evidence.status.network_id,
            2,
            attempt(&evidence.status),
            limits(),
            &pool,
            CommitteeHistoryPagesV1 {
                pages: interrupted.into_iter(),
                max_bytes: total,
                max_blocks: limits().block_count,
            },
        ),
        Err(NativeJournalError::SourcePool)
    ));
    assert_eq!(pool.reserved_bytes(), 0);

    let held = pool.try_reserve_bytes(pool.limit_bytes()).unwrap();
    assert!(matches!(
        selection(&evidence, &pages, total, limits(), &pool),
        Err(NativeJournalError::Block(
            iroha_data_model::block::SharedBlockAdmissionError::Admission(_)
        ))
    ));
    drop(held);
    let (_, cursor) = selection(&evidence, &pages, total, limits(), &pool).unwrap();
    assert_eq!(cursor.journal_height(1).unwrap(), 15);
    drop(cursor);
    assert_eq!(pool.reserved_bytes(), 0);
}

/// Substitute only the certificate, retaining the signed block hash and canonical wire form.
fn changed_certificate(artifact: &NativeFinalityArtifact) -> NativeFinalityArtifact {
    let block = artifact.decode_block(limits()).unwrap();
    let cert = block.commit_certificate().unwrap();
    let replacement = if block.header().height().get() == 1 {
        let scope = CertifiedResultScope::TairaGlobal;
        let (header, mut result) = CertifiedResultV1::decode(cert.result_preimage(), scope)
            .unwrap()
            .into_parts();
        result.execution.world_state_root = Hash::new(b"changed genesis result").into();
        let preimage = CertifiedResultV1::new(header, result, scope)
            .unwrap()
            .preimage()
            .unwrap();
        CommitCertificate::from_untrusted_parts(Vec::new(), Vec::new(), preimage, Vec::new())
    } else {
        let mut qc: iroha_sumeragi::message::Qc =
            norito::decode_canonical(cert.commit_qc()).unwrap();
        qc.agg_sig.0[5] ^= 1;
        CommitCertificate::from_untrusted_parts(
            cert.consensus_header().to_vec(),
            norito::encode_canonical(&qc).unwrap(),
            cert.result_preimage().to_vec(),
            cert.availability().to_vec(),
        )
    };
    let original_hash = block.hash();
    let changed = block.with_commit_certificate(Some(replacement));
    assert_eq!(changed.hash(), original_hash);
    NativeFinalityArtifact::from_block(&changed, limits()).unwrap()
}

#[test]
fn selection_checks_genesis_result_successor_quorum_and_exact_status_wires() {
    let mut evidence = selection_evidence_fixture();
    let pool = AllocationBudget::new(limits().allocated_bytes);
    let genesis = changed_certificate(&evidence.finality_journal.blocks[0]);
    let successor = changed_certificate(&evidence.finality_journal.blocks[1]);
    let (pages, _) = split(&mut evidence.finality_journal, &[1, 2, 10]);
    let cap = limits().journal_bytes;
    for (index, artifact) in [genesis, successor].into_iter().enumerate() {
        let mut substituted = pages.clone();
        substituted[index] = page(&[artifact]);
        assert!(selection(&evidence, &substituted, cap, limits(), &pool).is_err());
    }

    // Both named observations must match their actual authenticated wire, even if the
    // observing status and the selecting block arrive on opposite sides of a page cut.
    let mut altered = evidence.clone();
    let selected = altered.status.selected.as_mut().unwrap();
    selected.selecting_finality = changed_certificate(&selected.selecting_finality);
    assert!(selection(&altered, &pages, cap, limits(), &pool).is_err());
    evidence.status.latest_finality = changed_certificate(&evidence.status.latest_finality);
    assert!(selection(&evidence, &pages, cap, limits(), &pool).is_err());
    assert_eq!(pool.reserved_bytes(), 0);
}

#[test]
fn paged_custody_requires_incumbent_authorization_for_the_exact_session() {
    let mut evidence = evidence_fixture();
    let pool = AllocationBudget::new(limits().allocated_bytes);
    let network = evidence.status.network_id;
    let pinned = attempt(&evidence.status);
    let (pages, max_bytes) = split(&mut evidence.finality_journal, &[1, 10, 13]);
    let verify = |source: &ValidatorCommitteeProvisioningEvidenceV1| {
        verify_paged_validator_committee_provisioning_evidence_v1(
            source,
            &chain_id(),
            network,
            2,
            pinned,
            limits(),
            &pool,
            CommitteeHistoryPagesV1 {
                pages: pages.iter().cloned().map(Ok),
                max_bytes,
                max_blocks: limits().block_count,
            },
        )
    };
    let accepted = verify(&evidence).unwrap();
    assert_eq!(accepted.observed_height(), 14);
    assert_eq!(
        accepted.transition(),
        &evidence.status.selected.as_ref().unwrap().transition
    );
    assert_eq!(
        accepted.session().record(),
        evidence.status.pending_beacon_session.as_ref().unwrap()
    );
    assert!(pool.reserved_bytes() > 0);
    drop(accepted);
    assert_eq!(pool.reserved_bytes(), 0);

    evidence.beacon_finalization.signatures.pop().unwrap();
    assert!(verify(&evidence).is_err());
    assert_eq!(pool.reserved_bytes(), 0);
}
