//! Retained lane encoding keeps the actual Queue admission through local clock waits.

use super::{tests::*, *};
use crate::{
    queue::Queue,
    state::{World, WorldReadOnly},
    sumeragi::{
        lanes::global::QueueLaneTransactions,
        test_chain::{CertifiedTestChain, TestChainConfig},
    },
    tx::AcceptedTransaction,
};
use iroha_crypto::{Algorithm, KeyPair};
use iroha_data_model::{
    account::{Account, AccountId},
    isi::{InstructionBox, Log, Register},
    parameter::{Parameter, system::SumeragiParameters},
    sumeragi_lanes::{
        SumeragiFixedLane, SumeragiLaneMember, SumeragiLanePolicy, SumeragiLaneRoute,
    },
};
use iroha_model_base::{
    peer::PeerId,
    topology::{DataSpaceId, LaneId},
};
use iroha_primitives::time::{MockTimeHandle, TimeSource};
use std::sync::atomic::AtomicU64;

type RetainedLane = LaneExecutor<Global, Accept, QueueLaneTransactions>;

struct Fixture {
    chain: CertifiedTestChain,
    queue: Arc<Queue>,
    accepted: AcceptedTransaction<'static>,
    source: Arc<QueueLaneTransactions>,
    queue_clock: MockTimeHandle,
    lane_clock: MockTimeHandle,
    lane: RetainedLane,
}

impl Fixture {
    fn new() -> Self {
        let key = KeyPair::from_seed(vec![0x71; 32], Algorithm::Ed25519);
        let account = AccountId::new(key.public_key().clone());
        let lane_id = LaneId::new(16);
        let mut committee = (0x61..=0x64)
            .map(|seed| {
                let key = KeyPair::from_seed(vec![seed; 32], Algorithm::BlsNormal);
                SumeragiLaneMember {
                    peer: PeerId::new(key.public_key().clone()),
                    pop: iroha_crypto::bls_normal_pop_prove(key.private_key()).unwrap(),
                }
            })
            .collect::<Vec<_>>();
        committee.sort();
        let policy = SumeragiLanePolicy {
            da_layout: iroha_sumeragi::availability::recommended_data_availability_layout(),
            anchor_freshness: 16,
            max_merge_blocks: 8,
            stall_window: 1000,
            lane_params: SumeragiParameters::default(),
            fixed: vec![SumeragiFixedLane {
                lane: lane_id,
                dataspace: DataSpaceId::UNIVERSAL,
                committee,
            }],
            routes: vec![SumeragiLaneRoute {
                lane: lane_id,
                account: Some(account.to_string()),
                instruction: None,
            }],
            autoscale: None,
        };
        let mut config = TestChainConfig::new(World::new(), 1_000);
        config
            .genesis_instructions
            .push(Register::account(Account::new(account)).into());
        config
            .genesis_parameters
            .push(Parameter::Custom(policy.into_custom_parameter()));
        let mut chain = CertifiedTestChain::start(config).unwrap();
        chain.commit_at(2_000, Vec::new());
        chain.commit_at(3_000, Vec::new());
        // Match the anchor used by the mock Global clock and the real Queue.
        chain.commit_at(4_000, Vec::new());
        chain.commit_at(5_000, Vec::new());
        let (lane_clock, lane_time) = TimeSource::new_mock(Duration::from_millis(4_999));
        // Queue residence and proposer pacing observe the same injected local clock.
        let queue_clock = lane_clock.clone();
        let queue_time = lane_time.clone();
        let configuration = iroha_config::parameters::actual::Queue {
            transaction_time_to_live: Duration::from_secs(3),
            ..iroha_config::parameters::actual::Queue::default()
        };
        let queue = Arc::new(Queue::test(configuration, &queue_time));
        let signed = chain.sign(
            &key,
            [InstructionBox::from(Log::new(
                iroha_data_model::Level::INFO,
                "lane original admission".into(),
            ))],
            3_000,
        );
        let accepted = AcceptedTransaction::accept_with_time_source(
            signed,
            &chain.network_id(),
            Duration::from_secs(1),
            chain.state().view().world().parameters().transaction(),
            &iroha_data_model::crypto_admission_policy::CryptoAdmissionPolicyV1::new(vec![
                iroha_crypto::Algorithm::Ed25519,
                iroha_crypto::Algorithm::Secp256k1,
            ])
            .expect("explicit current admission fixture policy"),
            &queue_time,
        )
        .unwrap();
        queue.push(accepted.clone(), chain.state().view()).unwrap();
        let source = Arc::new(QueueLaneTransactions::new(
            chain
                .state()
                .world_view()
                .sumeragi_lanes()
                .lane(lane_id)
                .unwrap(),
            queue.clone(),
            chain.state().clone(),
            lane_time.clone(),
        ));
        let anchors = Arc::new(Global {
            applied: AtomicU64::new(5),
        });
        let lane = executor_with_clock(&anchors, Some(source.clone()), lane_time);
        Self {
            chain,
            queue,
            accepted,
            source,
            queue_clock,
            lane_clock,
            lane,
        }
    }

