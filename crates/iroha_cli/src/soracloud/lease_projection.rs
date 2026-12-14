//! Check the proposed lease against the committed view used for placement.
use iroha::data_model::isi::error::{InstructionExecutionError, InvalidParameterError};
use iroha_core::smartcontracts::isi::soracloud::project_http_service_lease_state;

use super::*;

impl InrouRequirements {
    /// A transaction cannot be included in the already committed block.
    pub(super) fn earliest_inclusion_height(&self, service: &str) -> Result<u64> {
        self.block_height
            .checked_add(1)
            .ok_or_else(|| eyre!("Inrou service `{service}` has no possible next block height"))
    }
}

/// A depleted revision can recover with a larger cumulative allowance. Evaluate the
/// proposed terms before rejecting any slot, without trusting an old readiness flag.
pub(super) fn check_upgrade(
    status: &ServiceStatusOutput,
    bundle: &SoraDeploymentBundleV1,
) -> Result<()> {
    let name = &bundle.service.service_name;
    let requirements = status
        .inrou_requirements
        .as_ref()
        .ok_or_else(|| eyre!("Inrou upgrade `{name}` requires current lease inputs"))?;
    let lease = &status
        .service_lease
        .as_ref()
        .ok_or_else(|| eyre!("Inrou upgrade `{name}` requires an existing hosted-service lease"))?
        .authoritative_state;
    let storage = requirements.accounted_storage_bytes;
    let placements = status
        .inrou_placement
        .as_ref()
        .ok_or_else(|| eyre!("Inrou upgrade `{name}` requires current reservations"))?;
    if requirements.block_height < lease.lease_started_height
        || lease.replica_count != bundle.service.replicas
        || placements
            .placements
            .iter()
            .any(|slot| slot.lease_started_height != lease.lease_started_height)
    {
        return Err(eyre!(
            "Inrou upgrade `{name}` has inconsistent lease and placement data"
        ));
    }
    let earliest_height = requirements.earliest_inclusion_height(name.as_ref())?;
    let next =
        project_http_service_lease_state(bundle, Some((lease, storage)), earliest_height, true)
            .map_err(|error| {
                // The outer instruction error only names the error category.
                let reason = match error {
                    InstructionExecutionError::InvalidParameter(
                        InvalidParameterError::SmartContract(reason),
                    ) => reason,
                    other => other.to_string(),
                };
                eyre!("Inrou upgrade `{name}` cannot extend this lease. {reason}")
            })?
            .ok_or_else(|| eyre!("Inrou upgrade `{name}` requires a hosted-service lease"))?;
    if next.status != SoraServiceLeaseStatusV1::Active {
        return Err(eyre!(
            "Inrou upgrade `{name}` requires an active lease after applying the proposed terms"
        ));
    }
    iroha_core::soracloud_runtime::validate_inrou_revision_reporter_capacity(
        &next,
        &bundle.service.service_version,
        placements,
    )
    .map_err(Report::msg)?;
    for slot in 1..=next.replica_count.get() {
        if !next
            .has_revision_egress(&bundle.service.service_version, slot, storage)
            .wrap_err_with(|| {
                format!("invalid egress allocation for Inrou service `{name}` slot {slot}")
            })?
        {
            return Err(eyre!(
                "Inrou upgrade `{name}` slot {slot} has no remaining egress quota"
            ));
        }
    }
    Ok(())
}
