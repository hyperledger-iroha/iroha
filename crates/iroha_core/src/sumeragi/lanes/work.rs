//! The global work of one committed global block (`specs/sumeragi_lanes.md` §0, §8).
//!
//! Every global validator executes every merged transaction, so lanes add no execution
//! capacity: the inputs a global block executes, by the lane that carried them, and the lane
//! blocks it merges measure the global chain's load, not the lane count. The work is read from
//! the committed executed block alone, so a speculative execution attempt never counts.

use std::collections::BTreeMap;

use iroha_data_model::block::SignedBlock;
use iroha_model_base::topology::LaneId;

use super::routing::GLOBAL_LANE;
use crate::state::WorldReadOnly;

/// The work one committed global block did.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct GlobalBlockWork {
    /// Executed inputs by carrying lane: the block's own under lane `0`, each merged input under
    /// the lane its execution context names.
    pub inputs: BTreeMap<LaneId, u64>,
    /// Lane blocks merged, by lane, stale and no-effect ones included: each moved its lane's
    /// merged frontier.
    pub merged_frames: BTreeMap<LaneId, u64>,
}

impl GlobalBlockWork {
    /// The work of the executed `block`. The merged inputs are its trailing
    /// [`SignedBlock::merged_entrypoint_count`] entrypoints, whose execution contexts align
    /// with them one to one.
    #[must_use]
    pub fn of(block: &SignedBlock) -> Self {
        let mut work = Self::default();
        let total = block.network_entrypoint_count();
        let merged = block.merged_entrypoint_count();
        let own = total.saturating_sub(merged);
        if own > 0 {
            work.inputs
                .insert(GLOBAL_LANE, u64::try_from(own).unwrap_or(u64::MAX));
        }
        if let Some(context) = block.execution_context() {
            let first = context.external.len().saturating_sub(merged);
            for entry in &context.external[first..] {
                let count = work.inputs.entry(entry.lane_id).or_default();
                *count = count.saturating_add(1);
            }
        }
        if let Some(section) = block.lane_merge() {
            for merge in &section.merges {
                let frames = merge
                    .to
                    .checked_sub(merge.from)
                    .map_or(0, |span| span.saturating_add(1));
                let count = work.merged_frames.entry(merge.lane).or_default();
                *count = count.saturating_add(frames);
            }
        }
        work
    }

    /// All inputs the block executed.
    #[must_use]
    pub fn total_inputs(&self) -> u64 {
        self.inputs
            .values()
            .fold(0, |sum, count| sum.saturating_add(*count))
    }

    /// Add `other`'s work to this one, lane by lane.
    pub fn add(&mut self, other: &Self) {
        for (target, source) in [
            (&mut self.inputs, &other.inputs),
            (&mut self.merged_frames, &other.merged_frames),
        ] {
            for (lane, count) in source {
                let total = target.entry(*lane).or_default();
                *total = total.saturating_add(*count);
            }
        }
    }
}

/// Input slots of one global block over the committed `world` (§4.2): the global execution
/// ceiling per block, whatever the lane count.
#[must_use]
pub fn input_slots(world: &impl WorldReadOnly) -> usize {
    super::merge::block_capacity(world)
}
