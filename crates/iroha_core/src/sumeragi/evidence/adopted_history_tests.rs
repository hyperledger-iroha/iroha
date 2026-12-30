//! Double-signing reports on the adopted Taira store, where blocks up to A are archived.
//!
//! Working choice of owner decision 3: "double signing at or below the last old block can no
//! longer be punished on chain". Two votes at A+1 or A+2, and two proposals of one leader up to
//! A+1+W with the demotion window W, also need an archived block. Every later report holds.

use super::*;
use crate::{
    block::BlockValidationError,
    state::{
        native_execution_tip::taira_fixture::AdoptedTairaStore, parameter_cell_block_for_testing,
        set_parameter_cell_for_testing,
    },
    sumeragi::{
        certified_chain::taira_suffix_fixture::SuffixAuthor,
        crypto::{BlsCrypto, KeyPairSigner},
        evidence_history::{NativeEvidenceError, subject, verify_from_state},
        lanes::routing::test_support,
        schedule::core_epoch,
        test_chain::fixture_keys,
    },
};
use iroha_data_model::{
    block::consensus::SumeragiRootScope,
    parameter::{
        Parameter,
        system::{SumeragiNposParameters, SumeragiParameter},
    },
};
use iroha_sumeragi::{
    crypto::Signer as _,
    message::{BlockHeader, Proposal, Vote, VoteKind},
    types::{ControlWitness, Hash32, SIGNATURE_LEN, Signature},
};
use std::num::{NonZeroU64, NonZeroUsize};

/// Last archived height of the fixture. Its current blocks are 4 to 6.
const A: u64 = 3;
/// Height of the block that would carry a report.
const CARRIER: u64 = A + 4;
/// Committee seat that signs twice.
const SEAT: u32 = 2;
/// Demotion window of the network.
const WINDOW: u64 = 128;

/// The adopted store with the root scope, the evidence horizon and one demotion window.
fn store(window: u64) -> AdoptedTairaStore {
    let store = AdoptedTairaStore::new(3, 3);
    let world = &store.state().world;
    let mut parameters = parameter_cell_block_for_testing(world).unwrap();
    for parameter in [
        test_support::metadata(SumeragiRootScope::Global),
        Parameter::Custom(SumeragiNposParameters::default().into_custom_parameter()),
        Parameter::Sumeragi(SumeragiParameter::DemotionWindow(
            NonZeroU64::new(window).unwrap(),
        )),
    ] {
        set_parameter_cell_for_testing(
            &mut parameters,
            parameter,
            world.sccp_committee_generations.allocation_budget(),
        )
        .unwrap();
    }
    parameters.commit();
    store
}

/// Two votes that [`SEAT`] really signed for different blocks at `height`.
fn double_vote(store: &AdoptedTairaStore, height: u64) -> NativeEvidence {
    let author = SuffixAuthor::after(store.archive.anchor(), fixture_keys(), 1_000);
    let signer = KeyPairSigner::new(&author.keys()[SEAT as usize]).unwrap();
    let vote = |byte| {
        let mut vote = Vote {
            kind: VoteKind::Prepare,
            instance: author.instance(),
            epoch: core_epoch(author.epoch()).unwrap().id,
            height,
            view: 0,
            block_hash: Hash32([byte; 32]),
            result: Hash32([0x72; 32]),
            signer: SEAT,
            sig: Signature([0; SIGNATURE_LEN]),
        };
        vote.sig = signer.sign(&vote.preimage()).unwrap();
        vote
    };
    NativeEvidence::VoteEquivocation(vote(0x71), vote(0x73))
}

/// Two proposals that `seat` really signed for view 0 at `height`. They accuse its leader.
fn double_proposal(store: &AdoptedTairaStore, height: u64, seat: u32) -> NativeEvidence {
    let author = SuffixAuthor::after(store.archive.anchor(), fixture_keys(), 1_000);
    let signer = KeyPairSigner::new(&author.keys()[seat as usize]).unwrap();
    let crypto = BlsCrypto::new();
    let proposal = |payload| {
        let mut proposal = Proposal {
            instance: author.instance(),
            height,
            view: 0,
            header: BlockHeader {
                instance: author.instance(),
                epoch: core_epoch(author.epoch()).unwrap().id,
                height,
                origin_view: 0,
                parent_hash: Hash32([0x61; 32]),
                parent_result: Hash32([0x62; 32]),
                payload_hash: Hash32([payload; 32]),
                availability_digest: Hash32([payload; 32]),
                payload_len: 1,
                proposer: seat,
                skipped_leaders: Vec::new(),
                control_witness: ControlWitness::empty(),
            },
            exclusion: None,
            justify: None,
            parent_qc: None,
            sig: Signature([0; SIGNATURE_LEN]),
        };
        proposal.sig = signer.sign(&proposal.signing_preimage(&crypto)).unwrap();
        Box::new(proposal)
    };
    NativeEvidence::ProposalEquivocation(proposal(0x71), proposal(0x73))
}

