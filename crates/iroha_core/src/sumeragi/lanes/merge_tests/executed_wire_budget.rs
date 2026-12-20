//! Merged lane work within the executed-wire limit (`specs/sumeragi_lanes.md` §4.2): a global
//! block's input slots bound its merged bytes, so certified lane frames that together exceed the
//! executed-wire room merge across later global blocks instead of halting the chain.

use iroha_data_model::parameter::{ExecutionOutputPolicyV1, system::BlockParameter};

use super::*;
use crate::sumeragi::test_chain::Signers;

const MIB: u64 = 1024 * 1024;
/// Executed-wire limit of the fixture: room for one bulky frame next to a full proposal.
const WIRE_LIMIT: u64 = 40 * MIB;
/// Message bytes of one bulky lane transaction.
const BULKY_BYTES: usize = 6 * 1024 * 1024;
/// Bulky frames certified ahead of the global chain: more than the executed-wire limit holds.
const FRAMES: u64 = 8;

/// A genesis output profile whose executed-wire limit leaves room for one bulky frame.
fn output_policy() -> ExecutionOutputPolicyV1 {
    let policy = ExecutionOutputPolicyV1 {
        max_outputs: 8_192,
        max_total_output_bytes: 16 * MIB,
        max_executed_wire_bytes: WIRE_LIMIT,
        ..ExecutionOutputPolicyV1::bootstrap()
    };
    policy.validate().expect("finite fixture output profile");
    policy
}

/// The lane fixture with [`output_policy`]; anchors stay fresh across every bulky frame.
fn bulky_fixture() -> Fixture {
    let fixture = Fixture::start_with_policy_and_configure(
        SumeragiLanePolicy {
            anchor_freshness: 16,
            ..policy()
        },
        |config| {
            config
                .genesis_parameters
                .push(Parameter::Block(BlockParameter::ExecutionOutput(
                    output_policy(),
                )));
        },
    );
    assert_eq!(fixture.record().active_from, 3);
    fixture
}

/// A lane transaction of [`BULKY_BYTES`] message bytes.
fn bulky(fixture: &Fixture, index: u8, created_ms: u64) -> SignedTransaction {
    let mut text = vec![b'a' + index; BULKY_BYTES];
    text[0] = b'#';
    fixture.chain.sign(
        &lane_user(),
        [InstructionBox::from(Log::new(
            Level::TRACE,
            String::from_utf8(text).expect("ASCII"),
        ))],
        created_ms,
    )
}

fn budget_at(fixture: &Fixture, height: u64) -> MergeBudget {
    MergeBudget::at(fixture.chain.state().view().world(), height).expect("scheduled height")
}

#[test]
fn frame_cost_takes_inputs_or_bytes_in_slots_whichever_is_larger() {
    let budget = MergeBudget::new(11, 11 * 10_000);
    assert_eq!(budget.slot_bytes, 10_000);
    assert_eq!(
        budget.frame_cost(0, 50_000),
        0,
        "a frame without inputs adds no bytes"
    );
    assert_eq!(
        budget.frame_cost(3, 0),
        3,
        "small inputs take one slot each"
    );
    let overhead = MERGED_INPUT_OVERHEAD_BYTES;
    assert_eq!(budget.frame_cost(1, 50_000 - overhead), 5);
    assert_eq!(budget.frame_cost(1, 50_001 - overhead), 6);
    // Each input's fixed overhead counts toward the frame's bytes.
    assert_eq!(
        MergeBudget::new(11, 11 * 1000).frame_cost(3, 0),
        4,
        "three inputs of overhead alone exceed three slots of 1000 bytes"
    );
    // Saturated bytes still count in whole slots.
    assert_eq!(
        budget.frame_cost(1, u64::MAX),
        usize::try_from(u64::MAX.div_ceil(10_000)).unwrap_or(usize::MAX)
    );
    // No room at all: every frame with inputs takes more slots than any block has.
    let empty = MergeBudget::new(11, 10);
    assert_eq!(empty.slot_bytes, 0);
    assert_eq!(empty.frame_cost(1, 0), usize::MAX);
    assert_eq!(empty.frame_cost(0, 0), 0);
    assert_eq!(MergeBudget::new(0, 1 << 30).slot_bytes, 0);
}

