//! Exact pinned staking custody and aggregate reserve validation at both snapshot cuts.

use super::*;
use iroha_data_model::nexus::DelegationContract;

/// A global request stops new elections before a certified replacement ends
/// the tenure. Participant registrations record both boundaries together.
pub(super) fn validate_validator_tenure(
    record: &PublicLaneValidatorRecord,
) -> Result<(), &'static str> {
    use PublicLaneValidatorStatus as Status;

    let start = record.activation_height;
    let requested = record.election_exit_height;
    let end = record.deactivation_height;
    if start == 0 {
        return Err("activation height must be positive");
    }
    if requested.is_some_and(|height| height < start) || end.is_some_and(|height| height < start) {
        return Err("exit or deactivation height precedes activation height");
    }
    if end.is_some_and(|height| requested.is_none_or(|request| request > height)) {
        return Err("deactivation lacks an earlier or matching exit request");
    }
    match record.status {
        Status::PendingActivation(height) if height != start => {
            Err("pending height does not match activation height")
        }
        Status::AwaitingReadiness(_) if record.lane_id != LaneId::SINGLE => {
            Err("only a global validator can await readiness")
        }
        Status::PendingActivation(_) | Status::Active | Status::AwaitingReadiness(_) => {
            if requested.is_some() {
                return Err("eligible or suspended tenure already has an exit request");
            }
            Ok(())
        }
        Status::Exited if end.is_none() => Err("completed exit has no deactivation height"),
        Status::Exited | Status::Exiting(_) | Status::Slashed(_) => {
            if requested.is_none() {
                return Err("terminal tenure has no exit request");
            }
            if record.lane_id != LaneId::SINGLE && end.is_none() {
                return Err("participant exit has no deactivation height");
            }
            Ok(())
        }
    }
}

/// A deposit at H can start at H+1 or a later scheduled activation. Compaction
/// only uses existing starts. Check both saved cuts against their own clocks.
pub(super) fn validate_stake_lot_heights_at_cut(
    world: &impl WorldReadOnly,
    height: u64,
) -> Result<(), String> {
    // Genesis top-ups share height one with registration. Before genesis
    // there cannot yet be a deposit made at an ordinary carrier height.
    let latest = if height <= 1 {
        1
    } else {
        height.saturating_add(1)
    };
    for (key, share) in world.public_lane_stake_shares().iter() {
        let newest = std::iter::once(&share.lots)
            .chain(share.pending_unbonds.values().map(|pending| &pending.lots))
            .filter_map(|lots| lots.last_key_value().map(|(&start, _)| start))
            .max();
        // Only a future activation needs a registration lookup. Earlier starts
        // are already checked against the activation floor in reserve validation.
        if let Some(start) = newest.filter(|start| *start > latest)
            && world
                .public_lane_validators()
                .get(&(key.0, key.1.clone()))
                .is_none_or(|record| record.activation_height != start)
        {
            return Err(
                "staking liability lot starts after the restored deposit window".to_owned(),
            );
        }
    }
    Ok(())
}

/// Reconcile durable reward history and live backing. Return the latest retained
/// right's height so the snapshot reader can check its own cut without rescanning.
pub fn validate_public_lane_stake_reserves_for_restore(
    world: &impl WorldReadOnly,
) -> Result<u64, crate::execution_attempt::ExecutionAttemptError<String>> {
    let latest = crate::validation_fee_rewards::validate_fee_reward_history(world)
        .map_err(|error| error.map_rejection(|error| error.to_string()))?;
    validate_public_lane_stake_reserves(world)?;
    Ok(latest)
}

