//! The start at A over a private copy: position, startup input and refusals.
//!
//! The State of the fixture executed nothing, and the committee that A certified for A+1 is the
//! real one. So these tests make no block after A. The offline rehearsal does that. The helpers
//! for `trial/tests.rs` and `chosen/tests.rs` use an ordinary certified test chain.

use super::*;
use crate::{
    kura::taira_fixture::ArchiveFixture,
    smartcontracts::isi::triggers::{
        TRIGGER_ENABLED_METADATA_KEY,
        specialized::{SpecializedAction, SpecializedTrigger},
    },
    state::{
        World,
        native_execution_tip::{
            NativeExecutionTipRecord,
            taira_cut_fixture::{Cut, CutStore, recertified, suffix},
        },
    },
    sumeragi::{
        certified_chain::AdoptedTairaStore,
        node::taira_cut_refusal_tests::node_start_refused,
        schedule::ScheduledSlot,
        test_chain::{CertifiedTestChain, Signers, TestChainConfig},
    },
};
use iroha_crypto::Algorithm;
use iroha_data_model::{
    IntoKeyValue, Level, Registrable,
    account::Account,
    block::CommitCertificate,
    events::{
        EventFilterBox, TriggeringEventType,
        pipeline::{BlockEventFilter, BlockStatus, PipelineEventFilterBox},
        time::{ExecutionTime, Schedule, TimeEventFilter},
    },
    isi::{InstructionBox, Log},
    ivm_c10::{
        ActionC10V1, EventFilterBoxC10V1, PipelineEventFilterBoxC10V1, StoredC10TriggerV1,
        TriggerC10V1,
    },
    parameter::{CustomParameter, Parameter, system::SumeragiParameters},
    sumeragi_finality::SumeragiFinalityProof,
    sumeragi_lanes::SumeragiLaneMember,
    transaction::SignedTransaction,
    trigger::{
        TriggerId,
        action::{EnsureTriggerAuthority, Repeats},
    },
    validation_fee::ValidationFeePolicyRegistryV1,
};
use iroha_model_base::{
    metadata::Metadata,
    topology::{DataSpaceId, LaneId},
};
use iroha_primitives::{json::Json, time::TimeSource};
use std::{collections::BTreeMap, path::Path};

const A: u64 = 3;

fn attempt(state: &Arc<State>, dir: &Path) -> Result<PreparedTairaCut, NodeError> {
    prepare_at_taira_cut(TairaCutInputs {
        state: Arc::clone(state),
        events: tokio::sync::broadcast::channel(16).0,
        lanes: dir.join("lanes"),
    })
}

pub(super) fn input_refused<T>(result: Result<T, NodeError>, expected: &str) {
    match result {
        Ok(_) => panic!("must be refused: {expected}"),
        Err(NodeError::Input(reason)) => {
            assert!(reason.contains(expected), "{reason:?} names {expected:?}");
        }
        Err(error) => panic!("another refusal than {expected:?}: {error:?}"),
    }
}

/// Every file below `root` with its bytes.
pub(super) fn files(root: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    let mut found = BTreeMap::new();
    let mut folders = vec![root.to_path_buf()];
    while let Some(folder) = folders.pop() {
        for entry in std::fs::read_dir(folder).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                folders.push(path);
            } else {
                let bytes = std::fs::read(&path).unwrap();
                found.insert(path, bytes);
            }
        }
    }
    found
}

pub(super) fn key(seed: u8) -> KeyPair {
    KeyPair::from_seed(vec![seed; 32], Algorithm::Ed25519)
}

/// A chain at height 3 that knows the account of `key(1)` and no account of `key(2)`.
pub(super) fn chain() -> CertifiedTestChain {
    chain_with(Signers::Quorum)
}

/// [`chain`] whose last block is certified by `signers`.
pub(super) fn chain_with(signers: Signers) -> CertifiedTestChain {
    let mut world = World::default();
    let id = AccountId::new(key(1).public_key().clone());
    let (id, value) = Account::new(id.clone()).build(&id).into_key_value();
    world.accounts.insert(id, value);
    let mut chain = CertifiedTestChain::start(TestChainConfig::new(world, 10_000)).unwrap();
    chain.commit(Vec::new());
    chain.commit_with(None, Vec::new(), signers);
    assert_eq!(chain.height(), 3);
    chain
}

