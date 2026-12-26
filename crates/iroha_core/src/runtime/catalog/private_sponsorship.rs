//! Child-governed selection of local sponsorship. The complete family moves as one.
//! Existing Worlds, funding rows and the original child foundation keep their definitions.

use super::*;
use crate::state::WorldReadOnly;
use additions::PRIVATE_SPONSORSHIP as PROGRAM;
use iroha_data_model::asset::{AssetBalancePolicy, AssetBalanceScope, AssetId};
use mv::storage::StorageReadOnly as _;

fn invalid(reason: &str) -> CatalogError {
    CatalogError::Addition {
        module: PROGRAM.module.into(),
        reason: reason.into(),
    }
}

fn binding<'a>(selection: &'a RootSelectionV1, wire: &str) -> Option<&'a BindingV1> {
    selection
        .bindings
        .binary_search_by(|b| b.wire_id.as_str().cmp(wire))
        .ok()
        .map(|i| &selection.bindings[i])
}

/// A publication alone grants nothing. The selection is checked for completeness
/// at activation, including the second check at the actual block boundary.
pub(crate) fn selected(selection: &RootSelectionV1) -> bool {
    let Some(first) = binding(selection, PROGRAM.rebinds[0]) else {
        return false;
    };
    let Ok(catalog) = release_catalog() else {
        return false;
    };
    catalog.native_module(&first.implementation) == Some(PROGRAM.module)
        && selection
            .active
            .binary_search(&first.implementation)
            .is_ok()
        && PROGRAM.rebinds.iter().all(|wire| {
            binding(selection, wire).is_some_and(|b| {
                b.implementation == first.implementation
                    && selection.active.binary_search(&b.interface).is_ok()
            })
        })
}

/// Program administration and charging have the same owner. Emergency
/// containment of that owner stops new charges, including those via contracts.
pub(crate) fn admits(selection: &RootSelectionV1, height: u64) -> bool {
    selected(selection)
        && PROGRAM.rebinds.iter().all(|wire| {
            binding(selection, wire).is_some_and(|b| {
                [b.implementation, b.interface]
                    .iter()
                    .all(|id| crate::runtime::blocking_restriction(selection, id, height).is_none())
            })
        })
}

/// Exact native operations admitted by the child scope reviewer. A receipt
/// allocation has no use on an independently executing, single-scope ledger.
pub(crate) fn local_instruction(instruction: &iroha_data_model::isi::InstructionBox) -> bool {
    iroha_data_model::isi::instruction_wire_id(instruction).is_some_and(|wire| {
        wire != "nexus::RegisterVerifiedFeeSponsorVaultAllocation"
            && PROGRAM.rebinds.contains(&wire)
    })
}

/// Resolve the current domain and balance policy at both stage and spend.
pub(crate) fn local_asset(
    world: &impl WorldReadOnly,
    id: &iroha_data_model::asset::AssetDefinitionId,
    scope: iroha_model_base::topology::DataSpaceId,
) -> bool {
    world.asset_definitions().get(id).is_some_and(|d| {
        d.balance_scope_policy() == AssetBalancePolicy::DataspaceRestricted
            && d.owning_domain.as_ref().is_some_and(|domain| {
                world.domain(domain).is_ok()
                    && world
                        .dataspace_catalog()
                        .by_alias(domain.dataspace().as_ref())
                        .map(|d| d.id)
                        == Some(scope)
            })
    })
}

pub(crate) fn check_transition(
    world: &impl WorldReadOnly,
    current: &RootSelectionV1,
    next: &RootSelectionV1,
) -> Result<(), CatalogError> {
    let catalog = release_catalog()?;
    let before = selected(current);
    let after = selected(next);
    if !after {
        if before
            || PROGRAM.rebinds.iter().any(|wire| {
                binding(next, wire).is_some_and(|b| {
                    catalog.native_module(&b.implementation) == Some(PROGRAM.module)
                })
            })
        {
            return Err(invalid("private sponsorship cannot be split or removed"));
        }
        return Ok(());
    }
    // Only original signed child genesis installs this authenticated authority.
    // The universal root cannot opt in by publishing the same definitions.
    let child = world
        .runtime_child_admin_state()
        .as_ref()
        .ok_or_else(|| invalid("missing signed child administrator"))?;
    if !crate::runtime::child_admin::enabled(next).map_err(|e| invalid(&e))? {
        return Err(invalid(
            "private sponsorship requires the signed child administrator foundation",
        ));
    }
    let fees = world
        .parameters()
        .root_fees()
        .ok_or_else(|| invalid("missing signed root fees"))?;
    let account = &fees.sponsor_vault_custody_account_id;
    if account == &fees.fee_sink_account_id
        || world.accounts().get(account).is_none()
        || crate::retail_fee::has_enrollment_record(world, account)
        // A DAY currency requires identity-bound retail endpoints and cannot
        // accept protocol vault funding or ordinary reserve transfers.
        || world.smart_contract_state().get(&crate::state::retail_daily_limit_state::activation_key(&fees.fee_asset_id)).is_some()
        || !local_asset(world, &fees.fee_asset_id,child.root.dataspace)
    {
        return Err(invalid(
            "private sponsorship requires separate registered non-retail custody and the signed local currency",
        ));
    }
    if !before {
        let addition = catalog.single_rebind_for(current, PROGRAM)?;
        if !addition.rebinds.iter().all(|(wire, interface)| {
            binding(next, wire).is_some_and(|b| {
                b.interface == *interface && b.implementation == addition.implementation
            })
        }) {
            return Err(invalid(
                "private sponsorship requires its exact predecessor composition",
            ));
        }
        let balance = AssetId::with_scope(
            fees.fee_asset_id.clone(),
            account.clone(),
            AssetBalanceScope::Dataspace(child.root.dataspace),
        );
        // Do not change the rules for a pending AMX refund, destination or
        // retail commission. The last case waits for the existing assessments
        // in this currency to drain without decoding a registry during cutover.
        if world
            .assets()
            .get(&balance)
            .is_some_and(|value| !value.as_ref().is_zero())
            || crate::sumeragi::amx::retained_account(world, account)
            || world
                .sumeragi_amx_participant()
                .canonical()
                .is_some_and(|state| {
                    state.escrows.iter().any(|entry| {
                        entry.settled.is_none()
                            && entry.leg.source.definition() == &fees.fee_asset_id
                            && entry.leg.retail_assessment.is_some()
                    })
                })
            || world.game_custody_by_account().get(account).is_some()
            || crate::state::range_bounds::index_members(world.asset_escrows_by_seller(), account)
                .next()
                .is_some()
            || crate::state::range_bounds::index_members(world.asset_escrows_by_buyer(), account)
                .next()
                .is_some()
            || crate::state::verified_fee_sponsor_vault_allocation_rows(world)
                .next()
                .is_some()
            || !world.fee_sponsor_programs().is_empty()
            || !world.fee_sponsor_vaults().is_empty()
            || !world.fee_sponsor_budget_counters().is_empty()
            || !world.fee_sponsor_enrollments().is_empty()
            || !world.fee_sponsor_program_revisions().is_empty()
        {
            return Err(invalid(
                "private sponsorship requires unused custody, settled fee obligations and empty sponsor ledgers",
            ));
        }
    }
    Ok(())
}