/// Reconcile pinned custody with all bonded and pending shares and exact asset backing.
pub fn validate_public_lane_stake_reserves(
    world: &impl WorldReadOnly,
) -> Result<(), crate::execution_attempt::ExecutionAttemptError<String>> {
    crate::validation_fee_rewards::validate_fee_custody_backing(world)
        .map_err(|error| error.map_rejection(|error| error.to_string()))?;
    let parameters = world.sumeragi_npos_parameters()?;
    let currency = parameters
        .as_ref()
        .map(|params| &params.xor_asset_definition_id);
    (|| -> Result<(), String> {
    let mut by_validator = BTreeMap::<(LaneId, AccountId), (Quantity, Quantity, Quantity, Quantity)>::new();
    for (key, share) in world.public_lane_stake_shares().iter() {
        if !public_lane_stake_share_matches_key(key, share) {
            return Err("staking custody source contains a noncanonical share".to_owned());
        }
        // Persisting a fully consumed position would occupy a share slot and
        // prevent pruning its exited registration even at zero custody.
        if share.bonded.is_zero() && share.pending_unbonds.is_empty() {
            return Err("staking custody contains an empty stake position".to_owned());
        }
        share.validate_lots().map_err(str::to_owned)?;
        let validator_key = (key.0, key.1.clone());
        let validator = world
            .public_lane_validators()
            .get(&validator_key)
            .ok_or_else(|| "staking custody source share has no validator".to_owned())?;
        if !public_lane_validator_record_matches_key(&validator_key, validator)
            || validator.stake_account != validator.validator
        {
            return Err("staking custody source contains a noncanonical validator".to_owned());
        }
        for lots in std::iter::once(&share.lots)
            .chain(share.pending_unbonds.values().map(|request| &request.lots))
        {
            if lots.first_key_value().is_some_and(|(&start, _)| start < validator.activation_height) {
                return Err("staking liability lots predate the registration".to_owned());
            }
            // The exit request closes deposits even if replacement is delayed.
            // A final same-block top-up can start at the exit boundary itself.
            if let Some(exit) = validator.election_exit_height
                && lots.last_key_value().is_some_and(|(&start, _)| start > exit)
            {
                return Err("staking liability lot starts after the exit boundary".to_owned());
            }
        }
        let (bonded, self_bonded, pending, nominated) = by_validator
            .entry(validator_key)
            .or_default();
        *bonded = bonded
            .checked_add(&share.bonded)
            .map_err(|_| "staking bonded total overflowed".to_owned())?;
        if key.2 == validator.validator {
            *self_bonded = self_bonded
                .checked_add(&share.bonded)
                .map_err(|_| "staking self-bonded total overflowed".to_owned())?;
        } else {
            let signed = DelegationContract::read(&share.metadata).map_err(str::to_owned)?;
            if signed.is_none() || signed != DelegationContract::read(&validator.metadata).map_err(str::to_owned)? {
                return Err("staking nomination does not match signed delegation terms".to_owned());
            }
            *nominated = nominated.checked_add(&share.bonded)
                .map_err(|_| "staking nomination overflowed".to_owned())?;
        }
        for (request_id, request) in &share.pending_unbonds {
            if request_id != &request.request_id
                || request.amount.is_zero()
                || request.slashable_through_height == 0
                || request.liability_release_height < request.slashable_through_height
            {
                return Err(
                    "staking custody source contains a noncanonical pending unbond".to_owned(),
                );
            }
            // The predecessor cut must cover the full native window as well.
            let policy = parameters.as_ref().ok_or("pending stake requires signed NPoS parameters")?;
            let minimum_release = request.slashable_through_height
                .checked_add(policy.evidence_horizon_blocks())
                .and_then(|height| height.checked_add(policy.slashing_delay_blocks()))
                .ok_or("staking liability release height overflows")?;
            if request.liability_release_height < minimum_release {
                return Err("staking liability release precedes the signed penalty deadline".to_owned());
            }
            let latest = request.slashable_through_height.saturating_add(1).max(validator.activation_height);
            if request.lots.last_key_value().is_some_and(|(&start, _)| start > latest) {
                return Err("pending stake lot starts after the unbond window".to_owned());
            }
            if key.2 != validator.validator {
                *nominated = nominated.checked_add(&request.amount)
                    .map_err(|_| "staking pending nomination overflowed".to_owned())?;
            }
            *pending = pending
                .checked_add(&request.amount)
                .map_err(|_| "staking pending-unbond total overflowed".to_owned())?;
        }
    }
    let mut expected_custody = BTreeMap::new();
    for (key, validator) in world.public_lane_validators().iter() {
        if !public_lane_validator_record_matches_key(key, validator)
            || validator.stake_account != validator.validator
        {
            return Err("staking custody source contains a noncanonical validator".to_owned());
        }
        validate_validator_tenure(validator).map_err(str::to_owned)?;
        let terms = DelegationContract::read(&validator.metadata).map_err(str::to_owned)?;
        let (bonded, self_bonded, pending, nominated) = by_validator
            .remove(key)
            .unwrap_or_default();
        if !nominated.is_zero() && !terms.is_some_and(|terms| terms.covers(&nominated)) {
            return Err("staking nominations exceed validator capacity".to_owned());
        }
        if bonded != validator.total_stake || self_bonded != validator.self_stake {
            return Err("staking validator totals do not match canonical shares".to_owned());
        }
        let held = bonded
            .checked_add(&pending)
            .map_err(|_| "staking held total overflowed".to_owned())?;
        if !held.is_zero() {
            expected_custody.insert(key.clone(), held);
        }
    }
    let mut expected_reserves = BTreeMap::<AssetId, Quantity>::new();
    for (key, (asset, held)) in world.public_lane_stake_custody().iter() {
        validate_xor_custody_shape(world, asset).map_err(|error| error.to_string())?;
        if currency != Some(asset.definition()) {
            return Err(
                "staking custody does not use the committed network XOR identity".to_owned(),
            );
        }
        if held.is_zero() || expected_custody.remove(key).as_ref() != Some(held) {
            return Err(
                "pinned staking custody is zero, orphaned or differs from canonical shares"
                    .to_owned(),
            );
        }
        let total = expected_reserves
            .entry(asset.clone())
            .or_insert_with(Quantity::zero);
        *total = total
            .checked_add(held)
            .map_err(|_| "staking reserve total overflowed".to_owned())?;
    }
    if !expected_custody.is_empty() {
        return Err("positive staking liability has no pinned custody asset".to_owned());
    }
    if world
        .public_lane_stake_reserves()
        .iter()
        .ne(expected_reserves.iter())
    {
        return Err("staking reserves do not match pinned validator custody".to_owned());
    }
    for (asset, reserved) in expected_reserves {
        let balance = world
            .assets()
            .get(&asset)
            .ok_or_else(|| format!("staking/reward custody asset {asset} is missing"))?;
        if balance.as_ref() < &reserved {
            return Err(format!(
                "staking/reward custody asset {asset} balance {} is below combined reserves {reserved}",
                balance.as_ref(),
            ));
        }
    }
    Ok(())
    })().map_err(crate::execution_attempt::ExecutionAttemptError::Rejected)
}

