//! Committee evidence of the original Taira network after its format change.
//!
//! The archive is the public originals 1 to 3. The journal starts at 4. The epoch boundary at 10
//! selects a seven-seat committee, and 14 is the observed tip.

use super::*;
use crate::{
    kura::taira_fixture::ArchiveFixture,
    sumeragi::{
        certified_chain::{
            TairaJournalPrefixV1,
            taira_suffix_fixture::{PARENT_WORLD, SuffixAuthor},
        },
        native_journal::NativeJournalCursor,
    },
};
use iroha_data_model::sumeragi_finality::{
    pq::TAIRA_CHAIN_ID_V1, taira_history::TairaEncodingBoundaryV1,
};

const A: u64 = 3;

struct Adopted {
    evidence: ValidatorCommitteeProvisioningEvidenceV1,
    archive: ArchiveFixture,
    pins: TairaEncodingBoundaryV1,
    /// Hash and result of A+2, as the four validators sign them.
    second: (HashOf<IrohaHeader>, [u8; 32]),
    /// Frames 15 and 16, the journal of a later phase.
    later: Vec<NativeFinalityArtifact>,
}

fn taira() -> ChainId {
    TAIRA_CHAIN_ID_V1.into()
}

fn published() -> [[u8; 32]; 2] {
    [Hash::new(PARENT_WORLD).into(); 2]
}

fn adopted() -> Adopted {
    let archive = ArchiveFixture::new();
    let keys = (1..=4)
        .map(|index| KeyPair::from_seed(vec![index; 32], Algorithm::BlsNormal))
        .collect::<Vec<_>>();
    let mut author = SuffixAuthor::after(archive.anchor(), keys, 10);
    let beacon = AllocationBudget::new(64 * 1024 * 1024);
    let mut pulse_at_9 = None;
    let mut transition = None;
    let mut artifacts = Vec::new();
    let mut first = None;
    let mut second = None;
    // The committee of A is registered before the author leaves its first epoch.
    for height in A + 1..=16 {
        let proposal = author.propose();
        let (_, parent, core, result) = author.parent();
        let pulse = (height == 9).then(|| {
            pulse_fixture(
                author.network(),
                author.keys(),
                height,
                (proposal.hash(), parent),
                GlobalThresholdBeaconPulseContextV1 {
                    instance: author.instance().0,
                    epoch: author.epoch().authorization.epoch,
                    epoch_context_id: author.epoch().context_id().unwrap(),
                    parent_consensus_hash: core.0,
                    parent_result: result.0,
                },
                &beacon,
            )
        });
        pulse_at_9 = pulse.clone().or(pulse_at_9);
        let boundary = (height == 10).then(|| {
            let pulse = pulse_at_9.as_ref().unwrap();
            let (fixture, boundary) = boundary_fixture(author.epoch(), height, parent, pulse);
            transition = Some(fixture);
            boundary
        });
        let signed = author.commit(proposal, pulse, boundary);
        artifacts.push(NativeFinalityArtifact::from_block(&signed.block, limits()).unwrap());
        if height == A + 2 {
            second = Some((signed.block.hash(), signed.result.0));
        }
        if height == A + 1 {
            author.authorize(A, &signed);
            first = Some(signed);
        }
    }
    let first = first.unwrap();
    let pins = archive.pins(first.block.hash(), first.result.0);
    let later = artifacts.split_off(11);
    let evidence = sealed_evidence(author.keys(), &transition.unwrap(), [6, 10], artifacts);
    Adopted {
        evidence,
        archive,
        pins,
        second: second.unwrap(),
        later,
    }
}

impl Adopted {
    fn prefix(&self) -> TairaJournalPrefixV1 {
        TairaJournalPrefixV1::new(
            self.archive.origin(),
            &self.pins,
            self.archive.anchor().clone(),
            None,
            published(),
            self.second,
        )
        .unwrap()
    }

    fn selection(&self) -> ValidatorCommitteeSelectionEvidenceV1 {
        let mut status = self.evidence.status.clone();
        let selected = status.selected.as_mut().unwrap();
        selected.transition.credentials = None;
        selected.transition.readiness.clear();
        status.pending_beacon_session = None;
        ValidatorCommitteeSelectionEvidenceV1 {
            status,
            finality_journal: self.evidence.finality_journal.clone(),
        }
    }

    fn attempt(&self) -> [u8; 32] {
        let selected = self.evidence.status.selected.as_ref().unwrap();
        selected.transition.preparation.transition_id().unwrap()
    }
}

type Pages = std::vec::IntoIter<Result<Vec<u8>, NativeJournalError>>;

fn paged(pages: &[Vec<u8>], max_blocks: usize) -> CommitteeHistoryPagesV1<Pages> {
    CommitteeHistoryPagesV1 {
        pages: pages
            .iter()
            .cloned()
            .map(Ok)
            .collect::<Vec<_>>()
            .into_iter(),
        max_bytes: limits().journal_bytes,
        max_blocks,
    }
}

