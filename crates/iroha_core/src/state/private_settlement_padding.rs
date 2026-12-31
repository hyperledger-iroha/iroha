//! The capsule-padding addition appends a second public projection at each
//! successful governance write. No mask is applied on replay or historical reads.

use super::{
    PrivateSettlementGlobalStateErrorV1 as Error, PrivateSettlementPaddingKeyV1 as Key,
    PrivateSettlementPaddingRevisionV1 as Row, PrivateSettlementPoolGovernanceProjectionV1 as Pool,
    PrivateSettlementPoolKeyV1 as PoolKey, StateTransaction, StorageReadOnly, WorldReadOnly,
    WorldView,
};
use iroha_data_model::{
    nexus::{
        PrivateSettlementCapsulePaddingV1 as Padding,
        PrivateSettlementPoolGovernanceRevisionV1 as Revision,
    },
    runtime::definition::RootSelectionV1,
};
use mv::storage::CommittedStorageView;

/// Check the append-only rows and the pool binding omitted from revision values.
pub(super) fn valid_padding_transition(
    selection: &RootSelectionV1,
    governance: &CommittedStorageView<'_, PoolKey, Pool>,
    rows: &CommittedStorageView<'_, Key, Row>,
) -> bool {
    // A digest cannot reveal a class change. Keep every previous row verbatim.
    rows.undo()
        .iter()
        .all(|(key, prior)| prior.as_ref().is_none_or(|old| rows.get(key) == Some(old)))
        && valid_padding_cut(selection, governance, rows)
        && (rows.is_empty()
            || governance.undo().iter().all(|(key, prior)| {
                prior.as_ref().is_none_or(|old| {
                    governance.get(key).is_some_and(|current| {
                        current.asset_binding_commitment == old.asset_binding_commitment
                    })
                })
            }))
}

/// Require one immutable row for every projected revision, with no orphan rows.
pub(super) fn valid_padding_cut(
    selection: &RootSelectionV1,
    governance: &impl StorageReadOnly<PoolKey, Pool>,
    rows: &impl StorageReadOnly<Key, Row>,
) -> bool {
    match crate::runtime::private_settlement_padding_enabled(selection) {
        Err(_) => return false,
        Ok(false) => return rows.is_empty(),
        Ok(true) => {}
    }
    let mut remaining = rows.len();
    for (pool, projection) in governance.iter() {
        if projection.route != pool.route
            || projection.pool_id != pool.pool_id
            || projection.validate_public_lineage().is_err()
        {
            return false;
        }
        for revision in projection
            .prior_revisions
            .iter()
            .copied()
            .chain(std::iter::once(projection.current_public_revision()))
        {
            let key = Key {
                pool: *pool,
                revision: revision.lifecycle.governance_revision,
            };
            if rows.get(&key).map(|row| row.governance) != Some(revision) {
                return false;
            }
            let Some(next) = remaining.checked_sub(1) else {
                return false;
            };
            remaining = next;
        }
    }
    remaining == 0
}

impl WorldView<'_> {
    /// Match the authenticated policy's class at its original revision, never the current mask.
    pub(crate) fn private_settlement_padding_matches(
        &self,
        pool: PoolKey,
        governance: Revision,
        capsule_padding: Padding,
    ) -> bool {
        let key = Key {
            pool,
            revision: governance.lifecycle.governance_revision,
        };
        let row = self.private_settlement_padding.get(&key);
        match crate::runtime::private_settlement_padding_enabled(self.runtime_selection()) {
            Ok(false) => row.is_none(),
            Ok(true) => {
                row == Some(&Row {
                    governance,
                    capsule_padding,
                })
            }
            Err(_) => false,
        }
    }
}

