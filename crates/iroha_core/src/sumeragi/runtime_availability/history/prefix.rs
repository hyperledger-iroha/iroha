//! The verified prefix that one lane lookup hands to the next.
//!
//! A walk checks every certificate of the committed prefix, and each carrier commits the complete
//! lane state. So one walk answers for every lane, and after a new block only that block is left
//! to check. The prefix keeps the cursor of the verifier, one fixed-size row per incarnation and
//! the identity of each context that a later lookup reads from the archive again. It keeps no
//! context bytes.
//!
//! A prefix lives in this process only. It is never serialized or accepted from a peer, and it is
//! no authority for a State tip: every lookup captures its own tip and verifies each carrier up to
//! that tip before it answers.

use super::{HistoryScan, LaneAuthority, LaneSelection, taira};
use crate::{
    state::{NativeExecutionEvidenceVerifier, NativeExecutionTip, VerifiedNativeExecutionCarrier},
    sumeragi::lanes::original::LaneCutTip,
};
use iroha_crypto::{Hash, HashOf};
use iroha_data_model::{NetworkId, block::BlockHeader, sumeragi_lanes::SumeragiLaneState};
use iroha_model_base::topology::LaneId;

/// Identity of one carrier that a walk of this process has authenticated.
///
/// Only a verified receipt creates it. Archive bytes that match its complete write root are
/// therefore the bytes that the walk has verified.
#[derive(Clone, Copy)]
pub(crate) struct LaneCarrier {
    network: NetworkId,
    height: u64,
    hash: HashOf<BlockHeader>,
    ordinary_root: Hash,
}

impl LaneCarrier {
    pub(super) fn native(network: NetworkId, receipt: &VerifiedNativeExecutionCarrier) -> Self {
        Self {
            network,
            height: receipt.block().header().height().get(),
            hash: receipt.block().hash(),
            ordinary_root: receipt.ordinary_writes_root(),
        }
    }

    pub(super) fn taira(source: &taira::TairaLaneSource) -> Self {
        let (network, height, hash, ordinary_root) = source.inputs();
        Self {
            network,
            height,
            hash,
            ordinary_root,
        }
    }

    pub(super) fn position(&self) -> (u64, HashOf<BlockHeader>) {
        (self.height, self.hash)
    }

    pub(crate) fn inputs(&self) -> (NetworkId, u64, HashOf<BlockHeader>, Hash) {
        (self.network, self.height, self.hash, self.ordinary_root)
    }
}

/// One incarnation that the walk has met.
pub(super) struct FollowedLane {
    pub(super) selected: LaneSelection,
    pub(super) created: Option<LaneCarrier>,
    pub(super) cut_tip: Option<LaneCutTip>,
    // Its history breaks the rules of the selection. Other lanes do not depend on it, and a
    // lookup of this lane makes its own walk, which reports the original error.
    unfit: bool,
}

/// Every incarnation in the walked prefix. Retired ones stay, because their history can still be
/// asked for. Like the admitted-key cache, these small rows are not charged to the read pool.
#[derive(Default)]
pub(super) struct FollowedLanes(Vec<FollowedLane>);

impl FollowedLanes {
    /// Observe the complete lane state after one authenticated carrier. The scan observes its
    /// `requested` lane itself. Observing the same carrier again changes nothing.
    pub(super) fn observe(
        &mut self,
        carrier: LaneCarrier,
        lanes: &SumeragiLaneState,
        requested: &LaneSelection,
    ) {
        for record in &lanes.lanes {
            if !requested.is_for(record.lane, &record.incarnation)
                && self.position(record.lane, &record.incarnation).is_none()
            {
                self.0.push(FollowedLane {
                    selected: LaneSelection::new(record.lane, record.incarnation),
                    created: None,
                    cut_tip: None,
                    unfit: false,
                });
            }
        }
        for followed in self.0.iter_mut().filter(|followed| !followed.unfit) {
            match followed.selected.observe(carrier.height, lanes) {
                Ok(true) => followed.created = Some(carrier),
                Ok(false) => {}
                Err(_) => followed.unfit = true,
            }
        }
    }

