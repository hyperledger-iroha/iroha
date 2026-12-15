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
