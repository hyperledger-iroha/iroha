//! Public parts of the Soracloud status response.
//!
//! Any account that can sign a request may read them. The runtime types are therefore a list of
//! what a node discloses about its workloads. They leave out host paths, process identifiers,
//! loopback listeners, error texts and effective environments, and a field that the runtime
//! gains later stays private until it is added here.

use std::collections::BTreeMap;

use iroha_data_model::{
    account::AccountId,
    soracloud::{
        SoraAgentRuntimeStatusV1, SoraContainerRuntimeV1, SoraInrouGuestIsaV1,
        SoraInrouReplicaHostAvailabilityV1, SoraServiceAuditEventV1, SoraServiceConfigMutationV1,
        SoraServiceExecutionPlaneV1, SoraServiceHealthStatusV1, SoraServiceLifecycleActionV1,
        SoraServiceSecretMutationV1,
    },
};
use norito::derive::{JsonDeserialize, JsonSerialize};

/// What one node discloses about the workloads it materializes.
#[derive(Clone, Debug, PartialEq, Eq, JsonSerialize, JsonDeserialize)]
#[norito(deny_unknown_fields)]
pub struct SoracloudRuntimeStatus {
    /// Schema version of the runtime snapshot this status describes.
    pub schema_version: u16,
    /// Height of the ledger state the runtime last reconciled.
    pub observed_height: u64,
    /// Hash of the block at that height, when there is one.
    #[norito(required)]
    pub observed_block_hash: Option<String>,
    /// Peer identity of the node, when it knows it.
    #[norito(required)]
    pub local_peer_id: Option<String>,
    /// Revisions by service name, then by version.
    pub services: BTreeMap<String, BTreeMap<String, SoracloudRevisionStatus>>,
    /// Agent apartments by name.
    pub apartments: BTreeMap<String, SoracloudApartmentStatus>,
    /// Whether the node runs Inrou guests.
    pub hosting: SoracloudHostingState,
    /// Services that the node cannot run. They have no entry in `services`. The node's log and
    /// its local snapshot file hold the reasons, which can name host paths.
    pub failed_services: Vec<String>,
    /// Agent apartments that the node cannot materialize.
    pub failed_apartments: Vec<String>,
    /// Whether the latest pass over the ledger state finished without an error of the node itself.
    /// It is false on a node that is configured to host and cannot start a guest, and after the
    /// network refused a transaction that the node submitted for its own replicas.
    pub last_pass_clean: bool,
}

/// Whether a node runs Inrou guests.
#[derive(Clone, Copy, Debug, PartialEq, Eq, JsonSerialize, JsonDeserialize)]
#[norito(tag = "state", content = "value")]
#[norito(deny_unknown_fields)]
pub enum SoracloudHostingState {
    /// Hosting is not configured.
    Disabled,
    /// Hosting is configured, but the node cannot prove that it is safe. It runs no guest.
    Fenced,
    /// The node runs the guests that the ledger assigns to it.
    Hosting,
    /// The node is shutting down and stops its guests.
    Stopping,
}

