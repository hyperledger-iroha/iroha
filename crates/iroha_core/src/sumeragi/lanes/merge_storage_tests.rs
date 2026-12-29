//! Keep local custody failures distinct from unavailable heights and malformed peer references.

use super::*;
use iroha_data_model::{
    parameter::system::SumeragiParameters, sumeragi_lanes::SumeragiLaneFrontier,
};
use iroha_model_base::topology::DataSpaceId;
use std::io;

#[derive(Debug, thiserror::Error)]
#[error("exact original lane I/O failure")]
struct OriginalFailure;
#[expect(
    clippy::struct_excessive_bools,
    reason = "Independent storage fault axes are combined by these test fixtures."
)]
struct Source {
    tip: u64,
    wait_error: bool,
    read_error: bool,
    available: bool,
    block: bool,
    kind: io::ErrorKind,
}
impl LaneBlockSource for Source {
    fn tip(
        &self,
        _: LaneId,
        _: &[u8; 32],
    ) -> Result<Option<u64>, crate::execution_attempt::ExecutionAttemptError<io::Error>> {
        if self.read_error {
            return Err(io::Error::new(self.kind, OriginalFailure).into());
        }
        Ok(Some(self.tip))
    }
    fn block(
        &self,
        _: LaneId,
        _: &[u8; 32],
        _: u64,
    ) -> Result<
        Option<CommittedLaneBlock>,
        crate::execution_attempt::ExecutionAttemptError<io::Error>,
    > {
        if self.read_error {
            return Err(io::Error::new(self.kind, OriginalFailure).into());
        }
        Ok(self.block.then_some(CommittedLaneBlock {
            block_hash: Hash32([1; 32]),
            result: Hash32([2; 32]),
            payload_len: 0,
            batch: None,
        }))
    }
    fn proposal_block(
        &self,
        lane: LaneId,
        incarnation: &[u8; 32],
        height: u64,
        _: &crate::sumeragi::lanes::ProposalReadScope,
    ) -> Result<
        Option<CommittedLaneBlock>,
        crate::execution_attempt::ExecutionAttemptError<std::io::Error>,
    > {
        self.block(lane, incarnation, height)
    }
    fn execution_block(
        &self,
        lane: LaneId,
        incarnation: &[u8; 32],
        height: u64,
        _request: &crate::sumeragi::lanes::ProposalReadScope,
    ) -> Result<
        Option<CommittedLaneBlock>,
        crate::execution_attempt::ExecutionAttemptError<std::io::Error>,
    > {
        self.block(lane, incarnation, height)
    }
    fn execution_wait_for(
        &self,
        lane: LaneId,
        incarnation: &[u8; 32],
        height: u64,
        timeout: Duration,
        _request: &crate::sumeragi::lanes::ProposalReadScope,
    ) -> Result<bool, crate::execution_attempt::ExecutionAttemptError<std::io::Error>> {
        self.wait_for(lane, incarnation, height, timeout)
    }
    fn release_cancelled_proposal_reads(&self) {}
    fn wait_for(
        &self,
        _: LaneId,
        _: &[u8; 32],
        _: u64,
        _: Duration,
    ) -> Result<bool, crate::execution_attempt::ExecutionAttemptError<io::Error>> {
        if self.wait_error {
            return Err(io::Error::new(self.kind, OriginalFailure).into());
        }
        Ok(self.available)
    }
}
fn inputs() -> (SumeragiLaneMerge, SumeragiLaneState, SumeragiLanePolicy) {
    let lane = LaneId::new(2);
    let incarnation = [9; 32];
    let merge = SumeragiLaneMerge {
        lane,
        incarnation,
        from: 1,
        to: 1,
        tip_hash: [1; 32],
        tip_result: [2; 32],
    };
    let record = SumeragiLaneRecord {
        lane,
        dataspace: DataSpaceId::new(0),
        incarnation,
        params: SumeragiParameters::default(),
        da_layout: iroha_sumeragi::availability::recommended_data_availability_layout(),
        committee: Vec::new(),
        created_at: 0,
        active_from: 2,
        closing: None,
        anchor_freshness: 16,
        merged: SumeragiLaneFrontier {
            height: 0,
            block_hash: [0; 32],
            result: [0; 32],
        },
        merged_at: 2,
        rescued: 0,
    };
    (
        merge,
        SumeragiLaneState {
            lanes: vec![record],
            ..Default::default()
        },
        SumeragiLanePolicy::for_chain(
            SumeragiParameters::default(),
            iroha_sumeragi::availability::recommended_data_availability_layout(),
        ),
    )
}
#[test]
fn wait_and_read_errors_preserve_original_io_source_including_would_block() {
    let (merge, lanes, policy) = inputs();
    for kind in [
        io::ErrorKind::InvalidData,
        io::ErrorKind::PermissionDenied,
        io::ErrorKind::WouldBlock,
    ] {
        for wait_error in [true, false] {
            let source = Source {
                tip: 1,
                wait_error,
                read_error: !wait_error,
                available: true,
                block: true,
                kind,
            };
            let MergeError::Storage(Attempt::Rejected(error)) = load(
                &[merge],
                &lanes,
                &policy,
                3,
                &source,
                Duration::ZERO,
                &crate::sumeragi::lanes::ProposalReadScope::new(),
            )
            .unwrap_err() else {
                panic!("storage is neither malformed consensus nor absent")
            };
            assert_eq!(error.kind(), kind);
            assert!(
                error
                    .get_ref()
                    .unwrap()
                    .downcast_ref::<OriginalFailure>()
                    .is_some()
            );
        }
    }
}
#[test]
fn absence_invalid_reference_and_byzantine_certified_batch_remain_distinct() {
    let (merge, lanes, policy) = inputs();
    let source = Source {
        tip: 1,
        wait_error: false,
        read_error: false,
        available: false,
        block: false,
        kind: io::ErrorKind::Other,
    };
    assert!(matches!(
        load(
            &[merge],
            &lanes,
            &policy,
            3,
            &source,
            Duration::ZERO,
            &crate::sumeragi::lanes::ProposalReadScope::new()
        ),
        Err(MergeError::Pending(_))
    ));
    let source = Source {
        available: true,
        ..source
    };
    assert!(matches!(
        load(
            &[merge],
            &lanes,
            &policy,
            3,
            &source,
            Duration::ZERO,
            &crate::sumeragi::lanes::ProposalReadScope::new()
        ),
        Err(MergeError::Pending(_))
    ));
    let source = Source {
        block: true,
        ..source
    };
    let blocks = load(
        &[merge],
        &lanes,
        &policy,
        3,
        &source,
        Duration::ZERO,
        &crate::sumeragi::lanes::ProposalReadScope::new(),
    )
    .unwrap();
    assert_eq!(blocks.len(), 1);
    assert!(blocks[0].1);
    assert!(blocks[0].2.batch.is_none());
    assert!(matches!(
        load(
            &[SumeragiLaneMerge {
                tip_hash: [7; 32],
                ..merge
            }],
            &lanes,
            &policy,
            3,
            &source,
            Duration::ZERO,
            &crate::sumeragi::lanes::ProposalReadScope::new()
        ),
        Err(MergeError::Invalid(_))
    ));
    assert_eq!(NoLanes.tip(merge.lane, &merge.incarnation).unwrap(), None);
    assert!(
        NoLanes
            .block(merge.lane, &merge.incarnation, 1)
            .unwrap()
            .is_none()
    );
    assert!(
        !NoLanes
            .wait_for(merge.lane, &merge.incarnation, 1, Duration::ZERO)
            .unwrap()
    );
}

