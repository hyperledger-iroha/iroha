//! Exact public pool originals borrowed from the existing funded certified World cut.

use super::*;
use iroha_data_model::{
    block::consensus::SumeragiRootScope,
    nexus::{
        PrivateSettlementPoolCutProofRefV1, PrivateSettlementPoolGovernanceProjectionV1,
        PrivateSettlementPoolKeyV1, PrivateSettlementPoolStateV1,
    },
};

/// The witness borrows a post-execution overlay, while the certified snapshot
/// precedes the tail. Bind each selected class row to that exact earlier cut.
fn require_padding_targets(
    snapshot: &WorldStateSnapshotV1,
    world: &WorldBlock<'_>,
    pool: PrivateSettlementPoolKeyV1,
    projection: &PrivateSettlementPoolGovernanceProjectionV1,
) -> Result<(), String> {
    if !crate::runtime::private_settlement_padding_enabled(world.runtime_selection.get())
        .map_err(|error| error.to_string())?
    {
        return Ok(());
    }
    for revision in projection
        .prior_revisions
        .iter()
        .copied()
        .chain(std::iter::once(projection.current_public_revision()))
    {
        let key = iroha_data_model::nexus::PrivateSettlementPaddingKeyV1 {
            pool,
            revision: revision.lifecycle.governance_revision,
        };
        let row = world
            .private_settlement_padding
            .get(&key)
            .filter(|row| row.governance == revision)
            .ok_or("selected pool padding does not match governance")?;
        require_target(
            snapshot,
            "world.private_settlement_padding",
            WorldStateElementKindV1::Table,
            Some(hash_value(&key)?),
            hash_value(row)?,
        )?;
    }
    Ok(())
}