/// One transaction with one log entry.
pub(super) fn log(chain: &CertifiedTestChain, key: &KeyPair, created_ms: u64) -> SignedTransaction {
    chain.sign(
        key,
        [InstructionBox::from(Log::new(Level::INFO, "cut".into()))],
        created_ms,
    )
}

pub(super) fn lane(merged: u64, active_from: u64) -> SumeragiLaneRecord {
    let member = |seed: u8| {
        let pair = KeyPair::from_seed(vec![seed; 32], iroha_crypto::Algorithm::BlsNormal);
        SumeragiLaneMember {
            peer: PeerId::new(pair.public_key().clone()),
            pop: iroha_crypto::bls_normal_pop_prove(pair.private_key()).unwrap(),
        }
    };
    let frontier = iroha_data_model::sumeragi_lanes::SumeragiLaneFrontier {
        height: merged,
        block_hash: [4; 32],
        result: [5; 32],
    };
    SumeragiLaneRecord {
        da_layout: iroha_sumeragi::availability::recommended_data_availability_layout(),
        lane: LaneId::new(5),
        dataspace: DataSpaceId::new(0),
        incarnation: [9; 32],
        params: SumeragiParameters::default(),
        committee: (1..=4).map(member).collect(),
        created_at: 1,
        active_from,
        closing: None,
        anchor_freshness: 2,
        merged: frontier,
        merged_at: 2,
        rescued: 0,
    }
}

pub(super) fn lanes(record: SumeragiLaneRecord) -> SumeragiLaneState {
    SumeragiLaneState {
        lanes: vec![record],
        ..SumeragiLaneState::default()
    }
}

#[test]
#[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
fn the_executor_is_positioned_at_the_audited_decision_of_a() {
    let store = CutStore::new();
    let dir = tempfile::tempdir().unwrap();
    let mut prepared = attempt(store.state(), dir.path()).unwrap();
    let origin = store.archive.origin();
    assert_eq!(prepared.instance(), origin.instance());
    assert_eq!(
        prepared.config_fingerprint(),
        origin.config_fingerprint().unwrap()
    );
    assert!(Arc::ptr_eq(prepared.state(), store.state()));
    assert_eq!(prepared.applied().unwrap(), A);
    let _: &mut StateExecutor = prepared.executor();

    // The core's own tip is the audited decision: the block store cannot read an archived body.
    let archived = store.archive.anchor();
    let init = prepared.init(1, Vec::new(), Vec::new()).unwrap();
    assert_eq!(init.instance, origin.instance());
    assert_eq!(init.genesis_height, GENESIS_HEIGHT);
    assert_eq!(init.tip.height, A);
    assert_eq!(init.tip.block_hash, Hash32(archived.core_hash()));
    assert_eq!(init.tip.result, Hash32(archived.result()));
    assert_eq!(init.tip.header.as_ref(), Some(archived.core_header()));
    let certificate = init.tip.commit_qc.as_ref().unwrap();
    assert_eq!(certificate.height, A);
    assert_eq!(certificate.block_hash, init.tip.block_hash);
    assert_eq!(certificate.result, init.tip.result);
    let window = init
        .recent_headers
        .iter()
        .map(|header| header.height)
        .collect::<Vec<_>>();
    assert_eq!(window, [2, 3]);
    assert_eq!(init.recent_headers.last(), init.tip.header.as_ref());
}

#[test]
#[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
fn a_state_or_a_store_that_does_not_stand_at_a_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let cases = [
        (
            Cut {
                committed: 1,
                ..Cut::exact()
            },
            "starts exactly at height 3, but the State is at 4 and the store ends at 4",
        ),
        (
            Cut {
                ahead: 1,
                ..Cut::exact()
            },
            "starts exactly at height 3, but the State is at 3 and the store ends at 4",
        ),
    ];
    for (cut, expected) in cases {
        input_refused(attempt(CutStore::with(cut).state(), dir.path()), expected);
    }
}