#[test]
fn bulky_lane_frames_merge_across_global_blocks_within_the_executed_wire_limit() {
    let mut fixture = bulky_fixture();
    fixture.chain.commit(Vec::new());
    fixture.chain.commit(Vec::new());
    assert_eq!(fixture.chain.height(), 3);
    let capacity = block_capacity(&fixture.chain.state().world_view());
    assert!(
        capacity >= usize::try_from(FRAMES).unwrap(),
        "the input count alone admits every frame in one block: {capacity}"
    );
    assert!(
        FRAMES * u64::try_from(BULKY_BYTES).unwrap() > WIRE_LIMIT,
        "the frames together exceed the executed-wire limit"
    );
    let transactions = (0..FRAMES)
        .map(|frame| {
            let index = u8::try_from(frame).unwrap();
            bulky(&fixture, index, GENESIS_MS - 100 + u64::from(index))
        })
        .collect::<Vec<_>>();
    for (height, transaction) in (1..).zip(&transactions) {
        fixture.certify(height, 3, vec![transaction.clone()]);
    }
    for merged in 1..=FRAMES {
        let proposal = fixture.chain.proposal(None, Vec::new());
        // The pending execution borrows the chain until it publishes.
        let block = {
            let mut executed = match fixture
                .chain
                .begin_proposal(proposal, iroha_sumeragi::types::ControlWitness::default())
            {
                Ok(executed) => executed,
                Err(error) => panic!(
                    "every global block merging lane work executes within the executed-wire limit\n{error}"
                ),
            };
            executed
                .publish(Signers::Quorum)
                .expect("the executed block publishes")
        };
        assert_eq!(block.block().merged_entrypoint_count(), 1);
        let (wire, _) = block
            .block()
            .executed_block_wire_identity()
            .expect("executed wire");
        assert!(wire <= WIRE_LIMIT, "{wire} bytes above {WIRE_LIMIT}");
        assert_eq!(fixture.record().merged.height, merged);
    }
    for transaction in &transactions {
        assert!(fixture.committed(transaction), "every bulky input executes");
    }
}

#[test]
fn expansion_refuses_merged_bytes_beyond_the_block_input_slots() {
    let mut fixture = bulky_fixture();
    fixture.chain.commit(Vec::new());
    fixture.chain.commit(Vec::new());
    let created = GENESIS_MS - 100;
    let first = bulky(&fixture, 0, created);
    let second = bulky(&fixture, 1, created + 1);
    fixture.certify(1, 3, vec![first]);
    let tip = fixture.certify(2, 3, vec![second]);
    let record = fixture.record();
    let result_at = |height| {
        fixture
            .stores
            .block(LANE, &record.incarnation, height)
            .expect("lane storage")
            .expect("certified frame")
            .result
            .0
    };
    let one = SumeragiLaneMerge {
        lane: LANE,
        incarnation: record.incarnation,
        from: 1,
        to: 1,
        tip_hash: fixture
            .stores
            .block(LANE, &record.incarnation, 1)
            .expect("lane storage")
            .expect("certified frame")
            .block_hash
            .0,
        tip_result: result_at(1),
    };
    let both = SumeragiLaneMerge {
        to: 2,
        tip_hash: tip.0,
        tip_result: result_at(2),
        ..one
    };
    let expand_with = |merge: SumeragiLaneMerge, floor: u64| {
        expand(
            fixture.chain.state(),
            &fixture.proposal(&[merge], floor),
            &*fixture.stores,
            Duration::ZERO,
            &mut crate::sumeragi::lanes::ProposalReadScope::new(),
        )
    };
    let budget = budget_at(&fixture, 4);
    let frame = fixture
        .stores
        .block(LANE, &record.incarnation, 1)
        .expect("lane storage")
        .expect("certified frame");
    let cost = budget.frame_cost(1, u64::from(frame.payload_len));
    assert!(
        cost <= budget.capacity && 2 * cost > budget.capacity,
        "one bulky frame fits a global block and two do not: {cost} of {budget:?}"
    );
    let single = expand_with(one, created + 1);
    assert!(single.is_ok(), "one bulky frame fits: {:?}", single.err());
    drop(single);
    let pair = expand_with(both, created + 2);
    assert!(
        matches!(pair, Err(MergeError::Invalid(_))),
        "two bulky frames exceed the input slots of one global block"
    );
    // The leader proposes the frame that fits and leaves the other for the next block.
    let proposed = propose(
        &fixture.chain.state().view(),
        &*fixture.stores,
        fixture.chain.height() + 1,
        &mut crate::sumeragi::lanes::ProposalReadScope::new(),
    )
    .expect("lane storage");
    assert_eq!(proposed.merges, vec![one]);
    assert_eq!(proposed.transactions, cost);
}