impl State {
    /// Borrow the exact canonical governance/frontier rows at a selected Global World cut.
    ///
    /// This low-level native publisher grants no HTTP read permission and returns no witness,
    /// restricted governance opening or committee signing capability. A route must establish
    /// current all-ledger read authorization before invoking it: the complete hash list
    /// exposes unrelated row identities and low-entropy values. Its callback must fund any
    /// retained output from the original operation budget.
    /// # Errors
    /// Wrong root, absent rows, unavailable original cut, post-result tail substitution,
    /// mismatched typed originals, finite snapshot bound or original acquisition refusal.
    pub fn with_native_private_settlement_pool_snapshot_v1<T>(
        &self,
        tip: &CommittedBlock,
        key: PrivateSettlementPoolKeyV1,
        budget: &AllocationBudget,
        consume: impl FnOnce(PrivateSettlementPoolCutProofRefV1<'_>) -> Result<T, String>,
    ) -> Result<T, WorldStateSnapshotError> {
        if tip.root_scope() != SumeragiRootScope::Global
            || key.pool_id.is_zero()
            || key.route.dataspace_id == iroha_model_base::topology::DataSpaceId::UNIVERSAL
            || key.route.lane_incarnation == Hash::prehashed([0; Hash::LENGTH])
        {
            return Err("private pool snapshot differs from the selected Global scope".into());
        }
        self.with_native_world_state_snapshot_cut_v1(tip, None, budget, |snapshot, world| {
            let governance: &PrivateSettlementPoolGovernanceProjectionV1 = world
                .private_settlement_governance
                .get(&key)
                .ok_or("selected private pool governance is absent")?;
            let pool: &PrivateSettlementPoolStateV1 = world
                .private_settlement_pools
                .get(&key)
                .ok_or("selected private pool frontier is absent")?;
            require_target(
                snapshot,
                "world.private_settlement_governance",
                WorldStateElementKindV1::Table,
                Some(hash_value(&key)?),
                hash_value(governance)?,
            )?;
            require_target(
                snapshot,
                "world.private_settlement_pools",
                WorldStateElementKindV1::Table,
                Some(hash_value(&key)?),
                hash_value(pool)?,
            )?;
            let governance_matches =
                governance.governance_digest == pool.restricted_pool_policy_digest;
            if governance.route != key.route
                || governance.pool_id != key.pool_id
                || pool.route != key.route
                || pool.pool_id != key.pool_id
                || !governance_matches
            {
                return Err("private pool originals disagree on route, pool or governance".into());
            }
            require_padding_targets(snapshot, world, key, governance)?;
            let proof = PrivateSettlementPoolCutProofRefV1::new(snapshot, governance, pool);
            if norito::canonical_frame_len(&proof).map_err(|error| error.to_string())?
                > MAX_WORLD_STATE_SNAPSHOT_BYTES_V1
            {
                return Err(
                    "private pool snapshot exceeds the existing complete World bound".into(),
                );
            }
            consume(proof).map_err(WorldStateSnapshotError::from)
        })
    }
}

impl State {
    /// Borrow same-cut pool, native assignment and Committee-role key originals.
    ///
    /// The response contains complete World hash preimages, including unrelated rows.
    /// The caller must authorize all-ledger disclosure; selected-dataspace permissions
    /// are insufficient. Restricted asset/policy openings and witnesses stay with their owners.
    /// # Errors
    /// Any original acquisition refusal, changed pre-tail source, missing or inactive assignment,
    /// malformed key lifecycle, finite response bound or original request-budget refusal.
    pub fn with_native_private_settlement_context_v1<T>(
        &self,
        tip: &CommittedBlock,
        selectors: &iroha_data_model::nexus::PrivateSettlementContextRequestV1,
        budget: &AllocationBudget,
        consume: impl FnOnce(
            iroha_data_model::nexus::PrivateSettlementContextsProofRefV1<'_>,
        ) -> Result<T, String>,
    ) -> Result<T, WorldStateSnapshotError> {
        use iroha_data_model::nexus::{
            PrivateSettlementContextProofRefV1, PrivateSettlementContextsProofRefV1,
            private_settlement_native_route_v1,
        };
        selectors.validate().map_err(|error| error.to_string())?;
        if tip.root_scope() != SumeragiRootScope::Global || tip.header().is_none() {
            return Err("private context requires a certified Global successor".into());
        }
        let height = tip.height();
        self.with_native_world_state_snapshot_cut_v1(tip, None, budget, |snapshot, world| {
            let parameters: &iroha_data_model::parameter::Parameters = world.parameters.get();
            let private_policy =
                iroha_data_model::privacy::PrivateSettlementPolicyV1::from_parameters(parameters)
                    .map_err(private_policy_snapshot_error)?;
            private_policy
                .validate_at_committed_height(height)
                .map_err(|error| error.to_string())?;
            require_target(
                snapshot,
                "world.parameters",
                WorldStateElementKindV1::Cell,
                None,
                hash_value(parameters)?,
            )?;
            let protocol_key = iroha_data_model::privacy::PrivacyProtocolPolicyKeyV1::new(
                iroha_data_model::privacy::PrivacyRuntimeProtocolIdV1::IrohaIvmPrivateNoteStarkV1,
            );
            let protocol_policy = world.privacy_protocol_policies.get(&protocol_key);
            if let Some(policy) = protocol_policy {
                policy
                    .validate_at_committed_height(height)
                    .map_err(|error| error.to_string())?;
                require_target(
                    snapshot,
                    "world.privacy_protocol_policies",
                    WorldStateElementKindV1::Table,
                    Some(hash_value(&protocol_key)?),
                    hash_value(policy)?,
                )?;
            }
            if parameters
                .custom()
                .contains_key(iroha_data_model::privacy::PrivateSettlementPolicyV1::parameter_id())
            {
                private_policy
                    .validate_protocol_policy(protocol_policy)
                    .map_err(private_policy_snapshot_error)?;
            }
            let lanes = world.sumeragi_lanes();
            require_target(
                snapshot,
                "world.sumeragi_lanes",
                WorldStateElementKindV1::Cell,
                None,
                hash_value(lanes)?,
            )?;
            let reference_bytes = selectors
                .pools
                .len()
                .checked_mul(std::mem::size_of::<PrivateSettlementContextProofRefV1<'_>>())
                .ok_or("private context reference geometry overflow")?;
            let _references = budget
                .try_reserve_bytes(reference_bytes)
                .map_err(|error| error.to_string())?;
            let mut contexts = Vec::with_capacity(selectors.pools.len());
            for key in selectors.pools.iter().copied() {
                let governance = world
                    .private_settlement_governance
                    .get(&key)
                    .ok_or("private governance absent")?;
                let pool = world
                    .private_settlement_pools
                    .get(&key)
                    .ok_or("private pool absent")?;
                let governance_matches =
                    governance.governance_digest == pool.restricted_pool_policy_digest;
                if governance.route != key.route
                    || governance.pool_id != key.pool_id
                    || pool.route != key.route
                    || pool.pool_id != key.pool_id
                    || !governance_matches
                {
                    return Err("private pool originals disagree".into());
                }
                governance
                    .validate_public_lineage()
                    .map_err(|error| error.to_string())?;
                for (field, value) in [
                    (
                        "world.private_settlement_governance",
                        hash_value(governance)?,
                    ),
                    ("world.private_settlement_pools", hash_value(pool)?),
                ] {
                    require_target(
                        snapshot,
                        field,
                        WorldStateElementKindV1::Table,
                        Some(hash_value(&key)?),
                        value,
                    )?;
                }
                require_padding_targets(snapshot, world, key, governance)?;
                let lane = private_settlement_native_route_v1(lanes, key.route, height)
                    .map_err(|error| error.to_string())?;
                let [first, second, third, fourth] = lane.committee.as_slice() else {
                    return Err(
                        "private context requires the exact native four-member committee".into(),
                    );
                };
                let keys = [
                    private_context_key_original(snapshot, world, &first.peer, height, budget)?,
                    private_context_key_original(snapshot, world, &second.peer, height, budget)?,
                    private_context_key_original(snapshot, world, &third.peer, height, budget)?,
                    private_context_key_original(snapshot, world, &fourth.peer, height, budget)?,
                ];

                contexts.push(PrivateSettlementContextProofRefV1::new(
                    PrivateSettlementPoolCutProofRefV1::new(snapshot, governance, pool),
                    parameters,
                    protocol_policy,
                    lanes,
                    keys,
                ));
            }
            let proof = PrivateSettlementContextsProofRefV1::new(contexts);
            if norito::canonical_frame_len(&proof).map_err(|error| error.to_string())?
                > MAX_WORLD_STATE_SNAPSHOT_BYTES_V1
            {
                return Err("private contexts exceed the existing complete World bound".into());
            }
            consume(proof).map_err(WorldStateSnapshotError::from)
        })
    }
}

fn private_context_key_original<'a>(
    snapshot: &WorldStateSnapshotV1,
    world: &'a WorldBlock<'_>,
    peer: &iroha_model_base::peer::PeerId,
    height: u64,
    budget: &AllocationBudget,
) -> Result<iroha_data_model::nexus::PrivateSettlementCommitteeKeyProofRefV1<'a>, String> {
    use iroha_data_model::{
        consensus::ConsensusKeyRole, nexus::PrivateSettlementCommitteeKeyProofRefV1,
    };
    use std::fmt::Write as _;
    struct Count(usize);
    impl std::fmt::Write for Count {
        fn write_str(&mut self, value: &str) -> std::fmt::Result {
            self.0 = self.0.checked_add(value.len()).ok_or(std::fmt::Error)?;
            Ok(())
        }
    }
    let mut count = Count(0);
    write!(count, "{}", peer.public_key()).map_err(|error| error.to_string())?;
    let _scratch = budget
        .try_reserve_bytes(count.0)
        .map_err(|error| error.to_string())?;
    let mut text = String::with_capacity(count.0);
    write!(text, "{}", peer.public_key()).map_err(|error| error.to_string())?;
    let index = world
        .consensus_keys_by_pk()
        .get(&text)
        .ok_or("private committee registry index absent")?;
    require_target(
        snapshot,
        "world.consensus_keys_by_pk",
        WorldStateElementKindV1::Table,
        Some(hash_value(&text)?),
        hash_value(index)?,
    )?;
    let original = index
        .iter()
        .filter(|id| id.role == ConsensusKeyRole::Committee)
        .filter_map(|id| world.consensus_keys().get(id).map(|record| (id, record)))
        .find(|(id, record)| {
            record.id == **id
                && &record.public_key == peer.public_key()
                && record.is_live_at(height, 0, 0)
        })
        .ok_or("private committee key is not live at the selected cut")?;
    require_target(
        snapshot,
        "world.consensus_keys",
        WorldStateElementKindV1::Table,
        Some(hash_value(original.0)?),
        hash_value(original.1)?,
    )?;
    Ok(PrivateSettlementCommitteeKeyProofRefV1::new(
        index, original.1,
    ))
}