#[cfg(test)]
mod tests {
    use super::*;
    use iroha_data_model::nexus::PublicLaneUnbonding;
    use iroha_test_samples::{ALICE_ID, ALICE_KEYPAIR, BOB_ID};

    fn fixture() -> (World, AssetId) {
        let mut world = World::new();
        let asset = AssetId::new(
            SumeragiNposParameters::default().xor_asset_definition_id,
            ALICE_ID.clone(),
        );
        for account in [ALICE_ID.clone(), BOB_ID.clone()] {
            let (id, value) = Account::new(account.clone())
                .build(&account)
                .into_key_value();
            world.accounts.insert(id, value);
        }
        let mut world = super::super::custody_fixture::registered_custody_world_for_test(
            world,
            &asset,
            Quantity::from(125_u64),
        );
        {
            let mut parameters = crate::state::parameter_cell_block_for_testing(&world)
                .expect("funded original parameter-only fixture block");
            crate::state::set_parameter_cell_for_testing(
                &mut parameters,
                iroha_data_model::parameter::Parameter::Custom(
                    SumeragiNposParameters {
                        evidence_horizon_blocks: 1,
                        slashing_delay_blocks: 1,
                        ..SumeragiNposParameters::default()
                    }
                    .into_custom_parameter(),
                ),
                world.sccp_committee_generations.allocation_budget(),
            )
            .expect("valid fixture parameters");
            parameters.commit();
        }
        let key = (LaneId::SINGLE, ALICE_ID.clone());
        world.public_lane_validators.insert(
            key.clone(),
            PublicLaneValidatorRecord {
                lane_id: key.0,
                validator: key.1.clone(),
                peer_id: PeerId::new(ALICE_KEYPAIR.public_key().clone()),
                stake_account: key.1.clone(),
                total_stake: Quantity::from(100_u64),
                self_stake: Quantity::from(100_u64),
                metadata: crate::smartcontracts::isi::staking::tests::delegation_fixture_terms(),
                status: PublicLaneValidatorStatus::Active,
                activation_height: 1,
                election_exit_height: None,
                deactivation_height: None,
            },
        );
        world.public_lane_stake_shares.insert(
            (key.0, key.1.clone(), key.1.clone()),
            PublicLaneStakeShare {
                lane_id: key.0,
                validator: key.1.clone(),
                staker: key.1.clone(),
                lots: [(1, Quantity::from(100_u64))].into(),
                bonded: Quantity::from(100_u64),
                pending_unbonds: BTreeMap::new(),
                metadata: Metadata::default(),
            },
        );
        let request_id = Hash::new(b"pinned staking pending");
        world.public_lane_stake_shares.insert(
            (key.0, key.1.clone(), BOB_ID.clone()),
            PublicLaneStakeShare {
                lane_id: key.0,
                validator: key.1.clone(),
                staker: BOB_ID.clone(),
                lots: Default::default(),
                bonded: Quantity::zero(),
                pending_unbonds: BTreeMap::from([(
                    request_id,
                    PublicLaneUnbonding {
                        request_id,
                        lots: [(1, Quantity::from(25_u64))].into(),
                        amount: Quantity::from(25_u64),
                        release_at_ms: 1000,
                        slashable_through_height: 1,
                        liability_release_height: 3,
                    },
                )]),
                metadata: crate::smartcontracts::isi::staking::tests::delegation_fixture_terms(),
            },
        );
        world
            .public_lane_stake_custody
            .insert(key, (asset.clone(), Quantity::from(125_u64)));
        world
            .public_lane_stake_reserves
            .insert(asset.clone(), Quantity::from(125_u64));
        (world, asset)
    }

