//! Reconcile Torii's committed Inrou health projection with a revision or release.
use super::*;

const INITIAL_PROCESS_GENERATION: u64 = 1;

#[derive(Clone, Debug, JsonSerialize, JsonDeserialize)]
#[norito(deny_unknown_fields)]
pub(super) struct InrouReadiness {
    service_version: String,
    service_manifest_hash: Hash,
    container_manifest_hash: Hash,
    process_generation: u64,
    desired_replicas: u16,
    pub(super) healthy_replicas: u16,
    pub(super) ready: bool,
    pub(super) slots: Vec<iroha_torii_shared::soracloud_status::InrouSlotReadiness>,
}

impl ServiceStatusOutput {
    pub(super) fn validate_inrou_readiness(&self) -> Result<()> {
        let revision = self
            .latest_revision
            .as_ref()
            .filter(|revision| revision.runtime == SoraContainerRuntimeV1::Inrou);
        match (revision, &self.inrou_readiness, &self.service_lease) {
            (None, None, _) if self.inrou_placement.is_none() => Ok(()),
            (Some(revision), Some(report), Some(lease))
                if revision.execution_plane == SoraServiceExecutionPlaneV1::HttpService
                    && self.current_version == revision.service_version
                    && self.active_rollout.is_none()
                    && report.service_version == revision.service_version
                    && report.service_manifest_hash == revision.service_manifest_hash
                    && report.container_manifest_hash == revision.container_manifest_hash
                    && report.process_generation != 0
                    && report.desired_replicas != 0
                    && (report.process_generation, report.desired_replicas)
                        == (revision.process_generation, revision.replicas)
                    && report.desired_replicas == lease.authoritative_state.replica_count.get()
                    && report.healthy_replicas <= report.desired_replicas
                    && (report.healthy_replicas == 0
                        || (lease.effective_status == SoraServiceLeaseStatusV1::Active
                            && lease.authoritative_state.status
                                == SoraServiceLeaseStatusV1::Active
                            && !lease.remaining_runtime_balance.is_zero()))
                    && report.ready == (report.healthy_replicas == report.desired_replicas) =>
            {
                let state = &lease.authoritative_state;
                state.validate().map_err(|error| eyre!(error))?;
                if let Some(record) = &self.inrou_placement {
                    record.validate().map_err(|error| eyre!(error))?;
                    if record.service_name.as_ref() != self.service_name.as_str()
                        || record.service_version != self.current_version
                        || record.desired_replica_count != revision.replicas
                        || lease.effective_status == SoraServiceLeaseStatusV1::Expired
                        || record.placements.iter().any(|slot| {
                            slot.lease_started_height != state.lease_started_height
                                || slot.economic_clock != state.economic_clock
                        })
                    {
                        return Err(eyre!(
                            "service `{}` has inconsistent Inrou placement for its current revision and lease",
                            self.service_name
                        ));
                    }
                }
                if report.healthy_replicas != 0 {
                    let available = self.inrou_placement.as_ref().map_or(0, |record| {
                        record
                            .placements
                            .iter()
                            .filter(|slot| slot.host_availability.is_available())
                            .count()
                    });
                    if usize::from(report.healthy_replicas) > available {
                        return Err(eyre!(
                            "service `{}` reports {} healthy Inrou replicas with only {available} available slots in the current lease",
                            self.service_name,
                            report.healthy_replicas
                        ));
                    }
                }
                Ok(())
            }
            _ => Err(eyre!(
                "service `{}` has missing or inconsistent inrou_readiness for its current revision",
                self.service_name
            )),
        }
    }
}

/// Apply the same revision and replica constraints to the Taira doctor response.
pub(crate) fn validate_projection(value: &json::Value) -> Result<()> {
    let service: ServiceStatusOutput = json::from_value(value.clone())?;
    service.validate_inrou_readiness()
}