#[test]
#[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
fn a_state_with_other_tips_than_the_audited_decisions_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let changes: [fn(&mut NativeExecutionTipRecord); 3] = [
        |tip| tip.core_hash[0] ^= 1,
        |tip| tip.result[0] ^= 1,
        |tip| tip.creation_time_ms += 1,
    ];
    for change in changes {
        let tip = CutStore::with(Cut {
            tip: change,
            ..Cut::exact()
        });
        input_refused(
            attempt(tip.state(), dir.path()),
            "the State differs from the archive at A",
        );
        let undo = CutStore::with(Cut {
            undo: change,
            ..Cut::exact()
        });
        input_refused(
            attempt(undo.state(), dir.path()),
            "does not hold the audited decisions of A and of the block before A",
        );
    }
}

/// The slots of A, A+1 and A+2 if the epoch of the fixture ended at `LAST`.
fn epoch_ends<const LAST: u64>(slots: &mut [ScheduledSlot]) {
    for slot in slots {
        let ScheduledSlot::Ready(config) = slot else {
            panic!("the epoch of the fixture ends long after A+2");
        };
        config.epoch.authorization.last_height = LAST;
        if config.height > LAST {
            *slot = ScheduledSlot::PendingBoundary {
                height: config.height,
                boundary_height: LAST,
                predecessor_context_id: config.epoch.context_id().unwrap(),
                params: config.params,
            };
        }
    }
}

/// Only the end of the epoch differs from the State that the first test starts on.
#[test]
#[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
fn an_a_whose_run_needs_the_beacon_or_ends_an_epoch_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let cases: [(fn(&mut [ScheduledSlot]), u64, &str); 3] = [
        (epoch_ends::<6>, 5, "must carry a beacon pulse"),
        (epoch_ends::<5>, 4, "must carry a beacon pulse"),
        (epoch_ends::<4>, 4, "ends its epoch"),
    ];
    for (schedule, block, duty) in cases {
        let store = CutStore::with(Cut {
            schedule,
            ..Cut::exact()
        });
        let before = files(&store.kura().store_root());
        input_refused(
            attempt(store.state(), dir.path()),
            &format!("the Taira cut cannot start at A = 3: block {block} {duty}"),
        );
        assert!(files(&store.kura().store_root()) == before);
    }
    // The refusal comes before the lane stores are opened.
    assert!(files(dir.path()).is_empty());
}

/// The action and the metadata of every trigger of these tests.
fn trigger_parts(enabled: bool) -> (Vec<InstructionBox>, AccountId, Metadata) {
    let mut metadata = Metadata::default();
    if !enabled {
        metadata.insert(
            TRIGGER_ENABLED_METADATA_KEY.parse().unwrap(),
            Json::new(false),
        );
    }
    (
        vec![InstructionBox::from(Log::new(Level::INFO, "cut".into()))],
        AccountId::new(key(1).public_key().clone()),
        metadata,
    )
}

/// Put one trigger into the World that `state` publishes.
pub(super) fn add_named_trigger(
    state: &State,
    name: &str,
    enabled: bool,
    filter: impl Into<EventFilterBox>,
) {
    fn trigger<F: EnsureTriggerAuthority>(
        name: &str,
        enabled: bool,
        filter: F,
    ) -> SpecializedTrigger<F> {
        let (work, owner, metadata) = trigger_parts(enabled);
        let mut action = SpecializedAction::new(work, Repeats::Exactly(1), owner, filter).unwrap();
        action.metadata = metadata;
        SpecializedTrigger::new(name.parse().unwrap(), action)
    }
    let mut block = state.world.triggers.block();
    let mut change = block.transaction();
    let added = match filter.into() {
        EventFilterBox::Time(filter) => change.add_time_trigger(trigger(name, enabled, filter)),
        EventFilterBox::Pipeline(filter) => {
            change.add_pipeline_trigger(trigger(name, enabled, filter))
        }
        _ => panic!("no test needs this filter"),
    };
    assert!(added.unwrap());
    change.apply();
    block.commit();
}

/// [`add_named_trigger`] for one active trigger with the name `cut_probe`.
pub(super) fn add_trigger(state: &State, filter: impl Into<EventFilterBox>) {
    add_named_trigger(state, "cut_probe", true, filter);
}

