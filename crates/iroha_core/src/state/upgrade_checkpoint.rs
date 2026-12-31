//! The upgrade checkpoint: the last block a running network's predecessor release executed before
//! the network adopted the live-upgrade foundation there (`specs/live_runtime_upgrades.md` §13).
//!
//! Blocks at or below the checkpoint are the predecessor's final history. This release never
//! re-executes or replays them: a node restores the approved imported State at the checkpoint
//! or a successor-certified snapshot of this release above the checkpoint
//! and executes forward, and only the archived predecessor release verifies the blocks up to it.
//! The configuration (`snapshot.upgrade_checkpoint`) names the adoption checkpoint, and Kura
//! checks it against the block it stores at that height. Kura also persists the highest learned
//! history boundary separately: removing the configuration or selecting an older snapshot cannot
//! lower it, and a committed startup floor may advance it beyond the adoption checkpoint.
//!
//! The configuration also pins the adoption record (`snapshot.upgrade_checkpoint.adoption_record`).
//! The durable Kura boundary records a height and a block, whether it
//! comes from an adoption or from a startup floor. [`require_configured_anchor`] compares the pin
//! with the record that the network ratified.

use iroha_config::parameters::user::UpgradeCheckpoint;
use iroha_crypto::{Hash, HashOf};
use iroha_data_model::{
    NetworkId, block::BlockHeader, runtime::lifecycle::AdoptionRecordV1,
    sumeragi_finality::pq::TAIRA_NETWORK_ID_V1,
};

/// A validated upgrade checkpoint.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UpgradeCheckpointV1 {
    /// Height of the last block the predecessor release executed.
    pub height: u64,
    /// Hash of that block.
    pub block_hash: HashOf<BlockHeader>,
}

impl UpgradeCheckpointV1 {
    /// The checkpoint block of a validated node configuration, without its adoption pin.
    #[must_use]
    pub fn from_config(checkpoint: &UpgradeCheckpoint) -> Self {
        Self {
            height: checkpoint.height,
            block_hash: HashOf::from_untyped_unchecked(Hash::prehashed(checkpoint.block_hash)),
        }
    }
}

/// Require that the configuration still names the adoption record that the network `ratified`.
///
/// Startup calls this for the restored State. A node whose operator removed the checkpoint, or
/// changed its block or its pin, is refused. Before ratification there is no record to compare.
///
/// # Errors
/// No checkpoint is configured, it names another block, or its pin is not the record's identity.
/// Taira's record has no pin, so any configured pin is refused there.
pub fn require_configured_anchor(
    network: &NetworkId,
    ratified: Option<&AdoptionRecordV1>,
    configured: Option<&UpgradeCheckpoint>,
) -> Result<(), String> {
    let Some(record) = ratified else {
        return Ok(());
    };
    if record.network != *network {
        return Err("ratified adoption record belongs to another network".into());
    }
    if (record.authorization == [0; 32]) != (*network.as_bytes() == TAIRA_NETWORK_ID_V1) {
        return Err("ratified adoption authorization is invalid for this network".into());
    }
    let configured = configured.ok_or_else(|| {
        format!(
            "the network ratified its adoption anchor at height {}, but snapshot.upgrade_checkpoint is not configured",
            record.height
        )
    })?;
    if record.height != configured.height || record.block_hash != configured.block_hash {
        return Err(format!(
            "snapshot.upgrade_checkpoint names height {}, but the network ratified its adoption anchor at height {} with another block",
            configured.height, record.height
        ));
    }
    let pin = if *network.as_bytes() == TAIRA_NETWORK_ID_V1 {
        None
    } else {
        Some(record.id().map_err(|error| error.to_string())?)
    };
    if configured.adoption_record != pin {
        return Err(
            "snapshot.upgrade_checkpoint.adoption_record is not the adoption record that the network ratified"
                .to_owned(),
        );
    }
    Ok(())
}

