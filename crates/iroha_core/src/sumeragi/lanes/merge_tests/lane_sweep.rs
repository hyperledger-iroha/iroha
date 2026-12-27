//! Deterministic lane sweep (`specs/sumeragi_lanes.md` §0): every global validator executes every
//! merged transaction, so the global chain executes at most its input slots per block whatever
//! the lane count. Lanes move admission and certification off the global chain; they never raise
//! its execution ceiling, and the ceiling never loses or rejects lane work.

use iroha_data_model::crypto_admission_policy::CryptoAdmissionPolicyV1;
use iroha_primitives::time::TimeSource;

use super::*;
use crate::sumeragi::{
    lanes::{ProposalReadScope, work::GlobalBlockWork},
    test_chain::Signers,
};

/// The `index`-th fixed lane of the sweep (the fixture's lane first).
fn sweep_lane(index: usize) -> LaneId {
    LaneId::new(LANE.as_u32() + u32::try_from(index).expect("small"))
}

/// The account whose transactions route to [`sweep_lane`] `index`.
fn sweep_user(index: usize) -> KeyPair {
    if index == 0 {
        lane_user()
    } else {
        key(0x60 + u8::try_from(index).expect("small"))
    }
}

/// `lanes` fixed lanes, each with its own routed account; anchors stay fresh across the sweep.
fn sweep_policy(lanes: usize) -> SumeragiLanePolicy {
    let base = policy();
    let committee = base.fixed[0].committee.clone();
    SumeragiLanePolicy {
        anchor_freshness: 16,
        fixed: (0..lanes)
            .map(|index| SumeragiFixedLane {
                lane: sweep_lane(index),
                dataspace: DataSpaceId::new(0),
                committee: committee.clone(),
            })
            .collect(),
        routes: (0..lanes)
            .map(|index| SumeragiLaneRoute {
                lane: sweep_lane(index),
                account: Some(AccountId::new(sweep_user(index).public_key().clone()).to_string()),
                instruction: None,
            })
            .collect(),
        ..base
    }
}

