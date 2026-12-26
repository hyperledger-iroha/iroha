//! Check the current validator inventory against the exact admitted bundles before publication.
//! This predicts placement from one snapshot. Core owns the final decision at execution time.

use std::cmp::Reverse;

use iroha::data_model::soracloud::{
    SORA_INROU_VMM_CPU_OVERHEAD_MILLIS_V1, SORA_INROU_VMM_MEMORY_OVERHEAD_BYTES_V1,
};
use iroha_core::soracloud_runtime::{
    inrou_bundle_per_replica_storage_bytes, inrou_replica_selection_digest,
};

use super::*;

/// How far the hosts must be prepared when a release is checked.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Stage {
    /// Artifacts are not distributed yet. A new service may name hosts that are not advertised
    /// or that still trust another guest, because the plan tells their operators what to trust.
    Preseed,
    /// The next step pays for SoraFS pins. Every host must be able to start its replica.
    Publish,
}

/// V1 assigns one replica per validator for the whole lease, including while unavailable.
/// A different guest, a free spare, or an old healthy report cannot replace a retained disk.
pub(super) fn preflight<'a>(
    stage: Stage,
    targets: &BTreeSet<SoraInrouPlacementTargetV1>,
    snapshot: &NetworkControlPlaneSnapshotV1,
    candidates: impl IntoIterator<
        Item = (
            &'a SoraDeploymentBundleV1,
            &'a SoraServiceMutationPreconditionV1,
        ),
    >,
) -> Result<()> {
    let hosts = match stage {
        Stage::Publish => {
            require_active_inrou_qualification_targets(targets, &snapshot.active_inrou_hosts)?
        }
        Stage::Preseed => snapshot
            .active_inrou_hosts
            .iter()
            .map(|host| (&host.validator_account_id, host))
            .collect(),
    };
    // The hosts that such a service reserves are unknown, so no placement can be predicted.
    if let Some(error) = snapshot.service_errors.first() {
        return Err(eyre!(
            "service `{}` has inconsistent ledger state: {}",
            error.service_name,
            error.error
        ));
    }
    let mut reserved = BTreeMap::new();
    let mut current = BTreeMap::new();
    let mut pending = BTreeMap::new();
    let mut inclusion_height = None;
    for service in &snapshot.services {
        if current
            .insert(service.service_name.as_str(), service)
            .is_some()
        {
            return Err(eyre!(
                "duplicate service `{}` in Inrou availability snapshot",
                service.service_name
            ));
        }
        let Some(revision) = service
            .latest_revision
            .as_ref()
            .filter(|revision| revision.runtime == SoraContainerRuntimeV1::Inrou)
        else {
            continue;
        };
        let name = &service.service_name;
        let lease = service
            .service_lease
            .as_ref()
            .ok_or_else(|| eyre!("Inrou service `{name}` has no authoritative lease"))?;
        let requirements = service.inrou_requirements.as_ref().ok_or_else(|| {
            eyre!("Inrou service `{name}` is missing current scheduling requirements")
        })?;
        let height = requirements.earliest_inclusion_height(name)?;
        if *inclusion_height.get_or_insert(height) != height {
            return Err(eyre!(
                "Inrou service `{name}` has a different snapshot height"
            ));
        }
        // Expiry releases both reserved and unfilled slots, but the deployment
        // still exists for name and revision preconditions. Suspension keeps disks.
        if height >= lease.authoritative_state.lease_expires_height {
            continue;
        }
        let retained = service.inrou_placement.as_ref();
        if let Some(record) = retained {
            for slot in &record.placements {
                if let Some(owner) = reserved.insert(
                    slot.validator_account_id.clone(),
                    service.service_name.clone(),
                ) {
                    return Err(eyre!(
                        "Inrou host `{}` is reserved by both `{owner}` and `{}`",
                        slot.validator_account_id,
                        service.service_name
                    ));
                }
            }
        }
        if lease.effective_status == SoraServiceLeaseStatusV1::Active
            && retained
                .is_none_or(|record| record.placements.len() < usize::from(revision.replicas))
        {
            pending.insert(
                name.parse::<Name>()?,
                PlacementDemand {
                    version: &revision.service_version,
                    replicas: revision.replicas,
                    targets: &requirements.placement_targets,
                    guest_platform: &requirements.guest_platform,
                    costs: ReplicaCost::from_revision(revision)?,
                    retained,
                },
            );
        }
    }
    // Torii executes the signed requests in order. New placements consume capacity for every
    // subsequent service in the same app, even though the network snapshot has not changed yet.
    for (bundle, precondition) in candidates {
        if bundle.container.runtime != SoraContainerRuntimeV1::Inrou {
            continue;
        }
        let service = &bundle.service;
        let name: &str = service.service_name.as_ref();
        if &service.placement_targets != targets {
            return Err(eyre!(
                "Inrou service `{name}` does not match the exact qualified validator roster"
            ));
        }
        let costs = ReplicaCost::new(bundle)?;
        let guest_platform = bundle
            .container
            .inrou
            .as_ref()
            .ok_or_else(|| eyre!("Inrou service `{name}` has no guest-platform manifest"))?;
        match precondition {
            SoraServiceMutationPreconditionV1::ServiceAbsent => {
                if current.contains_key(name) {
                    return Err(eyre!("Inrou deployment `{name}` is no longer absent"));
                }
                pending.insert(
                    service.service_name.clone(),
                    PlacementDemand {
                        version: &service.service_version,
                        replicas: service.replicas.get(),
                        targets,
                        guest_platform,
                        costs,
                        retained: None,
                    },
                );
            }
            SoraServiceMutationPreconditionV1::ExactCurrentRevision(expected) => {
                let status = current.get(name).ok_or_else(|| {
                    eyre!("Inrou upgrade `{name}` has no current service snapshot")
                })?;
                let placements = retained_slots(status, bundle, expected)?;
                revision::Deployed::find(snapshot, &service.service_name)?
                    .ok_or_else(|| eyre!("Inrou upgrade `{name}` has no current revision"))?
                    .check_admitted(bundle)?;
                lease_projection::check_upgrade(status, bundle)?;
                for slot in &placements.placements {
                    let validator = &slot.validator_account_id;
                    let host = hosts.get(validator).filter(|host| {
                        host.peer_id == slot.peer_id &&
                        targets.iter().any(|target| &target.validator_account_id == validator)
                    }).ok_or_else(|| eyre!(
                        "Inrou upgrade `{name}` slot {} requires its exact qualified host `{validator}` and peer `{}`",
                        slot.replica_slot, slot.peer_id
                    ))?;
                    // Evaluate the candidate afresh. A smaller revision can restore an unavailable slot.
                    costs.check_host(guest_platform, host, Some(slot.selected_guest_isa), true).map_err(|reason| eyre!(
                        "Inrou upgrade `{name}` slot {} on `{validator}` cannot serve the candidate. {reason}",
                        slot.replica_slot
                    ))?;
                }
            }
        }
        // Every Inrou mutation reconciles *all* active services in deployment-name order.
        // After the first pass no waiting slot can gain a host in this fixed snapshot:
        // V1 revision switches retain every slot, and later deploys only consume capacity.
        for (service_name, demand) in std::mem::take(&mut pending) {
            demand.assign(
                &service_name,
                &hosts,
                &mut reserved,
                (service_name == service.service_name).then_some(stage),
            )?;
        }
    }
    Ok(())
}

