//! Lane authority while the certified global State still stands at the last archived height.
//!
//! A started node learns each lane's authority from its own walk over the archive, which needs
//! a State above that height. The one run that extends the archive, and the review that
//! describes the archive, have only the State itself. The caller must have authenticated it.

use std::{collections::BTreeMap, io, path::PathBuf, sync::Arc};

use iroha_allocation::AllocationBudget;
use iroha_data_model::{
    NetworkId,
    sumeragi_lanes::{SumeragiLaneRecord, SumeragiLaneState},
};
use iroha_model_base::topology::LaneId;
use iroha_sumeragi::{
    crypto::Crypto,
    types::{Hash32, HeightConfig},
};

use super::LaneCutTip;
use crate::{
    execution_attempt::ExecutionAttemptError as Attempt,
    sumeragi::{
        availability_schedule::AvailabilitySchedule,
        crypto::BlsCrypto,
        lanes::{
            incarnation_instance, lane_height_config,
            registry::{LaneStoreAuthorities, LaneStoreAuthority, LaneStores},
        },
    },
};

/// The pinned committee and parameters of one lane record, with its merge cursor as the lane
/// cut tip.
pub(in crate::sumeragi) struct CutLane {
    instance: Hash32,
    config: HeightConfig,
    cut: Option<LaneCutTip>,
}

impl CutLane {
    /// The authority of `record` as the last archived State holds it.
    ///
    /// # Errors
    /// The record has no valid configuration.
    pub(in crate::sumeragi) fn new(
        crypto: &dyn Crypto,
        network: &NetworkId,
        chain_id: &str,
        record: &SumeragiLaneRecord,
    ) -> Result<Self, String> {
        Ok(Self {
            instance: incarnation_instance(
                crypto,
                network,
                chain_id,
                record.lane,
                &record.incarnation,
            ),
            config: lane_height_config(record).map_err(|error| error.to_string())?,
            cut: LaneCutTip::from_frontier(&record.merged),
        })
    }

    pub(in crate::sumeragi) fn config(&self) -> &HeightConfig {
        &self.config
    }
}

impl AvailabilitySchedule for CutLane {
    fn instance(&self) -> Hash32 {
        self.instance
    }

    fn height_config(
        &self,
        _: u64,
    ) -> Result<Option<iroha_sumeragi::availability::SourceConfig>, Attempt<io::Error>> {
        Ok(Some(self.config.clone().into()))
    }

    fn lane_cut_tip(&self) -> Option<LaneCutTip> {
        self.cut
    }
}

/// The authority of every active lane record of one State.
struct CutAuthorities(BTreeMap<(LaneId, [u8; 32]), Arc<CutLane>>);

impl LaneStoreAuthorities for CutAuthorities {
    fn authority(
        &self,
        lane: LaneId,
        incarnation: &[u8; 32],
        instance: Hash32,
    ) -> Result<Option<LaneStoreAuthority>, Attempt<io::Error>> {
        let Some(schedule) = self.0.get(&(lane, *incarnation)) else {
            return Ok(None);
        };
        if schedule.instance != instance {
            return Err(super::invalid("lane authority names another instance").into());
        }
        Ok(Some(LaneStoreAuthority {
            schedule: Arc::<CutLane>::clone(schedule),
        }))
    }
}

/// Admit the keys and proofs of possession of a lane's committee.
pub(in crate::sumeragi) fn admit(
    crypto: &BlsCrypto,
    record: &SumeragiLaneRecord,
) -> Result<(), String> {
    crypto
        .admit_committee(
            record
                .committee
                .iter()
                .map(|seat| (seat.peer.public_key(), seat.pop.as_slice())),
        )
        .map(drop)
        .map_err(|(seat, error)| format!("lane {} committee seat {seat}: {error}", record.lane))
}

/// The lane block stores of one seat for the active lanes of `lanes`, the lane State at the
/// last archived global height. Each lane's merge cursor there is its lane cut tip.
///
/// Opening a store takes its lock and may remove unfinished temporary files, so the caller
/// needs sole use of `root`.
///
/// # Errors
/// A committee key without a valid proof of possession, or an invalid lane record.
pub fn stores_at_cut(
    root: PathBuf,
    network: NetworkId,
    chain_id: String,
    budget: AllocationBudget,
    lanes: &SumeragiLaneState,
) -> Result<LaneStores, String> {
    let crypto = BlsCrypto::new();
    let mut authorities = BTreeMap::new();
    for record in &lanes.lanes {
        admit(&crypto, record)?;
        authorities.insert(
            (record.lane, record.incarnation),
            Arc::new(CutLane::new(&crypto, &network, &chain_id, record)?),
        );
    }
    Ok(LaneStores::new(
        root,
        network,
        chain_id,
        Arc::new(crypto),
        budget,
        Arc::new(CutAuthorities(authorities)),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sumeragi::lanes::{lane_genesis_result, tests::record};
    use iroha_data_model::sumeragi_lanes::SumeragiLaneFrontier;

    fn network() -> NetworkId {
        NetworkId::from_genesis_hash(iroha_crypto::HashOf::from_untyped_unchecked(
            iroha_crypto::Hash::new(b"lane authority at the cut"),
        ))
    }

    #[test]
    fn a_lane_record_keeps_its_epoch_and_takes_its_cursor_as_the_cut_tip() {
        let crypto = BlsCrypto::new();
        let mut original = record(None);
        let empty = CutLane::new(&crypto, &network(), "chain", &original).unwrap();
        assert_eq!(empty.lane_cut_tip(), None);
        original.merged = SumeragiLaneFrontier {
            height: 3,
            block_hash: [4; 32],
            result: [5; 32],
        };
        let lane = CutLane::new(&crypto, &network(), "chain", &original).unwrap();
        assert_eq!(
            lane.lane_cut_tip(),
            LaneCutTip::from_frontier(&original.merged)
        );
        // The moving cursor is no part of the lane's identity.
        assert_eq!(lane.instance(), empty.instance());
        let config = lane.height_config(4).unwrap().unwrap();
        assert_eq!(config.epoch.id.context, lane_genesis_result(&original));
        assert_eq!(&*config, lane.config());
    }

    #[test]
    fn only_a_listed_incarnation_with_its_own_instance_has_authority() {
        let crypto = BlsCrypto::new();
        let original = record(None);
        let lane = Arc::new(CutLane::new(&crypto, &network(), "chain", &original).unwrap());
        let authorities = CutAuthorities(BTreeMap::from([(
            (original.lane, original.incarnation),
            Arc::clone(&lane),
        )]));
        let ask = |incarnation: [u8; 32], instance| {
            authorities
                .authority(original.lane, &incarnation, instance)
                .map(|found| found.is_some())
        };
        assert!(ask(original.incarnation, lane.instance()).unwrap());
        assert!(!ask([8; 32], lane.instance()).unwrap());
        assert!(ask(original.incarnation, Hash32([1; 32])).is_err());
    }
}