/// [`add_named_trigger`] for the table of the C10 format.
pub(super) fn add_c10_trigger(
    state: &State,
    name: &str,
    enabled: bool,
    filter: EventFilterBoxC10V1,
) {
    let kind = match &filter {
        EventFilterBoxC10V1::Time(_) => TriggeringEventType::Time,
        EventFilterBoxC10V1::Pipeline(_) => TriggeringEventType::Pipeline,
        _ => panic!("no test needs this filter"),
    };
    let id: TriggerId = name.parse().unwrap();
    let (work, owner, metadata) = trigger_parts(enabled);
    let action = ActionC10V1::new(work, Repeats::Exactly(1), owner, filter)
        .unwrap()
        .with_metadata(metadata);
    let row = StoredC10TriggerV1::new(TriggerC10V1 {
        id: id.clone(),
        action,
    });
    let mut block = state.world.block();
    block.c10_triggers.insert(id.clone(), row);
    block.c10_trigger_candidates.insert(id, kind);
    block.commit();
}

/// One run at `time`.
pub(super) fn once(time: Duration) -> TimeEventFilter {
    TimeEventFilter::new(ExecutionTime::Schedule(Schedule::starting_at(time)))
}

/// One run after every approved block.
pub(super) fn each_block() -> BlockEventFilter {
    BlockEventFilter::new().for_status(BlockStatus::Approved)
}

/// Only the trigger differs from the State that the first test starts on.
#[test]
#[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
fn a_state_whose_trigger_can_run_without_a_transaction_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let cases: [fn(&State, Duration); 4] = [
        |state, time| add_trigger(state, once(time)),
        |state, _| add_trigger(state, PipelineEventFilterBox::from(each_block())),
        |state, time| {
            let filter = EventFilterBoxC10V1::Time(once(time));
            add_c10_trigger(state, "cut_probe", true, filter);
        },
        |state, _| {
            let filter = PipelineEventFilterBoxC10V1::Block(each_block());
            let filter = EventFilterBoxC10V1::Pipeline(filter);
            add_c10_trigger(state, "cut_probe", true, filter);
        },
    ];
    for add in cases {
        let store = CutStore::new();
        add(
            store.state(),
            store.archive.anchor().header().creation_time(),
        );
        input_refused(
            attempt(store.state(), dir.path()),
            "can run in the new blocks without a transaction and change what the validators \
             signed: cut_probe. ",
        );
    }
    // The refusal comes before the lane stores are opened.
    assert!(files(dir.path()).is_empty());

    // Its owner disabled this one, so it cannot run.
    let store = CutStore::new();
    let filter = PipelineEventFilterBox::from(each_block());
    add_named_trigger(store.state(), "cut_probe", false, filter);
    attempt(store.state(), dir.path()).unwrap();
}

/// Only the parameter differs from the State that the first test starts on.
#[test]
#[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
fn a_state_that_pays_out_validation_fees_is_refused() {
    let store = CutStore::new();
    let dir = tempfile::tempdir().unwrap();
    let id = ValidationFeePolicyRegistryV1::parameter_id();
    let registry = Parameter::Custom(CustomParameter::new(id, Json::new(())));
    let mut world = store.state().world.block();
    world.set_parameter_for_testing(registry).unwrap();
    world.commit();
    input_refused(
        attempt(store.state(), dir.path()),
        "the Taira cut cannot start at A = 3: the State holds the parameter ",
    );
    // The refusal comes before the lane stores are opened.
    assert!(files(dir.path()).is_empty());
}

/// An adopted store belongs to the ordinary start, also in a program with the feature.
#[test]
#[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
fn an_adopted_store_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    input_refused(
        attempt(AdoptedTairaStore::new(2, 1).state(), dir.path()),
        "the store was not opened at the Taira cut",
    );
}

/// The feature gives a node start nothing: the private copy at the cut is no commissioned store.
#[test]
#[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
fn a_node_start_on_the_private_copy_is_refused() {
    let store = CutStore::new();
    node_start_refused(
        Arc::clone(store.state()),
        &store.archive,
        "Taira adoption requires a freshly authenticated keyed snapshot",
    );
}

