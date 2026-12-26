//! Whether the selected terminal envelopes cover the committed output policy.
//!
//! Lifecycle and C10 executions can require larger terminal rows. At maximum permitted
//! trigger growth, the committed output policy must cover every candidate the source
//! profile allows. This is a local support check, never a ledger rejection or wire field.

use iroha_data_model::{
    block::output_budget::ExecutionOutputTerminalCeilings,
    parameter::{ExecutionOutputPolicyV1, FastpqSourcePolicyV1},
    runtime::definition::RootSelectionV1,
};
use mv::storage::StorageReadOnly as _;

use crate::state::WorldReadOnly;

/// The shared ABI alone does not select C10 results. Captured registrations can still
/// produce them after the service closes, until the last contract and trigger drain.
pub(crate) fn c10_outputs_required(world: &impl WorldReadOnly) -> bool {
    c10_for_selection(world, world.runtime_selection())
}

fn c10_for_selection(world: &impl WorldReadOnly, selection: &RootSelectionV1) -> bool {
    super::catalog::ivm_c10::selected(selection)
        || !world.c10_contract_profiles().is_empty()
        || !world.c10_triggers().is_empty()
}

/// Check a proposed successor with the committed policy and current captured obligations.
/// At activation the node repeats this check on the actual post-transition World.
pub(super) fn projected_output_support(
    world: &impl WorldReadOnly,
    selection: &RootSelectionV1,
) -> Result<(), String> {
    let block = world.parameters().block();
    output_support(
        selection,
        c10_for_selection(world, selection),
        block.execution_output(),
        block.fastpq_source(),
    )
}

/// Apply the output support check to the exact compiled selected service semantics.
/// # Errors
/// An unsupported service profile/closure or insufficient terminal capacity.
pub(crate) fn selected_output_support(
    world: &impl WorldReadOnly,
    policy: ExecutionOutputPolicyV1,
    source: FastpqSourcePolicyV1,
) -> Result<(), String> {
    output_support(
        world.runtime_selection(),
        c10_outputs_required(world),
        policy,
        source,
    )
}

/// Check the standalone lifecycle successor for the parameter-only preflight.
/// A node additionally checks outstanding registrations against its own World.
pub(super) fn lifecycle_output_support(
    selection: &RootSelectionV1,
    policy: ExecutionOutputPolicyV1,
    source: FastpqSourcePolicyV1,
) -> Result<(), String> {
    output_support(
        selection,
        super::catalog::ivm_c10::selected(selection),
        policy,
        source,
    )
}

/// Check the selected services and all result families that can still execute.
fn output_support(
    selection: &RootSelectionV1,
    c10: bool,
    policy: ExecutionOutputPolicyV1,
    source: FastpqSourcePolicyV1,
) -> Result<(), String> {
    let lifecycle =
        super::trigger_lifecycle_enabled(selection).map_err(|error| error.to_string())?;
    if lifecycle || c10 {
        policy.validate()?;
        source.validate(policy)?;
        let candidate_capacity = source.maximum_network_inputs(policy)?;
        let capacity = ExecutionOutputTerminalCeilings::derive_for_profiles(lifecycle, c10)?
            .envelope(policy.max_pipeline_triggers, policy.max_time_invocations)
            .maximum_network_inputs(&policy.limits())?;
        if capacity < candidate_capacity {
            return Err(format!(
                "committed terminal capacity {capacity} (lifecycle={lifecycle}, C10={c10}) does not cover source candidate capacity {candidate_capacity}"
            ));
        }
    }
    if super::parliament_anonymous_installed(selection)? {
        governance_start_output_support(policy)?;
    }
    Ok(())
}

/// Check that the committed output policy leaves the executed wire room for the
/// governance-start partition of the anonymous Parliament family beside every execution row
/// it allows. The partition counts towards no execution-row limit, so the unchanged
/// candidate capacity stays valid; only the complete wire bounds both.
///
/// # Errors
/// A diagnostic when the policy is invalid or its wire ceiling cannot hold the partition.
pub(crate) fn governance_start_output_support(
    policy: ExecutionOutputPolicyV1,
) -> Result<(), String> {
    policy.validate()?;
    // SPEC: §13.4 HC806 — the family is supported only where the wire holds its partition.
    if cfg!(all(test, sumeragi_core_mutation = "HC806")) {
        return Ok(());
    }
    policy.limits().validate_governance_start_room()
}

#[cfg(test)]
mod tests {
    use iroha_data_model::{
        block::output_budget::{ExecutionOutputPhase as Phase, ExecutionOutputTerminalCeilings},
        parameter::{ExecutionOutputPolicyV1, FastpqSourcePolicyV1},
    };

    use super::{governance_start_output_support, lifecycle_output_support};