struct PlacementDemand<'a> {
    version: &'a str,
    replicas: u16,
    targets: &'a BTreeSet<SoraInrouPlacementTargetV1>,
    guest_platform: &'a SoraInrouManifestV1,
    costs: ReplicaCost,
    retained: Option<&'a SoraInrouServicePlacementRecordV1>,
}

impl PlacementDemand<'_> {
    fn assign(
        &self,
        name: &Name,
        hosts: &BTreeMap<&AccountId, &SoraInrouHostCapabilityRecordV1>,
        reserved: &mut BTreeMap<AccountId, String>,
        // Set for the release being checked. Other services only consume capacity.
        candidate: Option<Stage>,
    ) -> Result<()> {
        let require_all = candidate.is_some();
        let trusted = candidate != Some(Stage::Preseed);
        let mut eligible = Vec::new();
        let mut blockers = Vec::new();
        for target in self.targets {
            let validator = &target.validator_account_id;
            if let Some(owner) = reserved.get(validator) {
                if require_all {
                    blockers.push(format!("`{validator}` reserved by `{owner}`"));
                }
                continue;
            }
            let Some(host) = hosts
                .get(validator)
                .filter(|host| host.peer_id == target.peer_id)
            else {
                // The host may still be waiting for this plan's guest. Its real ISA only breaks
                // ties between hosts with one digest, so any published ISA can stand in for it.
                if !trusted && let Some(isa) = self.guest_platform.guest_images.keys().next() {
                    eligible.push((validator, *isa));
                }
                continue;
            };
            match self
                .costs
                .check_host(self.guest_platform, host, None, trusted)
            {
                Ok(isa) => eligible.push((validator, isa)),
                Err(reason) if require_all => blockers.push(format!("`{validator}` {reason}")),
                Err(_) => {}
            }
        }
        if require_all && eligible.len() < usize::from(self.replicas) {
            return Err(eyre!(
                "Inrou deployment `{name}` has {}/{} eligible unreserved hosts. {}",
                eligible.len(),
                self.replicas,
                blockers.join(", ")
            ));
        }
        for slot in 1..=self.replicas {
            if eligible.is_empty() {
                break;
            }
            if self
                .retained
                .is_some_and(|record| record.placements.iter().any(|p| p.replica_slot == slot))
            {
                continue;
            }
            let mut ranked = Vec::with_capacity(eligible.len());
            for &(validator, isa) in &eligible {
                let digest = inrou_replica_selection_digest(name, self.version, slot, validator)
                    .map_err(|error| eyre!(error))?;
                ranked.push((Reverse(digest), isa, validator));
            }
            let (_, _, selected) = ranked
                .into_iter()
                .min()
                .ok_or_else(|| eyre!("Inrou deployment `{name}` has no host for slot {slot}"))?;
            reserved.insert(selected.clone(), name.to_string());
            eligible.retain(|(validator, _)| *validator != selected);
        }
        Ok(())
    }
}