/// One service revision on one node.
#[derive(Clone, Debug, PartialEq, Eq, JsonSerialize, JsonDeserialize)]
#[norito(deny_unknown_fields)]
pub struct SoracloudRevisionStatus {
    /// Whether this is the current revision, and not a rollout candidate.
    pub active: bool,
    /// Share of the traffic this revision receives.
    pub traffic_percent: u8,
    /// Runtime that executes the revision.
    pub runtime: SoraContainerRuntimeV1,
    /// Execution plane of the revision.
    pub execution_plane: SoraServiceExecutionPlaneV1,
    /// Hash of the admitted bundle.
    pub bundle_hash: String,
    /// Bundle path that the container manifest declares.
    pub bundle_path: String,
    /// Entrypoint that the container manifest declares.
    pub entrypoint: String,
    /// Guest images that the container manifest declares, for an Inrou service.
    #[norito(required)]
    pub inrou: Option<SoracloudGuestStatus>,
    /// Whether the node holds the bundle.
    pub bundle_available_locally: bool,
    /// Process generation the node runs, when it is known.
    #[norito(required)]
    pub process_generation: Option<u64>,
    /// Replicas that the service manifest declares.
    pub desired_replica_count: u16,
    /// Health of the revision on this node.
    pub health_status: SoraServiceHealthStatusV1,
    /// Load in basis points from the last report about the service on the ledger, or 0 without one.
    /// The node does not measure it.
    pub load_factor_bps: u16,
    /// Mailbox messages that wait in ledger state.
    pub authoritative_pending_mailbox_messages: u32,
    /// Handle of the active rollout, when there is one.
    #[norito(required)]
    pub rollout_handle: Option<String>,
    /// Generation of the config entries.
    pub config_generation: u64,
    /// Generation of the secret entries.
    pub secret_generation: u64,
    /// Artifacts that the node still has to fetch.
    pub missing_artifact_count: u32,
    /// Replica slots assigned to this node.
    pub local_replicas: Vec<SoracloudLocalReplicaStatus>,
}

/// Guest images of an Inrou revision, as its container manifest declares them.
#[derive(Clone, Debug, PartialEq, Eq, JsonSerialize, JsonDeserialize)]
#[norito(deny_unknown_fields)]
pub struct SoracloudGuestStatus {
    /// Guest instruction set the node selected.
    pub selected_guest_isa: SoraInrouGuestIsaV1,
    /// Kernel image path in the bundle.
    pub kernel_image_path: String,
    /// Root filesystem image path in the bundle.
    pub rootfs_image_path: String,
    /// Initrd image path in the bundle, when the manifest declares one.
    #[norito(required)]
    pub initrd_image_path: Option<String>,
    /// Name of the lease volume that holds the mutable root disk.
    pub root_volume_name: String,
}

/// One replica slot on the node that hosts it.
#[derive(Clone, Debug, PartialEq, Eq, JsonSerialize, JsonDeserialize)]
#[norito(deny_unknown_fields)]
pub struct SoracloudLocalReplicaStatus {
    /// One-based slot.
    pub replica_slot: u16,
    /// Block height that identifies the service lease.
    pub lease_started_height: u64,
    /// Incarnation of the host assignment.
    pub placement_incarnation: String,
    /// Whether the assigned host is eligible to serve this lease.
    pub host_availability: SoraInrouReplicaHostAvailabilityV1,
    /// Validator account of the host.
    pub validator_account_id: String,
    /// Peer identity of the host.
    pub peer_id: String,
    /// Health of the slot on this node.
    pub health_status: SoraServiceHealthStatusV1,
    /// Whether the guest process exists.
    pub running: bool,
    /// Whether the replica accepts requests.
    pub listening: bool,
    /// Whether the last start or health check failed. The node's log holds the reason.
    pub failed: bool,
}

/// One agent apartment on one node.
#[derive(Clone, Debug, PartialEq, Eq, JsonSerialize, JsonDeserialize)]
#[norito(deny_unknown_fields)]
pub struct SoracloudApartmentStatus {
    /// Hash of the apartment manifest.
    pub manifest_hash: String,
    /// Runtime status.
    pub status: SoraAgentRuntimeStatusV1,
    /// Process generation.
    pub process_generation: u64,
    /// Block height at which the lease expires.
    pub lease_expires_height: u64,
}