    fn wait_for_clock(&mut self) {
        assert!(
            matches!(self.lane.build(1, 0, 1 << 20, 1_000), Err(PublicationError::Retryable(reason)) if reason == "ClockAhead")
        );
        assert!(self.lane.payload_build.is_some());
        assert_eq!(self.queue.queued_len(), 1);
    }

    fn unrelated(&self, created_ms: u64) -> AcceptedTransaction<'static> {
        AcceptedTransaction::accept_with_time_source(
            self.chain.tick(created_ms),
            &self.chain.network_id(),
            Duration::from_secs(1),
            self.chain.state().view().world().parameters().transaction(),
            &iroha_data_model::crypto_admission_policy::CryptoAdmissionPolicyV1::new(vec![
                iroha_crypto::Algorithm::Ed25519,
                iroha_crypto::Algorithm::Secp256k1,
            ])
            .expect("explicit current admission fixture policy"),
            &self.queue_clock.source(),
        )
        .unwrap()
    }
}

#[test]
fn global_advance_between_frontier_and_queue_retries_the_original_admission() {
    let mut fixture = Fixture::new();
    let budget = &fixture.lane.budget;
    let held = budget.reserved_bytes();
    let queued = fixture.queue.retained_bytes();
    let select = |height| {
        fixture
            .source
            .candidates(height, 1 << 20, &BTreeSet::new(), budget)
    };
    // The executor sampled anchor 5. Global publishes before Queue selection starts.
    fixture.chain.commit_at(6_000, Vec::new());
    assert!(
        matches!(select(6), Err(LaneSelectionError::Changed)),
        "a newer Queue publication must not lend an older merge window"
    );
    assert!(matches!(select(8), Err(LaneSelectionError::Changed)));
    assert_eq!(budget.reserved_bytes(), held);
    assert_eq!(fixture.queue.retained_bytes(), queued);
    let (entries, lease) = select(7).unwrap();
    assert_eq!(
        entries.as_slice(),
        std::slice::from_ref(fixture.accepted.entrypoint())
    );
    assert!(fixture.source.lease_is_current(&lease, budget).unwrap());
    drop(lease);
    assert_eq!(budget.reserved_bytes(), held);
    assert_eq!(fixture.queue.queued_len(), 1);
}