#[test]
fn a_lane_store_that_does_not_end_at_its_merge_cursor_is_refused() {
    let check = |record: SumeragiLaneRecord, tip: Option<u64>| {
        require_lanes_at_cursors(&lanes(record), A, |_| Ok(tip))
    };
    check(lane(7, 2), Some(7)).unwrap();
    input_refused(
        check(lane(7, 2), Some(8)),
        "lane 5 ends at 8 in its store, but the State at A merged it up to 7",
    );
    input_refused(
        check(lane(7, 2), Some(6)),
        "lane 5 ends at 6 in its store, but the State at A merged it up to 7",
    );
    input_refused(
        check(lane(7, 2), None),
        "lane 5 has no block store on this node",
    );
    // Only A+2 reads a lane that becomes active at A+1. It is checked before A+1 is made.
    input_refused(check(lane(0, A + 1), Some(1)), "lane 5 ends at 1");
    check(lane(0, A + 1), Some(0)).unwrap();
    // Neither block reads a lane that becomes active later.
    check(lane(0, A + 2), None).unwrap();
}

#[test]
#[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
fn a_lane_store_that_cannot_be_read_is_refused() {
    input_refused(
        require_lanes_at_cursors(&lanes(lane(7, 2)), A, |_| {
            Err(io::Error::new(io::ErrorKind::InvalidData, "broken frame").into())
        }),
        "lane 5 block store: broken frame",
    );
    // The same refusal through the whole preparation: the State merged seven blocks of the
    // lane, and this seat holds none.
    let store = CutStore::with(Cut {
        lanes: || lanes(lane(7, 2)),
        ..Cut::exact()
    });
    let dir = tempfile::tempdir().unwrap();
    input_refused(
        attempt(store.state(), dir.path()),
        "lane 5 block store: this node has no lane blocks, but the lane cut tip is 7",
    );
}

#[test]
#[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
fn a_replay_that_does_not_follow_the_state_stores_nothing() {
    let store = CutStore::new();
    let dir = tempfile::tempdir().unwrap();
    let mut prepared = attempt(store.state(), dir.path()).unwrap();
    let later = CutStore::with(Cut {
        committed: 2,
        ..Cut::exact()
    });
    let budget = store.state().ivm_execution_budget();
    let block = SharedSignedBlock::try_new(later.blocks[1].block.clone(), &budget)
        .map_err(|(_, error)| error)
        .unwrap();
    input_refused(
        prepared.replay_certified(block),
        "cannot replay height 5 on a State at height 3",
    );
    assert_eq!(store.kura().blocks_count(), 3);
    assert_eq!(prepared.applied().unwrap(), A);
}

/// The slots of A, A+1 and A+2 under the committee of the fixture, whose keys are public.
fn fixture_committee(slots: &mut [ScheduledSlot]) {
    let archive = ArchiveFixture::new();
    let (author, _) = suffix(archive.anchor(), 0);
    for slot in slots {
        let ScheduledSlot::Ready(config) = slot else {
            panic!("the epoch of the fixture ends long after A+2");
        };
        config.epoch = author.epoch().clone();
    }
}