    fn restore(value: json::Value) -> Result<Box<State>, deserialize::StateRestoreError> {
        deserialize::KuraSeed {
            execution_budget: iroha_allocation::AllocationBudget::new(
                iroha_config::parameters::defaults::pipeline::IVM_EXECUTION_MAX_BYTES,
            ),
            lane_manifests: Arc::new(LaneManifestRegistry::empty()),
            kura: Kura::blank_kura_for_testing(),
            query_handle: crate::query::store::LiveQueryStore::start_test(),
            #[cfg(feature = "telemetry")]
            telemetry: crate::telemetry::StateTelemetry::default(),
        }
        .into_state_from_json(value)
    }

    #[test]
    fn restored_global_exit_keeps_open_tenure_until_actual_release() {
        use PublicLaneValidatorStatus as Status;

        let (world, _) = fixture();
        let key = (LaneId::SINGLE, ALICE_ID.clone());
        let set_tenure = |status, requested, end| {
            let mut rows = world.public_lane_validators.block();
            let row = rows.get_mut(&key).unwrap();
            row.status = status;
            row.election_exit_height = requested;
            row.deactivation_height = end;
            rows.commit();
        };
        for status in [Status::Exiting(42), Status::Slashed(Hash::new(b"delayed"))] {
            set_tenure(status, Some(8), None);
            world.validate_quantity_ledger_invariants().unwrap();
            validate_public_lane_stake_reserves(&world.view()).unwrap();
            let mut participant = world
                .public_lane_validators
                .view()
                .get(&key)
                .unwrap()
                .clone();
            participant.lane_id = LaneId::new(7);
            assert!(validate_validator_tenure(&participant).is_err());
            participant.deactivation_height = Some(8);
            validate_validator_tenure(&participant).unwrap();
            set_tenure(status, Some(8), Some(19));
            world.validate_quantity_ledger_invariants().unwrap();
            validate_public_lane_stake_reserves(&world.view()).unwrap();
        }
        for (status, requested, end) in [
            (Status::Exiting(42), None, None),
            (Status::Exiting(42), Some(0), None),
            (Status::Slashed(Hash::new(b"missing")), None, None),
            (Status::Slashed(Hash::new(b"too early")), Some(0), None),
            (Status::Slashed(Hash::new(b"missing")), None, Some(8)),
            (Status::Exited, Some(8), None),
            (Status::Exited, Some(8), Some(7)),
            (Status::Active, Some(8), None),
            (Status::AwaitingReadiness(2), Some(8), None),
            (Status::PendingActivation(9), None, None),
        ] {
            set_tenure(status, requested, end);
            assert!(world.validate_quantity_ledger_invariants().is_err());
            assert!(validate_public_lane_stake_reserves(&world.view()).is_err());
        }
        set_tenure(Status::Exited, Some(8), Some(19));
        world.validate_quantity_ledger_invariants().unwrap();
        validate_public_lane_stake_reserves(&world.view()).unwrap();
        let mut block = world.block();
        let own = (key.0, key.1.clone(), key.1.clone());
        block.public_lane_stake_shares.get_mut(&own).unwrap().lots = [(8, 100_u64.into())].into();
        validate_public_lane_stake_reserves(&block).unwrap();
        block.public_lane_stake_shares.get_mut(&own).unwrap().lots = [(9, 100_u64.into())].into();
        assert!(validate_public_lane_stake_reserves(&block).is_err());
    }

