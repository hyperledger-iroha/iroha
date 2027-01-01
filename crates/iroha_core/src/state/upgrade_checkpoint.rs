//! The upgrade checkpoint of a chain: its last block that a predecessor release executed, when
//! the network adopted the live-upgrade foundation there (`specs/live_runtime_upgrades.md` §13).
//!
//! Only the original Taira network has one. Every other network starts from its own genesis.
//!
//! Blocks at or below the checkpoint are the predecessor's final history. This release never
//! re-executes or replays them: a node restores a snapshot of this release above the checkpoint
//! and executes forward, and only the archived predecessor release verifies the blocks up to it.
//! The configuration (`snapshot.upgrade_checkpoint`) names the adoption checkpoint, and Kura
//! checks it against the block it stores at that height. Kura also persists the highest learned
//! history boundary separately: removing the configuration or selecting an older snapshot cannot
//! lower it, and a committed startup floor may advance it beyond the adoption checkpoint.
//! [`require_restored_adoption`] and [`require_replayed_anchor`] compare the configuration with
//! the adoption record that the network ratified.

use iroha_config::parameters::user::UpgradeCheckpoint;
use iroha_crypto::{Hash, HashOf};
use iroha_data_model::{
    NetworkId, block::BlockHeader, runtime::lifecycle::AdoptionRecordV1,
    sumeragi_finality::pq::TAIRA_NETWORK_ID_V1,
};

/// A validated upgrade checkpoint.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UpgradeCheckpointV1 {
    /// Height of the last block that the predecessor release executed.
    pub height: u64,
    /// Hash of that block.
    pub block_hash: HashOf<BlockHeader>,
}

impl UpgradeCheckpointV1 {
    /// The checkpoint of a validated node configuration.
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
/// changed its block, is refused. Before ratification there is no record to compare.
///
/// # Errors
/// The record belongs to another network or to one that cannot adopt, no checkpoint is
/// configured, or it names another block.
fn require_configured_anchor(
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
    if *network.as_bytes() != TAIRA_NETWORK_ID_V1 || record.authorization != [0; 32] {
        return Err("only the original Taira network has an adoption record".into());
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
    Ok(())
}

/// Recheck the anchor after replay, which can ratify one absent from the snapshot.
///
/// # Errors
/// A ratified anchor differs from the operator's local configuration.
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
    )
}

/// Apply the same adoption rules to startup and stopped-store replay.
///
/// # Errors
/// The snapshot belongs to another network, a ratified anchor differs from the configuration,
/// the original Taira network lacks its snapshot, anchor or archive, or another network
/// configures a checkpoint.
pub fn require_restored_adoption(
    state: &super::State,
    network: &NetworkId,
    configured: Option<&UpgradeCheckpoint>,
    from_snapshot: bool,
) -> Result<(), String> {
    if from_snapshot && state.network_id_ref() != network {
        return Err("restored snapshot belongs to a different network".into());
    }
    let anchor = crate::runtime::checkpoint::committed_anchor(&state.world_view());
    require_configured_anchor(
        network,
        anchor.as_ref().map(|anchor| &anchor.record),
        configured,
    )?;
    if *network.as_bytes() == TAIRA_NETWORK_ID_V1 {
        if !from_snapshot || anchor.is_none() || state.kura().taira_origin().is_none() {
            return Err("Taira adoption requires an authenticated snapshot with its ratified adoption anchor".into());
        }
    } else if configured.is_some() {
        return Err("only the original Taira network has an upgrade checkpoint".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use iroha_data_model::runtime::definition::SelectionId;

    fn network(bytes: [u8; 32]) -> NetworkId {
        NetworkId::from_genesis_hash(HashOf::from_untyped_unchecked(Hash::prehashed(bytes)))
    }

    /// Taira's ratified record and the configuration that names it.
    fn adopted() -> (AdoptionRecordV1, UpgradeCheckpoint) {
        let record = AdoptionRecordV1 {
            network: network(TAIRA_NETWORK_ID_V1),
            height: 5,
            block_hash: [7; 32],
            predecessor_world_root: [1; 32],
            imported_state_root: [2; 32],
            committee: [3; 32],
            selection: SelectionId([4; 32]),
            authorization: [0; 32],
        };
        let configured = UpgradeCheckpoint {
            height: record.height,
            block_hash: record.block_hash,
        };
        (record, configured)
    }

    #[test]
    fn ratified_anchor_must_be_the_configured_block() {
        let (record, configured) = adopted();
        let check = |configured: Option<&UpgradeCheckpoint>| {
            require_configured_anchor(&record.network, Some(&record), configured)
        };
        check(Some(&configured)).unwrap();
        assert!(check(None).unwrap_err().contains("is not configured"));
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
        let mut foreign = record;
        foreign.network = network([11; 32]);
        assert!(
            require_configured_anchor(&record.network, Some(&foreign), Some(&configured)).is_err()
        );
    }

    #[test]
    fn only_the_original_taira_network_has_an_adoption_record() {
        let (record, configured) = adopted();
        let other = network([9; 32]);
        for authorization in [[0; 32], [6; 32]] {
            let record = AdoptionRecordV1 {
                network: other,
                authorization,
                ..record
            };
            let error =
                require_configured_anchor(&other, Some(&record), Some(&configured)).unwrap_err();
            assert!(error.contains("only the original Taira network"), "{error}");
        }
        let mut authorized = record;
        authorized.authorization = [6; 32];
        assert!(
            require_configured_anchor(&record.network, Some(&authorized), Some(&configured))
                .is_err()
        );
    }

    #[test]
    fn nothing_is_compared_before_ratification() {
        let (record, configured) = adopted();
        require_configured_anchor(&record.network, None, None).unwrap();
        require_configured_anchor(&record.network, None, Some(&configured)).unwrap();
    }

    #[test]
    fn the_configured_checkpoint_names_its_height_and_block() {
        let configured = UpgradeCheckpoint {
            height: 5,
            block_hash: [7; 32],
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
