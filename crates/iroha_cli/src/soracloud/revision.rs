//! Check a release against the deployed service before pins are paid for or hosts are preseeded.
//!
//! Core owns the revision-identity rule. This module rebuilds its inputs from committed status,
//! so a release that admission would reject stops while it is still free.

use iroha::data_model::soracloud::{find_sora_service_material_conflict_v1, require_fhe_support};
use iroha_core::soracloud_runtime::validate_soracloud_service_revision_identity;
use iroha_model_base::chain::ChainId;

use super::*;

/// What the signer of a release may change.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ReleaseAuthority {
    /// The account holds `CanManageSoracloud`.
    Platform,
    /// The account holds only direct grants for the service.
    ServiceGrants,
}

/// The deployed service that an upgrade replaces.
#[derive(Clone, Copy)]
pub(super) struct Deployed<'a> {
    service: &'a ServiceStatusOutput,
    revision: &'a ControlPlaneServiceRevision,
}

impl<'a> Deployed<'a> {
    /// Find `service` in committed status. An absent service has not been deployed.
    pub(super) fn find(
        snapshot: &'a NetworkControlPlaneSnapshotV1,
        service: &Name,
    ) -> Result<Option<Self>> {
        // Torii leaves such a service out of the list. It is deployed all the same.
        if let Some(broken) = snapshot
            .service_errors
            .iter()
            .find(|error| error.service_name == service.as_ref())
        {
            return Err(eyre!(
                "service `{service}` has inconsistent ledger state: {}",
                broken.error
            ));
        }
        let mut matching = snapshot
            .services
            .iter()
            .filter(|status| status.service_name == service.as_ref());
        let Some(status) = matching.next() else {
            return Ok(None);
        };
        if matching.next().is_some() {
            return Err(eyre!("status lists service `{service}` more than once"));
        }
        let revision = status
            .latest_revision
            .as_ref()
            .ok_or_else(|| eyre!("status has no current revision for service `{service}`"))?;
        Ok(Some(Self {
            service: status,
            revision,
        }))
    }