/// At raw World restore there is no projected routing catalog yet. Check the
/// signed root, asset and exact backing using persisted records alone. Normal
/// fee admission revalidates the domain alias against the projected catalog.
pub(crate) fn check_snapshot(world: &impl WorldReadOnly) -> Result<(), CatalogError> {
    let selection = world.runtime_selection();
    if !selected(selection) {
        return check_transition(world, selection, selection);
    }
    let root = &world
        .runtime_child_admin_state()
        .as_ref()
        .ok_or_else(|| invalid("missing private root authority"))?
        .root;
    let policy = world
        .parameters()
        .root_fees()
        .ok_or_else(|| invalid("missing private fee policy"))?;
    let custody = &policy.sponsor_vault_custody_account_id;
    if !crate::runtime::child_admin::enabled(selection).map_err(|e| invalid(&e))?
        || custody == &policy.fee_sink_account_id
        || world.accounts().get(custody).is_none()
        || crate::retail_fee::has_enrollment_record(world, custody)
        || world
            .asset_definitions()
            .get(&policy.fee_asset_id)
            .is_none_or(|definition| {
                definition.balance_scope_policy() != AssetBalancePolicy::DataspaceRestricted
                    || definition
                        .owning_domain
                        .as_ref()
                        .is_none_or(|domain| world.domain(domain).is_err())
            })
        || crate::state::verified_fee_sponsor_vault_allocation_rows(world)
            .next()
            .is_some()
    {
        return Err(invalid("invalid private root custody"));
    }
    let mut allocated = iroha_primitives::numeric::Quantity::zero();
    for (key, vault) in world.fee_sponsor_vaults().iter() {
        if key != &vault.key
            || key.asset_definition_id != policy.fee_asset_id
            || world.fee_sponsor_programs().get(&key.program_id).is_none()
        {
            return Err(invalid("foreign or unowned private program balance"));
        }
        allocated = allocated
            .checked_add(&vault.balance)
            .map_err(|_| invalid("private vault sum overflow"))?;
    }
    let id = AssetId::with_scope(
        policy.fee_asset_id.clone(),
        custody.clone(),
        AssetBalanceScope::Dataspace(root.dataspace),
    );
    if !world.assets().get(&id).map_or_else(
        || allocated.is_zero(),
        |amount| amount.as_ref() == &allocated,
    ) {
        return Err(invalid(
            "private vault sum differs from scoped physical custody",
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::World;
    #[test]
    fn private_fee_sponsor_requires_a_complete_governed_child_selection() {
        let catalog = release_catalog().unwrap();
        let (original, definitions) = catalog.child_foundation().unwrap();
        assert_eq!(
            crate::runtime::child_foundation_selection_id().unwrap(),
            original.id().unwrap()
        );
        let network = NetworkId::from_genesis_hash(iroha_crypto::HashOf::from_untyped_unchecked(
            iroha_crypto::Hash::prehashed([13; 32]),
        ));
        let change = catalog
            .activation(PROGRAM.module, &original, &definitions, network, 9, [4; 32])
            .unwrap();
        let after = change.apply(&original, &definitions).unwrap().selection;
        assert!(!selected(&original));
        assert!(admits(&after, 9));
        assert_eq!(catalog.unsupported(&after), None);
        assert_eq!(after.installed_storage, original.installed_storage);
        let global = World::default();
        let world = global.view();
        assert!(check_transition(&world, &original, &after).is_err());
        assert!(check_transition(&world, &after, &original).is_err());
        for wire in PROGRAM.rebinds {
            let mut partial = after.clone();
            *partial
                .bindings
                .iter_mut()
                .find(|b| b.wire_id == *wire)
                .unwrap() = binding(&original, wire).unwrap().clone();
            assert!(!selected(&partial));
            assert!(check_transition(&world, &original, &partial).is_err());
        }
    }
}