#[test]
fn recovered_lane_waits_for_its_own_merge_before_certifying_more_work() {
    use crate::{
        queue::Queue,
        sumeragi::lanes::{
            executor::AnchorSource, global::QueueLaneTransactions, lane_genesis_hash,
            lane_height_config,
        },
    };

    let mut fixture = Fixture::start_with_policy_and_configure(sweep_policy(3), |_| {});
    fixture.chain.commit(Vec::new());
    fixture.chain.commit(Vec::new());
    let state = Arc::clone(fixture.chain.state());
    let record = fixture.record();
    // Five unmerged frames already consume five rotations of three lanes
    // within the sixteen-height freshness window.
    for height in 1..=5 {
        let tx = fixture.log(&lane_user(), &format!("pending {height}"), GENESIS_MS - 1);
        fixture.certify(height, 3, vec![tx]);
    }
    let (_, time) = TimeSource::new_mock(Duration::from_millis(GENESIS_MS + 30_000));
    let queue = Arc::new(Queue::test(Default::default(), &time));
    let pending = TransactionEntrypoint::External(fixture.log(
        &lane_user(),
        "original behind the frontier",
        GENESIS_MS - 1,
    ));
    let accepted = AcceptedTransaction::new_unchecked_entrypoint(Cow::Owned(pending.clone()));
    queue.push_with_lane_with_state(accepted, &state).unwrap();
    let charge = queue.retained_bytes();
    assert!(charge > 0);
    let source = Arc::new(QueueLaneTransactions::new(
        &record,
        Arc::clone(&queue),
        Arc::clone(&state),
        time.clone(),
    ));
    let anchors = Arc::new(GlobalAnchors::new(
        Arc::clone(&state),
        Arc::new(AppliedWatch::new(3, Some(fixture.anchor(3)))),
    ));
    let tip = Some((3, fixture.anchor(3)));
    assert_eq!(anchors.proposal_tip(&record, 5).unwrap(), tip);
    let sibling = fixture.record_of(sweep_lane(1));
    assert_eq!(anchors.proposal_tip(&sibling, 1).unwrap(), tip);
    let mut foreign = record.clone();
    foreign.incarnation[0] ^= 1;
    assert_eq!(anchors.proposal_tip(&foreign, 1).unwrap(), None);
    let network = fixture.chain.network_id();
    let mut lane = LaneExecutor::begin_recover(
        (
            record.clone(),
            lane_height_config(&record).unwrap(),
            fixture.stores.instance(LANE, &record.incarnation),
        ),
        (
            Arc::clone(&anchors),
            StatelessChecks::new(network),
            Some(source),
        ),
        lane_genesis_hash(&network, &record),
        fixture.stores.store(LANE, &record.incarnation).unwrap(),
        Arc::clone(&fixture.crypto),
        state.ivm_execution_budget(),
        time,
    )
    .complete()
    .unwrap_or_else(|(_, error)| panic!("recover original unmerged frames: {error}"));
    for view in [0, 1] {
        assert!(
            lane.build(6, view, 1 << 20, 1_000).unwrap().is_none(),
            "a fresh lane frame must wait for its original merge frontier"
        );
        assert_eq!(queue.queued_len(), 1);
        assert_eq!(queue.retained_bytes(), charge);
    }
    fixture.chain.commit_entrypoints(Vec::new());
    assert_eq!(fixture.record().merged.height, 5);
    assert_eq!(anchors.proposal_tip(&sibling, 6).unwrap(), None);
    let resumed = lane.build(6, 1, 1 << 20, 1_000).unwrap().unwrap();
    let batch = LaneBatch::from_payload(resumed.payload.as_slice()).unwrap();
    assert_eq!(batch.anchor_height, 4);
    assert_eq!(batch.transactions, [pending]);
    assert!(!resumed.admission.defer_reservation());
    assert_eq!(queue.queued_len(), 1);
    assert_eq!(queue.retained_bytes(), charge);
}

