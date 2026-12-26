//! Projection of a node's Soracloud runtime into its public status.

use iroha_core::soracloud_runtime::{
    SoracloudRuntimeHostingStateV1, SoracloudRuntimeReplicaPlan, SoracloudRuntimeRevisionRole,
    SoracloudRuntimeServicePlan, SoracloudRuntimeSnapshot,
};
use iroha_torii_shared::soracloud_status::{
    SoracloudApartmentStatus, SoracloudGuestStatus, SoracloudHostingState,
    SoracloudLocalReplicaStatus, SoracloudRevisionStatus, SoracloudRuntimeStatus,
};

/// Project what any signed reader may learn from `snapshot`.
///
/// This copies named fields. A field added to the snapshot stays private until it is added here
/// and to [`SoracloudRuntimeStatus`].
pub(crate) fn public_runtime_status(snapshot: &SoracloudRuntimeSnapshot) -> SoracloudRuntimeStatus {
    SoracloudRuntimeStatus {
        schema_version: snapshot.schema_version,
        observed_height: snapshot.observed_height,
        observed_block_hash: snapshot.observed_block_hash.clone(),
        local_peer_id: snapshot.local_peer_id.clone(),
        services: snapshot
            .services
            .iter()
            .map(|(name, revisions)| {
                let revisions = revisions
                    .iter()
                    .map(|(version, plan)| (version.clone(), revision_status(plan)))
                    .collect();
                (name.clone(), revisions)
            })
            .collect(),
        apartments: snapshot
            .apartments
            .iter()
            .map(|(name, plan)| {
                let apartment = SoracloudApartmentStatus {
                    manifest_hash: plan.manifest_hash.clone(),
                    status: plan.status,
                    process_generation: plan.process_generation,
                    lease_expires_height: plan.lease_expires_height,
                };
                (name.clone(), apartment)
            })
            .collect(),
        hosting: match snapshot.hosting {
            SoracloudRuntimeHostingStateV1::Disabled => SoracloudHostingState::Disabled,
            SoracloudRuntimeHostingStateV1::Fenced => SoracloudHostingState::Fenced,
            SoracloudRuntimeHostingStateV1::Hosting => SoracloudHostingState::Hosting,
            SoracloudRuntimeHostingStateV1::Stopping => SoracloudHostingState::Stopping,
        },
        // The daemon writes whole error chains into the snapshot, and those name host paths.
        failed_services: snapshot.service_failures.keys().cloned().collect(),
        failed_apartments: snapshot.apartment_failures.keys().cloned().collect(),
        last_pass_clean: snapshot.last_error.is_none(),
    }
}

fn revision_status(plan: &SoracloudRuntimeServicePlan) -> SoracloudRevisionStatus {
    let missing_artifacts = plan
        .artifacts
        .iter()
        .filter(|artifact| !artifact.available_locally)
        .count();
    SoracloudRevisionStatus {
        active: plan.role == SoracloudRuntimeRevisionRole::Active,
        traffic_percent: plan.traffic_percent,
        runtime: plan.runtime,
        execution_plane: plan.execution_plane,
        bundle_hash: plan.bundle_hash.clone(),
        bundle_path: plan.bundle_path.clone(),
        entrypoint: plan.entrypoint.clone(),
        inrou: plan.inrou.as_ref().map(|inrou| SoracloudGuestStatus {
            selected_guest_isa: inrou.selected_guest_isa,
            kernel_image_path: inrou.kernel_image_path.clone(),
            rootfs_image_path: inrou.rootfs_image_path.clone(),
            initrd_image_path: inrou.initrd_image_path.clone(),
            root_volume_name: inrou.root_volume_name.clone(),
        }),
        bundle_available_locally: plan.bundle_available_locally,
        process_generation: plan.process_generation,
        desired_replica_count: plan.desired_replica_count,
        health_status: plan.health_status,
        load_factor_bps: plan.load_factor_bps,
        authoritative_pending_mailbox_messages: plan.authoritative_pending_mailbox_messages,
        rollout_handle: plan.rollout_handle.clone(),
        config_generation: plan.config_generation,
        secret_generation: plan.secret_generation,
        missing_artifact_count: u32::try_from(missing_artifacts).unwrap_or(u32::MAX),
        local_replicas: plan.local_replicas.iter().map(replica_status).collect(),
    }
}

fn replica_status(replica: &SoracloudRuntimeReplicaPlan) -> SoracloudLocalReplicaStatus {
    SoracloudLocalReplicaStatus {
        replica_slot: replica.replica_slot,
        lease_started_height: replica.lease_started_height,
        placement_incarnation: replica.placement_incarnation.clone(),
        host_availability: replica.host_availability,
        validator_account_id: replica.validator_account_id.clone(),
        peer_id: replica.peer_id.clone(),
        health_status: replica.health_status,
        running: replica.pid.is_some_and(|pid| pid != 0),
        listening: replica
            .listen_base_url
            .as_ref()
            .is_some_and(|url| !url.is_empty()),
        failed: replica.last_error.is_some(),
    }
}
