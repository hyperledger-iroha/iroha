//! Governed refinement of the first matching generic deployment rule.
//! The original ordered policy and its signed context are immutable.
use super::*;
use crate::execution_attempt::{ExecutionAttemptError, canonical_decode_attempt_error};
use iroha_data_model::{
    alias_setup::AliasDataspaceBootstrapGrantV1, block::consensus::SumeragiRootScope,
    deployment_route_policy::DeploymentRoutePolicyV1, nexus::LaneVisibility,
};

fn read<T>(
    decode: impl FnOnce() -> Result<T, norito::json::Error>,
) -> Result<Option<T>, ExecutionDeferred> {
    match norito::core::classify_decode_attempt(|| {
        decode().map_err(norito::json::Error::into_core_error)
    }) {
        Ok(value) => Ok(Some(value)),
        Err(error) => match canonical_decode_attempt_error(error, |_| ()) {
            ExecutionAttemptError::Deferred(reason) => Err(reason),
            ExecutionAttemptError::Rejected(()) => Ok(None),
        },
    }
}

fn sns_read<T>(value: Result<T, crate::sns::SnsError>) -> Result<Option<T>, ExecutionDeferred> {
    match value {
        Ok(value) => Ok(Some(value)),
        Err(crate::sns::SnsError::Deferred(reason)) => Err(reason),
        Err(_) => Ok(None),
    }
}

/// Defer the fast path for native stages whose placement may require committed State.
pub(super) fn requires_world(instruction: &dyn Instruction) -> bool {
    if let Some(commit) = instruction
        .as_any()
        .downcast_ref::<CommitContractDeployment>()
    {
        return commit.expected_previous_contract_address.is_none()
            && commit.contract_alias.domain_segment().is_none()
            && contract_address_dataspace_target(&commit.contract_address)
                .is_some_and(|ds| ds != DataSpaceId::UNIVERSAL);
    }
    instruction_label_matches("smartcontract::deploy", instruction)
        && contract_artifact_dataspace_target(instruction)
            .is_some_and(|ds| ds != DataSpaceId::UNIVERSAL)
}

fn stage_for(instruction: &dyn Instruction, ds: DataSpaceId, alias: &str) -> bool {
    if let Some(commit) = instruction
        .as_any()
        .downcast_ref::<CommitContractDeployment>()
    {
        return commit.contract_alias.domain_segment().is_none()
            && commit.contract_alias.dataspace_segment() == alias
            && contract_address_dataspace_target(&commit.contract_address) == Some(ds)
            && commit.expected_previous_contract_address.is_none();
    }
    instruction_label_matches("smartcontract::deploy", instruction)
        && contract_artifact_dataspace_target(instruction) == Some(ds)
}