    #[test]
    fn restored_lots_obey_both_cut_heights_and_the_original_pending_window() {
        let (world, _) = fixture();
        let mut block = world.block();
        let own = (LaneId::SINGLE, ALICE_ID.clone(), ALICE_ID.clone());
        let nominee = (LaneId::SINGLE, ALICE_ID.clone(), BOB_ID.clone());
        let request = Hash::new(b"pinned staking pending");
        validate_stake_lot_heights_at_cut(&block, 0).unwrap();
        validate_stake_lot_heights_at_cut(&block, 1).unwrap();
        block.public_lane_stake_shares.get_mut(&own).unwrap().lots = [(2, 100_u64.into())].into();
        assert!(validate_stake_lot_heights_at_cut(&block, 1).is_err());
        block.public_lane_stake_shares.get_mut(&own).unwrap().lots = [(4, 100_u64.into())].into();
        validate_stake_lot_heights_at_cut(&block, 3).unwrap();
        assert!(validate_stake_lot_heights_at_cut(&block, 2).is_err());
        block.public_lane_stake_shares.get_mut(&own).unwrap().lots = [(1, 100_u64.into())].into();
        let set_pending = |block: &mut WorldBlock<'_>, start, release| {
            let share = block.public_lane_stake_shares.get_mut(&nominee).unwrap();
            let pending = share.pending_unbonds.get_mut(&request).unwrap();
            pending.lots = [(start, pending.amount.clone())].into();
            pending.slashable_through_height = 5;
            pending.liability_release_height = release;
        };
        set_pending(&mut block, 4, 7);
        validate_public_lane_stake_reserves(&block).unwrap();
        validate_stake_lot_heights_at_cut(&block, 3).unwrap();
        assert!(validate_stake_lot_heights_at_cut(&block, 2).is_err());
        set_pending(&mut block, 4, 6);
        assert!(validate_public_lane_stake_reserves(&block).is_err());
        // A top-up at H immediately unbonded at H can be first liable
        // at H+1 even if the withdrawal's frozen cutoff is H itself.
        set_pending(&mut block, 6, 7);
        validate_public_lane_stake_reserves(&block).unwrap();
        validate_stake_lot_heights_at_cut(&block, 5).unwrap();
        set_pending(&mut block, 7, 7);
        assert!(validate_public_lane_stake_reserves(&block).is_err());