#[test]
fn lane_scan_survives_a_saturated_prefix_and_competing_global_reads() {
    let fixture = Fixture::new();
    let state = fixture.chain.state();
    let queue = &fixture.queue;
    queue.clear_all();
    let first = fixture.unrelated(3_001);
    let first_hash = first.hash_as_entrypoint();
    queue.push(first, state.view()).unwrap();
    queue.push(fixture.accepted.clone(), state.view()).unwrap();
    let budget = &fixture.lane.budget;
    let one = std::num::NonZeroUsize::MIN;
    let scan = || {
        fixture
            .source
            .candidates_in_window(6, 1 << 20, &BTreeSet::new(), budget, one)
    };
    // A single-entry window exercises the same boundary as the production scan cap.
    assert!(matches!(
        scan(),
        Err(LaneSelectionError::Publication(PublicationError::Retryable(reason)))
            if reason == "lane queue scan pending"
    ));
    let global = queue.bounded_pending_inputs(&state.view(), one).unwrap();
    assert_eq!(global[0].hash_as_entrypoint(), first_hash);
    // Occupy the original pool before capture. The same page must retry once
    // that capacity returns, even with a foreign input still at the FIFO front.
    let held = budget
        .try_reserve_bytes(budget.limit_bytes() - budget.reserved_bytes())
        .unwrap();
    assert!(
        matches!(
            scan(),
            Err(LaneSelectionError::Publication(PublicationError::Deferred(
                _
            )))
        ),
        "an independent lane must reach its own original admission behind a saturated prefix"
    );
    drop(held);
    let (selected, lease) = scan().unwrap();
    assert_eq!(
        selected.as_slice(),
        std::slice::from_ref(fixture.accepted.entrypoint())
    );
    assert!(fixture.source.lease_is_current(&lease, budget).unwrap());
    assert_eq!(queue.queued_len(), 2);
}

#[test]
fn lane_scan_retries_new_admissions_after_a_view_change() {
    let mut fixture = Fixture::new();
    let state = fixture.chain.state();
    fixture.queue.clear_all();
    for created in [3_001, 3_002] {
        fixture
            .queue
            .push(fixture.unrelated(created), state.view())
            .unwrap();
    }
    assert!(matches!(
        fixture.source.candidates_in_window(
            6,
            1 << 20,
            &BTreeSet::new(),
            &fixture.lane.budget,
            std::num::NonZeroUsize::MIN,
        ),
        Err(LaneSelectionError::Publication(
            PublicationError::Retryable(_)
        ))
    ));
    // This wake belonged to the previous request. The replacement starts with
    // the old continuation and receives no further admissions or wakeups.
    fixture
        .queue
        .push(fixture.accepted.clone(), state.view())
        .unwrap();
    fixture.lane_clock.set(Duration::from_millis(5_000));
    assert!(
        matches!(fixture.lane.build(1, 1, 1 << 20, 1_000), Err(PublicationError::Retryable(reason))
            if reason == "lane Queue admission changed"),
        "a replacement build cannot report EMPTY past a new admission"
    );
    let payload = fixture.lane.build(1, 1, 1 << 20, 1_000).unwrap().unwrap();
    let batch = LaneBatch::from_payload(payload.payload.as_slice()).unwrap();
    assert_eq!(batch.transactions, [fixture.accepted.entrypoint().clone()]);
    assert_eq!(fixture.queue.queued_len(), 3);
}

#[test]
fn lane_scan_revisits_its_own_future_input_despite_later_admissions() {
    let fixture = Fixture::new();
    let queue = &fixture.queue;
    let state = fixture.chain.state();
    queue.push(fixture.unrelated(3_001), state.view()).unwrap();
    fixture.lane_clock.set(Duration::from_millis(2_999));
    let scan = || {
        fixture.source.candidates_in_window(
            6,
            1 << 20,
            &BTreeSet::new(),
            &fixture.lane.budget,
            std::num::NonZeroUsize::MIN,
        )
    };
    assert!(matches!(
        scan(),
        Err(LaneSelectionError::Publication(
            PublicationError::Retryable(_)
        ))
    ));
    // Later arrivals cannot extend this pass indefinitely. The end of the
    // original suffix must preserve the first window's outstanding clock wait.
    queue.push(fixture.unrelated(3_002), state.view()).unwrap();
    assert!(matches!(scan(), Err(LaneSelectionError::ClockAhead)));
    fixture.lane_clock.set(Duration::from_millis(3_000));
    let (entries, lease) = scan().unwrap();
    assert_eq!(
        entries.as_slice(),
        std::slice::from_ref(fixture.accepted.entrypoint())
    );
    assert!(
        fixture
            .source
            .lease_is_current(&lease, &fixture.lane.budget)
            .unwrap()
    );
    assert_eq!(queue.queued_len(), 3);
}

