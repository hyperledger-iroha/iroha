//! Resolve a retired public instance in one original funded execution prefix.
//! The instance is only a selector. The authenticated creation, retirement and
//! merged frontier, original PoPs and local custody all come from that prefix.

use super::super::{PinnedLaneAvailability, admit_lane_authority, state_view_error};
use super::{
    HistoryCapture, HistoryScan, LaneSelection, invalid, original_history_attempt, pending,
};
use crate::{
    execution_attempt::ExecutionAttemptError as Attempt,
    state::{State, VerifiedNativeExecutionCarrier, is_stable_state_view_generation},
    sumeragi::{
        availability_schedule::AvailabilitySchedule, crypto::BlsCrypto, lanes::incarnation_instance,
    },
};
use iroha_data_model::sumeragi_lanes::{
    SumeragiLaneFrontier, SumeragiLaneMergeSection, SumeragiLaneRecord, SumeragiLaneState,
};
use iroha_model_base::topology::{DataSpaceId, LaneId};
use iroha_sumeragi::types::Hash32;
use std::{io, sync::Arc, task::Poll};

// Only scalar observations of authenticated carriers survive the first scan.
// The native schedule owner separately retains the original creation bytes and PoPs.
#[derive(Clone, Copy)]
struct Selection {
    lane: LaneId,
    incarnation: [u8; 32],
    active_from: u64,
    frontier: SumeragiLaneFrontier,
    retirement: Option<u64>,
    retired: bool,
}

impl Selection {
    fn begin(height: u64, record: &SumeragiLaneRecord) -> Option<Self> {
        // The first successor also authenticates genesis. No valid incarnation
        // can already have merged at its first observable height.
        (record.dataspace == DataSpaceId::UNIVERSAL
            && record.lane != LaneId::SINGLE
            && record.created_at == height
            && record.created_at.checked_add(2) == Some(record.active_from)
            && record.merged.height == 0)
            .then_some(Self {
                lane: record.lane,
                incarnation: record.incarnation,
                active_from: record.active_from,
                frontier: record.merged,
                retirement: record.retirement_height(),
                retired: false,
            })
    }

    fn observe(
        &mut self,
        height: u64,
        lanes: &SumeragiLaneState,
        section: Option<&SumeragiLaneMergeSection>,
    ) -> Result<(), String> {
        // Global applies merges *before* removing closing records. Include the
        // final carrier even when only a replacement is visible in its poststate.
        let mut advanced = false;
        if let Some(section) = section {
            for merge in &section.merges {
                if merge.incarnation != self.incarnation {
                    continue;
                }
                if self.retired
                    || advanced
                    || merge.lane != self.lane
                    || height <= self.active_from
                    || self.retirement.is_some_and(|end| height > end)
                    || merge.is_empty()
                    || self.frontier.height.checked_add(1) != Some(merge.from)
                {
                    return Err("invalid historical lane merge interval".into());
                }
                self.frontier = SumeragiLaneFrontier {
                    height: merge.to,
                    block_hash: merge.tip_hash,
                    result: merge.tip_result,
                };
                advanced = true;
            }
        }
        if let Some(record) = lanes
            .lane(self.lane)
            .filter(|record| record.incarnation == self.incarnation)
        {
            let frontier_mismatch = self.frontier != record.merged;
            if self.retired
                || record.dataspace != DataSpaceId::UNIVERSAL
                || record.active_from != self.active_from
                || frontier_mismatch
                || (advanced && record.merged_at != height)
                || self
                    .retirement
                    .is_some_and(|end| record.retirement_height() != Some(end))
            {
                return Err("historical lane frontier differs from certified poststate".into());
            }
            self.retirement = record.retirement_height();
        } else if !self.retired {
            // Settlement can keep the original closing record in the certified
            // poststate past its due height. Only actual absence proves removal.
            if self.retirement.is_none_or(|end| height < end)
                || (cfg!(all(test, sumeragi_core_mutation = "HC892"))
                    && self.retirement != Some(height))
            {
                return Err("historical lane disappeared before retirement".into());
            }
            self.retired = true;
        }
        Ok(())
    }
}