/// Whether one replica slot can serve through the node that was asked.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, JsonSerialize, JsonDeserialize)]
#[norito(tag = "state", content = "value")]
#[norito(deny_unknown_fields)]
pub enum InrouSlotState {
    /// The slot is healthy, runs the current config and is reachable.
    Ready,
    /// No host is assigned.
    Unassigned,
    /// The assigned host is not eligible: its advert lapsed or it lost its validator seat.
    HostUnavailable,
    /// The slot has used its egress share of the reporting epoch.
    EgressExhausted,
    /// The host has not reported on the current process.
    Unreported,
    /// The host reports that the guest is starting.
    Hydrating,
    /// The host reports a failing guest.
    Degraded,
    /// The host reports that the guest cannot serve.
    Unavailable,
    /// The guest still runs with earlier config entries.
    ConfigOutdated,
    /// The ledger reports a healthy slot, but this node has no connection to it.
    Unreachable,
}

/// One replica slot in a readiness report.
#[derive(Clone, Debug, PartialEq, Eq, JsonSerialize, JsonDeserialize)]
#[norito(deny_unknown_fields)]
pub struct InrouSlotReadiness {
    /// One-based slot.
    pub replica_slot: u16,
    /// Whether the slot can serve.
    pub state: InrouSlotState,
    /// Why it cannot, when a host or the scheduler gave a reason.
    #[norito(required)]
    pub reason: Option<String>,
    /// Validator account of the assigned host.
    #[norito(required)]
    pub validator_account_id: Option<AccountId>,
    /// Peer identity of the assigned host.
    #[norito(required)]
    pub peer_id: Option<String>,
    /// Response bytes the slot may still send in this reporting epoch.
    #[norito(required)]
    pub remaining_egress_bytes: Option<u64>,
}

/// Why one service is missing from the control-plane service list.
#[derive(Clone, Debug, PartialEq, Eq, JsonSerialize, JsonDeserialize)]
#[norito(deny_unknown_fields)]
pub struct ControlPlaneServiceError {
    /// Service whose ledger state is inconsistent.
    pub service_name: String,
    /// The inconsistency.
    pub error: String,
}