#[test]
fn stale_lane_worker_cannot_select_or_lend_recreated_lane_work() {
    let fixture = Fixture::new();
    let state = fixture.chain.state();
    let mut old = state
        .world_view()
        .sumeragi_lanes()
        .lane(LaneId::new(16))
        .unwrap()
        .clone();
    old.incarnation[0] ^= 1;
    let stale = QueueLaneTransactions::new(
        &old,
        fixture.queue.clone(),
        state.clone(),
        fixture.queue_clock.source(),
    );
    let budget = &fixture.lane.budget;
    let skip = BTreeSet::new();
    let (entries, lease) = stale.candidates(6, 1 << 20, &skip, budget).unwrap();
    assert!(
        entries.is_empty() && lease.is_none(),
        "a retired worker must not receive a replacement incarnation's queue inputs"
    );
    let (entries, lease) = fixture
        .source
        .candidates(6, 1 << 20, &skip, budget)
        .unwrap();
    assert_eq!(
        entries.as_slice(),
        std::slice::from_ref(fixture.accepted.entrypoint())
    );
    assert!(fixture.source.lease_is_current(&lease, budget).unwrap());
    assert!(!stale.lease_is_current(&lease, budget).unwrap());
    assert_eq!(fixture.queue.queued_len(), 1);
}

#[test]
fn lane_clock_ignores_future_inputs_routed_elsewhere() {
    let fixture = Fixture::new();
    let queue = &fixture.queue;
    queue.clear_all();
    queue
        .push(fixture.unrelated(5_000), fixture.chain.state().view())
        .unwrap();
    let selection = fixture
        .source
        .candidates(6, 1 << 20, &BTreeSet::new(), &fixture.lane.budget);
    assert!(
        matches!(selection, Ok((entries, None)) if entries.is_empty()),
        "another route's future input must not arm this lane's clock"
    );
    assert_eq!(queue.queued_len(), 1);
}

#[test]
fn lane_original_queue_lease_survives_unrelated_admissions_without_recapture() {
    let mut fixture = Fixture::new();
    fixture.wait_for_clock();
    fixture.lane_clock.set(Duration::from_millis(5_000));
    let original = fixture.lane.build(1, 0, 1 << 20, 1_000).unwrap().unwrap();
    let funded = fixture.lane.budget.reserved_bytes();
    for created in 3_001..=3_016 {
        let unrelated = fixture.unrelated(created);
        let hash = unrelated.hash_as_entrypoint();
        fixture
            .queue
            .push(unrelated, fixture.chain.state().view())
            .unwrap();
        let retained = fixture.lane.build(1, 0, 1 << 20, 1_000).unwrap().expect(
            "unrelated Queue admissions must not retire the original completed lane payload",
        );
        assert_eq!(
            retained.payload.as_slice().as_ptr(),
            original.payload.as_slice().as_ptr(),
            "unrelated Queue admissions must not replace the original completed lane payload"
        );
        assert_eq!(retained.payload.as_slice(), original.payload.as_slice());
        assert_eq!(fixture.lane.budget.reserved_bytes(), funded);
        assert_eq!(fixture.queue.remove_committed_hashes([hash], None), 1);
        let retained = fixture.lane.build(1, 0, 1 << 20, 1_000).unwrap().unwrap();
        assert_eq!(
            retained.payload.as_slice().as_ptr(),
            original.payload.as_slice().as_ptr()
        );
    }
    fixture.queue.clear_all();
    fixture
        .queue
        .push(fixture.accepted.clone(), fixture.chain.state().view())
        .unwrap();
    let replacement = fixture.lane.build(1, 0, 1 << 20, 1_000).unwrap().unwrap();
    assert_eq!(replacement.payload.as_slice(), original.payload.as_slice());
    assert_ne!(
        replacement.payload.as_slice().as_ptr(),
        original.payload.as_slice().as_ptr()
    );
}

