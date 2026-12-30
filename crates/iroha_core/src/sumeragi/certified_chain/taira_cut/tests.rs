//! Root, parent context and parent certificate of A+1 on a private copy that ends at A.
//!
//! The archive holds the public originals of the network. Only the committee of A+1 is a test
//! committee, because no test has the keys of the real one. These tests compile only with the
//! feature `taira-cut`. The refusals of an ordinary node start are tested without it, in
//! `sumeragi/node/taira_cut_refusal_tests.rs`.

use super::*;
use crate::{
    state::{
        WorldReadOnly as _,
        native_execution_tip::{
            NativeExecutionTipRecord,
            taira_cut_fixture::{Cut, CutStore, header_only},
        },
    },
    sumeragi::certified_chain::{
        AdoptedTairaStore, ParentServiceError, ParentServicePreparation,
        SuccessorContextPreparation, admit_parent_service_fixture, authenticated_root,
    },
};
use iroha_data_model::{
    block::SignedBlock,
    consensus::{
        GlobalThresholdBeaconPulseContextV1, NposConsensusEffects, NposParentServiceCommitQc,
        PARENT_SERVICE_COMMIT_QC_MAX_BYTES,
    },
};
use iroha_sumeragi::message::Qc;

mod archive;

const A: u64 = 3;

fn refusal<T>(read: Result<T, ExecutionAttemptError<ChainReadError>>) -> ChainReadError {
    match read {
        Err(ExecutionAttemptError::Rejected(error)) => error,
        Err(ExecutionAttemptError::Deferred(error)) => panic!("deferred, not refused: {error:?}"),
        Ok(_) => panic!("the read must fail closed"),
    }
}

/// A proposal of A+1 that carries `certificate` as the certificate of its parent.
fn proposal(store: &CutStore, certificate: Option<Vec<u8>>) -> SignedBlock {
    let mut block = store.author.propose().into_resultless_proposal().unwrap();
    assert_eq!(block.header().height().get(), A + 1);
    block.set_npos_consensus_effects(certificate.map(|bytes| NposConsensusEffects {
        parent_service_commit_qc: Some(NposParentServiceCommitQc::from_untrusted(bytes)),
        ..NposConsensusEffects::default()
    }));
    admit_parent_service_fixture(&mut block, &store.state().ivm_execution_budget()).unwrap();
    block
}

fn certificate_of_a(store: &CutStore) -> Vec<u8> {
    let certificate = store.archive.anchor().archive_certificate();
    certificate.commit_qc().to_vec()
}

/// For a rehearsal one test committee stands in A, in the State around it and in the decision
/// before it. The ordinary fixture keeps the real committee of A.
#[test]
#[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
fn a_rehearsal_store_names_one_committee_and_one_epoch_around_a() {
    let store = CutStore::with(Cut::rehearsal());
    let archived = store.archive.anchor();
    let view = store.state().view();
    let window = view.world().consensus_schedule();
    let epoch = &window.ready(A).unwrap().epoch;
    for height in A..=A + 2 {
        assert_eq!(&window.ready(height).unwrap().epoch, epoch, "slot {height}");
    }
    assert_eq!(&archived.commitment().schedule.current, epoch);
    let predecessor = store.kura().taira_cut_predecessor().unwrap();
    assert_eq!(window.get(A), Some(&predecessor.commitment().schedule.next));
    let seats = store
        .author
        .keys()
        .iter()
        .map(iroha_crypto::KeyPair::public_key)
        .collect::<Vec<_>>();
    let committee = epoch.committee.iter();
    assert_eq!(
        committee
            .map(|member| member.validator.public_key())
            .collect::<Vec<_>>(),
        seats
    );

    let ordinary = CutStore::new();
    let genuine = ordinary.archive.anchor();
    assert_ne!(genuine.committee(), archived.committee());
    assert_eq!(genuine.block_hash(), archived.block_hash());
}