fn retained_slots<'a>(
    status: &'a ServiceStatusOutput,
    bundle: &SoraDeploymentBundleV1,
    expected: &SoraServiceExactCurrentRevisionPreconditionV1,
) -> Result<&'a SoraInrouServicePlacementRecordV1> {
    let candidate = &bundle.service;
    let name = &candidate.service_name;
    let revision = status
        .latest_revision
        .as_ref()
        .ok_or_else(|| eyre!("Inrou upgrade `{name}` has no current revision"))?;
    if revision.service_version != expected.service_version
        || revision.service_manifest_hash != expected.service_manifest_hash
        || revision.container_manifest_hash != expected.container_manifest_hash
        || revision.process_generation != expected.process_generation
        || status.config_generation != expected.config_generation
        || status.secret_generation != expected.secret_generation
    {
        return Err(eyre!(
            "Inrou upgrade `{name}` current revision or generation changed during publication"
        ));
    }
    if status.inrou_requirements.is_none() {
        return Err(eyre!(
            "Inrou upgrade `{name}` is missing current scheduling requirements"
        ));
    }
    let placements = status.inrou_placement.as_ref().ok_or_else(|| {
        eyre!("Inrou upgrade `{name}` requires the current lease's exact replica assignments")
    })?;
    if placements.placements.len() != usize::from(candidate.replicas.get()) {
        return Err(eyre!(
            "Inrou upgrade `{name}` has only {}/{} assigned slots in the current lease",
            placements.placements.len(),
            candidate.replicas
        ));
    }
    Ok(placements)
}

struct ReplicaCost {
    cpu_millis: u64,
    memory_bytes: u64,
    storage_bytes: u64,
}