#[test]
fn lane_original_queue_lease_survives_unrelated_admission_during_actual_encoding() {
    let mut fixture = Fixture::new();
    fixture.wait_for_clock();
    fixture.lane_clock.set(Duration::from_millis(5_000));
    let unrelated = fixture.unrelated(3_001);
    let queue = fixture.queue.clone();
    let state = fixture.chain.state().clone();
    let result = fixture
        .lane
        .finish_payload_with_encoder(None, |batch, mut writer| {
            norito::codec::encode_adaptive_into(batch, &mut writer)?;
            queue.push(unrelated, state.view()).unwrap();
            Ok(())
        });
    assert!(
        result.is_ok(),
        "unrelated Queue admissions during encoding must preserve the original lane payload"
    );
    let (original, _) = result.unwrap();
    assert_eq!(fixture.queue.queued_len(), 2);
    let retained = fixture.lane.build(1, 0, 1 << 20, 1_000).unwrap().unwrap();
    assert_eq!(
        retained.payload.as_slice().as_ptr(),
        original.as_slice().as_ptr()
    );
}

#[test]
fn lane_original_queue_lease_keeps_exact_capacity_refusal_until_original_pool_release() {
    let mut fixture = Fixture::new();
    let budget = fixture.lane.budget.clone();
    let occupied = budget
        .try_reserve_bytes(budget.limit_bytes() - budget.reserved_bytes())
        .unwrap();
    let expected = budget
        .try_reserve(Queue::pending_payload_lease_layout_for_test(1))
        .unwrap_err();
    let Err(PublicationError::Deferred(
        crate::sumeragi::driver::traits::PublicationDeferral::Execution(original),
    )) = fixture.lane.build(1, 0, 1 << 20, 1_000)
    else {
        panic!("lane Queue lease funding must preserve its original typed allocation refusal");
    };
    assert_eq!(original.allocation_refusal(), Some(&expected));
    assert!(fixture.lane.payload_build.is_none());
    assert_eq!(fixture.queue.queued_len(), 1);
    drop(occupied);
    fixture.wait_for_clock();
    fixture.lane_clock.set(Duration::from_millis(5_000));
    assert!(fixture.lane.build(1, 0, 1 << 20, 1_000).unwrap().is_some());
}

#[test]
fn lane_original_queue_lease_retires_expiry_and_withdrawal_during_clock_wait() {
    for expire in [false, true] {
        let mut fixture = Fixture::new();
        fixture.wait_for_clock();
        let before = fixture.lane.budget.reserved_bytes();
        fixture.lane_clock.set(Duration::from_millis(5_000));
        if expire {
            fixture.queue_clock.set(Duration::from_millis(6_001));
        } else {
            fixture.queue.clear_all();
        }
        assert!(
            matches!(fixture.lane.finish_payload(None), Err(PublicationError::Retryable(reason)) if reason == "lane Queue admission retired"),
            "lane clock retry must retire expired or withdrawn original Queue admission"
        );
        assert!(fixture.lane.payload_build.is_none());
        assert!(
            fixture.lane.budget.reserved_bytes() < before,
            "retired lane lease and encoding release their original backing"
        );
        fixture.queue.cull_expired_entries_if_due();
        assert_eq!(fixture.queue.queued_len(), 0);
        fixture.queue_clock.set(Duration::from_millis(5_000));
        assert!(fixture.lane.build(1, 0, 1 << 20, 1_000).unwrap().is_none());
        // Only a fresh real admission can grant a replacement lease after retirement.
        fixture
            .queue
            .push(fixture.accepted.clone(), fixture.chain.state().view())
            .unwrap();
        assert!(fixture.lane.build(1, 0, 1 << 20, 1_000).unwrap().is_some());
    }
}