/// Stand in for what Torii left out of an audit event, so that a client can check the rest.
///
/// A control-plane status with `sensitive_fields_hidden` has no state keys, config changes,
/// secret changes or emergency-access reasons. The ledger requires them for some actions, and
/// [`SoraServiceAuditEventV1::validate`] refuses an event without them.
///
/// # Errors
/// Returns the name of a field that is present although the status says that it is hidden.
pub fn stand_in_for_hidden_audit_fields(
    event: &mut SoraServiceAuditEventV1,
) -> Result<(), &'static str> {
    use SoraServiceLifecycleActionV1 as Action;

    for (field, hidden) in [
        ("state_key", event.state_key.is_none()),
        ("config_mutations", event.config_mutations.is_empty()),
        ("secret_mutations", event.secret_mutations.is_empty()),
        ("break_glass_reason", event.break_glass_reason.is_none()),
    ] {
        if !hidden {
            return Err(field);
        }
    }
    match event.action {
        Action::StateMutation | Action::FheJobRun | Action::DecryptionRequest => {
            event.state_key = Some("/hidden".to_owned());
        }
        Action::ConfigMutation => event
            .config_mutations
            .push(SoraServiceConfigMutationV1::Delete("hidden".to_owned())),
        Action::SecretMutation => event
            .secret_mutations
            .push(SoraServiceSecretMutationV1::Delete("hidden".to_owned())),
        _ => {}
    }
    if event.break_glass == Some(true) {
        event.break_glass_reason = Some("hidden".to_owned());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use iroha_crypto::Hash;

    use super::*;

    fn audit_event(action: SoraServiceLifecycleActionV1) -> SoraServiceAuditEventV1 {
        SoraServiceAuditEventV1 {
            schema_version: iroha_data_model::soracloud::SORA_SERVICE_AUDIT_EVENT_VERSION_V1,
            sequence: 7,
            block_height: 7,
            block_timestamp_ms: 7,
            action,
            service_name: "web_portal".parse().expect("service name"),
            from_version: None,
            to_version: "1.0.0".to_owned(),
            service_manifest_hash: Hash::new(b"service"),
            container_manifest_hash: Hash::new(b"container"),
            process_generation: 1,
            config_generation: 0,
            secret_generation: 0,
            config_snapshot_hash: Hash::new(b"config"),
            secret_snapshot_hash: Hash::new(b"secret"),
            governance_tx_hash: None,
            binding_name: None,
            state_key: None,
            config_mutations: Vec::new(),
            secret_mutations: Vec::new(),
            rollout_state: None,
            policy_name: None,
            policy_snapshot_hash: None,
            jurisdiction_tag: None,
            consent_evidence_hash: None,
            break_glass: None,
            break_glass_reason: None,
            lease_usage: None,
            service_lease_commitment: None,
            lease_reporting_epoch_rollover: None,
            signer: "ed0120CE7FA46C9DCE7EA4B125E2E36BDB63EA33073E7590AC92816AE1E861B7048B03"
                .parse()
                .expect("public key"),
        }
    }

    #[test]
    fn hidden_audit_fields_get_stand_ins_that_the_ledger_rules_accept() {
        use SoraServiceLifecycleActionV1 as Action;

        let mut state = audit_event(Action::StateMutation);
        state.governance_tx_hash = Some(Hash::new(b"governance"));
        state.binding_name = Some("records".parse().expect("binding name"));
        let mut fhe = state.clone();
        fhe.action = Action::FheJobRun;
        fhe.policy_name = Some("policy".parse().expect("policy name"));
        fhe.policy_snapshot_hash = Some(Hash::new(b"policy"));
        let mut decryption = fhe.clone();
        decryption.action = Action::DecryptionRequest;
        decryption.jurisdiction_tag = Some("us_hipaa".to_owned());
        decryption.break_glass = Some(false);
        let mut emergency = decryption.clone();
        emergency.break_glass = Some(true);

        for hidden in [
            state,
            fhe,
            decryption,
            emergency,
            audit_event(Action::ConfigMutation),
            audit_event(Action::SecretMutation),
        ] {
            assert!(hidden.validate().is_err(), "{:?}", hidden.action);
            let mut checked = hidden;
            stand_in_for_hidden_audit_fields(&mut checked).expect("nothing sensitive is present");
            checked
                .validate()
                .unwrap_or_else(|error| panic!("{:?}: {error}", checked.action));
            // The stand-ins are now present, and a status that hides them may not carry them.
            assert!(stand_in_for_hidden_audit_fields(&mut checked).is_err());
        }

        // Nothing is missing here, and other defects are still found.
        let mut deploy = audit_event(Action::Deploy);
        stand_in_for_hidden_audit_fields(&mut deploy).expect("nothing sensitive is present");
        assert_eq!(deploy, audit_event(Action::Deploy));
        let mut broken = audit_event(Action::SecretMutation);
        broken.process_generation = 0;
        stand_in_for_hidden_audit_fields(&mut broken).expect("nothing sensitive is present");
        assert!(broken.validate().is_err());
    }

    #[test]
    fn slot_readiness_round_trips_and_refuses_unknown_fields() {
        let slot = InrouSlotReadiness {
            replica_slot: 2,
            state: InrouSlotState::Unassigned,
            reason: Some("0 of 4 replica hosts are available".to_owned()),
            validator_account_id: None,
            peer_id: None,
            remaining_egress_bytes: Some(1_024),
        };
        let mut value = norito::json::to_value(&slot).expect("slot serializes");
        assert_eq!(
            value
                .pointer("/state/state")
                .and_then(|state| state.as_str()),
            Some("Unassigned")
        );
        assert_eq!(
            norito::json::from_value::<InrouSlotReadiness>(value.clone()).expect("slot parses"),
            slot
        );
        value
            .as_object_mut()
            .expect("slot is an object")
            .insert("host_path".to_owned(), norito::json::Value::Null);
        assert!(norito::json::from_value::<InrouSlotReadiness>(value).is_err());
    }
}