#[test]
fn saturated_lane_prefix_keeps_ready_global_inputs_in_the_same_block() {
    use crate::{queue::Queue, sumeragi::lanes::global::QueueLaneTransactions};

    let mut fixture = Fixture::start_with_policy_and_configure(sweep_policy(3), |_| {});
    fixture.chain.commit(Vec::new());
    fixture.chain.commit(Vec::new());
    let state = fixture.chain.state().clone();
    let (_, time) = TimeSource::new_mock(Duration::from_millis(GENESIS_MS + 3_000));
    let queue = Arc::new(Queue::test(Default::default(), &time));
    let lane = QueueLaneTransactions::new(
        &fixture.record(),
        queue.clone(),
        state.clone(),
        time.clone(),
    );
    let capacity = block_capacity(&state.world_view());
    assert_eq!(capacity, 11);
    let admit = |key: &KeyPair, i: usize| {
        let tx = fixture.log(key, &format!("saturated input {i}"), GENESIS_MS - 1);
        let entry = TransactionEntrypoint::External(tx);
        let accepted = AcceptedTransaction::new_unchecked_entrypoint(Cow::Owned(entry.clone()));
        queue.push_with_lane_with_state(accepted, &state).unwrap();
        entry
    };
    let carried: Vec<_> = (0..capacity).map(|i| admit(&lane_user(), i)).collect();
    let original = |scope: &mut ProposalReadScope| {
        scope
            .reserve_direct_inputs(&queue, &state.view(), 4, time.now())
            .unwrap();
    };
    let mut empty = ProposalReadScope::new();
    let future = fixture.log(&other_user(), "future direct input", GENESIS_MS + 3_001);
    queue
        .push_with_lane_with_state(
            AcceptedTransaction::new_unchecked_entrypoint(Cow::Owned(
                TransactionEntrypoint::External(future),
            )),
            &state,
        )
        .unwrap();
    original(&mut empty);
    assert_eq!(empty.direct_inputs, Some(0));
    let direct: Vec<_> = (0..4).map(|i| admit(&other_user(), i)).collect();
    let mut request = ProposalReadScope::new();
    original(&mut request);
    // A previous selection looked past the direct rows. A suffix of new
    // lane work alone would fill the remaining three slots by count.
    drop(
        queue
            .pending_input_window(&state.view(), payload::queue_scan_limit(capacity), capacity)
            .unwrap(),
    );
    for i in capacity..capacity + 3 {
        admit(&lane_user(), i);
    }
    let (first, lease) = lane
        .candidates(
            4,
            usize::MAX,
            &BTreeSet::new(),
            &state.ivm_execution_budget(),
        )
        .unwrap();
    assert_eq!(
        first.len(),
        8,
        "fresh lanes must leave a fair share for ready Global inputs"
    );
    assert_eq!(first, carried[..8]);
    assert!(
        lane.lease_is_current(&lease, &state.ivm_execution_budget())
            .unwrap()
    );
    fixture.certify_entrypoints(1, 3, first);
    fixture.certify_entrypoints(2, 3, carried[8..].to_vec());

    // The older request retains its original all-lane offer even after new admissions.
    original(&mut empty);
    let choose =
        |scope: &mut ProposalReadScope| propose(&state.view(), &*fixture.stores, 4, scope).unwrap();
    assert_eq!(choose(&mut empty).transactions, capacity);
    let merges = choose(&mut request);
    assert_eq!(
        merges.transactions, 8,
        "optional lane frames must not starve the direct FIFO"
    );
    assert_eq!(merges.merges[0].to, 1);
    let selected = payload::select_with_input_limit(
        &state.view(),
        &queue,
        usize::MAX,
        capacity,
        &merges,
        time.now(),
    )
    .unwrap();
    assert_eq!(selected.transactions.len() + merges.transactions, capacity);
    for (resident, expected) in selected.transactions.iter().zip(&direct) {
        assert_eq!(resident.entrypoint(), expected);
    }
    queue.clear_all();
    original(&mut request);
    assert_eq!(choose(&mut request).merges, merges.merges);
    let mut fresh = ProposalReadScope::new();
    original(&mut fresh);
    assert_eq!(choose(&mut fresh).transactions, capacity);
}

#[test]
fn ready_rescue_shares_the_direct_budget_only_after_the_parent_cutoff() {
    use crate::queue::Queue;

    let mut fixture = Fixture::start_with_policy_and_configure(sweep_policy(3), |_| {});
    fixture.chain.commit(Vec::new());
    fixture.chain.commit(Vec::new());
    let state = fixture.chain.state();
    let created = GENESIS_MS + 1;
    let (_, time) = TimeSource::new_mock(Duration::from_millis(created));
    let queue = Queue::test(Default::default(), &time);
    let entry = TransactionEntrypoint::External(fixture.log(&lane_user(), "stalled", created));
    queue
        .push_with_lane_with_state(
            AcceptedTransaction::new_unchecked_entrypoint(Cow::Owned(entry)),
            state,
        )
        .unwrap();
    let view = state.view();
    let budget = MergeBudget::at(view.world(), 4).unwrap();
    assert_eq!(budget.direct_scan_limit().get(), 44);
    let (pending, _) = queue
        .bounded_lane_inputs(&view, budget.direct_scan_limit(), Default::default())
        .unwrap();
    let routing = crate::sumeragi::lanes::routing::RoutingSnapshot::of(&view).unwrap();
    let mut inputs = routing.inputs(view.world());
    let cadence = view.world().parameters().sumeragi().block_cadence_ms.get();
    inputs.ledger_time_ms = created + 2 * inputs.policy.unwrap().anchor_freshness * cadence;
    assert_eq!(
        budget
            .direct_share(&inputs, 4, &pending, time.now(), &mut Default::default())
            .unwrap(),
        0
    );
    inputs.ledger_time_ms += 1;
    assert_eq!(
        budget
            .direct_share(&inputs, 4, &pending, time.now(), &mut Default::default())
            .unwrap(),
        1
    );
}