#[test]
fn lane_original_queue_lease_rechecks_withdrawal_after_actual_encoding() {
    let mut fixture = Fixture::new();
    fixture.wait_for_clock();
    fixture.lane_clock.set(Duration::from_millis(5_000));
    let queue = fixture.queue.clone();
    let result = fixture
        .lane
        .finish_payload_with_encoder(None, |batch, mut writer| {
            norito::codec::encode_adaptive_into(batch, &mut writer)?;
            queue.clear_all();
            Ok(())
        });
    assert!(
        matches!(result, Err(PublicationError::Retryable(reason)) if reason == "lane Queue admission retired"),
        "lane retained output must not outlive its original Queue admission"
    );
    assert!(fixture.lane.payload_build.is_none());
    assert!(fixture.lane.build(1, 0, 1 << 20, 1_000).unwrap().is_none());
}

#[test]
fn lane_first_signature_rechecks_original_admission_after_signed_row_authoring() {
    use crate::sumeragi::crypto::BlsCrypto;
    use iroha_sumeragi::{crypto::SigningError, testing::proposal_signing_request};

    let mut fixture = Fixture::new();
    fixture.wait_for_clock();
    fixture.lane_clock.set(Duration::from_millis(5_000));
    let (payload, _) = fixture.lane.finish_payload(None).unwrap();
    let budget = fixture.lane.budget.clone();
    let limit = budget.limit_bytes();
    let reserved = budget.reserved_bytes();
    budget.set_limit_bytes(reserved);
    assert!(matches!(
        fixture.lane.finish_built_payload(None),
        Err(PublicationError::Deferred(PublicationDeferral::Execution(
            _
        )))
    ));
    assert_eq!(budget.reserved_bytes(), reserved);
    budget.set_limit_bytes(limit);
    let built = fixture.lane.finish_built_payload(None).unwrap();
    assert!(std::ptr::eq(payload.as_slice(), built.payload.as_slice()));
    let before = budget.reserved_bytes();
    let retry = fixture.lane.finish_built_payload(None).unwrap();
    assert_eq!(retry.admission, built.admission);
    assert_eq!(budget.reserved_bytes(), before);
    let body = block(
        &fixture.lane,
        1,
        fixture.lane.applied.block_hash,
        built.payload,
    );
    let hash = body.hash(&BlsCrypto::new());
    let request = proposal_signing_request(&body, hash, 0, Hash32::ZERO, false);
    assert_eq!(built.admission.check(&request), Ok(()));

    // The signing task outlives the builder. A byte-identical replacement
    // cannot authorize the original asynchronous first signature.
    fixture.lane.payload_build = None;
    assert_eq!(built.admission.check(&request), Ok(()));
    fixture.queue.clear_all();
    fixture
        .queue
        .push(fixture.accepted.clone(), fixture.chain.state().view())
        .unwrap();
    assert_eq!(
        built.admission.check(&request),
        Err(SigningError::Refused),
        "lane signature cannot borrow a later admission of the original input"
    );
    let certified = proposal_signing_request(&body, hash, 0, Hash32::ZERO, true);
    assert_eq!(built.admission.check(&certified), Ok(()));
    let restored = fixture.lane.recover_proposal_admission(&body).unwrap();
    assert_eq!(restored.check(&request), Ok(()));
}