    #[test]
    fn c10_terminals_must_fit_alone_and_with_lifecycle_until_last_registration_drains() {
        use iroha_crypto::{Hash, HashOf};
        use iroha_data_model::{
            NetworkId,
            events::execute_trigger::ExecuteTriggerEventFilter,
            isi::{InstructionBox, Log},
            ivm_c10::{ActionC10V1, EventFilterBoxC10V1, StoredC10TriggerV1, TriggerC10V1},
            level::Level,
            smart_contract::ContractArtifactId,
            trigger::{TriggerId, action::Repeats},
        };
        use iroha_model_base::topology::DataSpaceId;

        use super::{c10_outputs_required, selected_output_support};
        use crate::{
            runtime::catalog::additions, smartcontracts::ivm::profile::ResolvedIvmProfile,
        };

        let catalog = crate::runtime::release_catalog().unwrap();
        let network = NetworkId::from_genesis_hash(HashOf::from_untyped_unchecked(Hash::new(
            b"C10 terminal support",
        )));
        let source = FastpqSourcePolicyV1::bootstrap();
        for (lifecycle, previous) in [(false, &catalog.baseline), (true, &catalog.lifecycle)] {
            let selected = catalog
                .activation(
                    additions::IVM_C10.module,
                    previous,
                    &catalog.definitions,
                    network,
                    150,
                    [0xc1; 32],
                )
                .unwrap()
                .apply(previous, &catalog.definitions)
                .unwrap()
                .selection;
            let bounds =
                ExecutionOutputTerminalCeilings::derive_for_profiles(lifecycle, true).unwrap();
            let network_bytes = bounds.for_phase(Phase::Network);
            let time_bytes = bounds.for_phase(Phase::Time);
            let mut exact = ExecutionOutputPolicyV1::bootstrap();
            exact.max_pipeline_triggers = 0;
            exact.max_time_triggers = 1;
            exact.max_time_invocations = 1;
            exact.max_outputs = 2;
            exact.max_output_bytes = network_bytes.max(time_bytes);
            exact.max_total_output_bytes = network_bytes + time_bytes;
            let mut short_row = exact;
            short_row.max_output_bytes -= 1;
            let mut short_total = exact;
            short_total.max_total_output_bytes -= 1;

            let world = crate::state::World::new();
            let mut block = world.block();
            *block.runtime_selection.get_mut() = previous.clone();
            for tight in [short_row, short_total] {
                source.validate(tight).unwrap();
                selected_output_support(&block, tight, source).unwrap();
            }
            *block.runtime_selection.get_mut() = selected.clone();
            assert!(c10_outputs_required(&block));
            selected_output_support(&block, exact, source).unwrap();
            for tight in [short_row, short_total] {
                assert!(selected_output_support(&block, tight, source).is_err());
            }

            // Closing the service leaves installed storage. Each nonempty registry
            // independently keeps C10 capacity necessary, even with no new admissions.
            let mut closed = previous.clone();
            closed.installed_storage = selected.installed_storage;
            *block.runtime_selection.get_mut() = closed;
            let key = ContractArtifactId::new(DataSpaceId::UNIVERSAL, Hash::new(b"captured"));
            block
                .c10_contract_profiles
                .insert(key, ResolvedIvmProfile::interface_default().definition_id());
            assert!(selected_output_support(&block, short_total, source).is_err());
            block.c10_contract_profiles.remove(key);
            let id: TriggerId = "retained".parse().unwrap();
            let action = ActionC10V1::new(
                vec![InstructionBox::from(Log::new(
                    Level::INFO,
                    "retained".into(),
                ))],
                Repeats::Exactly(1),
                iroha_test_samples::ALICE_ID.clone(),
                EventFilterBoxC10V1::ExecuteTrigger(
                    ExecuteTriggerEventFilter::new().for_trigger(id.clone()),
                ),
            )
            .unwrap();
            block.c10_triggers.insert(
                id.clone(),
                StoredC10TriggerV1::new(TriggerC10V1 {
                    id: id.clone(),
                    action,
                }),
            );
            assert!(selected_output_support(&block, short_row, source).is_err());
            block.c10_triggers.remove(id);
            assert!(!c10_outputs_required(&block));
            selected_output_support(&block, short_total, source).unwrap();
        }
    }

    #[test]
    fn the_anonymous_family_needs_wire_room_for_its_governance_start_partition() {
        use iroha_data_model::governance::anonymous_ballot::GOVERNANCE_START_OUTPUT_BYTES_V1;

        let policy = ExecutionOutputPolicyV1::bootstrap();
        governance_start_output_support(policy).unwrap();
        let mut exact = policy;
        exact.max_executed_wire_bytes =
            exact.max_total_output_bytes + GOVERNANCE_START_OUTPUT_BYTES_V1;
        governance_start_output_support(exact).unwrap();
        let mut tight = exact;
        tight.max_executed_wire_bytes -= 1;
        tight.validate().unwrap();
        assert!(
            governance_start_output_support(tight).is_err(),
            "the anonymous family needs wire room for its governance-start partition"
        );
    }