    /// The guest platform that every revision in this lease keeps. IVM services have none.
    pub(super) fn guest_platform(&self) -> Option<&'a SoraInrouManifestV1> {
        self.service
            .inrou_requirements
            .as_ref()
            .map(|requirements| &requirements.guest_platform)
    }

    /// The exact revision and material that a mutation signs as its starting point.
    pub(super) fn precondition(&self) -> SoraServiceExactCurrentRevisionPreconditionV1 {
        SoraServiceExactCurrentRevisionPreconditionV1 {
            service_version: self.revision.service_version.clone(),
            service_manifest_hash: self.revision.service_manifest_hash,
            container_manifest_hash: self.revision.container_manifest_hash,
            process_generation: self.revision.process_generation,
            config_generation: self.service.config_generation,
            secret_generation: self.service.secret_generation,
        }
    }

    /// The revision that a rollback to `version` must bring up, or `None` for an IVM service.
    pub(super) fn inrou_rollback(
        &self,
        version: &str,
    ) -> Result<Option<readiness::ExpectedInrouRevision>> {
        (self.revision.runtime == SoraContainerRuntimeV1::Inrou)
            .then(|| {
                readiness::ExpectedInrouRevision::rollback(
                    &self.service.service_name,
                    version,
                    self.revision.process_generation,
                    self.revision.replicas,
                )
            })
            .transpose()
    }

    /// Apply Core's rules for the next revision to an unpublished workspace.
    pub(super) fn check(&self, candidate: &UnpublishedDeploymentBundleV1) -> Result<()> {
        let name = &self.service.service_name;
        let guests = self
            .check_version(&candidate.service.service_version)
            .and_then(|()| self.unchanged_guest_artifacts(candidate))
            .wrap_err_with(|| format!("cannot upgrade service `{name}`"))?;
        self.check_admitted(&candidate.clone().into_admitted(guests)?)
    }

    /// Apply Core's rules for the next revision to a complete deployment bundle.
    pub(super) fn check_admitted(&self, candidate: &SoraDeploymentBundleV1) -> Result<()> {
        let name = &self.service.service_name;
        self.check_version(&candidate.service.service_version)?;
        validate_soracloud_service_revision_identity(
            &self.with_deployed_identity(candidate.clone())?,
            candidate,
        )
        .map_err(|reason| eyre!("cannot upgrade service `{name}`: {reason}"))
    }

    /// Refuse what Core lets only the holder of `CanManageSoracloud` change in an upgrade.
    ///
    /// Status does not name the terms of a service without a lease, and a lease keeps the highest
    /// deposit, balance and duration of its revisions. Core still refuses a change of those terms
    /// that this check cannot see.
    pub(super) fn check_scope(
        &self,
        authority: ReleaseAuthority,
        service: &SoraServiceManifestV1,
        capabilities: &SoraCapabilityPolicyV1,
        resources: &SoraResourceLimitsV1,
    ) -> Result<()> {
        if authority == ReleaseAuthority::Platform {
            return Ok(());
        }
        let deployed = self.revision;
        let same_capabilities = capabilities.network == deployed.network
            && capabilities.allow_state_writes == deployed.allow_state_writes
            && capabilities.allow_model_inference == deployed.allow_model_inference
            && capabilities.allow_model_training == deployed.allow_model_training;
        let same_resources = resources.cpu_millis.get() == deployed.cpu_millis
            && resources.memory_bytes.get() == deployed.memory_bytes
            && resources.ephemeral_storage_bytes.get() == deployed.ephemeral_storage_bytes
            && resources.max_open_files_per_process.get() == deployed.max_open_files_per_process
            && resources.max_tasks.get() == deployed.max_tasks;
        let terms = &service.economics;
        let same_terms = self.service.service_lease.as_ref().is_none_or(|lease| {
            let lease = &lease.authoritative_state;
            let duration = lease
                .lease_expires_height
                .saturating_sub(lease.lease_started_height);
            terms.quota_class == lease.quota_class
                && terms.deployment_deposit <= lease.deployment_deposit
                && terms.prepaid_runtime_balance <= lease.prepaid_runtime_balance
                && terms.lease_duration_blocks.get() <= duration
        });
        let changed = [
            ("route", deployed_route(deployed)? == service.route),
            ("replicas", service.replicas.get() == deployed.replicas),
            ("resources", same_resources),
            ("capabilities", same_capabilities),
            ("economics", same_terms),
        ]
        .into_iter()
        .filter_map(|(field, same)| (!same).then_some(field))
        .collect::<Vec<_>>();
        if changed.is_empty() {
            return Ok(());
        }
        Err(eyre!(
            "cannot upgrade service `{}`: the account holds only grants for this service, and changing its {} needs the `CanManageSoracloud` permission",
            self.service.service_name,
            changed.join(", ")
        ))
    }

    /// A version names one immutable revision. Core rejects it again, even after a rollback.
    fn check_version(&self, version: &str) -> Result<()> {
        let name = &self.service.service_name;
        let admitted = &self.service.admitted_versions;
        if admitted.iter().any(|known| known == version) {
            return Err(eyre!(
                "service `{name}` already has a revision `{version}`; set `service_version` to a version that was never deployed"
            ));
        }
        Ok(())
    }

    /// Give every staged guest image its deployed reference. The bytes are compared later.
    fn unchanged_guest_artifacts(
        &self,
        candidate: &UnpublishedDeploymentBundleV1,
    ) -> Result<BTreeMap<SoraInrouGuestIsaV1, SoraPublishedInrouGuestImageArtifactV1>> {
        let name = &self.service.service_name;
        if candidate.container.runtime != self.revision.runtime {
            // Only one of the two runtimes has a guest platform, so there is nothing to project.
            return Err(eyre!(
                "service `{name}` cannot change its container runtime from {:?} to {:?}; deploy a service with another name",
                self.revision.runtime,
                candidate.container.runtime
            ));
        }
        let Some(source) = candidate.container.inrou.as_ref() else {
            return Ok(BTreeMap::new());
        };
        let platform = self
            .guest_platform()
            .ok_or_else(|| eyre!("status has no guest platform for Inrou service `{name}`"))?;
        let staged = source
            .guest_images
            .keys()
            .map(|isa| parse_unpublished_inrou_guest_isa(isa))
            .collect::<Result<BTreeSet<_>>>()?;
        if !staged.iter().eq(platform.guest_images.keys()) {
            let list = |isas: &mut dyn Iterator<Item = &SoraInrouGuestIsaV1>| {
                isas.map(|isa| isa.as_str()).collect::<Vec<_>>().join(", ")
            };
            return Err(eyre!(
                "an upgrade of `{name}` must keep the deployed guest architectures ({}); this workspace has {}",
                list(&mut platform.guest_images.keys()),
                list(&mut staged.iter())
            ));
        }
        Ok(platform
            .guest_images
            .iter()
            .map(|(isa, image)| (*isa, image.published_artifact.clone()))
            .collect())
    }

    /// Replace the fields that Core compares with their deployed values.
    fn with_deployed_identity(
        &self,
        mut bundle: SoraDeploymentBundleV1,
    ) -> Result<SoraDeploymentBundleV1> {
        let revision = self.revision;
        bundle.container.runtime = revision.runtime;
        bundle.service.execution_plane = revision.execution_plane;
        bundle.service.route = deployed_route(revision)?;
        bundle
            .service
            .lease_volumes
            .clone_from(&revision.lease_volumes);
        bundle
            .service
            .state_bindings
            .clone_from(&revision.state_bindings);
        bundle.service.replicas = std::num::NonZeroU16::new(revision.replicas)
            .ok_or_else(|| eyre!("status reports a deployed revision with zero replicas"))?;
        if let Some(requirements) = self.service.inrou_requirements.as_ref() {
            bundle
                .service
                .placement_targets
                .clone_from(&requirements.placement_targets);
            bundle.container.inrou = Some(requirements.guest_platform.clone());
        }
        Ok(bundle)
    }
}