/// The committed consensus schedule after global height `tip`: merge selection
/// reads the proposed height's block cap from it (`MergeBudget::at`), as every live chain has one.
fn schedule_after(tip: u64) -> crate::sumeragi::schedule::RetainedConsensusSchedule {
    use crate::sumeragi::schedule::{
        ChainParamsRecord, ConsensusSchedule, RetainedConsensusSchedule, ScheduledConfig,
        ScheduledSlot,
    };
    use iroha_data_model::parameter::system::{SumeragiConsensusMode, SumeragiParameters};
    let signed = crate::sumeragi::epoch::tests::genesis_fixture(
        SumeragiConsensusMode::Permissioned,
        64,
        false,
    );
    let epoch = crate::sumeragi::epoch::authenticated_genesis(&signed)
        .map(|genesis| genesis.into_parts().0)
        .expect("authenticated fixture genesis epoch");
    let params = ChainParamsRecord::from_parameters(&SumeragiParameters::default());
    let graph = ConsensusSchedule::from_owned_entries(
        (tip..=tip + 2)
            .map(|height| {
                ScheduledSlot::Ready(ScheduledConfig {
                    height,
                    epoch: epoch.clone(),
                    params,
                })
            })
            .collect(),
    )
    .expect("fixture schedule window lies inside the genesis epoch");
    RetainedConsensusSchedule::admit(&graph, &iroha_allocation::AllocationBudget::new(1 << 20))
        .expect("admit fixture schedule")
}