    #[test]
    fn refuses_v1_only_row_or_aggregate_capacity() {
        let selection = &crate::runtime::release_catalog().unwrap().lifecycle;
        let old = ExecutionOutputTerminalCeilings::derive().unwrap();
        let new = ExecutionOutputTerminalCeilings::derive_for_lifecycle(true).unwrap();
        let old_max = old
            .for_phase(Phase::Network)
            .max(old.for_phase(Phase::Time));
        let new_max = new
            .for_phase(Phase::Network)
            .max(new.for_phase(Phase::Time));
        assert!(new_max > old_max);
        let old_sum = old.for_phase(Phase::Network) + old.for_phase(Phase::Time);
        for row_deficit in [false, true] {
            let mut policy = ExecutionOutputPolicyV1::bootstrap();
            policy.max_pipeline_triggers = 0;
            policy.max_time_triggers = 1;
            policy.max_time_invocations = 1;
            policy.max_outputs = 2;
            if row_deficit {
                policy.max_output_bytes = old_max;
            } else {
                policy.max_output_bytes = new_max;
                policy.max_total_output_bytes = old_sum.max(new_max);
            }
            policy.validate().unwrap();
            assert!(
                lifecycle_output_support(selection, policy, FastpqSourcePolicyV1::bootstrap())
                    .is_err()
            );
        }
    }

    #[test]
    fn checks_maximum_growth_and_accepts_exact_successor_capacity() {
        let selection = &crate::runtime::release_catalog().unwrap().lifecycle;
        let source = FastpqSourcePolicyV1::bootstrap();
        let old = ExecutionOutputTerminalCeilings::derive().unwrap();
        let new = ExecutionOutputTerminalCeilings::derive_for_lifecycle(true).unwrap();
        let mut policy = ExecutionOutputPolicyV1::bootstrap();
        policy.max_pipeline_triggers = 2;
        policy.max_time_triggers = 4;
        policy.max_time_invocations = 4;
        policy.max_outputs = 9; // One Network, two Pipeline events of two, four Time.
        policy.max_output_bytes = [Phase::Network, Phase::Pipeline, Phase::Time]
            .into_iter()
            .map(|phase| new.for_phase(phase))
            .max()
            .unwrap();
        let plan_bytes = |bounds: ExecutionOutputTerminalCeilings| {
            bounds.for_phase(Phase::Network)
                + 4 * bounds.for_phase(Phase::Pipeline)
                + 4 * bounds.for_phase(Phase::Time)
        };
        policy.max_total_output_bytes = plan_bytes(old);
        policy.validate().unwrap();
        assert!(lifecycle_output_support(selection, policy, source).is_err());
        policy.max_total_output_bytes = plan_bytes(new);
        lifecycle_output_support(selection, policy, source).unwrap();
        lifecycle_output_support(selection, ExecutionOutputPolicyV1::bootstrap(), source).unwrap();
    }

    #[test]
    fn covers_the_unchanged_candidate_cap() {
        let selection = &crate::runtime::release_catalog().unwrap().lifecycle;
        let old = ExecutionOutputTerminalCeilings::derive().unwrap();
        let new = ExecutionOutputTerminalCeilings::derive_for_lifecycle(true).unwrap();
        let mut policy = ExecutionOutputPolicyV1::bootstrap();
        policy.max_pipeline_triggers = 0;
        policy.max_time_triggers = 1;
        policy.max_time_invocations = 1;
        policy.max_outputs = 3;
        policy.max_output_bytes = new
            .for_phase(Phase::Network)
            .max(new.for_phase(Phase::Time));
        policy.max_total_output_bytes = new.for_phase(Phase::Network) + new.for_phase(Phase::Time);
        assert!(
            policy.max_total_output_bytes
                >= 2 * old.for_phase(Phase::Network) + old.for_phase(Phase::Time)
        );
        policy.validate().unwrap();
        assert_eq!(policy.maximum_terminal_network_inputs().unwrap(), 2);
        assert_eq!(
            new.envelope(0, 1)
                .maximum_network_inputs(&policy.limits())
                .unwrap(),
            1,
            "one feasible successor root is insufficient if the source admits two"
        );
        let bootstrap_source = FastpqSourcePolicyV1::bootstrap();
        let source_for = |count| {
            FastpqSourcePolicyV1::from_sizing(
                policy,
                bootstrap_source.intrinsic,
                bootstrap_source.mandatory,
                count,
            )
            .unwrap()
        };
        assert!(lifecycle_output_support(selection, policy, source_for(2)).is_err());
        lifecycle_output_support(selection, policy, source_for(1)).unwrap();
    }
}