/// Only a generic deployment matcher can be specialized. The entire batch
/// must be explicit native first-install stages for the one selected target.
pub(super) fn refine<W: WorldReadOnly>(
    matched: Option<&LaneRoutingRule>,
    target: &TransactionDataspaceTarget,
    lanes: &LaneCatalog,
    catalog: &DataSpaceCatalog,
    tx: &dyn TransactionRoutingView,
    world: &W,
    ledger_time_ms: Option<u64>,
) -> Result<Option<LaneRoutingRule>, ExecutionDeferred> {
    let (Some(rule), Some(now), Some(authority), Some(Executable::Instructions(instructions))) =
        (matched, ledger_time_ms, tx.authority_opt(), tx.executable())
    else {
        return Ok(None);
    };
    if rule.matcher.account.is_some()
        || rule.matcher.instruction.as_deref() != Some("smartcontract::deploy")
        || rule.dataspace != Some(DataSpaceId::UNIVERSAL)
        || instructions.is_empty()
        || target.has_universal_target
        || target.coordinator_route
        || target.participants.len() != 1
    {
        return Ok(None);
    }
    let Some(custom) = crate::runtime::committed_policy::deployment_route_parameter(
        world.runtime_selection(),
        world.parameters(),
    ) else {
        return Ok(None);
    };
    let Some(policy) =
        read(|| norito::json::from_str::<DeploymentRoutePolicyV1>(custom.payload().get()))?
    else {
        return Ok(None);
    };
    let ds = DataSpaceId::new(policy.dataspace_id);
    let lane = LaneId::new(policy.physical_lane);
    if policy.validate().is_err()
        || ds == DataSpaceId::UNIVERSAL
        || target.dataspace_id != Some(ds)
        || !target.participants.contains(&ds)
        || !lanes.lanes().iter().any(|profile| {
            profile.id == lane
                && profile.dataspace_id == ds
                && profile.visibility == LaneVisibility::Restricted
                && !lane_uses_reserved_autoscale_metadata(profile)
        })
    {
        return Ok(None);
    }
    let Some(entry) = catalog.by_id(ds) else {
        return Ok(None);
    };
    let name = entry.alias.as_str();
    if !instructions.iter().all(|item| stage_for(&**item, ds, name))
        || !matches!(
            crate::sumeragi::lanes::routing::read_routing_root_scope(world)?,
            Some(SumeragiRootScope::Global)
        )
        || crate::state::dataspace_retirement::routing_retired(world, ds)?
    {
        return Ok(None);
    }
    // The native admission path still independently checks the exact committee,
    // lane incarnation, activity and scope. No lane-number equality is assumed.
    let Ok(expected) = AliasDataspaceBootstrapGrantV1::try_new(name, authority.clone()) else {
        return Ok(None);
    };
    let Ok(id) = expected.parameter_id() else {
        return Ok(None);
    };
    let Some(raw) = world.parameters().custom().get(&id) else {
        return Ok(None);
    };
    if expected.dataspace.dataspace_id != ds
        || expected.dataspace.canonical_name.as_ref() != name
        || read(|| AliasDataspaceBootstrapGrantV1::from_custom_parameter(raw))?.flatten()
            != Some(expected)
        || sns_read(crate::sns::active_dataspace_owner_and_generation_by_alias(
            world, name, now,
        ))?
        .flatten()
            != Some((authority.clone(), policy.ownership_generation))
        || sns_read(crate::sns::resolve_active_dataspace_id_by_alias(
            world, catalog, name, now,
        ))? != Some(ds)
    {
        return Ok(None);
    }
    let account = format!("admin@{name}");
    let Ok(alias) = AccountAlias::from_literal(&account, catalog) else {
        return Ok(None);
    };
    if alias.dataspace != ds
        || !original_account_alias_matches(world, catalog, &alias, authority, now)?
    {
        return Ok(None);
    }
    Ok(Some(LaneRoutingRule {
        lane,
        dataspace: Some(ds),
        matcher: LaneRoutingMatcher {
            account: Some(account),
            instruction: Some("smartcontract::deploy".to_owned()),
            description: None,
        },
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stage_requires_exact_target_and_original_read_failures_stay_distinct() {
        let ds = DataSpaceId::new(31);
        let upload = RegisterSmartContractBytes {
            artifact_id: iroha_data_model::smart_contract::ContractArtifactId::new(
                ds,
                Hash::new([1u8]),
            ),
            code: vec![1],
        };
        assert!(requires_world(&upload));
        assert!(stage_for(&upload, ds, "sample"));
        assert!(!requires_world(&RegisterSmartContractBytes {
            artifact_id: iroha_data_model::smart_contract::ContractArtifactId::new(
                DataSpaceId::UNIVERSAL,
                Hash::new([1u8])
            ),
            code: vec![1],
        }));
        assert!(!stage_for(&upload, DataSpaceId::UNIVERSAL, "sample"));
        assert_eq!(
            read(|| norito::json::from_str::<u64>("4")).unwrap(),
            Some(4)
        );
        assert_eq!(read(|| norito::json::from_str::<u64>("{}")).unwrap(), None);
        assert_eq!(sns_read(Ok(7)).unwrap(), Some(7));
        assert_eq!(
            sns_read::<u64>(Err(crate::sns::SnsError::NotFound("expired".into()))).unwrap(),
            None
        );
    }
}