fn private_policy_snapshot_error(
    error: iroha_data_model::privacy::PrivateSettlementPolicyParameterErrorV1,
) -> WorldStateSnapshotError {
    match error {
        iroha_data_model::privacy::PrivateSettlementPolicyParameterErrorV1::Codec(original) => {
            WorldStateSnapshotError::Encoding(original)
        }
        error => WorldStateSnapshotError::Invalid(error.to_string()),
    }
}

#[test]
fn private_settlement_publication_rejects_a_missing_or_changed_archived_class() {
    use crate::{
        private_settlement::{
            sidecar_store::tests::sidecar_fixture, state::PrivateSettlementPoolGovernanceExtV1 as _,
        },
        runtime::{activate_additions_for_testing, catalog::additions::PRIVATE_SETTLEMENT_PADDING},
    };
    use iroha_data_model::nexus::{
        PrivateSettlementCapsulePaddingV1 as Class, PrivateSettlementPaddingKeyV1 as Key,
        PrivateSettlementPaddingRevisionV1 as Row,
    };

    let fixture = sidecar_fixture();
    let mut projection =
        PrivateSettlementPoolGovernanceProjectionV1::from_restricted(&fixture.pool_governance)
            .unwrap();
    let pool = PrivateSettlementPoolKeyV1 {
        route: projection.route,
        pool_id: projection.pool_id,
    };
    let original = projection.current_public_revision();
    projection.prior_revisions.push(original);
    projection.lifecycle.governance_revision += 1;
    projection.lifecycle.activation_height += 1;
    projection.audit_key_epoch += 1;
    projection.audit_policy_digest = Hash::new(b"second audit policy");
    projection.governance_digest = Hash::new(b"second governance record");
    projection.validate_public_lineage().unwrap();
    let successor = projection.current_public_revision();
    let world = crate::state::World::default();
    activate_additions_for_testing(&world, PRIVATE_SETTLEMENT_PADDING.module).unwrap();
    let mut block = world.block();
    let mut snapshot = WorldStateSnapshotV1 {
        schema_hash: selection_schema(block.runtime_selection.get()).unwrap(),
        entries: Vec::new(),
    };
    for (governance, capsule_padding) in [(successor, Class::KiB16), (original, Class::KiB4)] {
        let key = Key {
            pool,
            revision: governance.lifecycle.governance_revision,
        };
        let row = Row {
            governance,
            capsule_padding,
        };
        block.private_settlement_padding.insert(key, row);
        // The current row alone cannot authenticate the missing archive, nor
        // can a row that arrived only in the overlay after certification.
        assert!(require_padding_targets(&snapshot, &block, pool, &projection).is_err());
        snapshot.entries.push(WorldStateSnapshotEntryV1 {
            field_id: "world.private_settlement_padding".into(),
            kind: WorldStateElementKindV1::Table,
            key_hash: Some(hash_value(&key).unwrap()),
            value_hash: hash_value(&row).unwrap(),
        });
    }
    snapshot.entries.sort_by_key(|entry| entry.key_hash);
    require_padding_targets(&snapshot, &block, pool, &projection).unwrap();
    block.private_settlement_padding.insert(
        Key {
            pool,
            revision: original.lifecycle.governance_revision,
        },
        Row {
            governance: original,
            capsule_padding: Class::KiB16,
        },
    );
    assert!(require_padding_targets(&snapshot, &block, pool, &projection).is_err());
}