/// One row of the sweep table.
#[derive(Debug, PartialEq, Eq)]
struct SweepRow {
    lanes: usize,
    inputs: usize,
    capacity: usize,
    blocks: usize,
    merged: u64,
}

/// The leader's proposal at the next height: the lane frames `propose` reserves first, then as
/// many of `own` as the remaining input slots hold. Returns the proposal and the slots it uses.
fn propose_next(
    fixture: &Fixture,
    own: &[SignedTransaction],
    capacity: usize,
) -> (SignedBlock, usize) {
    let height = fixture.chain.height() + 1;
    let view = fixture.chain.state().view();
    let merges = propose(
        &view,
        &*fixture.stores,
        height,
        &mut ProposalReadScope::new(),
    )
    .expect("lane storage");
    assert!(merges.transactions <= capacity, "lane frames fit the block");
    let own = &own[..own.len().min(capacity - merges.transactions)];
    let parent = view
        .latest_block()
        .expect("parent history read completes")
        .expect("parent");
    let cadence = Duration::from_millis(
        view.world()
            .consensus_schedule()
            .ready(height)
            .expect("the schedule authorizes the next height")
            .params
            .block_time_ms,
    );
    let block_time = own
        .iter()
        .map(|tx| tx.creation_time() + Duration::from_millis(1))
        .fold(
            (parent.header().creation_time() + cadence)
                .max(Duration::from_millis(merges.time_floor_ms)),
            Duration::max,
        );
    let (_, time_source) = TimeSource::new_mock(block_time);
    let parameters = view.world().parameters().transaction();
    let admission = CryptoAdmissionPolicyV1::new(vec![Algorithm::Ed25519])
        .expect("the sweep signs with Ed25519");
    let accepted = own
        .iter()
        .map(|tx| {
            AcceptedTransaction::accept_with_time_source(
                tx.clone(),
                &fixture.chain.network_id(),
                Duration::from_secs(1),
                parameters,
                &admission,
                &time_source,
            )
            .expect("the sweep transaction is accepted")
        })
        .collect::<Vec<_>>();
    drop(view);
    let proposal = payload::assemble_with_merges(
        fixture.chain.state(),
        Assembly {
            parent: &parent,
            view: 0,
            cadence,
            proposed_time: Duration::ZERO,
        },
        &accepted,
        &merges,
    )
    .expect("assembly");
    (proposal, merges.transactions + own.len())
}