#[test]
fn replacement_read_bound_counts_frames_without_inputs_and_rotates_by_height() {
    let (_, mut lanes, mut policy) = inputs();
    policy.max_merge_blocks = 8;
    let mut sibling = lanes.lanes[0].clone();
    sibling.lane = LaneId::new(3);
    sibling.incarnation = [10; 32];
    lanes.lanes.push(sibling);
    let mut world = crate::state::World::new();
    world
        .set_parameter_for_testing(iroha_data_model::parameter::Parameter::Custom(
            policy.into_custom_parameter(),
        ))
        .unwrap();
    let state = State::new_for_testing(
        world,
        crate::kura::Kura::blank_kura_for_testing(),
        crate::query::store::LiveQueryStore::start_test(),
    );
    let mut next = state.world.block();
    *next.sumeragi_lanes.get_mut() = lanes;
    *next.consensus_schedule.get_mut() = schedule_after(2);
    next.commit();
    let source = Source {
        tip: 16,
        wait_error: false,
        read_error: false,
        available: true,
        block: true,
        kind: io::ErrorKind::Other,
    };
    let view = state.view();
    for (height, round, expected) in [
        (3, 0, vec![(2, 8), (3, 8)]),
        (3, 1, vec![(3, 4)]),
        (3, 2, vec![(3, 2)]),
        (3, 3, vec![(3, 1)]),
        (4, u64::MAX, vec![(2, 1)]),
    ] {
        let mut request = ProposalReadScope::for_build(round);
        let selected = propose(&view, &source, height, &mut request).unwrap();
        assert_eq!(selected.transactions, 0);
        assert_eq!(
            selected
                .merges
                .iter()
                .map(|range| (range.lane.as_u32(), range.to))
                .collect::<Vec<_>>(),
            expected
        );
    }
}

#[test]
fn final_representable_lane_height_can_be_merged_only_once() {
    let (mut merge, mut lanes, policy) = inputs();
    merge.from = u64::MAX;
    merge.to = u64::MAX;
    let source = Source {
        tip: u64::MAX,
        wait_error: false,
        read_error: false,
        available: true,
        block: true,
        kind: io::ErrorKind::Other,
    };
    let mut world = crate::state::World::new();
    world
        .set_parameter_for_testing(iroha_data_model::parameter::Parameter::Custom(
            policy.clone().into_custom_parameter(),
        ))
        .unwrap();
    let state = State::new_for_testing(
        world,
        crate::kura::Kura::blank_kura_for_testing(),
        crate::query::store::LiveQueryStore::start_test(),
    );
    for frontier in [u64::MAX - 1, u64::MAX] {
        let mut next = state.world.block();
        lanes.lanes[0].merged.height = frontier;
        *next.sumeragi_lanes.get_mut() = lanes.clone();
        *next.consensus_schedule.get_mut() = schedule_after(2);
        next.commit();
        let view = state.view();
        let mut request = ProposalReadScope::new();
        let selected = propose(&view, &source, 3, &mut request).unwrap();
        let loaded = load(
            &[merge],
            view.world().sumeragi_lanes(),
            &policy,
            3,
            &source,
            Duration::ZERO,
            &request,
        );
        if frontier == u64::MAX {
            assert!(selected.merges.is_empty());
            assert!(matches!(loaded, Err(MergeError::Invalid(_))));
        } else {
            assert_eq!(selected.merges, [merge]);
            assert_eq!(loaded.unwrap().len(), 1);
        }
    }
}

#[test]
fn held_lane_cannot_extend_its_frontier_after_retirement() {
    let (merge, mut lanes, policy) = inputs();
    let closing = &mut lanes.lanes[0];
    closing.created_at = 1;
    closing.active_from = 3;
    closing.merged_at = 3;
    closing.closing = Some(5);
    closing.anchor_freshness = 4;
    let due = closing.retirement_height().unwrap();
    assert_eq!(due, 10);
    let mut world = crate::state::World::new();
    world
        .set_parameter_for_testing(iroha_data_model::parameter::Parameter::Custom(
            policy.clone().into_custom_parameter(),
        ))
        .unwrap();
    let state = State::new_for_testing(
        world,
        crate::kura::Kura::blank_kura_for_testing(),
        crate::query::store::LiveQueryStore::start_test(),
    );
    let mut next = state.world.block();
    *next.sumeragi_lanes.get_mut() = lanes.clone();
    *next.consensus_schedule.get_mut() = schedule_after(due - 1);
    next.commit();
    let source = Source {
        tip: 1,
        wait_error: false,
        read_error: false,
        available: true,
        block: true,
        kind: io::ErrorKind::WouldBlock,
    };
    let view = state.view();
    // The retirement carrier can still consume the original certified prefix.
    let mut request = ProposalReadScope::new();
    let last = propose(&view, &source, due, &mut request).unwrap();
    assert_eq!(last.merges, [merge]);
    let loaded = load(
        &last.merges,
        &lanes,
        &policy,
        due,
        &source,
        Duration::ZERO,
        &request,
    )
    .unwrap();
    assert_eq!(loaded.len(), 1);

    // A registered settlement keeps the record visible. Neither a proposal nor
    // validation of an overdue reference may consult its tip, wait or read.
    let blocked = Source {
        wait_error: true,
        read_error: true,
        ..source
    };
    assert!(propose(&view, &blocked, due, &mut ProposalReadScope::new()).is_err());
    assert!(MergeBudget::at(view.world(), due + 1).is_some());
    let mut request = ProposalReadScope::new();
    let proposed = propose(&view, &blocked, due + 1, &mut request);
    drop(view);
    let receive = |merges: &[SumeragiLaneMerge], lanes: &SumeragiLaneState| {
        load(
            merges,
            lanes,
            &policy,
            due + 1,
            &blocked,
            Duration::ZERO,
            &request,
        )
    };
    let received = receive(&[merge], &lanes);
    assert!(
        matches!(proposed, Ok(plan) if plan.merges.is_empty())
            && matches!(received, Err(MergeError::Invalid(_))),
        "a settlement hold cannot extend the original merge window"
    );

    // Even a missing earlier lane cannot mask an invalid later reference.
    let mut sibling = lanes.lanes[0].clone();
    sibling.lane = LaneId::new(1);
    sibling.incarnation = [11; 32];
    sibling.closing = None;
    let earlier = SumeragiLaneMerge {
        lane: sibling.lane,
        incarnation: sibling.incarnation,
        ..merge
    };
    lanes.lanes.insert(0, sibling);
    assert!(matches!(
        receive(&[earlier], &lanes),
        Err(MergeError::Storage(_))
    ));
    assert!(matches!(
        receive(&[earlier, merge], &lanes),
        Err(MergeError::Invalid(_))
    ));

    // The remaining lane still gets its turn in a replacement proposal.
    let mut next = state.world.block();
    *next.sumeragi_lanes.get_mut() = lanes;
    next.commit();
    let mut replacement = ProposalReadScope::for_build(u64::MAX);
    let selected = propose(&state.view(), &source, due + 1, &mut replacement).unwrap();
    assert_eq!(selected.merges, [earlier]);
}