/// A seat can hand in a block with a correct certificate and a damaged result. No test can sign
/// for the real committee of A+1, so this replays A+2 under the committee of the fixture.
#[test]
#[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
fn a_replay_that_fails_after_the_store_names_the_file_to_replace() {
    let store = CutStore::new();
    let dir = tempfile::tempdir().unwrap();
    let mut prepared = attempt(store.state(), dir.path()).unwrap();
    let mut later = CutStore::with(Cut {
        committed: 1,
        schedule: fixture_committee,
        ..Cut::exact()
    });
    let budget = later.state().ivm_execution_budget();
    prepared.state = Arc::clone(later.state());
    prepared.availability = Arc::new(
        NativeGlobalAvailability::new(
            Arc::clone(later.state()),
            prepared.identity.instance,
            Arc::clone(&prepared.crypto),
        )
        .unwrap(),
    );
    let shared: SharedCrypto = prepared.crypto.clone();
    prepared.blocks = Arc::new(KuraBlockStore::new(
        Arc::clone(later.kura()),
        shared,
        GENESIS_HEIGHT,
        prepared.identity.root_scope,
        Staging::new(),
        budget.clone(),
        prepared.availability.clone(),
    ));

    // The result of A+1 stands in the certificate of A+2.
    let first = later.blocks[0].block.commit_certificate().unwrap();
    let first = first.result_preimage().to_vec();
    let block = later.author.extend_unauthorized(1).remove(0).block;
    let own = block.commit_certificate().unwrap();
    let damaged = CommitCertificate::from_untrusted_parts(
        own.consensus_header().to_vec(),
        own.commit_qc().to_vec(),
        first,
        own.availability().to_vec(),
    );
    let block = block.with_commit_certificate(Some(damaged));
    let block = SharedSignedBlock::try_new(block, &budget)
        .map_err(|(_, error)| error)
        .unwrap();
    let error = prepared.replay_certified(block).unwrap_err();
    assert!(matches!(error, NodeError::Input(_)), "{error:?}");
    let reason = error.to_string();
    for part in [
        "replay of height 5 failed: ",
        "5.norito of this seat is bad: replace it",
    ] {
        assert!(reason.contains(part), "{reason}");
    }
    // The block is stored and not executed. Every later call refuses this copy.
    assert_eq!(later.kura().blocks_count(), 5);
    assert_eq!(later.state().view().height(), 4);
    input_refused(
        prepared.applied(),
        "the State is at 4 and the store ends at 5",
    );
}

/// The test above shows where this text is used. This one shows its two cases.
#[test]
fn a_refusal_after_a_block_is_stored_names_the_file_to_replace() {
    let failed = stored_block_refused(
        4,
        NodeError::Replay {
            height: 4,
            reason: ReplayError::MissingBody,
        },
    );
    let text = failed.to_string();
    assert!(text.contains("replay of height 4 failed: committed body missing"));
    assert!(text.contains("4.norito of this seat is bad"), "{text}");
    assert!(text.contains("from another seat"), "{text}");
    // A shortage of memory says nothing about the file.
    let deferred = crate::execution_attempt::ExecutionDeferred::from(
        ivm::error::ExecutionDeferral::ActiveMemoryCapacity,
    );
    assert!(matches!(
        stored_block_refused(4, NodeError::Deferred(deferred)),
        NodeError::Deferred(_)
    ));
}

/// The committee that A certified for A+1 is the real one, and the fixture's own signed this.
#[test]
#[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
fn a_replay_with_a_wrong_certificate_stores_nothing() {
    let store = CutStore::new();
    let dir = tempfile::tempdir().unwrap();
    let mut prepared = attempt(store.state(), dir.path()).unwrap();
    let next = CutStore::with(Cut {
        committed: 1,
        ..Cut::exact()
    });
    let budget = store.state().ivm_execution_budget();
    let before = files(&store.kura().store_root());
    // A second attempt meets the same refusal, so the first one left nothing behind.
    for _ in 0..2 {
        let block = SharedSignedBlock::try_new(next.blocks[0].block.clone(), &budget)
            .map_err(|(_, error)| error)
            .unwrap();
        let Err(NodeError::Replay { height, reason }) = prepared.replay_certified(block) else {
            panic!("a certificate of another committee must be refused");
        };
        assert_eq!(height, A + 1);
        assert_eq!(reason.to_string(), "the commit certificate does not verify");
    }
    assert!(files(&store.kura().store_root()) == before);
    assert_eq!(store.kura().blocks_count(), 3);
    assert_eq!(prepared.applied().unwrap(), A);
}