fn offenders(admitted: &ChargedBuffer<AdmittedEvidence>) -> Vec<u32> {
    admitted.as_slice()[0]
        .attribution()
        .offenders
        .iter()
        .map(|offender| offender.signer)
        .collect()
}

fn admit(
    store: &AdoptedTairaStore,
    native: &NativeEvidence,
) -> Result<ChargedBuffer<AdmittedEvidence>, EvidenceAdmissionError> {
    let state = store.state();
    admission::prepare_admissions(
        state,
        state.state_view_generation(),
        CARRIER,
        &[Evidence::from_native(native).unwrap()],
    )
}

#[test]
#[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
fn a_report_that_needs_an_archived_block_is_invalid_for_good() {
    // The network's own window. Every vote is judged by the two blocks before it, and a report
    // against the leader needs the headers of the whole window.
    let store = store(WINDOW);
    let state = store.state();
    let reports = [2, A, A + 1, A + 2]
        .map(|height| double_vote(&store, height))
        .into_iter()
        .chain((0..4).map(|seat| double_proposal(&store, A + 3, seat)));
    for native in reports {
        let (_, height, _) = subject(&native);
        // The answer of the first request is final: a second request gets the same one.
        for _ in 0..2 {
            let Err(error) = admit(&store, &native) else {
                panic!("height {height}: a report over archived blocks must be refused");
            };
            assert!(
                matches!(&error, EvidenceAdmissionError::Invalid(text) if text.contains("report needs a block from before the cut")),
                "height {height}: {error:?}"
            );
            assert!(!admission::retryable(&error));
            // Replicas reject the proposal that carries it.
            assert!(matches!(
                classify(error),
                BlockValidationError::NposEffectsInvalid(_)
            ));
        }
        // A node that sees the two votes itself does not keep the report for a later proposal.
        assert!(matches!(
            observe(state, &native),
            Err(EvidenceAdmissionError::Invalid(_))
        ));
        let pending =
            pending_evidence_admissions(state, CARRIER, state.state_view_generation()).unwrap();
        assert!(pending.as_slice().is_empty());
    }
}

#[test]
#[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
fn a_double_vote_is_punished_from_the_third_current_block_on() {
    // The window of the network reaches back to block 2, but a double vote does not need it.
    let store = store(WINDOW);
    let native = double_vote(&store, A + 3);
    let mut read = 0;
    let verified = verify_from_state(&store.state().view(), &native, |_, _| {
        read += 1;
        Ok(())
    })
    .unwrap();
    assert_eq!(verified.height(), A + 3);
    assert!(read > 0);
    drop(verified);
    let admitted = admit(&store, &native).unwrap();
    assert_eq!(admitted.as_slice()[0].attribution().height, A + 3);
    assert_eq!(offenders(&admitted), [SEAT]);
}

#[test]
#[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
fn an_archived_report_is_refused_before_any_read_and_never_blames_the_nodes_storage() {
    let store = store(WINDOW);
    let view = store.state().view();
    for native in [
        double_vote(&store, A + 2),
        double_proposal(&store, A + 3, SEAT),
    ] {
        let mut read = 0;
        let error = verify_from_state(&view, &native, |_, _| {
            read += 1;
            Ok(())
        })
        .map(drop)
        .unwrap_err();
        assert!(
            matches!(&error, NativeEvidenceError::Context(_)),
            "{error:?}"
        );
        assert_eq!(read, 0);
        assert!(matches!(
            classify(error.into()),
            BlockValidationError::NposEffectsInvalid(_)
        ));
    }
    // The bare walk over the same blocks gives the other class: damaged local storage, on every
    // honest node. The report must never reach it.
    let position = |height: u64| NonZeroUsize::new(usize::try_from(height).unwrap()).unwrap();
    let error = view
        .canonical_history()
        .visit_executed_backwards(position(A), position(A + 1), |_, _| Ok(()), |_| Ok(()))
        .unwrap_err();
    assert!(matches!(
        classify(EvidenceAdmissionError::History(error)),
        BlockValidationError::LocalStorageRecoveryRequired { .. }
    ));
}

#[test]
#[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
fn a_report_against_the_leader_is_punished_once_its_whole_window_is_current() {
    // With a window of 1 an offence at A+3 needs blocks A+1 and A+2 only.
    let store = store(1);
    let accepted = (0..4)
        .filter_map(|seat| admit(&store, &double_proposal(&store, A + 3, seat)).ok())
        .map(|admitted| offenders(&admitted))
        .collect::<Vec<_>>();
    // Four seats signed, and only the report about the real leader of the view holds.
    assert_eq!(accepted.len(), 1, "{accepted:?}");
    assert_eq!(accepted[0].len(), 1);

    let admitted = admit(&store, &double_vote(&store, A + 3)).unwrap();
    assert_eq!(offenders(&admitted), [SEAT]);
}