pub(super) fn app_blocker(
    service: &SoraServiceManifestV1,
    app: &SoraAppInfraManifestV1,
    status: &ServiceStatusOutput,
    submitted: Option<&[ExpectedInrouRevision]>,
) -> Option<String> {
    let name = &service.service_name;
    let Some(report) = &status.inrou_readiness else {
        return Some(format!(
            "service `{name}` has no authoritative Inrou readiness report"
        ));
    };
    if let Some(submitted) = submitted {
        let Some(expected) = submitted
            .iter()
            .find(|revision| revision.service_name == name.as_ref())
        else {
            return Some(format!(
                "service `{name}` was not submitted as an Inrou revision of this release"
            ));
        };
        if report.process_generation != expected.process_generation {
            return Some(format!(
                "service `{name}` has process generation {}, expected {} for this release",
                report.process_generation, expected.process_generation
            ));
        }
    }
    if report.service_version != service.service_version
        || report.desired_replicas != service.replicas.get()
        || !app.services.iter().any(|reference| {
            reference.service_name == *name
                && reference.runtime == SoraContainerRuntimeV1::Inrou
                && reference.service_version == report.service_version
                && reference.service_manifest_hash == report.service_manifest_hash
                && reference.container_manifest_hash == report.container_manifest_hash
        })
    {
        return Some(format!(
            "service `{name}` does not match the requested Inrou revision in the committed app"
        ));
    }
    (!report.ready).then(|| {
        format!(
            "service `{name}` revision `{}` is committed with {}/{} healthy Inrou replicas",
            report.service_version, report.healthy_replicas, report.desired_replicas
        )
    })
}

/// Identity selected by the signed mutation, including Core's next generation.
#[derive(Clone, Debug, JsonSerialize, JsonDeserialize)]
#[norito(deny_unknown_fields)]
pub(super) struct ExpectedInrouRevision {
    pub(super) service_name: String,
    service_version: String,
    /// Hashes of the submitted manifests. A rollback submits none: its version names one
    /// admitted revision, because Core never admits a version twice.
    #[norito(required)]
    manifests: Option<ManifestHashes>,
    process_generation: u64,
    pub(super) desired_replicas: u16,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, JsonSerialize, JsonDeserialize)]
#[norito(deny_unknown_fields)]
struct ManifestHashes {
    service: Hash,
    container: Hash,
}

fn next_process_generation(current: u64) -> Result<u64> {
    current
        .checked_add(1)
        .ok_or_else(|| eyre!("Inrou process generation is exhausted"))
}

impl ExpectedInrouRevision {
    pub(super) fn new(
        submitted: &SoraDeploymentBundleV1,
        precondition: &SoraServiceMutationPreconditionV1,
    ) -> Result<Self> {
        let process_generation = match precondition {
            SoraServiceMutationPreconditionV1::ServiceAbsent => INITIAL_PROCESS_GENERATION,
            SoraServiceMutationPreconditionV1::ExactCurrentRevision(current) => {
                next_process_generation(current.process_generation)?
            }
        };
        Ok(Self {
            service_name: submitted.service.service_name.to_string(),
            service_version: submitted.service.service_version.clone(),
            manifests: Some(ManifestHashes {
                service: submitted.service_manifest_hash(),
                container: submitted.container_manifest_hash(),
            }),
            process_generation,
            desired_replicas: submitted.service.replicas.get(),
        })
    }

    /// Expect an earlier revision to replace the one at `current_generation`.
    /// Every revision in one lease has the same replica count.
    pub(super) fn rollback(
        service_name: &str,
        target_version: &str,
        current_generation: u64,
        replicas: u16,
    ) -> Result<Self> {
        Ok(Self {
            service_name: service_name.to_owned(),
            service_version: target_version.to_owned(),
            manifests: None,
            process_generation: next_process_generation(current_generation)?,
            desired_replicas: replicas,
        })
    }

    pub(super) fn matches(&self, report: &InrouReadiness) -> bool {
        report.service_version == self.service_version
            && self.manifests.is_none_or(|expected| {
                expected
                    == ManifestHashes {
                        service: report.service_manifest_hash,
                        container: report.container_manifest_hash,
                    }
            })
            && report.process_generation == self.process_generation
            && report.desired_replicas == self.desired_replicas
    }

    /// The process generation of a later release or rollback that took this one's place.
    pub(super) fn replaced_by(&self, current: &ControlPlaneServiceRevision) -> Option<u64> {
        (current.process_generation > self.process_generation).then_some(current.process_generation)
    }

    pub(super) fn deployment_status(&self, response: &json::Value) -> Result<&'static str> {
        // Torii reports `null` for a service without a current Inrou revision.
        let report = response
            .get("inrou_readiness")
            .map(|value| json::from_value::<Option<InrouReadiness>>(value.clone()))
            .transpose()?
            .flatten();
        let Some(report) = report.filter(|report| self.matches(report)) else {
            return Ok("revision_unconfirmed");
        };
        Ok(if report.ready {
            "ready"
        } else {
            "committed_pending_readiness"
        })
    }
}