fn select(
    adopted: &Adopted,
    evidence: &ValidatorCommitteeSelectionEvidenceV1,
    archive: &TairaJournalPrefixV1,
    history: Option<CommitteeHistoryPagesV1<Pages>>,
    pool: &AllocationBudget,
) -> Result<(VerifiedValidatorCommitteeSelectionV1, NativeJournalCursor), NativeJournalError> {
    verify_adopted_validator_committee_selection_evidence_v1(
        evidence,
        &taira(),
        adopted.pins.network,
        2,
        adopted.attempt(),
        limits(),
        pool,
        archive,
        history,
    )
}

fn page(blocks: &[NativeFinalityArtifact]) -> Vec<u8> {
    norito::encode_canonical(&NativeFinalityJournal {
        blocks: blocks.to_vec(),
    })
    .unwrap()
}

#[test]
#[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
fn genesis_rooted_verifiers_refuse_a_journal_that_continues_the_archive() {
    // This is every committee evidence command before this change.
    let adopted = adopted();
    let evidence = adopted.selection();
    let pool = AllocationBudget::new(limits().allocated_bytes);
    let error = verify_validator_committee_selection_evidence_v1(
        &evidence,
        &taira(),
        adopted.pins.network,
        2,
        adopted.attempt(),
        limits(),
        &pool,
    )
    .map(drop)
    .unwrap_err();
    eprintln!("genesis-rooted selection verifier: {error}");
    let mut journal = evidence.finality_journal.clone();
    // The archived originals are not current frames either.
    journal.blocks.insert(
        0,
        NativeFinalityArtifact {
            block_wire: adopted.archive.proof(1).block_wire.clone(),
        },
    );
    let mut with_genesis = evidence;
    with_genesis.finality_journal = journal;
    let error = verify_validator_committee_selection_evidence_v1(
        &with_genesis,
        &taira(),
        adopted.pins.network,
        2,
        adopted.attempt(),
        limits(),
        &pool,
    )
    .map(drop)
    .unwrap_err();
    eprintln!("with the archived genesis prepended: {error}");
}

#[test]
#[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
fn a_selection_continues_the_archive_with_or_without_pages() {
    let adopted = adopted();
    let archive = adopted.prefix();
    let full = adopted.selection();
    let pool = AllocationBudget::new(limits().allocated_bytes);
    for ends in [&[][..], &[1], &[2, 7], &[1, 2, 6, 10]] {
        let mut evidence = full.clone();
        let mut pages = Vec::new();
        let mut start = 0;
        for &end in ends {
            pages.push(page(&full.finality_journal.blocks[start..end]));
            start = end;
        }
        evidence.finality_journal.blocks = full.finality_journal.blocks[start..].to_vec();
        let history = (!pages.is_empty()).then(|| paged(&pages, limits().block_count));
        let (selected, clock) = select(&adopted, &evidence, &archive, history, &pool).unwrap();
        let expected = &full.status.selected.as_ref().unwrap().transition;
        assert_eq!(selected.preparation(), &expected.preparation);
        assert_eq!(selected.observed_height(), 14);
        assert_eq!(clock.tip().unwrap().height(), 14);
        assert_eq!(clock.network_id(), adopted.pins.network);
        // The clock also verifies the phase journals that follow this observation.
        let mut clock = clock;
        clock
            .advance(
                (&NativeFinalityJournal {
                    blocks: adopted.later.clone(),
                })
                    .into(),
            )
            .unwrap();
        assert_eq!(clock.tip().unwrap().height(), 16);
        drop(clock);
        drop(selected);
        assert_eq!(pool.reserved_bytes(), 0);
    }
}

#[test]
#[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
fn provisioning_continues_the_archive() {
    let adopted = adopted();
    let archive = adopted.prefix();
    let pool = AllocationBudget::new(limits().allocated_bytes);
    let accepted = verify_adopted_validator_committee_provisioning_evidence_v1::<Pages>(
        &adopted.evidence,
        &taira(),
        adopted.pins.network,
        2,
        adopted.attempt(),
        limits(),
        &pool,
        &archive,
        None,
    )
    .unwrap();
    assert_eq!(accepted.observed_height(), 14);
    assert_eq!(
        accepted.session().record(),
        adopted
            .evidence
            .status
            .pending_beacon_session
            .as_ref()
            .unwrap()
    );
}