        // A cancelled future registration may never have been liable at all.
        let validator = block
            .public_lane_validators
            .get_mut(&(own.0, own.1.clone()))
            .unwrap();
        validator.activation_height = 9;
        validator.status = PublicLaneValidatorStatus::PendingActivation(9);
        block.public_lane_stake_shares.get_mut(&own).unwrap().lots = [(9, 100_u64.into())].into();
        set_pending(&mut block, 9, 7);
        validate_public_lane_stake_reserves(&block).unwrap();
        validate_stake_lot_heights_at_cut(&block, 2).unwrap();
    }

    #[test]
    fn pinned_stake_custody_requires_exact_liabilities_and_backing() {
        let (mut world, asset) = fixture();
        assert!(validate_public_lane_stake_reserves(&world.view()).is_ok());
        // Every bonded and pending-unbond unit must remain backed.
        let (id, value) = Asset::new(asset.clone(), Quantity::from(124_u64)).into_key_value();
        world.assets.insert(id, value);
        let error = validate_public_lane_stake_reserves(&world.view())
            .map_err(crate::execution_attempt::expect_completed_rejection)
            .unwrap_err();
        assert!(error.contains("below combined reserves"), "{error}");
        let (id, value) = Asset::new(asset.clone(), Quantity::from(125_u64)).into_key_value();
        world.assets.insert(id, value);
        world.public_lane_stake_custody.insert(
            (LaneId::SINGLE, ALICE_ID.clone()),
            (asset.clone(), Quantity::from(100_u64)),
        );
        assert!(
            validate_public_lane_stake_reserves(&world.view()).is_err(),
            "pending unbonds remain held"
        );
        world.public_lane_stake_custody.insert(
            (LaneId::SINGLE, ALICE_ID.clone()),
            (asset.clone(), Quantity::from(125_u64)),
        );
        world
            .public_lane_stake_reserves
            .insert(asset, Quantity::from(124_u64));
        assert!(
            validate_public_lane_stake_reserves(&world.view()).is_err(),
            "aggregate must be exact"
        );
    }

    #[test]
    fn restored_nominations_require_matching_commission_and_exact_lots() {
        let (world, _) = fixture();
        let key = (LaneId::SINGLE, ALICE_ID.clone(), BOB_ID.clone());
        let mut block = world.block();
        block
            .public_lane_stake_shares
            .get_mut(&key)
            .unwrap()
            .metadata = Metadata::default();
        assert!(
            validate_public_lane_stake_reserves(&block)
                .unwrap_err()
                .to_string()
                .contains("signed delegation terms")
        );
        let mut terms = crate::smartcontracts::isi::staking::tests::delegation_fixture_terms();
        terms.insert(DelegationContract::COMMISSION.parse().unwrap(), 10_u32);
        block
            .public_lane_stake_shares
            .get_mut(&key)
            .unwrap()
            .metadata = terms.clone();
        assert!(
            validate_public_lane_stake_reserves(&block)
                .unwrap_err()
                .to_string()
                .contains("signed delegation terms")
        );
        // Only the pending 25 XOR is delegated. The operator's 100 XOR is exempt.
        terms.insert(
            DelegationContract::LIMIT.parse().unwrap(),
            24_999_999_999_u64,
        );
        let operator = (key.0, key.1.clone());
        block
            .public_lane_validators
            .get_mut(&operator)
            .unwrap()
            .metadata = terms.clone();
        block
            .public_lane_stake_shares
            .get_mut(&key)
            .unwrap()
            .metadata = terms.clone();
        assert!(
            validate_public_lane_stake_reserves(&block)
                .unwrap_err()
                .to_string()
                .contains("exceed validator capacity")
        );
        terms.insert(
            DelegationContract::LIMIT.parse().unwrap(),
            25_000_000_000_u64,
        );
        block
            .public_lane_validators
            .get_mut(&operator)
            .unwrap()
            .metadata = terms.clone();
        assert!(
            validate_public_lane_stake_reserves(&block)
                .unwrap_err()
                .to_string()
                .contains("signed delegation terms")
        );
        block
            .public_lane_stake_shares
            .get_mut(&key)
            .unwrap()
            .metadata = terms;
        validate_public_lane_stake_reserves(&block).unwrap();
        let share = block.public_lane_stake_shares.get_mut(&key).unwrap();
        share
            .pending_unbonds
            .values_mut()
            .next()
            .unwrap()
            .lots
            .clear();
        assert!(
            validate_public_lane_stake_reserves(&block)
                .unwrap_err()
                .to_string()
                .contains("lots")
        );
    }

    #[test]
    fn pinned_stake_custody_rejects_wrong_xor_scope_and_precision() {
        use iroha_data_model::asset::{AssetBalancePolicy, AssetBalanceScope};
        use iroha_primitives::numeric::NumericSpec;
        let (world, asset) = fixture();
        validate_public_lane_stake_reserves(&world.view()).unwrap();
        for (spec, scope) in [
            (NumericSpec::default(), AssetBalancePolicy::Global),
            (NumericSpec::fractional(18), AssetBalancePolicy::Global),
            (
                NumericSpec::fractional(9),
                AssetBalancePolicy::DataspaceRestricted,
            ),
        ] {
            let mut block = world.block();
            let definition = block.asset_definitions.get_mut(asset.definition()).unwrap();
            definition.spec = spec;
            definition.balance_scope_policy = scope;
            let error = validate_public_lane_stake_reserves(&block).unwrap_err();
            assert!(
                error
                    .to_string()
                    .contains("global network XOR with scale nine"),
                "{error}"
            );
        }
        let mut block = world.block();
        block
            .public_lane_stake_custody
            .get_mut(&(LaneId::SINGLE, ALICE_ID.clone()))
            .unwrap()
            .0 = AssetId::with_scope(
            asset.definition().clone(),
            ALICE_ID.clone(),
            AssetBalanceScope::Dataspace(DataSpaceId::new(7)),
        );
        assert!(
            validate_public_lane_stake_reserves(&block)
                .unwrap_err()
                .to_string()
                .contains("exact global XOR custody")
        );
    }

    #[test]
    fn pinned_stake_custody_snapshot_rejects_wrong_precision_in_both_cuts() {
        use iroha_primitives::numeric::NumericSpec;
        for invalid_previous in [false, true] {
            let (world, asset) = fixture();
            if invalid_previous {
                let mut definitions = world.asset_definitions.block();
                definitions.get_mut(asset.definition()).unwrap().spec = NumericSpec::fractional(18);
                definitions.commit();
            }
            let state = State::new(
                world,
                Kura::blank_kura_for_testing(),
                crate::query::store::LiveQueryStore::start_test(),
            );
            {
                let mut block = state.world.block();
                block
                    .asset_definitions
                    .get_mut(asset.definition())
                    .unwrap()
                    .spec = NumericSpec::fractional(if invalid_previous { 9 } else { 18 });
                block.commit();
            }
            let error = restore(json::to_value(&state).unwrap())
                .err()
                .expect("wrong-precision retained XOR must reject");
            assert!(
                error
                    .to_string()
                    .contains("global network XOR with scale nine"),
                "{error}"
            );
        }
    }

    #[test]
    fn pinned_stake_custody_rejects_missing_orphan_and_zero_rows() {
        let (world, asset) = fixture();
        {
            let mut block = world.block();
            block
                .public_lane_stake_shares
                .get_mut(&(LaneId::SINGLE, ALICE_ID.clone(), BOB_ID.clone()))
                .unwrap()
                .pending_unbonds
                .clear();
            block.public_lane_stake_custody.insert(
                (LaneId::SINGLE, ALICE_ID.clone()),
                (asset.clone(), 100_u64.into()),
            );
            block
                .public_lane_stake_reserves
                .insert(asset.clone(), 100_u64.into());
            assert!(
                validate_public_lane_stake_reserves(&block)
                    .unwrap_err()
                    .to_string()
                    .contains("empty stake position")
            );
        }
        {
            let mut block = world.block();
            block
                .public_lane_stake_custody
                .remove((LaneId::SINGLE, ALICE_ID.clone()));
            assert!(validate_public_lane_stake_reserves(&block).is_err());
        }
        for amount in [Quantity::zero(), Quantity::one()] {
            let mut block = world.block();
            block
                .public_lane_stake_custody
                .insert((LaneId::SINGLE, BOB_ID.clone()), (asset.clone(), amount));
            assert!(validate_public_lane_stake_reserves(&block).is_err());
        }
        let mut block = world.block();
        block.public_lane_stake_reserves.insert(
            AssetId::new(asset.definition().clone(), BOB_ID.clone()),
            Quantity::zero(),
        );
        assert!(validate_public_lane_stake_reserves(&block).is_err());
    }

    #[test]
    fn pinned_stake_custody_snapshot_preserves_and_validates_both_cuts() {
        let (world, asset) = fixture();
        let state = State::new(
            world,
            Kura::blank_kura_for_testing(),
            crate::query::store::LiveQueryStore::start_test(),
        );
        {
            let mut block = state.world.block();
            let key = (LaneId::SINGLE, ALICE_ID.clone());
            let validator = block.public_lane_validators.get_mut(&key).unwrap();
            validator.total_stake = Quantity::from(90_u64);
            validator.self_stake = Quantity::from(90_u64);
            let share = block
                .public_lane_stake_shares
                .get_mut(&(key.0, key.1.clone(), key.1.clone()))
                .unwrap();
            share.bonded = Quantity::from(90_u64);
            share.lots = [(1, share.bonded.clone())].into();
            block
                .public_lane_stake_custody
                .insert(key, (asset.clone(), Quantity::from(115_u64)));
            block
                .public_lane_stake_reserves
                .insert(asset.clone(), Quantity::from(115_u64));
            **block.assets.get_mut(&asset).unwrap() = Quantity::from(115_u64);
            block.commit();
        }
        let value = json::to_value(&state).unwrap();
        let restored = restore(value.clone()).expect("exact current and predecessor custody");
        let roundtrip = json::to_value(restored.as_ref()).unwrap();
        for field in ["public_lane_stake_custody", "public_lane_stake_reserves"] {
            assert_eq!(
                value.as_object().unwrap().get(field),
                roundtrip.as_object().unwrap().get(field),
                "{field}"
            );
            for cut in ["blocks", "revert"] {
                let mut invalid = value.clone();
                invalid
                    .as_object_mut()
                    .unwrap()
                    .get_mut(field)
                    .unwrap()
                    .as_object_mut()
                    .unwrap()
                    .insert(cut.to_owned(), json::Value::Array(Vec::new()));
                assert!(
                    restore(invalid).is_err(),
                    "{field}.{cut} must not lose custody"
                );
            }
        }
        // An invalid new start must fail before publication, then remain
        // detectable on the original undo cut after the current row is repaired.
        for (start, cut) in [(2, "blocks"), (1, "revert")] {
            let mut block = state.world.block();
            let share = block
                .public_lane_stake_shares
                .get_mut(&(LaneId::SINGLE, ALICE_ID.clone(), ALICE_ID.clone()))
                .unwrap();
            share.lots = [(start, share.bonded.clone())].into();
            block.commit();
            let error = restore(json::to_value(&state).unwrap())
                .err()
                .expect("future liability cannot be restored on either cut");
            assert!(
                error
                    .to_string()
                    .contains(&format!("public_lane_stake_shares.{cut}")),
                "{error}"
            );
        }
        for invalid_previous in [false, true] {
            let (mut world, asset) = fixture();
            let initial = if invalid_previous { 124_u64 } else { 125 };
            let (id, balance) = Asset::new(asset.clone(), Quantity::from(initial)).into_key_value();
            world.assets.insert(id, balance);
            let state = State::new(
                world,
                Kura::blank_kura_for_testing(),
                crate::query::store::LiveQueryStore::start_test(),
            );
            let mut block = state.world.block();
            **block.assets.get_mut(&asset).unwrap() =
                Quantity::from(if invalid_previous { 125_u64 } else { 124 });
            block.commit();
            let error = restore(json::to_value(&state).unwrap())
                .err()
                .expect("underbacked combined custody");
            let cut = if invalid_previous { "revert" } else { "blocks" };
            assert!(
                error
                    .to_string()
                    .contains(&format!("public_lane_stake_reserves.{cut}")),
                "{error}"
            );
        }
    }
}