/// Rebuild the admitted route. Torii writes the two enums as their variant names.
fn deployed_route(revision: &ControlPlaneServiceRevision) -> Result<Option<SoraRouteTargetV1>> {
    fn variant<T: Copy + std::fmt::Debug>(all: &[T], name: &str) -> Option<T> {
        all.iter()
            .copied()
            .find(|value| format!("{value:?}") == name)
    }
    let route = match (
        revision.route_host.as_ref(),
        revision.route_path_prefix.as_ref(),
        revision.route_service_port,
        revision.route_visibility.as_deref(),
        revision.route_tls_mode.as_deref(),
    ) {
        (None, None, None, None, None) => return Ok(None),
        (Some(host), Some(path_prefix), Some(port), Some(visibility), Some(tls_mode)) => {
            std::num::NonZeroU16::new(port)
                .zip(variant(
                    &[
                        SoraRouteVisibilityV1::Public,
                        SoraRouteVisibilityV1::Internal,
                    ],
                    visibility,
                ))
                .zip(variant(
                    &[
                        SoraTlsModeV1::Required,
                        SoraTlsModeV1::Optional,
                        SoraTlsModeV1::Disabled,
                    ],
                    tls_mode,
                ))
                .map(|((service_port, visibility), tls_mode)| SoraRouteTargetV1 {
                    host: host.clone(),
                    path_prefix: path_prefix.clone(),
                    service_port,
                    visibility,
                    tls_mode,
                })
        }
        _ => None,
    };
    route
        .map(Some)
        .ok_or_else(|| eyre!("status reports an incomplete or unknown deployed route"))
}

/// Config and secret names that the service holds after a release.
pub(super) struct Materials<'a> {
    /// Material sent with the release.
    pub(super) configs: &'a BTreeMap<String, Json>,
    /// Material sent with the release.
    pub(super) secrets: &'a BTreeMap<String, SecretEnvelopeV1>,
}

/// Refuse a secret whose encryption this network does not admit.
pub(super) fn check_secret_encryption(
    chain: &ChainId,
    name: &str,
    secret: &SecretEnvelopeV1,
) -> Result<()> {
    require_fhe_support(chain, secret.encryption.require_production_support()).wrap_err_with(|| {
        format!("network `{chain}` does not admit the encryption of secret `{name}`; use `ClientCiphertext`")
    })
}

impl Materials<'_> {
    /// Refuse an encryption declaration that this network does not admit.
    pub(super) fn check_encryption(
        &self,
        chain: &ChainId,
        service: &SoraServiceManifestV1,
    ) -> Result<()> {
        for binding in &service.state_bindings {
            require_fhe_support(chain, binding.encryption.require_production_support())
                .wrap_err_with(|| {
                    format!(
                        "network `{chain}` does not admit the encryption of state binding `{}` in service `{}`; use `ClientCiphertext`",
                        binding.binding_name, service.service_name
                    )
                })?;
        }
        self.secrets
            .iter()
            .try_for_each(|(name, secret)| check_secret_encryption(chain, name, secret))
    }

    /// Reject missing required names and names with no valid file layout. `stored` reads the
    /// names an upgraded service already holds; it runs only if the release omits one.
    pub(super) fn check(
        &self,
        container: &UnpublishedContainerManifestV1,
        stored_configs: impl FnOnce() -> Result<BTreeSet<String>>,
        stored_secrets: impl FnOnce() -> Result<BTreeSet<String>>,
    ) -> Result<()> {
        check_names(
            "config",
            &container.required_config_names,
            self.configs.keys(),
            stored_configs,
        )?;
        check_names(
            "secret",
            &container.required_secret_names,
            self.secrets.keys(),
            stored_secrets,
        )
    }
}

fn check_names<'a>(
    kind: &str,
    required: &[String],
    supplied: impl Iterator<Item = &'a String>,
    stored: impl FnOnce() -> Result<BTreeSet<String>>,
) -> Result<()> {
    let mut names = supplied.cloned().collect::<BTreeSet<_>>();
    if required.iter().any(|name| !names.contains(name)) {
        names.extend(stored()?);
    }
    let missing = required
        .iter()
        .filter(|name| !names.contains(*name))
        .map(String::as_str)
        .collect::<Vec<_>>();
    if !missing.is_empty() {
        return Err(eyre!(
            "the service requires {kind} values that neither this release nor the deployed service provides: {}; add them to the initial {kind}s file of the release",
            missing.join(", ")
        ));
    }
    if let Some((parent, name)) =
        find_sora_service_material_conflict_v1(names.iter().map(String::as_str))
    {
        return Err(eyre!(
            "{kind} `{parent}` cannot be both a stored name and a parent of `{name}`"
        ));
    }
    Ok(())
}