/// The proposer's side. It fails without the change: the ordinary preparation refuses the
/// parent A with "invalid archived parent-service boundary".
#[test]
#[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
fn a_proposer_takes_the_parent_and_its_certificate_from_the_audited_archive() {
    let store = CutStore::new();
    let view = store.state().view();
    let mut prepared = ParentServicePreparation::default();
    prepared.prepare(&view, A).unwrap();
    let parent = ParentServicePreparation::archived_parent_carrier(&view)
        .unwrap()
        .unwrap();
    assert_eq!(parent.hash(), store.archive.anchor().block_hash());
    assert_eq!(parent.header(), store.archive.anchor().header());
    // Nothing is lent before the complete relation was verified and the copy prepared.
    assert!(prepared.proposal_original(&view, &parent).is_err());
    prepared
        .prepare_producer_copy(&view, &parent, None)
        .unwrap();
    let original = prepared.proposal_original(&view, &parent).unwrap();
    assert_eq!(original[..], certificate_of_a(&store)[..]);
    // The same stages serve a retry.
    prepared.prepare(&view, A).unwrap();
    assert_eq!(
        prepared.proposal_original(&view, &parent).unwrap()[..],
        original[..]
    );
}

/// The voter's side: the certificate in the proposal is verified under the committee that A-1
/// certified for A.
#[test]
#[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
fn a_voter_verifies_the_certificate_of_a_in_the_proposal_of_a_plus_1() {
    let store = CutStore::new();
    let view = store.state().view();
    let block = proposal(&store, Some(certificate_of_a(&store)));
    let mut prepared = ParentServicePreparation::default();
    prepared.prepare(&view, A).unwrap();
    prepared.prepare_proposal_qc(&view, &block, None).unwrap();
    let service = prepared.authenticate(&view, &block).unwrap().unwrap();
    service.require_proposal(&block).unwrap();
    assert_eq!(service.height(), A);
    assert_eq!(
        u128::from(service.timestamp_ms()),
        store.archive.anchor().header().creation_time().as_millis()
    );
    let committee = &store.archive.proof(A).committee;
    let quorum = committee.len() - (committee.len() - 1) / 3;
    assert_eq!(service.signer_keys().count(), quorum);
    for key in service.signer_keys() {
        assert!(committee.iter().any(|member| &member.public_key == key));
    }
}

#[test]
#[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
fn a_voter_refuses_every_other_certificate_of_the_parent() {
    let store = CutStore::new();
    let view = store.state().view();
    let genuine: Qc = norito::decode_canonical(&certificate_of_a(&store)).unwrap();
    let mut offered = Vec::new();
    for mutate in 0..7 {
        let mut changed = genuine.clone();
        match mutate {
            0 => changed.instance = Hash32([0x17; 32]),
            1 => changed.height -= 1,
            2 => changed.block_hash = Hash32([0x27; 32]),
            3 => changed.result.0[0] ^= 1,
            4 => changed.epoch.epoch += 1,
            5 => changed.agg_sig.0[5] ^= 1,
            6 => changed.view += 1,
            _ => unreachable!(),
        }
        offered.push(Some(norito::encode_canonical(&changed).unwrap()));
    }
    // The genuine certificate of A-1, none at all, an empty one and one over the bound.
    let predecessor = store.kura().taira_cut_predecessor().unwrap();
    offered.push(Some(predecessor.archive_certificate().commit_qc().to_vec()));
    offered.push(None);
    offered.push(Some(Vec::new()));
    offered.push(Some(vec![0; PARENT_SERVICE_COMMIT_QC_MAX_BYTES + 1]));
    for (case, certificate) in offered.into_iter().enumerate() {
        let block = proposal(&store, certificate);
        let mut prepared = ParentServicePreparation::default();
        prepared.prepare(&view, A).unwrap();
        assert!(
            matches!(
                prepared.prepare_proposal_qc(&view, &block, None),
                Err(ParentServiceError::Invalid(_))
            ),
            "case {case} must be refused as an invalid proposal"
        );
        assert!(prepared.authenticate(&view, &block).is_err(), "case {case}");
    }
}