/// Commit `load(capacity)` transactions spread round-robin over lane 0 and `lanes` fixed lanes,
/// each lane certifying one transaction per lane block ahead of the global chain, and drain them.
fn sweep(lanes: usize, load: impl FnOnce(usize) -> usize) -> SweepRow {
    let mut fixture = Fixture::start_with_policy_and_configure(sweep_policy(lanes), |config| {
        for index in 1..lanes {
            let id = AccountId::new(sweep_user(index).public_key().clone());
            let (id, value) = Account::new(id.clone()).build(&id).into_key_value();
            config.world.accounts.insert(id, value);
        }
    });
    fixture.chain.commit(Vec::new());
    fixture.chain.commit(Vec::new());
    assert_eq!(fixture.chain.height(), 3);
    let capacity = block_capacity(&fixture.chain.state().world_view());
    let total = load(capacity);
    let wire_limit = fixture
        .chain
        .state()
        .view()
        .world()
        .parameters()
        .block()
        .execution_output()
        .max_executed_wire_bytes;
    let mut own = Vec::new();
    let mut carried = vec![Vec::new(); lanes];
    for index in 0..total {
        let created = GENESIS_MS - 5_000 + u64::try_from(index).expect("small");
        match index % (lanes + 1) {
            0 => own.push(fixture.log(&other_user(), &format!("own {index}"), created)),
            carrier => carried[carrier - 1].push(fixture.log(
                &sweep_user(carrier - 1),
                &format!("lane {carrier} {index}"),
                created,
            )),
        }
    }
    for (index, transactions) in carried.iter().enumerate() {
        for (height, transaction) in (1..).zip(transactions) {
            fixture.certify_entrypoints_on(
                sweep_lane(index),
                height,
                3,
                vec![TransactionEntrypoint::External(transaction.clone())],
            );
        }
    }
    let mut blocks = 0;
    let mut merged = 0;
    let mut executed = 0;
    loop {
        let pending = own
            .iter()
            .filter(|tx| !fixture.committed(tx))
            .cloned()
            .collect::<Vec<_>>();
        let remaining = carried
            .iter()
            .flatten()
            .filter(|tx| !fixture.committed(tx))
            .count()
            + pending.len();
        if remaining == 0 {
            break;
        }
        assert!(blocks < total, "the sweep drains");
        let (proposal, slots) = propose_next(&fixture, &pending, capacity);
        assert!(slots <= capacity, "{slots} slots above {capacity}");
        // The pending execution borrows the chain until it publishes.
        let block = {
            let mut execution = fixture
                .chain
                .begin_proposal(proposal, iroha_sumeragi::types::ControlWitness::default())
                .unwrap_or_else(|error| panic!("every swept global block executes\n{error}"));
            execution
                .publish(Signers::Quorum)
                .expect("the executed block publishes")
        };
        let work = GlobalBlockWork::of(block.block());
        assert!(
            work.total_inputs() <= u64::try_from(capacity).expect("small"),
            "a global block executes at most its input slots"
        );
        let (wire, _) = block
            .block()
            .executed_block_wire_identity()
            .expect("executed wire");
        assert!(wire <= wire_limit, "{wire} bytes above {wire_limit}");
        for index in 0..block.block().network_entrypoint_count() {
            let (_, output) = block
                .block()
                .network_execution_output_at(u32::try_from(index).expect("small"))
                .expect("every input has an output");
            assert!(output.result().is_ok(), "no swept input is rejected");
        }
        merged += work.total_inputs() - work.inputs.get(&GLOBAL_LANE).copied().unwrap_or(0);
        executed += work.total_inputs();
        blocks += 1;
    }
    assert_eq!(
        executed,
        u64::try_from(total).expect("small"),
        "every input executes exactly once"
    );
    SweepRow {
        lanes,
        inputs: total,
        capacity,
        blocks,
        merged,
    }
}

#[test]
fn lane_count_never_raises_the_global_execution_ceiling() {
    let mut rows = Vec::new();
    for lanes in [0, 1, 2, 4] {
        // Fixed load: three blocks of work, however many lanes carry it.
        let fixed = sweep(lanes, |capacity| 3 * capacity);
        // Proportional load: one block of work per carrier (lane 0 and each lane).
        let proportional = sweep(lanes, |capacity| capacity * (lanes + 1));
        for row in [fixed, proportional] {
            assert_eq!(
                row.blocks,
                row.inputs.div_ceil(row.capacity),
                "the global blocks needed depend on the work alone, not on the lane count"
            );
            rows.push(row);
        }
    }
    println!("lanes inputs slots/block blocks merged");
    for row in &rows {
        println!(
            "{:>5} {:>6} {:>11} {:>6} {:>6}",
            row.lanes, row.inputs, row.capacity, row.blocks, row.merged
        );
    }
    assert!(
        rows.iter().all(|row| (row.lanes == 0) == (row.merged == 0)),
        "lanes carry work exactly when they exist"
    );
}