pub(super) struct Lookup {
    state: Arc<State>,
    crypto: Arc<BlsCrypto>,
    instance: Hash32,
    selected: Option<Selection>,
}

impl Lookup {
    pub(super) fn observe(
        &mut self,
        receipt: &VerifiedNativeExecutionCarrier,
        selector: &mut LaneSelection,
    ) -> io::Result<bool> {
        self.observe_parts(
            receipt.block().header().height().get(),
            receipt.lanes(),
            receipt.block().lane_merge(),
            selector,
        )
    }

    // Only the original prefix readers supply the certified state and executed merge.
    pub(super) fn observe_parts(
        &mut self,
        height: u64,
        lanes: &SumeragiLaneState,
        section: Option<&SumeragiLaneMergeSection>,
        selector: &mut LaneSelection,
    ) -> io::Result<bool> {
        if self.selected.is_none() {
            let Some(record) = lanes.lanes.iter().find(|record| {
                record.created_at == height
                    && incarnation_instance(
                        &*self.crypto,
                        self.state.network_id_ref(),
                        self.state.chain_id_ref().as_ref(),
                        record.lane,
                        &record.incarnation,
                    ) == self.instance
            }) else {
                return Ok(false);
            };
            self.selected = Some(
                Selection::begin(height, record)
                    .ok_or_else(|| invalid("invalid retired public lane creation"))?,
            );
            *selector = LaneSelection::new(record.lane, record.incarnation);
        }
        self.selected
            .as_mut()
            .expect("original creation")
            .observe(height, lanes, section)
            .map_err(invalid)?;
        selector.observe(height, lanes)
    }

    pub(super) fn incarnation(&self) -> Option<[u8; 32]> {
        self.selected.map(|selected| selected.incarnation)
    }

    pub(super) fn retired(&self) -> Option<(LaneId, [u8; 32], Hash32)> {
        self.selected
            .filter(|s| s.retired && s.frontier.height > 0)
            .map(|s| (s.lane, s.incarnation, self.instance))
    }
}

pub(in crate::sumeragi) struct RetiredRead {
    target: Lookup,
    capture: Option<HistoryCapture>,
    scan: Option<HistoryScan>,
}

pub(in crate::sumeragi) struct RetiredAuthority {
    pub(in crate::sumeragi) schedule: Arc<dyn AvailabilitySchedule>,
    pub(in crate::sumeragi) frontier: SumeragiLaneFrontier,
}

impl RetiredRead {
    pub(in crate::sumeragi) fn new(
        state: Arc<State>,
        crypto: Arc<BlsCrypto>,
        instance: Hash32,
    ) -> Self {
        Self {
            target: Lookup {
                state,
                crypto,
                instance,
                selected: None,
            },
            capture: None,
            scan: None,
        }
    }