#[test]
#[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
fn an_adopted_journal_must_start_at_a_plus_1_of_the_commissioned_network() {
    let adopted = adopted();
    let archive = adopted.prefix();
    let full = adopted.selection();
    let pool = AllocationBudget::new(limits().allocated_bytes);
    let refused = |evidence: &ValidatorCommitteeSelectionEvidenceV1,
                   archive: &TairaJournalPrefixV1,
                   history| {
        let error = select(&adopted, evidence, archive, history, &pool)
            .map(drop)
            .unwrap_err();
        assert_eq!(pool.reserved_bytes(), 0);
        error.to_string()
    };
    // A+2 first, an empty suffix and a repeated A+1.
    let mut late = full.clone();
    late.finality_journal.blocks.remove(0);
    eprintln!("late start: {}", refused(&late, &archive, None));
    let mut empty = full.clone();
    empty.finality_journal.blocks.clear();
    refused(&empty, &archive, None);
    let first = page(&full.finality_journal.blocks[..1]);
    refused(&full, &archive, Some(paged(&[first], limits().block_count)));
    // The count starts at A+1: eleven blocks do not fit in ten.
    refused(&full, &archive, Some(paged(&[], 10)));
    select(&adopted, &full, &archive, Some(paged(&[], 11)), &pool).unwrap();
    // Pins of another first block or result.
    for change in [
        |pins: &mut TairaEncodingBoundaryV1| pins.current_result[0] ^= 1,
        |pins: &mut TairaEncodingBoundaryV1| {
            pins.current_block = HashOf::from_untyped_unchecked(Hash::new(b"other first block"));
        },
    ] {
        let mut pins = adopted.pins;
        change(&mut pins);
        let other = TairaJournalPrefixV1::new(
            adopted.archive.origin(),
            &pins,
            adopted.archive.anchor().clone(),
            None,
            published(),
            adopted.second,
        )
        .unwrap();
        refused(&full, &other, None);
    }
    // A World that the migration did not publish, at A+1 and at A+2.
    for index in 0..2 {
        let mut roots = published();
        roots[index][0] ^= 1;
        let other = TairaJournalPrefixV1::new(
            adopted.archive.origin(),
            &adopted.pins,
            adopted.archive.anchor().clone(),
            None,
            roots,
            adopted.second,
        )
        .unwrap();
        assert!(refused(&full, &other, None).contains("published World"));
    }
}

/// The journal is complete and certified, and both published roots are right. Only the signed
/// hash and result of A+2 tell it from the journal of another run over the same A+1.
#[test]
#[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
fn an_adopted_journal_must_hold_the_a_plus_2_that_the_four_signed() {
    let adopted = adopted();
    let full = adopted.selection();
    let pool = AllocationBudget::new(limits().allocated_bytes);
    select(&adopted, &full, &adopted.prefix(), None, &pool).unwrap();
    let (hash, result) = adopted.second;
    let mut other_result = result;
    other_result[0] ^= 1;
    let other_hash = HashOf::from_untyped_unchecked(Hash::new(b"A+2 of another run"));
    for second in [(other_hash, result), (hash, other_result)] {
        let other = TairaJournalPrefixV1::new(
            adopted.archive.origin(),
            &adopted.pins,
            adopted.archive.anchor().clone(),
            None,
            published(),
            second,
        )
        .unwrap();
        let error = select(&adopted, &full, &other, None, &pool)
            .map(drop)
            .unwrap_err()
            .to_string();
        assert_eq!(pool.reserved_bytes(), 0);
        assert!(error.contains("signed migration facts"), "{error}");
    }
}

#[test]
#[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
fn an_archive_seals_only_its_own_pinned_decision() {
    let adopted = adopted();
    let sealed = |pins: &TairaEncodingBoundaryV1| {
        TairaJournalPrefixV1::new(
            adopted.archive.origin(),
            pins,
            adopted.archive.anchor().clone(),
            None,
            published(),
            adopted.second,
        )
    };
    assert_eq!(sealed(&adopted.pins).unwrap().last_archived(), A);
    for change in [
        |pins: &mut TairaEncodingBoundaryV1| pins.last_archived += 1,
        |pins: &mut TairaEncodingBoundaryV1| pins.archived_result[0] ^= 1,
        |pins: &mut TairaEncodingBoundaryV1| pins.archived_block = pins.foundation_block,
    ] {
        let mut pins = adopted.pins;
        change(&mut pins);
        assert!(sealed(&pins).is_err());
    }
}

#[test]
#[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
fn an_adopted_verifier_refuses_another_chain_or_network() {
    let adopted = adopted();
    let archive = adopted.prefix();
    let evidence = adopted.selection();
    let pool = AllocationBudget::new(limits().allocated_bytes);
    let other = NetworkId::from_genesis_hash(adopted.pins.foundation_block);
    for (chain, network) in [
        (ChainId::from("other"), adopted.pins.network),
        (taira(), other),
    ] {
        assert!(
            verify_adopted_validator_committee_selection_evidence_v1::<Pages>(
                &evidence,
                &chain,
                network,
                2,
                adopted.attempt(),
                limits(),
                &pool,
                &archive,
                None,
            )
            .is_err()
        );
    }
}