#[test]
fn a_fresh_frame_too_large_for_any_global_block_is_merged_without_effect() {
    let mut fixture = bulky_fixture();
    fixture.chain.commit(Vec::new());
    fixture.chain.commit(Vec::new());
    // Two bulky inputs in one certified frame exceed the room of an otherwise empty block.
    let created = GENESIS_MS - 100;
    let oversized = [bulky(&fixture, 0, created), bulky(&fixture, 1, created + 1)];
    fixture.certify(1, 3, oversized.to_vec());
    let small = fixture.log(&lane_user(), "after the oversized frame", created + 2);
    fixture.certify(2, 3, vec![small.clone()]);
    let budget = budget_at(&fixture, 4);
    let frame = fixture
        .stores
        .block(LANE, &fixture.record().incarnation, 1)
        .expect("lane storage")
        .expect("certified frame");
    let batch = frame.batch.as_ref().expect("a lane batch");
    assert!(
        budget.frame_cost(batch.transactions.len(), u64::from(frame.payload_len)) > budget.capacity
    );
    fixture.chain.commit(Vec::new());
    let merged = fixture.chain.committed(4);
    assert_eq!(
        fixture.record().merged.height,
        2,
        "an oversized frame does not stall its lane"
    );
    assert_eq!(merged.block().merged_entrypoint_count(), 1);
    for transaction in &oversized {
        assert!(
            !fixture.committed(transaction),
            "an oversized frame has no effect"
        );
    }
    assert!(fixture.committed(&small), "the next frame executes");
}

#[test]
fn native_lane_queue_bounds_a_frame_by_its_merged_slot_cost() {
    use super::super::super::global::QueueLaneTransactions;
    use crate::queue::Queue;
    use iroha_primitives::time::TimeSource;

    let mut fixture = bulky_fixture();
    fixture.chain.commit(Vec::new());
    fixture.chain.commit(Vec::new());
    let state = Arc::clone(fixture.chain.state());
    let (_, clock) = TimeSource::new_mock(Duration::from_millis(GENESIS_MS + 3_000));
    let queue = Arc::new(Queue::test(Default::default(), &clock));
    let lane = QueueLaneTransactions::new(
        &fixture.record(),
        Arc::clone(&queue),
        Arc::clone(&state),
        clock,
    );
    let budget = state.ivm_execution_budget();
    // Two bulky transactions fit the queue's retained-byte budget, not one global block.
    let expected = (0..2)
        .map(|index| bulky(&fixture, index, GENESIS_MS - 10 + u64::from(index)))
        .map(TransactionEntrypoint::External)
        .collect::<Vec<_>>();
    for tx in &expected {
        let accepted = AcceptedTransaction::new_unchecked_entrypoint(Cow::Owned(tx.clone()));
        queue.push_with_lane_with_state(accepted, &state).unwrap();
    }
    let (first, lease) = lane
        .candidates(4, usize::MAX, &BTreeSet::new(), &budget)
        .unwrap();
    assert_eq!(
        first,
        expected[..1],
        "a lane frame carries no more bytes than one global block merges"
    );
    assert!(lane.lease_is_current(&lease, &budget).unwrap());
    fixture.certify_entrypoints(1, 3, first);
    let frame = fixture
        .stores
        .block(LANE, &fixture.record().incarnation, 1)
        .expect("lane storage")
        .expect("certified frame");
    let batch = frame.batch.as_ref().expect("a lane batch");
    assert!(budget_at(&fixture, 4).slots(&frame, batch).is_some());
    let merged = fixture.chain.commit_entrypoints(Vec::new());
    assert_eq!(merged.block().merged_entrypoint_count(), 1);
    assert_eq!(fixture.record().merged.height, 1);
}