    // Only retirement can be decided by a sealed historical cut. The caller
    // checks the current reader independently on every transport admission.
    pub(in crate::sumeragi) fn poll(
        &mut self,
    ) -> Result<Poll<Option<RetiredAuthority>>, Attempt<io::Error>> {
        let state = &self.target.state;
        if self.scan.is_none() {
            if self.capture.is_none() {
                let generation = state.state_view_generation();
                let view = state.try_view_once().map_err(state_view_error)?;
                self.capture = HistoryCapture::from_view(state, &view, generation)?;
            }
            let Some(capture) = self.capture.take() else {
                return Ok(Poll::Ready(None));
            };
            // The unknown identity cannot select a record. Lookup installs the
            // actual lane and incarnation only upon verifying the creation.
            match HistoryScan::open_captured(capture, LaneId::SINGLE, [0; 32]) {
                Ok(scan) => self.scan = Some(scan),
                Err((capture, error)) => {
                    self.capture = Some(capture);
                    return Err(error);
                }
            }
        }
        let scan = self.scan.as_mut().expect("original retired lookup");
        if !scan.completed {
            scan.progress(Some(&mut self.target))
                .map_err(original_history_attempt)?;
        }
        if !scan.completed {
            return Ok(Poll::Pending);
        }
        let Some((lane, _, instance)) = self.target.retired() else {
            return Ok(Poll::Ready(None));
        };
        // Later Global appends do not invalidate this immutable prefix. Rejoin
        // its exact last carrier to the installed journal before transfer.
        let state = &self.target.state;
        let generation = state.state_view_generation();
        let carrier = state.committed_block_hash_at_height(scan.height);
        if !is_stable_state_view_generation(generation, state.state_view_generation()) {
            return Err(pending("Global journal changed during historical handoff").into());
        }
        if carrier != Some(scan.carrier) || state.kura().native_consensus_gate().is_closed() {
            return Err(invalid("retired lane prefix left the committed journal").into());
        }
        let Some(super::AuthorityRead::Ready(authority)) = &scan.authority else {
            return Ok(Poll::Ready(None));
        };
        if authority.lane() != lane {
            return Err(invalid("retired authority names another lane").into());
        }
        admit_lane_authority(
            &self.target.crypto,
            authority,
            &state.ivm_execution_budget(),
        )?;
        let lane_cut_tip = scan.lane_cut_tip();
        let authority = self
            .scan
            .take()
            .expect("completed scan")
            .finish()
            .expect("verified authority");
        Ok(Poll::Ready(Some(RetiredAuthority {
            schedule: Arc::new(PinnedLaneAvailability {
                instance,
                authority,
                lane_cut_tip,
            }),
            frontier: self
                .target
                .selected
                .expect("authenticated retired frontier")
                .frontier,
        })))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use iroha_data_model::sumeragi_lanes::SumeragiLaneMerge;

    #[test]
    fn selection_rejects_gaps_private_records_and_post_retirement_merges() {
        let mut record = SumeragiLaneRecord {
            da_layout: iroha_sumeragi::availability::recommended_data_availability_layout(),
            lane: LaneId::new(16),
            dataspace: DataSpaceId::new(9),
            incarnation: [4; 32],
            params: Default::default(),
            committee: Vec::new(),
            created_at: 1,
            active_from: 3,
            closing: Some(5),
            anchor_freshness: 4,
            merged: SumeragiLaneFrontier::default(),
            merged_at: 3,
            rescued: 0,
        };
        assert!(Selection::begin(1, &record).is_none());
        record.dataspace = DataSpaceId::UNIVERSAL;
        assert!(Selection::begin(3, &record).is_none());
        let mut selection = Selection::begin(1, &record).unwrap();
        let mut live = SumeragiLaneState {
            lanes: vec![record.clone()],
            ..Default::default()
        };
        selection.observe(3, &live, None).unwrap();
        live.lanes[0].merged.result[0] ^= 1;
        assert!(selection.observe(4, &live, None).is_err());
        live.lanes[0].merged = record.merged;
        live.lanes[0].merged.block_hash[0] ^= 1;
        assert!(selection.observe(4, &live, None).is_err());
        let gone = SumeragiLaneState::default();
        assert!(selection.observe(9, &gone, None).is_err());
        let mut section = SumeragiLaneMergeSection {
            merges: vec![SumeragiLaneMerge {
                lane: record.lane,
                incarnation: record.incarnation,
                from: 2,
                to: 2,
                tip_hash: [7; 32],
                tip_result: [8; 32],
            }],
            ..Default::default()
        };
        assert!(selection.observe(10, &gone, Some(&section)).is_err());
        section.merges[0].from = 1;
        let mut held = selection;
        live.lanes[0] = record;
        held.observe(10, &live, None).unwrap();
        assert!(!held.retired);
        assert!(held.observe(11, &live, Some(&section)).is_err());
        held.observe(11, &live, None).unwrap();
        assert!(
            held.observe(12, &gone, None).is_ok() && held.retired,
            "a certified release after the scheduled height must retire the held lane"
        );
        assert!(held.observe(13, &live, None).is_err());
        selection.observe(10, &gone, Some(&section)).unwrap();
        assert!(selection.retired);
        assert_eq!(selection.frontier.height, 2);
        section.merges[0].from = 3;
        section.merges[0].to = 3;
        assert!(selection.observe(11, &gone, Some(&section)).is_err());
    }
}
