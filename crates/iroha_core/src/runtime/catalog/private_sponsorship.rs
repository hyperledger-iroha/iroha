//! Child-governed selection of local sponsorship. The complete family moves as one.
//! Existing Worlds, funding rows and the original child foundation keep their definitions.

use super::*;
use crate::state::WorldReadOnly;
use additions::{PRIVATE_FEE_CUSTODY as GUARD, PRIVATE_SPONSORSHIP as PROGRAM};
use iroha_data_model::asset::{AssetBalancePolicy, AssetBalanceScope, AssetId};
use iroha_data_model::nexus::{
    FeeSponsorProgramId, FeeSponsorProgramLifecycle, FeeSponsorProgramRevisionKey,
    FeeSponsorRuleSelector, FeeSponsorVaultKey,
};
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
    owns_family(selection, PROGRAM.module)
}

fn owns_family(selection: &RootSelectionV1, module: &str) -> bool {
    let Some(first) = binding(selection, PROGRAM.rebinds[0]) else {
        return false;
    };
    let Ok(catalog) = release_catalog() else {
        return false;
    };
    catalog.native_module(&first.implementation) == Some(module)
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

/// The guarded foundation rejects credits even before sponsorship is enabled.
/// Existing owners can drain earlier unallocated funds under ordinary authority.
pub(crate) fn custody_protected(world: &impl WorldReadOnly) -> bool {
    let selection = world.runtime_selection();
    selected(selection) || owns_family(selection, GUARD.module)
}

/// Bound new schedule work by both programs and selector lookups per height.
pub(crate) const MAX_ACTIVATIONS_PER_HEIGHT: usize = 16;
pub(crate) const MAX_REVISION_SELECTORS: usize = 256;

/// Recheck mutable preconditions on the same cut for quote projection and
/// block-start execution. The immutable revision was validated at scheduling.
pub(crate) fn activation_ready(
    world: &impl WorldReadOnly,
    id: &FeeSponsorProgramId,
    number: u64,
    height: u64,
) -> bool {
    let Some(child) = world.runtime_child_admin_state().as_ref() else {
        return false;
    };
    let Some(fees) = world.parameters().root_fees() else {
        return false;
    };
    let scope = child.root.dataspace;
    let Some(program) = world.fee_sponsor_programs().get(id) else {
        return false;
    };
    if program.staged_revision != Some(number)
        || matches!(
            program.lifecycle,
            FeeSponsorProgramLifecycle::Closing | FeeSponsorProgramLifecycle::Closed
        )
        || !admits(world.runtime_selection(), height)
        || !crate::state::range_bounds::has_sponsor_enrollment(world, id)
        || !local_asset(world, &fees.fee_asset_id, scope)
    {
        return false;
    }
    let key = FeeSponsorProgramRevisionKey::new(id.clone(), number);
    let Some(revision) = world.fee_sponsor_program_revisions().get(&key) else {
        return false;
    };
    let [budget] = revision.asset_budgets.as_slice() else {
        return false;
    };
    let vault = FeeSponsorVaultKey {
        program_id: id.clone(),
        asset_definition_id: fees.fee_asset_id.clone(),
    };
    let Ok(minimum) = budget.reserve_floor.checked_add(&budget.per_transaction) else {
        return false;
    };
    if budget.asset_definition_id != fees.fee_asset_id
        || world
            .fee_sponsor_vaults()
            .get(&vault)
            .is_none_or(|v| v.balance < minimum)
    {
        return false;
    }
    revision.rules.iter().all(|rule| {
        rule.selectors.iter().all(|selector| match selector {
            FeeSponsorRuleSelector::NativeInstruction(s) => {
                binding(world.runtime_selection(), &s.wire_id).is_some()
                    && s.asset_definition_id.as_ref().is_none_or(|asset| {
                        if rule.effect == iroha_data_model::nexus::FeeSponsorRuleEffect::Allow {
                            local_asset(world, asset, scope)
                        } else {
                            world.asset_definitions().get(asset).is_some()
                        }
                    })
            }
            FeeSponsorRuleSelector::PrivatePayment(s) => {
                binding(world.runtime_selection(), &s.wire_id).is_some()
                    && local_asset(world, &s.asset_definition_id, scope)
            }
            FeeSponsorRuleSelector::ContractCall(s)
            | FeeSponsorRuleSelector::EnrolledMultisigContractCall(s) => {
                world.contract_instances().get(&s.contract_address) == Some(&s.code_hash)
            }
            FeeSponsorRuleSelector::BeneficiaryLimit(_) | FeeSponsorRuleSelector::Multisig(_) => {
                true
            }
            FeeSponsorRuleSelector::Ivm(_) | FeeSponsorRuleSelector::IvmProved(_) => false,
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

/// A drained retirement disables the outgoing owner and explicitly lifts
/// only the dormant counterpart. The disable height gives each governed
/// switch a distinct selection identity, including a later reactivation.
pub(super) fn draft_owner_switch(
    catalog: &ReleaseCatalog,
    current: &RootSelectionV1,
    next: &mut RootSelectionV1,
    transitions: &mut Vec<SelectionTransitionV1>,
    height: u64,
) -> Result<(), CatalogError> {
    use iroha_data_model::runtime::definition::RestrictionV1;
    let wire = PROGRAM.rebinds[0];
    let old = binding(current, wire)
        .ok_or_else(|| invalid("missing custody owner"))?
        .implementation;
    if ![PROGRAM.module, GUARD.module]
        .iter()
        .any(|module| Some(*module) == catalog.native_module(&old))
    {
        // The original bundle still owns unrelated instructions.
        return Ok(());
    }
    if current.restrictions.iter().any(|r| r.definition == old) {
        return Err(invalid(
            "lift containment before changing the private custody owner",
        ));
    }
    let new = binding(next, wire)
        .ok_or_else(|| invalid("missing successor custody owner"))?
        .implementation;
    if let Some(previous) = current.restrictions.iter().find(|r| r.definition == new) {
        if !matches!(previous.restriction, RestrictionV1::Disabled(at) if at < height) {
            return Err(invalid(
                "custody successor is restricted or was just retired",
            ));
        }
        transitions.push(SelectionTransitionV1::Lift(new));
        next.restrictions.retain(|r| r.definition != new);
    }
    let restriction = RestrictionKindV1::Disabled;
    transitions.push(SelectionTransitionV1::Restrict {
        definition: old,
        restriction,
    });
    next.restrictions.push(RestrictionEntryV1 {
        definition: old,
        restriction: restriction.at(height),
    });
    next.restrictions.sort_by_key(|r| r.definition);
    Ok(())
}

/// Only a closed tombstone and its immutable history may cross a disabled
/// period. An account is never implicitly enrolled on a later activation.
fn drained(world: &impl WorldReadOnly) -> bool {
    let Some(fees) = world.parameters().root_fees() else {
        return false;
    };
    world.fee_sponsor_vaults().is_empty()
        && world.fee_sponsor_enrollments().is_empty()
        && world.fee_sponsor_budget_counters().is_empty()
        && world.fee_sponsor_programs().iter().all(|(id, p)| {
            id == &p.id
                && id.sponsor != fees.sponsor_vault_custody_account_id
                && p.payout_account == id.sponsor
                && p.lifecycle == FeeSponsorProgramLifecycle::Closed
                && p.active_revision.is_none()
                && p.staged_revision.is_none()
                && p.scheduled_activation.is_none()
        })
        && world
            .fee_sponsor_program_revisions()
            .iter()
            .all(|(key, revision)| {
                key.program_id == revision.program_id
                    && key.revision == revision.revision
                    && world.fee_sponsor_programs().get(&key.program_id).is_some()
            })
}

/// A caller-supplied change set must preserve the same disabled predecessor
/// and monotonic switch height as an operator draft. Neither a binding alone
/// nor a copied prior selection can bypass the longer disable notice.
pub(crate) fn check_governed_transition(
    world: &impl WorldReadOnly,
    current: &RootSelectionV1,
    next: &RootSelectionV1,
    height: u64,
) -> Result<(), CatalogError> {
    use iroha_data_model::runtime::definition::RestrictionV1;
    check_transition(world, current, next)?;
    if (selected(current) && owns_family(next, GUARD.module))
        || (owns_family(current, GUARD.module) && selected(next))
    {
        let wire = PROGRAM.rebinds[0];
        let old = binding(current, wire)
            .ok_or_else(|| invalid("missing old owner"))?
            .implementation;
        let new = binding(next, wire)
            .ok_or_else(|| invalid("missing new owner"))?
            .implementation;
        if current.restrictions.iter().any(|r| {
            r.definition == old
                || (r.definition == new
                    && !matches!(r.restriction, RestrictionV1::Disabled(at) if at < height))
        }) || !next
            .restrictions
            .iter()
            .any(|r| r.definition == old && r.restriction == RestrictionV1::Disabled(height))
            || next.restrictions.iter().any(|r| r.definition == new)
        {
            return Err(invalid(
                "private custody switch must disable the old owner and activate its exact counterpart at a fresh height",
            ));
        }
    }
    Ok(())
}

pub(crate) fn check_transition(
    world: &impl WorldReadOnly,
    current: &RootSelectionV1,
    next: &RootSelectionV1,
) -> Result<(), CatalogError> {
    let catalog = release_catalog()?;
    let before = selected(current);
    let after = selected(next);
    let guarded_before = owns_family(current, GUARD.module);
    let guarded_after = owns_family(next, GUARD.module);
    if !after && !guarded_after {
        if before
            || guarded_before
            || PROGRAM.rebinds.iter().any(|wire| {
                binding(next, wire).is_some_and(|b| {
                    [PROGRAM.module, GUARD.module]
                        .contains(&catalog.native_module(&b.implementation).unwrap_or_default())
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
    if before != after || guarded_before != guarded_after {
        let addition = catalog.single_rebind_for(current, if after { PROGRAM } else { GUARD })?;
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
        // Custody-only adoption never appropriates the existing balance.
        // The prior owner may still drain it. Activation and retirement
        // require a clean physical cut and no remaining obligations.
        if ((after || before)
            && world
                .assets()
                .get(&balance)
                .is_some_and(|value| !value.as_ref().is_zero()))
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
            || !drained(world)
            || (!before && !guarded_before && !world.fee_sponsor_programs().is_empty())
        {
            return Err(invalid(
                "private sponsorship requires unused custody, settled fee obligations and empty sponsor ledgers",
            ));
        }
    }
    Ok(())
}

/// A new child cannot import a pre-funded custody account. This final H1
/// check covers ordinary transfers that preceded the signed fee parameter.
pub(crate) fn check_foundation(world: &impl WorldReadOnly) -> Result<(), CatalogError> {
    if !owns_family(world.runtime_selection(), GUARD.module) {
        return Ok(());
    }
    check_snapshot(world)?;
    let fees = world
        .parameters()
        .root_fees()
        .ok_or_else(|| invalid("missing initial fee policy"))?;
    let root = world
        .runtime_child_admin_state()
        .as_ref()
        .ok_or_else(|| invalid("missing initial child authority"))?;
    let asset = AssetId::with_scope(
        fees.fee_asset_id.clone(),
        fees.sponsor_vault_custody_account_id.clone(),
        AssetBalanceScope::Dataspace(root.root.dataspace),
    );
    if world
        .assets()
        .get(&asset)
        .is_some_and(|amount| !amount.as_ref().is_zero())
    {
        return Err(invalid("initial fee custody must have no ordinary balance"));
    }
    Ok(())
}

/// At raw World restore there is no projected routing catalog yet. Check the
/// signed root, asset and exact backing using persisted records alone. Normal
/// fee admission revalidates the domain alias against the projected catalog.
pub(crate) fn check_snapshot(world: &impl WorldReadOnly) -> Result<(), CatalogError> {
    let selection = world.runtime_selection();
    let guarded = owns_family(selection, GUARD.module);
    if !guarded && !selected(selection) {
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
            .smart_contract_state()
            .get(&crate::state::retail_daily_limit_state::activation_key(
                &policy.fee_asset_id,
            ))
            .is_some()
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
    if guarded {
        if !drained(world) {
            return Err(invalid("custody-only child retains a sponsor obligation"));
        }
        return Ok(());
    }
    let mut due = BTreeMap::<u64, usize>::new();
    for (id, program) in world.fee_sponsor_programs().iter() {
        if id != &program.id || program.payout_account != id.sponsor || &id.sponsor == custody {
            return Err(invalid("invalid private program owner"));
        }
        if let Some(schedule) = program.scheduled_activation {
            let count = due.entry(schedule.activate_at_height).or_default();
            *count += 1;
            if *count > MAX_ACTIVATIONS_PER_HEIGHT
                || program.staged_revision != Some(schedule.revision)
            {
                return Err(invalid("invalid private activation schedule"));
            }
        }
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
    #[test]
    fn private_fee_sponsor_guarded_child_is_distinct_and_retires_only_after_drain() {
        use iroha_data_model::nexus::FeeSponsorProgram;
        use iroha_test_samples::ALICE_ID;

        let (state, _, _, _) = crate::executor::root_fees::private_sponsor_before_selection();
        let catalog = release_catalog().unwrap();
        let fresh = crate::runtime::guarded_child_foundation_selection_id().unwrap();
        assert_ne!(
            fresh,
            crate::runtime::child_foundation_selection_id().unwrap()
        );
        let (guarded, definitions) = catalog.signed_child_foundation(fresh).unwrap();
        assert_eq!(guarded.id().unwrap(), fresh);
        assert!(!selected(&guarded));
        assert!(owns_family(&guarded, GUARD.module));
        let change = crate::runtime::draft_addition(
            &state.world_view(),
            state.network_id,
            GUARD.module,
            3,
            [9; 32],
        )
        .unwrap();
        assert_eq!(change.successor, fresh);

        let spaces = state.world_view().dataspace_catalog().clone();
        let mut block = state.world.block();
        block.dataspace_catalog = spaces;
        check_transition(&block, block.runtime_selection(), &guarded).unwrap();
        for (id, descriptor) in definitions {
            block.runtime_definitions.insert(id, descriptor);
        }
        *block.runtime_selection.get_mut() = guarded.clone();
        check_foundation(&block).unwrap();
        assert!(custody_protected(&block));
        let start =
            crate::runtime::draft_addition(&block, state.network_id, PROGRAM.module, 4, [9; 32])
                .unwrap();
        let applied = start
            .apply(
                &guarded,
                &crate::runtime::change_set::PublishedDefinitions(&block.runtime_definitions),
            )
            .unwrap();
        check_transition(&block, &guarded, &applied.selection).unwrap();
        for (id, descriptor) in applied.published {
            block.runtime_definitions.insert(id, descriptor);
        }
        *block.runtime_selection.get_mut() = applied.selection;
        let retire =
            crate::runtime::draft_addition(&block, state.network_id, GUARD.module, 6, [9; 32])
                .unwrap();
        let retired = retire
            .apply(
                block.runtime_selection(),
                &crate::runtime::change_set::PublishedDefinitions(&block.runtime_definitions),
            )
            .unwrap()
            .selection;
        assert!(!selected(&retired));
        assert!(owns_family(&retired, GUARD.module));
        check_governed_transition(&block, block.runtime_selection(), &retired, 6).unwrap();
        assert!(check_governed_transition(&block, block.runtime_selection(), &retired, 7).is_err());
        let id = FeeSponsorProgramId::new(ALICE_ID.clone(), "retire".parse().unwrap());
        let mut row = FeeSponsorProgram::new(id.clone(), ALICE_ID.clone());
        block.fee_sponsor_programs.insert(id.clone(), row.clone());
        assert!(check_transition(&block, block.runtime_selection(), &retired).is_err());
        row.lifecycle = FeeSponsorProgramLifecycle::Closed;
        block.fee_sponsor_programs.insert(id, row);
        check_transition(&block, block.runtime_selection(), &retired).unwrap();
        let custody = block
            .parameters()
            .root_fees()
            .unwrap()
            .sponsor_vault_custody_account_id
            .clone();
        let invalid = FeeSponsorProgramId::new(custody.clone(), "reserved".parse().unwrap());
        let mut row = FeeSponsorProgram::new(invalid.clone(), custody);
        row.lifecycle = FeeSponsorProgramLifecycle::Closed;
        block.fee_sponsor_programs.insert(invalid.clone(), row);
        assert!(!drained(&block));
        block.fee_sponsor_programs.remove(invalid);
        let first = block.runtime_selection().id().unwrap();
        *block.runtime_selection.get_mut() = retired;
        let resume =
            crate::runtime::draft_addition(&block, state.network_id, PROGRAM.module, 8, [9; 32])
                .unwrap();
        assert_ne!(resume.successor, first);
        assert!(crate::runtime::change_set::needs_disable_notice(&resume));
        assert!(
            crate::runtime::draft_addition(&block, state.network_id, PROGRAM.module, 6, [9; 32])
                .is_err()
        );
    }
}