#[test]
fn only_the_certificate_of_the_block_itself_passes_before_it_is_stored() {
    let chain = chain();
    let crypto = Arc::new(BlsCrypto::new());
    let schedule = NativeGlobalAvailability::new(
        Arc::clone(chain.state()),
        chain.instance(),
        Arc::clone(&crypto),
    )
    .unwrap();
    let block = SignedBlock::clone(chain.committed(3).block());
    require_certified(&schedule, &crypto, &block).unwrap();

    let refusal = |certificate: Option<CommitCertificate>| {
        let block = block.clone().with_commit_certificate(certificate);
        match require_certified(&schedule, &crypto, &block) {
            Err(Attempt::Rejected(error)) => error.to_string(),
            other => panic!("the certificate must be refused: {other:?}"),
        }
    };
    let own = block.commit_certificate().unwrap();
    let with = |header: &[u8], commit_qc: &[u8]| {
        Some(CommitCertificate::from_untrusted_parts(
            header.to_vec(),
            commit_qc.to_vec(),
            own.result_preimage().to_vec(),
            own.availability().to_vec(),
        ))
    };
    let earlier = SignedBlock::clone(chain.committed(2).block());
    let earlier = earlier.commit_certificate().unwrap();
    let mut forged: Qc = norito::decode_canonical(own.commit_qc()).unwrap();
    forged.result = Hash32([9; 32]);
    let forged = norito::encode_canonical(&forged).unwrap();
    assert_eq!(refusal(None), "the block has no commit certificate");
    assert_eq!(
        refusal(with(earlier.consensus_header(), earlier.commit_qc())),
        "the certificate is for another instance or height"
    );
    for commit_qc in [earlier.commit_qc(), forged.as_slice()] {
        assert_eq!(
            refusal(with(own.consensus_header(), commit_qc)),
            "the commit certificate does not verify"
        );
    }
    // Damaged bytes are refused too. The decoder words that refusal.
    refusal(with(own.consensus_header(), &own.commit_qc()[1..]));
}

/// The trial passes the archived parent and stops at the missing transaction. The State of this
/// fixture was not built to execute a block, so the values of a trial are tested on a certified
/// test chain, in `trial/tests.rs`.
#[test]
#[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
fn a_refused_trial_at_the_cut_leaves_state_and_store_unchanged() {
    let store = CutStore::new();
    let dir = tempfile::tempdir().unwrap();
    let mut prepared = attempt(store.state(), dir.path()).unwrap();
    let observe = || {
        (
            norito::json::to_json(&store.state().world).unwrap(),
            files(&store.kura().store_root()),
        )
    };
    let before = observe();
    assert!(!before.1.is_empty());
    for _ in 0..2 {
        input_refused(
            prepared.trial(store.archive.proof(A), Vec::new(), 1),
            "the trial of A+1 is refused: block proposal must contain at least one transaction",
        );
    }
    assert!(observe() == before, "a trial changed State or store");
    assert_eq!(prepared.applied().unwrap(), A);
    // Only a trial that succeeds has a time for its records.
    assert_eq!(prepared.recording_time(), Duration::ZERO);
}

#[test]
#[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
fn a_trial_above_a_is_refused() {
    let store = CutStore::new();
    let dir = tempfile::tempdir().unwrap();
    let mut prepared = attempt(store.state(), dir.path()).unwrap();
    let later = CutStore::with(Cut {
        committed: 1,
        ..Cut::exact()
    });
    prepared.state = Arc::clone(later.state());
    assert_eq!(prepared.applied().unwrap(), A + 1);
    input_refused(
        prepared.trial(store.archive.proof(A), Vec::new(), 1),
        "a trial of the Taira cut needs the State exactly at height 3",
    );
}

/// The handed-out proof file is checked before anything is assembled.
#[test]
#[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
fn a_trial_with_another_proof_than_a_valid_one_of_a_is_refused() {
    let store = CutStore::new();
    let dir = tempfile::tempdir().unwrap();
    let mut prepared = attempt(store.state(), dir.path()).unwrap();
    let genuine = store.archive.proof(A);
    let certificate = store.archive.anchor().archive_certificate();
    let wire = SumeragiFinalityProof {
        block_wire: store.archive.proof(A - 1).block_wire.clone(),
        ..genuine.clone()
    };
    let others = [
        store.archive.proof(1).clone(),
        store.archive.proof(A - 1).clone(),
        wire,
        // The block of A with a certificate that nobody signed, in correct frames.
        recertified(genuine, certificate, |qc| qc.agg_sig.0[95] ^= 1),
    ];
    for proof in others {
        input_refused(
            prepared.trial(&proof, Vec::new(), 1),
            "the proof file does not prove the archived block A",
        );
    }
    // The genuine file passes this check and stops at the missing transaction.
    input_refused(
        prepared.trial(genuine, Vec::new(), 1),
        "block proposal must contain at least one transaction",
    );
}