/// Recheck the pin after replay, which can ratify an anchor absent from the snapshot.
///
/// # Errors
/// A ratified anchor differs from the operator's local trust configuration.
pub fn require_replayed_anchor(
    state: &super::State,
    network: &NetworkId,
    configured: Option<&UpgradeCheckpoint>,
) -> Result<(), String> {
    let anchor = crate::runtime::checkpoint::committed_anchor(&state.world_view());
    require_configured_anchor(
        network,
        anchor.as_ref().map(|anchor| &anchor.record),
        configured,
    )?;
    // A restore at H cannot have its first successor in the State view yet. Verify
    // the join as soon as replay has applied it, before releasing any replay evidence.
    if let Some(approval) = state.kura().verified_adoption() {
        require_configured_anchor(network, Some(approval.record()), configured)?;
        if u64::try_from(state.committed_height()).map_err(|e| e.to_string())?
            > approval.record().height
        {
            let view = state.view();
            let history = crate::sumeragi::certified_chain::CertifiedChain::new(&view)
                .map_err(|error| error.to_string())?;
            crate::runtime::checkpoint::adoption_record(
                &history,
                network,
                state.kura().adoption_authority(),
            )
            .map_err(|error| error.to_string())?;
        }
    }
    Ok(())
}

/// Apply the same adoption rules to startup, stopped-store replay and exact floor rehearsal.
/// The snapshot height names the original restore point even after replay advances State.
///
/// # Errors
/// Missing snapshot or authority, wrong network, missing or inconsistent approval, or a
/// certified successor that did not execute against the approved imported root.
pub fn require_restored_adoption(
    state: &super::State,
    network: &NetworkId,
    configured: Option<&UpgradeCheckpoint>,
    snapshot_height: Option<u64>,
) -> Result<(), String> {
    use crate::runtime::checkpoint::{AdoptionAuthority, adoption_record, committed_anchor};
    let anchor = committed_anchor(&state.world_view());
    if snapshot_height.is_some() && state.network_id_ref() != network {
        return Err("restored snapshot belongs to a different network".into());
    }
    require_configured_anchor(
        network,
        anchor.as_ref().map(|anchor| &anchor.record),
        configured,
    )?;
    if *network.as_bytes() == TAIRA_NETWORK_ID_V1 {
        if snapshot_height.is_none() || anchor.is_none() || state.kura().taira_origin().is_none() {
            return Err("Taira adoption requires an authenticated snapshot with its ratified adoption anchor".into());
        }
        return Ok(());
    }
    let Some(checkpoint) = configured else {
        if state.kura().verified_adoption().is_some() {
            return Err("the installed adoption has no configured pin".into());
        }
        return Ok(());
    };
    if snapshot_height.is_none_or(|height| {
        height < checkpoint.height
            || state
                .kura()
                .history_boundary()
                .is_some_and(|floor| height < floor.height)
    }) {
        return Err("adoption requires an authenticated snapshot at or above its checkpoint and durable floor".into());
    }
    let Some(authority @ AdoptionAuthority::Approved(approval)) = state.kura().adoption_authority()
    else {
        if snapshot_height == Some(checkpoint.height) {
            return Err(
                "a snapshot not above its checkpoint requires a verified certificate".into(),
            );
        }
        return Err("adoption requires a verified certificate on the restored journal".into());
    };
    require_configured_anchor(network, Some(approval.record()), Some(checkpoint))?;
    let view = state.view();
    if u64::try_from(state.committed_height()).map_err(|e| e.to_string())? == checkpoint.height {
        use super::{StateReadOnly, WorldReadOnly};
        let tip = super::native_execution_tip::NativeExecutionTip::approved_predecessor(
            state.kura(),
            state.chain_id_ref(),
            network,
            view.block_hashes(),
        )?;
        if snapshot_height != Some(checkpoint.height)
            || view.native_execution_tip() != Some(tip)
            || !crate::runtime::keyed_state::selected(view.world().runtime_selection())
            || view
                .world()
                .runtime_selection()
                .id()
                .map_err(|e| e.to_string())?
                != approval.record().selection
        {
            return Err("restored State differs from approved adoption height or selection".into());
        }
        // This is a claim only. Node preparation must still authenticate the cold keyed root.
        return Ok(());
    }
    let history = crate::sumeragi::certified_chain::CertifiedChain::new(&view)
        .map_err(|error| error.to_string())?;
    adoption_record(&history, network, Some(authority)).map_err(|error| error.to_string())?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use iroha_data_model::runtime::definition::SelectionId;

    fn network(bytes: [u8; 32]) -> NetworkId {
        NetworkId::from_genesis_hash(HashOf::from_untyped_unchecked(Hash::prehashed(bytes)))
    }

    /// A ratified record and the configuration that names it.
    fn adopted(network: NetworkId) -> (AdoptionRecordV1, UpgradeCheckpoint) {
        let record = AdoptionRecordV1 {
            network,
            height: 5,
            block_hash: [7; 32],
            predecessor_world_root: [1; 32],
            imported_state_root: [2; 32],
            committee: [3; 32],
            selection: SelectionId([4; 32]),
            authorization: if *network.as_bytes() == TAIRA_NETWORK_ID_V1 {
                [0; 32]
            } else {
                [6; 32]
            },
        };
        let configured = UpgradeCheckpoint {
            height: record.height,
            block_hash: record.block_hash,
            adoption_record: Some(record.id().unwrap()),
        };
        (record, configured)
    }

    #[test]
    fn ratified_anchor_must_be_the_pinned_record() {
        let network = network([9; 32]);
        let (record, configured) = adopted(network);
        let check = |configured: Option<&UpgradeCheckpoint>| {
            require_configured_anchor(&network, Some(&record), configured)
        };
        check(Some(&configured)).unwrap();

        assert!(check(None).unwrap_err().contains("is not configured"));
        for adoption_record in [None, Some([8; 32])] {
            let changed = UpgradeCheckpoint {
                adoption_record,
                ..configured
            };
            assert!(
                check(Some(&changed))
                    .unwrap_err()
                    .contains("adoption_record is not")
            );
        }
        for changed in [
            UpgradeCheckpoint {
                height: 6,
                ..configured
            },
            UpgradeCheckpoint {
                block_hash: [8; 32],
                ..configured
            },
        ] {
            assert!(check(Some(&changed)).unwrap_err().contains("another block"));
        }
        // A record that differs only in a field the checkpoint does not name has another pin.
        let mut foreign = record;
        foreign.network = super::tests::network([11; 32]);
        assert!(require_configured_anchor(&network, Some(&foreign), Some(&configured)).is_err());
        let mut unauthorized = record;
        unauthorized.authorization = [0; 32];
        let zero = UpgradeCheckpoint {
            adoption_record: Some(unauthorized.id().unwrap()),
            ..configured
        };
        assert!(require_configured_anchor(&network, Some(&unauthorized), Some(&zero)).is_err());
        let mut other = record;
        other.imported_state_root = [5; 32];
        assert!(require_configured_anchor(&network, Some(&other), Some(&configured)).is_err());
    }

    #[test]
    fn nothing_is_compared_before_ratification() {
        let network = network([9; 32]);
        let (_, configured) = adopted(network);
        require_configured_anchor(&network, None, None).unwrap();
        require_configured_anchor(&network, None, Some(&configured)).unwrap();
    }

    #[test]
    fn taira_anchor_has_no_pin() {
        let taira = network(TAIRA_NETWORK_ID_V1);
        let (record, pinned) = adopted(taira);
        let configured = UpgradeCheckpoint {
            adoption_record: None,
            ..pinned
        };
        require_configured_anchor(&taira, Some(&record), Some(&configured)).unwrap();
        assert!(require_configured_anchor(&taira, Some(&record), Some(&pinned)).is_err());
    }

    #[test]
    fn the_configured_checkpoint_names_its_height_and_block() {
        let configured = UpgradeCheckpoint {
            height: 5,
            block_hash: [7; 32],
            adoption_record: Some([8; 32]),
        };
        assert_eq!(
            UpgradeCheckpointV1::from_config(&configured),
            UpgradeCheckpointV1 {
                height: 5,
                block_hash: HashOf::from_untyped_unchecked(Hash::prehashed([7; 32])),
            }
        );
    }
}