#[test]
#[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
fn the_archived_parent_serves_only_a_itself() {
    let store = CutStore::new();
    let view = store.state().view();
    for height in [1, A - 1, A + 1] {
        assert!(
            ParentServicePreparation::default()
                .prepare(&view, height)
                .is_err()
        );
    }
    // Another block at the height of A is no parent, also when it has the same predecessor.
    let archived = store.archive.anchor().header();
    let other = header_only(&IrohaHeader::new(
        archived.height(),
        archived.prev_block_hash(),
        archived.merkle_root(),
        u64::try_from(archived.creation_time().as_millis()).unwrap() + 1,
        0,
    ));
    let mut prepared = ParentServicePreparation::default();
    prepared.prepare(&view, A).unwrap();
    assert!(matches!(
        prepared.prepare_producer_copy(&view, &other, None),
        Err(ParentServiceError::Invalid(reason))
            if reason == "assembly parent differs from original executed parent"
    ));
    // A preparation belongs to the State that it was made for.
    let restarted = CutStore::new();
    let other_view = restarted.state().view();
    assert!(prepared.prepare(&other_view, A).is_err());
}

#[test]
#[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
fn the_context_of_a_plus_1_names_the_audited_decision_of_a() {
    let store = CutStore::new();
    let view = store.state().view();
    let archived = store.archive.anchor();
    let header = store.author.propose().header();
    let window = view.world().consensus_schedule();
    let epoch = &window.ready(A + 1).unwrap().epoch;
    let expected = GlobalThresholdBeaconPulseContextV1 {
        instance: archived.core_header().instance.0,
        epoch: epoch.authorization.epoch,
        epoch_context_id: epoch.context_id().unwrap(),
        parent_consensus_hash: archived.core_hash(),
        parent_result: archived.result(),
    };
    let both = |expected: &GlobalThresholdBeaconPulseContextV1| {
        let direct = schedule::authenticate_successor_context(&view, &header, expected);
        let retained =
            SuccessorContextPreparation::default().authenticate(&view, &header, expected);
        assert_eq!(direct.is_ok(), retained.is_ok(), "both readers agree");
        direct
    };
    both(&expected).unwrap();
    let changes: [fn(&mut GlobalThresholdBeaconPulseContextV1); 5] = [
        |context| context.instance[0] ^= 1,
        |context| context.epoch += 1,
        |context| context.epoch_context_id[0] ^= 1,
        |context| context.parent_consensus_hash[0] ^= 1,
        |context| context.parent_result[0] ^= 1,
    ];
    for change in changes {
        let mut changed = expected;
        change(&mut changed);
        assert!(both(&changed).is_err());
    }
    // A header that does not extend A.
    let foreign = IrohaHeader::new(
        header.height(),
        archived.header().prev_block_hash(),
        header.merkle_root(),
        u64::try_from(header.creation_time().as_millis()).unwrap(),
        0,
    );
    assert!(schedule::authenticate_successor_context(&view, &foreign, &expected).is_err());
}