fn start_inputs(dir: &Path, assert_fresh_key: bool) -> StartInputs<P2pNet<IrohaNetwork>> {
    let (_, time) = TimeSource::new_mock(Duration::ZERO);
    StartInputs {
        net: Arc::new(P2pNet::new(IrohaNetwork::closed_for_tests())),
        queue: Arc::new(Queue::test(
            iroha_config::parameters::actual::Queue::default(),
            &time,
        )),
        key_pair: crate::sumeragi::test_chain::fixture_keys()[0].clone(),
        beacon_signer: None,
        config: NodeConfig {
            role: NodeRole::Validator,
            records_dir: dir.join("records"),
            installation_log: dir.join("keys/installation.log"),
            bodies_dir: dir.join("bodies"),
            local: SumeragiLocalOverrides::default(),
            assert_fresh_key,
            retired_keys: Vec::new(),
        },
        observer: Arc::new(LogObserver),
        driver: DriverConfig::default(),
    }
}

#[test]
#[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
fn an_observer_cannot_start_a_cut_seat_or_open_its_signing_records() {
    let store = CutStore::new();
    let dir = tempfile::tempdir().unwrap();
    let prepared = attempt(store.state(), dir.path()).unwrap();
    let mut inputs = start_inputs(dir.path(), false);
    inputs.config.role = NodeRole::Observer;
    input_refused(
        prepared.start(inputs, [[0; 32]; 2], Vec::new()),
        "an observer cannot sign",
    );
    for file in ["records", "keys", "bodies"] {
        assert!(!dir.path().join(file).exists(), "{file}");
    }
}

/// The key of a seat signed for this chain before. Without its own records it could sign twice.
#[test]
#[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
fn a_seat_without_its_live_safety_records_does_not_start() {
    let store = CutStore::new();
    let dir = tempfile::tempdir().unwrap();
    let prepared = attempt(store.state(), dir.path()).unwrap();
    input_refused(
        prepared.start(start_inputs(dir.path(), true), [[0; 32]; 2], Vec::new()),
        "refuses a fresh-key assertion",
    );
    for file in ["records", "keys", "bodies"] {
        assert!(!dir.path().join(file).exists(), "{file}");
    }
    let prepared = attempt(store.state(), dir.path()).unwrap();
    input_refused(
        prepared.start(start_inputs(dir.path(), false), [[0; 32]; 2], Vec::new()),
        "this seat has no safety record for the Taira instance",
    );
    // The refusal left two empty folders and no entry in the installation log.
    for file in ["records", "keys"] {
        assert!(files(&dir.path().join(file)).is_empty(), "{file}");
    }
    assert!(!dir.path().join("bodies").exists());
}

/// The ordinary installation gives a generated key a fresh record. At the cut that record would
/// hide that the live one is missing.
#[test]
#[ignore = "requires the authenticated TAIRA_MIGRATION_INPUT_DIR archive"]
fn a_generated_key_gets_no_fresh_safety_record_at_the_cut() {
    let store = CutStore::new();
    let dir = tempfile::tempdir().unwrap();
    let inputs = start_inputs(dir.path(), false);
    let own = core_key(inputs.key_pair.public_key()).unwrap();
    let records =
        FileRecordStore::open(&inputs.config.records_dir, &inputs.config.installation_log).unwrap();
    crate::sumeragi::records::register_generated_key(&records, &own).unwrap();
    drop(records);
    let observe = || ["records", "keys"].map(|file| files(&dir.path().join(file)));
    let before = observe();
    assert!(before.iter().all(|files| !files.is_empty()));
    let prepared = attempt(store.state(), dir.path()).unwrap();
    input_refused(
        prepared.start(inputs, [[0; 32]; 2], Vec::new()),
        "this seat has no safety record for the Taira instance",
    );
    assert!(
        observe() == before,
        "a refused start wrote a record or a log entry"
    );
    assert!(!dir.path().join("bodies").exists());
}