impl ReplicaCost {
    fn new(bundle: &SoraDeploymentBundleV1) -> Result<Self> {
        let resources = bundle.container.resources;
        let name = &bundle.service.service_name;
        Ok(Self {
            cpu_millis: resources.checked_inrou_host_cpu_millis().ok_or_else(|| {
                eyre!("Inrou service `{name}` CPU including VMM overhead exceeds u64")
            })?,
            memory_bytes: resources.checked_inrou_host_memory_bytes().ok_or_else(|| {
                eyre!("Inrou service `{name}` memory including VMM overhead exceeds u64")
            })?,
            storage_bytes: inrou_bundle_per_replica_storage_bytes(bundle)
                .ok_or_else(|| eyre!("Inrou service `{name}` per-replica storage exceeds u64"))?,
        })
    }

    fn from_revision(revision: &ControlPlaneServiceRevision) -> Result<Self> {
        // Torii projects container limits before VMM overhead and before adding private volumes.
        let storage_bytes = revision
            .lease_volumes
            .iter()
            .filter(|volume| volume.kind.is_per_replica())
            .try_fold(revision.ephemeral_storage_bytes, |total, volume| {
                total.checked_add(volume.max_total_bytes.get())
            })
            .ok_or_else(|| eyre!("current Inrou per-replica storage exceeds u64"))?;
        Ok(Self {
            cpu_millis: u64::from(revision.cpu_millis) + SORA_INROU_VMM_CPU_OVERHEAD_MILLIS_V1,
            memory_bytes: revision
                .memory_bytes
                .checked_add(SORA_INROU_VMM_MEMORY_OVERHEAD_BYTES_V1)
                .ok_or_else(|| eyre!("current Inrou memory including VMM overhead exceeds u64"))?,
            storage_bytes,
        })
    }

    fn check_host(
        &self,
        guest_platform: &SoraInrouManifestV1,
        host: &SoraInrouHostCapabilityRecordV1,
        assigned_isa: Option<SoraInrouGuestIsaV1>,
        require_trusted_guest: bool,
    ) -> Result<SoraInrouGuestIsaV1> {
        let isa = host
            .supported_guest_isas
            .iter()
            .copied()
            .next()
            .ok_or_else(|| eyre!("missing host-native guest ISA"))?;
        if let Some(required) = assigned_isa
            && required != isa
        {
            return Err(eyre!(
                "assigned guest ISA {} differs from advertised {}",
                required.as_str(),
                isa.as_str()
            ));
        }
        let guest = guest_platform
            .guest_images
            .get(&isa)
            .ok_or_else(|| eyre!("candidate has no guest image for host ISA {}", isa.as_str()))?;
        let (candidate, trusted) = (&guest.published_artifact, &host.trusted_guest_artifact);
        if require_trusted_guest && candidate != trusted {
            // Equal content with another manifest digest means that only the metadata differs.
            let cause = if candidate.content_cid == trusted.content_cid {
                "The image bytes are the same, but they were published with another --sorafs-retention-epoch or another publisher key"
            } else {
                "The image bytes differ"
            };
            return Err(eyre!(
                "trusted {} guest artifact differs from the candidate. {cause}. Publish the trusted artifact, or set the host's soracloud_runtime.inrou trusted_guest_manifest_digest_hex = \"{}\" and trusted_guest_content_cid = \"{}\" and restart it",
                isa.as_str(),
                candidate.manifest_digest_hex,
                candidate.content_cid
            ));
        }
        if self.cpu_millis > u64::from(host.max_cpu_millis) {
            return Err(eyre!(
                "CPU including VMM overhead requires {} millis, host has {}",
                self.cpu_millis,
                host.max_cpu_millis
            ));
        }
        if self.memory_bytes > host.max_memory_bytes {
            return Err(eyre!(
                "memory including VMM overhead requires {} bytes, host has {}",
                self.memory_bytes,
                host.max_memory_bytes
            ));
        }
        if self.storage_bytes > host.max_storage_bytes {
            return Err(eyre!(
                "ephemeral and per-replica volume storage requires {} bytes, host has {}",
                self.storage_bytes,
                host.max_storage_bytes
            ));
        }
        Ok(isa)
    }
}