impl StateTransaction<'_, '_> {
    /// The planner found an exact retry. The original class still has to match.
    pub(super) fn check_private_settlement_padding_retry_v1(
        &self,
        pool: PoolKey,
        governance: Revision,
        capsule_padding: Padding,
    ) -> Result<(), Error> {
        let key = Key {
            pool,
            revision: governance.lifecycle.governance_revision,
        };
        if self.world.private_settlement_padding.get(&key)
            != Some(&Row {
                governance,
                capsule_padding,
            })
        {
            return Err(Error::Substitution);
        }
        Ok(())
    }

    /// Finish every fallible check before the first mutation, including at a due block start.
    pub(super) fn ensure_private_settlement_padding_allowed_v1(
        &self,
        pool: PoolKey,
        projection: &Pool,
        capsule_padding: Padding,
    ) -> Result<(Key, Row), Error> {
        let rows = &self.world.private_settlement_padding;
        for previous in &projection.prior_revisions {
            let key = Key {
                pool,
                revision: previous.lifecycle.governance_revision,
            };
            if rows.get(&key).map(|row| &row.governance) != Some(previous) {
                return Err(Error::Substitution);
            }
        }
        let key = Key {
            pool,
            revision: projection.lifecycle.governance_revision,
        };
        if rows.get(&key).is_some() {
            return Err(Error::Substitution);
        }
        if !self
            .private_settlement_policy_v1()?
            .current_limits
            .permits_padding(capsule_padding)
        {
            return Err(Error::Governance);
        }
        Ok((
            key,
            Row {
                governance: projection.current_public_revision(),
                capsule_padding,
            },
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use iroha_crypto::Hash;
    use iroha_data_model::{
        nexus::{PrivateSettlementPoolGovernanceLifecycleV1, PrivateSettlementRouteV1},
        privacy::PrivacyPoolIdV1,
    };
    use iroha_model_base::topology::{DataSpaceId, LaneId};
    use mv::storage::Storage;

    /// The leakage comparison decodes these rows in Python
    /// (`scripts/private_settlement_leakage_audit.py`, schema `padding-v1`). Both sides read
    /// one fixture: an activation and then a rotation, so the undo cut lacks the second row.
    #[test]
    fn snapshot_rows_match_the_leakage_comparison_fixture() {
        let pool = PoolKey {
            route: PrivateSettlementRouteV1 {
                dataspace_id: DataSpaceId::new(7),
                lane_id: LaneId::new(3),
                lane_incarnation: Hash::prehashed([0x31; 32]),
            },
            pool_id: PrivacyPoolIdV1::new([0x42; 32]),
        };
        let row = |revision: u64, capsule_padding| Row {
            governance: Revision {
                audit_policy_digest: Hash::prehashed([0x51; 32]),
                audit_key_epoch: revision,
                lifecycle: PrivateSettlementPoolGovernanceLifecycleV1 {
                    governance_revision: revision,
                    activation_height: 5 + revision,
                    retirement_height: None,
                },
                governance_digest: Hash::prehashed([0x61; 32]),
            },
            capsule_padding,
        };
        let rows = Storage::<Key, Row>::new();
        for (revision, padding) in [(1, Padding::KiB4), (2, Padding::KiB16)] {
            let mut block = rows.block();
            block.insert(Key { pool, revision }, row(revision, padding));
            block.commit();
        }
        let pools = Storage::<PoolKey, u64>::new();
        {
            let mut block = pools.block();
            block.insert(pool, 0);
            block.commit();
        }
        let actual = format!(
            r#"{{"private_settlement_padding":{},"private_settlement_pool_keys":{}}}"#,
            norito::json::to_json(&rows).unwrap(),
            norito::json::to_json(&pools).unwrap(),
        );
        let fixture = include_str!(
            "../../../../fixtures/privacy/private_settlement_padding_snapshot_v1.json"
        );
        assert_eq!(
            norito::json::from_str::<norito::json::Value>(&actual).unwrap(),
            norito::json::from_str::<norito::json::Value>(fixture).unwrap(),
            "actual rows: {actual}"
        );
    }
}