    /// Keep the last original block that an archived Taira State names for each lane.
    pub(super) fn bind_cut_tips(&mut self, lanes: &SumeragiLaneState) {
        for followed in &mut self.0 {
            if let Some(frontier) = taira::frontier_of(lanes, followed.selected.incarnation()) {
                followed.cut_tip = LaneCutTip::from_frontier(&frontier);
            }
        }
    }

    fn position(&self, lane: LaneId, incarnation: &[u8; 32]) -> Option<usize> {
        self.0
            .iter()
            .position(|followed| followed.selected.is_for(lane, incarnation))
    }
}

/// Everything a later lookup needs to continue after the last verified carrier.
pub(in crate::sumeragi) struct LanePrefix {
    verifier: NativeExecutionEvidenceVerifier,
    taira: Option<taira::LaneHistory>,
    tip: NativeExecutionTip,
    last: LaneCarrier,
    lanes: FollowedLanes,
}

impl LanePrefix {
    /// Height of the last verified carrier.
    pub(in crate::sumeragi) fn height(&self) -> u64 {
        self.tip.height()
    }
}

impl HistoryScan {
    /// Continue after `prefix` instead of starting at signed genesis.
    ///
    /// The captured State decides. A prefix beyond its tip, on another tip at the same height or
    /// of another archive is dropped, and this scan starts at genesis. A prefix whose history of
    /// the requested lane is unfit is returned for the next lookup, and this scan makes its own
    /// walk. A shorter prefix needs no comparison here: the first carrier after it must name its
    /// last carrier as parent.
    pub(in crate::sumeragi::runtime_availability) fn resume(
        &mut self,
        mut prefix: LanePrefix,
    ) -> Option<LanePrefix> {
        let verified = prefix.tip.height();
        let same_archive = match (&self.taira, &prefix.taira) {
            (None, None) => true,
            (Some(opened), Some(walked)) => opened.boundary == walked.boundary,
            _ => false,
        };
        if verified > self.height
            || (verified == self.height && prefix.tip != self.original_tip)
            || !same_archive
        {
            return None;
        }
        let requested = prefix.lanes.position(self.lane, &self.incarnation);
        if requested.is_some_and(|index| prefix.lanes.0[index].unfit) {
            self.followed = None;
            return Some(prefix);
        }
        if !prefix.verifier.admit_longer_interval(&self.verifier) {
            return None;
        }
        if let Some(index) = requested {
            let lane = prefix.lanes.0.swap_remove(index);
            self.selected = lane.selected;
            self.created = lane.created;
            self.lane_cut_tip = lane.cut_tip;
        }
        self.verifier = prefix.verifier;
        self.taira = prefix.taira;
        self.followed = Some(prefix.lanes);
        self.last = Some(prefix.last);
        self.next = verified + 1;
        None
    }

    /// Transfer the authority of a completed scan, and the prefix it has verified.
    ///
    /// An incomplete scan gives neither. A scan for one lane alone gives no prefix.
    pub(in crate::sumeragi::runtime_availability) fn finish_lookup(
        self,
    ) -> (Option<LaneAuthority>, Option<LanePrefix>) {
        if !self.completed {
            return (None, None);
        }
        let prefix = match (self.followed, self.last) {
            (Some(mut lanes), Some(last)) => {
                // A requested identity that no carrier has created yet leaves no row.
                if self.selected.is_created() {
                    lanes.0.push(FollowedLane {
                        selected: self.selected,
                        created: self.created,
                        cut_tip: self.lane_cut_tip,
                        unfit: false,
                    });
                }
                Some(LanePrefix {
                    verifier: self.verifier,
                    taira: self.taira,
                    tip: self.original_tip,
                    last,
                    lanes,
                })
            }
            _ => None,
        };
        let authority = match self.authority {
            Some(super::AuthorityRead::Ready(owner)) => Some(owner),
            _ => None,
        };
        (authority, prefix)
    }
}

#[cfg(test)]
mod tests;