/// `propose` keeps the lane selection in its own text, which a reviewed model pins. The start-up
/// check of the node asks `mergeable`: both must name the same stores at each edge of the window.
#[test]
fn a_proposal_asks_exactly_the_stores_that_the_start_check_covers() {
    let (_, mut lanes, policy) = inputs();
    let record = &mut lanes.lanes[0];
    record.created_at = 1;
    record.active_from = 3;
    record.merged_at = 3;
    record.closing = Some(5);
    record.anchor_freshness = 4;
    let due = record.retirement_height().unwrap();
    let mut world = crate::state::World::new();
    world
        .set_parameter_for_testing(iroha_data_model::parameter::Parameter::Custom(
            policy.into_custom_parameter(),
        ))
        .unwrap();
    let state = State::new_for_testing(
        world,
        crate::kura::Kura::blank_kura_for_testing(),
        crate::query::store::LiveQueryStore::start_test(),
    );
    // Any store that is asked refuses, so a refused proposal is one that asked.
    let unreadable = Source {
        tip: 1,
        wait_error: true,
        read_error: true,
        available: true,
        block: true,
        kind: io::ErrorKind::Other,
    };
    let commit = |lanes: &SumeragiLaneState, height: u64| {
        let mut next = state.world.block();
        *next.sumeragi_lanes.get_mut() = lanes.clone();
        *next.consensus_schedule.get_mut() = schedule_after(height - 1);
        next.commit();
    };
    for (height, asked) in [(3, false), (4, true), (due, true), (due + 1, false)] {
        commit(&lanes, height);
        let view = state.view();
        assert!(MergeBudget::at(view.world(), height).is_some());
        let proposed = propose(&view, &unreadable, height, &mut ProposalReadScope::new());
        assert_eq!(proposed.is_err(), asked, "height {height}");
        assert_eq!(mergeable(&lanes, height).count(), usize::from(asked));
    }

    // Beside a lane that stays open. Every store has a block now, so a proposal names each lane
    // that it asks.
    let mut open = lanes.lanes[0].clone();
    open.lane = LaneId::new(1);
    open.incarnation = [11; 32];
    open.closing = None;
    let both = vec![open.lane, lanes.lanes[0].lane];
    lanes.lanes.insert(0, open);
    let readable = Source {
        wait_error: false,
        read_error: false,
        ..unreadable
    };
    for (height, expected) in [
        (3, Vec::new()),
        (4, both.clone()),
        (due, both.clone()),
        (due + 1, both[..1].to_vec()),
    ] {
        commit(&lanes, height);
        let mut request = ProposalReadScope::new();
        let proposed = propose(&state.view(), &readable, height, &mut request).unwrap();
        let merged = proposed.merges.iter().map(|merge| merge.lane);
        assert_eq!(merged.collect::<Vec<_>>(), expected, "height {height}");
        let covered = mergeable(&lanes, height).map(|record| record.lane);
        assert_eq!(covered.collect::<Vec<_>>(), expected, "height {height}");
    }
}