#[test]
#[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
fn the_root_serves_a_to_a_plus_2_and_nothing_above() {
    for committed in 0..=2 {
        let store = CutStore::with(Cut {
            committed,
            ..Cut::exact()
        });
        let view = store.state().view();
        let chain = CertifiedChain::new(&view).unwrap();
        assert_eq!(chain.instance(), store.archive.origin().instance());
        assert_eq!(chain.genesis_hash(), store.archive.origin().header().hash());
        assert_eq!(chain.first_current_height(), A + 1);
        assert_eq!(
            authenticated_root(&view).unwrap(),
            (chain.instance(), SumeragiRootScope::Global)
        );
        assert_eq!(authenticated_instance(&view).unwrap(), chain.instance());
        let context = taira_context(&view).unwrap().unwrap();
        assert_eq!(context.instance, chain.instance());
        assert_eq!(context.root_scope, SumeragiRootScope::Global);
        assert_eq!(archived_tip(&view).unwrap().is_some(), committed == 0);
        for height in 1..=A {
            assert_eq!(
                refusal(chain.certified(height)),
                ChainReadError::Archived { height }
            );
        }
        for (index, block) in store.blocks.iter().enumerate() {
            let certified = chain.certified(A + 1 + index as u64).unwrap();
            assert_eq!(certified.block_hash(), block.block.hash());
            assert_eq!(certified.core_hash(), block.core_hash);
            assert_eq!(certified.result(), block.result);
        }
        assert!(chain.certified(A + 1 + committed as u64).is_err());
    }
    let above = CutStore::with(Cut {
        committed: 3,
        ..Cut::exact()
    });
    let view = above.state().view();
    assert_eq!(
        refusal(CertifiedChain::new(&view)),
        ChainReadError::ForeignGenesis
    );
    assert_eq!(
        refusal(authenticated_instance(&view)),
        ChainReadError::ForeignGenesis
    );
}

/// The audit of A+1 after its execution, as `replay_certified` runs it.
#[test]
#[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
fn the_first_current_block_is_certified_from_its_execution() {
    let store = CutStore::with(Cut {
        committed: 1,
        ..Cut::exact()
    });
    let view = store.state().view();
    let height = NonZeroUsize::new(usize::try_from(A + 1).unwrap()).unwrap();
    let first = CertifiedChain::new(&view)
        .unwrap()
        .certified_from_execution(height, |_, _| Ok(()))
        .unwrap()
        .into_committed();
    assert_eq!(first.block_hash(), store.blocks[0].block.hash());
    assert_eq!(first.result(), store.blocks[0].result);
}

#[test]
#[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
fn a_native_tip_that_differs_from_the_audited_decision_is_refused() {
    let changes: [fn(&mut NativeExecutionTipRecord); 4] = [
        |tip| tip.core_hash[0] ^= 1,
        |tip| tip.result[0] ^= 1,
        |tip| tip.creation_time_ms += 1,
        |tip| {
            tip.iroha_hash = HashOf::from_untyped_unchecked(Hash::new(b"another block"));
        },
    ];
    for tip in changes {
        let store = CutStore::with(Cut {
            tip,
            ..Cut::exact()
        });
        let view = store.state().view();
        assert!(matches!(
            archived_tip(&view),
            Err(ChainReadError::Discontinuous { height: A })
        ));
        assert!(CertifiedChain::new(&view).is_err());
        assert!(matches!(
            ParentServicePreparation::default().prepare(&view, A),
            Err(ParentServiceError::NativeSource(
                ChainReadError::Discontinuous { height: A }
            ))
        ));
        assert!(ParentServicePreparation::archived_parent_carrier(&view).is_err());
    }
}

#[test]
#[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
fn the_audited_header_of_a_gives_the_ledger_clock() {
    let store = CutStore::new();
    assert_eq!(
        store.state().view().latest_block_creation_time().unwrap(),
        Some(store.archive.anchor().header().creation_time())
    );
}

/// An adopted store has a commissioned boundary. The source at A never applies to it, also in a
/// program that was built with the feature.
#[test]
#[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
fn an_adopted_store_is_never_at_the_cut() {
    let store = AdoptedTairaStore::new(2, 1);
    let view = store.state().view();
    assert!(store.kura().taira_cut_decisions().is_none());
    assert!(store.kura().taira_cut_tip().is_none());
    assert!(store.kura().taira_cut_predecessor().is_none());
    assert!(archived_tip(&view).unwrap().is_none());
    assert!(
        ParentServicePreparation::archived_parent_carrier(&view)
            .unwrap()
            .is_none()
    );
    assert!(matches!(
        cut_root(&view),
        Err(ExecutionAttemptError::Rejected(
            ChainReadError::ForeignGenesis
        ))
    ));
}