#[test]
fn busy_queue_defers_lane_reservation_and_reuses_the_paid_selection() {
    let mut fixture = Fixture::new();
    fixture.wait_for_clock();
    fixture.lane_clock.set(Duration::from_millis(5_000));
    let original = fixture.lane.build(1, 0, 1 << 20, 1_000).unwrap().unwrap();
    let charged = fixture.lane.budget.reserved_bytes();
    assert!(!original.admission.defer_reservation());
    {
        let _busy = fixture.queue.hold_payload_mutation_fence_for_test();
        assert!(
            original.admission.defer_reservation(),
            "a busy queue must defer the unreserved lane proposal"
        );
    }
    assert!(!original.admission.defer_reservation());
    let retry = fixture.lane.build(1, 0, 1 << 20, 1_000).unwrap().unwrap();
    assert_eq!(retry.admission, original.admission);
    assert!(std::ptr::eq(
        retry.payload.as_slice(),
        original.payload.as_slice()
    ));
    assert_eq!(fixture.lane.budget.reserved_bytes(), charged);
    assert_eq!(fixture.queue.queued_len(), 1);
}

#[test]
fn superseded_lane_selection_releases_only_its_stranded_signing_owner() {
    use crate::sumeragi::crypto::BlsCrypto;
    use iroha_sumeragi::{crypto::SigningError, testing::proposal_signing_request};

    let mut fixture = Fixture::new();
    fixture.wait_for_clock();
    fixture.lane_clock.set(Duration::from_millis(5_000));
    let built = fixture.lane.finish_built_payload(None).unwrap();
    let body = block(
        &fixture.lane,
        1,
        fixture.lane.applied.block_hash,
        built.payload,
    );
    let request =
        proposal_signing_request(&body, body.hash(&BlsCrypto::new()), 0, Hash32::ZERO, false);
    assert!(!built.admission.defer_reservation());
    assert_eq!(built.admission.check(&request), Ok(()));
    fixture.chain.commit_at(6_000, Vec::new());
    assert!(
        built.admission.defer_reservation(),
        "a new Global publication permanently supersedes unreserved lane work"
    );
    assert_eq!(built.admission.check(&request), Err(SigningError::Refused));
    assert_eq!(fixture.queue.queued_len(), 1);
    let budget = fixture.lane.budget.clone();
    fixture.lane.payload_build = None;
    let retained = budget.reserved_bytes();
    drop(built.admission);
    assert!(budget.reserved_bytes() < retained);
    assert_eq!(fixture.queue.queued_len(), 1);
}

#[test]
fn lane_signature_lease_retains_expiry_and_publication_through_authoring() {
    for advance in [false, true] {
        let mut fixture = Fixture::new();
        fixture.lane_clock.set(Duration::from_millis(5_000));
        let (_, lease) = fixture
            .source
            .candidates(6, 1 << 20, &BTreeSet::new(), &fixture.lane.budget)
            .unwrap();
        assert!(lease.admits_first_proposal());
        if advance {
            fixture.chain.commit_at(6_000, Vec::new());
        } else {
            fixture.queue_clock.advance(Duration::from_secs(4));
        }
        assert!(!lease.admits_first_proposal());
        assert_eq!(fixture.queue.queued_len(), 1);
    }
}

#[test]
fn lane_original_queue_lease_preserves_same_output_across_clock_rewind_and_retires_readmission() {
    let mut fixture = Fixture::new();
    fixture.wait_for_clock();
    fixture.lane_clock.set(Duration::from_millis(5_000));
    let original = fixture.lane.build(1, 0, 1 << 20, 1_000).unwrap().unwrap();
    let reserved = fixture.lane.budget.reserved_bytes();
    fixture.lane_clock.rewind(Duration::from_millis(1));
    assert!(
        matches!(fixture.lane.build(1, 0, 1 << 20, 1_000), Err(PublicationError::Retryable(reason)) if reason == "ClockAhead")
    );
    assert_eq!(fixture.lane.budget.reserved_bytes(), reserved);
    fixture.lane_clock.advance(Duration::from_millis(1));
    let retried = fixture.lane.build(1, 0, 1 << 20, 1_000).unwrap().unwrap();
    assert_eq!(
        original.payload.as_slice().as_ptr(),
        retried.payload.as_slice().as_ptr()
    );
    let lease = &fixture.lane.payload_build.as_ref().unwrap().lease;
    assert!(
        fixture
            .source
            .lease_is_current(lease, &fixture.lane.budget)
            .unwrap()
    );
    assert!(
        !fixture
            .source
            .lease_is_current(lease, &AllocationBudget::new(1 << 20))
            .unwrap()
    );
    fixture.queue.clear_all();
    fixture
        .queue
        .push(fixture.accepted.clone(), fixture.chain.state().view())
        .unwrap();
    assert!(
        matches!(fixture.lane.finish_payload(None), Err(PublicationError::Retryable(reason)) if reason == "lane Queue admission retired"),
        "same-hash readmission must not revive the retained lane Queue lease"
    );
    let replacement = fixture.lane.build(1, 0, 1 << 20, 1_000).unwrap().unwrap();
    assert_eq!(original.payload.as_slice(), replacement.payload.as_slice());
    assert_ne!(
        original.payload.as_slice().as_ptr(),
        replacement.payload.as_slice().as_ptr()
    );
}

#[test]
fn lane_original_queue_lease_preserves_sealed_carriers_and_retires_readmission() {
    use iroha_data_model::transaction::signed::{
        SealedTransactionCommitmentPayload, SealedTransactionReveal,
        SignedSealedTransactionCommitment, compute_sealed_transaction_commitment,
    };

    for reveal in [false, true] {
        let mut fixture = Fixture::new();
        let key = KeyPair::from_seed(vec![0x71; 32], Algorithm::Ed25519);
        let signed = fixture.accepted.external().unwrap().clone();
        let salt = [0x72; 32];
        let network = fixture.chain.network_id();
        let digest = compute_sealed_transaction_commitment(&network, &signed, salt, 9);
        let carrier = if reveal {
            TransactionEntrypoint::SealedReveal(SealedTransactionReveal::new(digest, signed, salt))
        } else {
            TransactionEntrypoint::SealedCommitment(SignedSealedTransactionCommitment::sign(
                SealedTransactionCommitmentPayload::new(
                    network,
                    signed.authority().clone(),
                    digest,
                    2,
                    9,
                    None,
                ),
                key.private_key(),
            ))
        };
        let accepted = AcceptedTransaction::accept_entrypoint_at_time(
            carrier.clone(),
            &network,
            Duration::from_secs(1),
            fixture
                .chain
                .state()
                .view()
                .world()
                .parameters()
                .transaction(),
            &iroha_data_model::crypto_admission_policy::CryptoAdmissionPolicyV1::new(vec![
                iroha_crypto::Algorithm::Ed25519,
                iroha_crypto::Algorithm::Secp256k1,
            ])
            .expect("explicit current admission fixture policy"),
            Duration::from_millis(4_999),
        )
        .unwrap();
        fixture.queue.clear_all();
        fixture
            .queue
            .push(accepted.clone(), fixture.chain.state().view())
            .unwrap();
        fixture.wait_for_clock();
        fixture.lane_clock.set(Duration::from_millis(5_000));
        let original = fixture.lane.build(1, 0, 1 << 20, 1_000).unwrap().unwrap();
        let batch = LaneBatch::from_payload(original.payload.as_slice()).unwrap();
        assert_eq!(batch.transactions, vec![carrier]);

        fixture.queue.clear_all();
        fixture
            .queue
            .push(accepted, fixture.chain.state().view())
            .unwrap();
        assert!(
            matches!(fixture.lane.finish_payload(None), Err(PublicationError::Retryable(reason)) if reason == "lane Queue admission retired"),
            "same sealed carrier readmission must not revive its original Queue lease"
        );
        let replacement = fixture.lane.build(1, 0, 1 << 20, 1_000).unwrap().unwrap();
        assert_eq!(replacement.payload.as_slice(), original.payload.as_slice());
        assert_ne!(
            replacement.payload.as_slice().as_ptr(),
            original.payload.as_slice().as_ptr()
        );
    }
}
