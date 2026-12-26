//! Installed SoraCloud definitions selected by the original governed root.
//!
//! The original schema names and field order belong to the installed definitions.
//! The selected wire ID or storage definition determines the decoder before any
//! bytes are read. Only a deployment with representable lease status can move
//! directly to the successor. A replica report must first be cleared by its owner.

use std::{cmp::Ordering, collections::BTreeMap, num::NonZeroU16};

use iroha_crypto::Hash;
use iroha_model_base::name::Name;
use iroha_primitives::numeric::Quantity;
use iroha_schema::IntoSchema;
use norito::codec::{Decode, Encode};

use crate::{
    DeriveJsonDeserialize, DeriveJsonSerialize,
    account::AccountId,
    smart_contract::manifest::ManifestProvenance,
    soracloud::{
        self as current, SoraInrouGuestIsaV1, SoraServiceConfigEntryV1, SoraServiceHealthStatusV1,
        SoraServiceLeaseClockV1, SoraServiceLeaseEgressCheckpointV1, SoraServiceLeaseVolumeStateV1,
        SoraServiceRolloutStateV1, SoraServiceSecretEntryV1, SoracloudFhePolicyRecordV1,
    },
};

/// A governed transition could not preserve the installed evidence.
#[derive(Debug, PartialEq, Eq, thiserror::Error)]
pub enum MigrationError {
    /// The stored key is noncanonical or differs from the identity in the value.
    #[error("SoraCloud storage key does not match the installed value")]
    WrongKey,
    /// A suspended service must stay suspended until its obligations are resolved.
    #[error("the successor cannot represent a suspended SoraCloud lease")]
    SuspendedLease,
    /// No generation binding can be recovered from a replica row in isolation.
    #[error("drain installed Inrou observations before activating the successor")]
    LiveReplica,
    /// Only the original authority can supply the missing signed fields.
    #[error("fresh SoraCloud instruction required to bind {0}")]
    FreshInstructionRequired(&'static str),
    /// The storage reserved for all replicas cannot be represented exactly.
    #[error("SoraCloud deployment storage accounting overflow")]
    StorageOverflow,
    /// The projected deployment violates a successor invariant.
    #[error(transparent)]
    InvalidDeployment(#[from] current::SoracloudManifestError),
}

// Each instruction must preserve the original exact field boundaries. A signature
// over those bytes cannot assert a later revision, sequence or observation.
macro_rules! installed_instruction {
    ($name:ident, $missing:literal, { $($field:ident: $ty:ty),+ $(,)? }) => {
        impl crate::seal::Instruction for $name {}

        impl PartialOrd for $name {
            fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
                Some(self.encode().cmp(&other.encode()))
            }
        }

        impl<'a> norito::core::DecodeFromSlice<'a> for $name {
            fn decode_from_slice(bytes: &'a [u8]) -> Result<(Self, usize), norito::core::Error> {
                let flags = norito::core::effective_decode_flags()
                    .unwrap_or_else(norito::core::default_encode_flags);
                let mut offset = 0usize;
                $(
                    let $field = super::decode_aos_canonical_field::<$ty>(
                        super::read_aos_field(bytes, &mut offset, flags)?,
                        flags,
                    )?;
                )+
                if offset != bytes.len() {
                    return Err(norito::core::Error::LengthMismatch);
                }
                norito::core::note_payload_access(bytes, offset);
                Ok((Self { $($field),+ }, offset))
            }
        }

        impl TryFrom<$name> for super::soracloud::$name {
            type Error = MigrationError;

            fn try_from(_: $name) -> Result<Self, Self::Error> {
                Err(MigrationError::FreshInstructionRequired($missing))
            }
        }
    };
}

/// Service rollback signed over the service name and target version.
#[derive(
    Clone,
    Debug,
    PartialEq,
    Eq,
    Encode,
    Decode,
    IntoSchema,
    DeriveJsonSerialize,
    DeriveJsonDeserialize,
)]
#[norito(deny_unknown_fields)]
#[derive(norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::isi::soracloud::RollbackSoracloudService")]
pub struct RollbackSoracloudService {
    /// Service to roll back.
    pub service_name: Name,
    /// Explicit already-admitted target version.
    pub target_version: String,
    /// Provenance attestation over the rollback payload.
    pub provenance: ManifestProvenance,
}
installed_instruction!(RollbackSoracloudService, "the exact current revision", {
    service_name: Name,
    target_version: String,
    provenance: ManifestProvenance,
});

/// Rollout step signed without an expected update sequence.
#[derive(
    Clone,
    Debug,
    PartialEq,
    Eq,
    Encode,
    Decode,
    IntoSchema,
    DeriveJsonSerialize,
    DeriveJsonDeserialize,
)]
#[norito(deny_unknown_fields)]
#[derive(norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::isi::soracloud::AdvanceSoracloudRollout")]
pub struct AdvanceSoracloudRollout {
    /// Service whose rollout should advance.
    pub service_name: Name,
    /// Deterministic rollout handle.
    pub rollout_handle: String,
    /// Health observation for the current rollout step.
    pub healthy: bool,
    /// Optional promotion target for healthy steps.
    #[norito(required)]
    pub promote_to_percent: Option<u8>,
    /// Governance transaction hash attached to the rollout step.
    pub governance_tx_hash: Hash,
    /// Provenance attestation over the rollout payload.
    pub provenance: ManifestProvenance,
}
installed_instruction!(AdvanceSoracloudRollout, "the rollout update sequence", {
    service_name: Name,
    rollout_handle: String,
    healthy: bool,
    promote_to_percent: Option<u8>,
    governance_tx_hash: Hash,
    provenance: ManifestProvenance,
});

/// Host withdrawal signed over the validator identity.
#[derive(
    Clone,
    Debug,
    PartialEq,
    Eq,
    Encode,
    Decode,
    IntoSchema,
    DeriveJsonSerialize,
    DeriveJsonDeserialize,
)]
#[norito(deny_unknown_fields)]
#[derive(norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::isi::soracloud::WithdrawSoracloudInrouHost")]
pub struct WithdrawSoracloudInrouHost {
    /// Validator account that owns the host advert.
    pub validator_account_id: AccountId,
    /// Provenance attestation over the withdrawal payload.
    pub provenance: ManifestProvenance,
}
installed_instruction!(WithdrawSoracloudInrouHost, "the advertisement time", {
    validator_account_id: AccountId,
    provenance: ManifestProvenance,
});

/// Replica observation signed without process or configuration generations.
#[derive(
    Clone,
    Debug,
    PartialEq,
    Eq,
    Encode,
    Decode,
    IntoSchema,
    DeriveJsonSerialize,
    DeriveJsonDeserialize,
)]
#[norito(deny_unknown_fields)]
#[derive(norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::isi::soracloud::SetSoracloudInrouReplicaRuntimeState")]
pub struct SetSoracloudInrouReplicaRuntimeState {
    /// Runtime state to persist.
    pub state: SoraInrouReplicaRuntimeStateV1,
}
installed_instruction!(SetSoracloudInrouReplicaRuntimeState, "the process and config generations", {
    state: SoraInrouReplicaRuntimeStateV1,
});

/// Replica removal bound to the placement incarnation alone.
#[derive(
    Clone,
    Debug,
    PartialEq,
    Eq,
    Encode,
    Decode,
    IntoSchema,
    DeriveJsonSerialize,
    DeriveJsonDeserialize,
)]
#[norito(deny_unknown_fields)]
#[derive(norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::isi::soracloud::ClearSoracloudInrouReplicaRuntimeState")]
pub struct ClearSoracloudInrouReplicaRuntimeState {
    /// Service whose replica state should be removed.
    pub service_name: Name,
    /// Service revision whose replica state should be removed.
    pub service_version: String,
    /// One-based replica slot whose recorded state should be removed.
    pub replica_slot: u16,
    /// Compare-and-swap incarnation of the runtime state being removed.
    pub expected_placement_incarnation: Hash,
}
installed_instruction!(ClearSoracloudInrouReplicaRuntimeState, "the process generation and observation time", {
    service_name: Name,
    service_version: String,
    replica_slot: u16,
    expected_placement_incarnation: Hash,
});

/// Installed replica observation keyed by service, revision and slot.
#[derive(
    Clone,
    Debug,
    PartialEq,
    Eq,
    Encode,
    Decode,
    IntoSchema,
    DeriveJsonSerialize,
    DeriveJsonDeserialize,
)]
#[norito(deny_unknown_fields)]
#[derive(norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::soracloud::SoraInrouReplicaRuntimeStateV1")]
pub struct SoraInrouReplicaRuntimeStateV1 {
    /// Schema version. Must equal [`crate::soracloud::SORA_INROU_REPLICA_RUNTIME_STATE_VERSION_V1`].
    pub schema_version: u16,
    /// Service whose placed replica is being tracked.
    pub service_name: Name,
    /// Service revision currently materialized for the placed replica.
    pub service_version: String,
    /// One-based placed replica slot.
    pub replica_slot: u16,
    /// Exact host-assignment incarnation materialized by this runtime state.
    pub placement_incarnation: Hash,
    /// Validator currently hosting the replica.
    pub validator_account_id: AccountId,
    /// Peer identifier currently hosting the replica.
    pub peer_id: String,
    /// Guest ISA currently materializing the replica.
    pub selected_guest_isa: SoraInrouGuestIsaV1,
    /// Current health classification for the placed replica.
    pub health_status: SoraServiceHealthStatusV1,
    /// Load factor in basis points (`0..=10_000`) for the placed replica.
    pub load_factor_bps: u16,
    /// Active materialized bundle hash.
    pub materialized_bundle_hash: Hash,
    /// Hosted-service reporting epoch acknowledged before this replica serves.
    pub reporting_epoch: u64,
    /// Total authoritative egress bytes accounted for the placed replica so far.
    pub accounted_egress_bytes: u64,
    /// Timestamp when this replica state was last refreshed.
    pub updated_at_ms: u64,
    /// Human-readable last runtime error, when present.
    #[norito(required)]
    pub last_error: Option<String>,
}

/// Installed lease status, including a policy suspension.
#[derive(
    Clone,
    Copy,
    Debug,
    PartialEq,
    Eq,
    Encode,
    Decode,
    IntoSchema,
    Default,
    DeriveJsonSerialize,
    DeriveJsonDeserialize,
)]
#[norito(tag = "status", content = "value")]
#[norito(deny_unknown_fields)]
#[derive(norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::soracloud::SoraServiceLeaseStatusV1")]
pub enum SoraServiceLeaseStatusV1 {
    /// Lease is active and the service may be routed/materialized.
    #[default]
    Active,
    /// Lease expired at or before the observed canonical block height.
    Expired,
    /// Prepaid runtime balance is exhausted.
    Exhausted,
    /// Lease was suspended by policy and must fail closed.
    Suspended,
}

/// Installed lease with its exact balances, prices and reporter history.
#[derive(
    Clone,
    Debug,
    PartialEq,
    Eq,
    Encode,
    Decode,
    IntoSchema,
    DeriveJsonSerialize,
    DeriveJsonDeserialize,
)]
#[norito(deny_unknown_fields)]
#[derive(norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::soracloud::SoraServiceLeaseStateV1")]
pub struct SoraServiceLeaseStateV1 {
    /// Schema version. Must equal [`crate::soracloud::SORA_SERVICE_LEASE_STATE_VERSION_V1`].
    pub schema_version: u16,
    /// Explicit clock domain for all lease start, expiry, and billing fields.
    pub economic_clock: SoraServiceLeaseClockV1,
    /// Current fail-closed status.
    pub status: SoraServiceLeaseStatusV1,
    /// Scheduler/quota class assigned to the service.
    pub quota_class: String,
    /// Replica count whose private lease disks are reserved and billed.
    pub replica_count: NonZeroU16,
    /// Anti-spam deployment deposit locked for the service.
    pub deployment_deposit: Quantity,
    /// Prepaid runtime balance available to the service.
    pub prepaid_runtime_balance: Quantity,
    /// Runtime charge applied per active block.
    pub runtime_price_per_block: Quantity,
    /// Storage charge applied per GiB and active block.
    pub storage_price_per_gib_block: Quantity,
    /// Egress charge applied per MiB when usage is reported.
    pub egress_price_per_mib: Quantity,
    /// Canonical block height when the lease became active.
    pub lease_started_height: u64,
    /// Canonical block height at which the lease must fail closed.
    pub lease_expires_height: u64,
    /// Monotonic reporting epoch, independent of the economic lease clock.
    pub reporting_epoch: u64,
    /// Exact bytes settled from all finalized prior reporting epochs.
    pub settled_egress_bytes: u128,
    /// Canonically sorted reporter checkpoints keyed by reporting epoch,
    /// revision, slot, placement incarnation, and validator. Every retained
    /// checkpoint belongs to the current reporting epoch.
    pub egress_reporter_checkpoints: Vec<SoraServiceLeaseEgressCheckpointV1>,
    /// Cached exact sum of settled bytes and all current-epoch checkpoints.
    pub accounted_egress_bytes: u128,
    /// Human-readable reason when the lease is not active.
    #[norito(required)]
    pub last_status_reason: Option<String>,
}

/// Installed deployment and its authoritative material and lease records.
#[derive(
    Clone,
    Debug,
    PartialEq,
    Eq,
    Encode,
    Decode,
    IntoSchema,
    DeriveJsonSerialize,
    DeriveJsonDeserialize,
)]
#[norito(deny_unknown_fields)]
#[derive(norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::soracloud::SoraServiceDeploymentStateV1")]
pub struct SoraServiceDeploymentStateV1 {
    /// Schema version. Must equal [`crate::soracloud::SORA_SERVICE_DEPLOYMENT_STATE_VERSION_V1`].
    pub schema_version: u16,
    /// Service whose lifecycle is being tracked.
    pub service_name: Name,
    /// Currently active service version.
    pub current_service_version: String,
    /// Hash of the active service manifest.
    pub current_service_manifest_hash: Hash,
    /// Hash of the active container manifest.
    pub current_container_manifest_hash: Hash,
    /// Count of admitted distinct revisions for the service.
    pub revision_count: u32,
    /// Current simulated process generation for the active revision.
    pub process_generation: u64,
    /// Audit sequence that started the current process generation.
    pub process_started_sequence: u64,
    /// Monotonic generation of service config updates.
    pub config_generation: u64,
    /// Monotonic generation of service secret updates.
    pub secret_generation: u64,
    /// Authoritative config entries scoped to the active service deployment.
    pub service_configs: BTreeMap<String, SoraServiceConfigEntryV1>,
    /// Authoritative encrypted secret entries scoped to the active service deployment.
    pub service_secrets: BTreeMap<String, SoraServiceSecretEntryV1>,
    /// Versioned governance-authenticated FHE policy material scoped to this service.
    pub fhe_policy_records: BTreeMap<Name, SoracloudFhePolicyRecordV1>,
    /// Active rollout, when the candidate is still under evaluation.
    #[norito(required)]
    pub active_rollout: Option<SoraServiceRolloutStateV1>,
    /// Most recent rollout observation for the service.
    #[norito(required)]
    pub last_rollout: Option<SoraServiceRolloutStateV1>,
    /// Authoritative hosted-service lease and prepaid economics, when this
    /// deployment targets the HTTP service plane.
    #[norito(required)]
    pub service_lease: Option<SoraServiceLeaseStateV1>,
    /// Authoritative lease-backed storage bindings attached to the deployment.
    pub lease_volume_states: Vec<SoraServiceLeaseVolumeStateV1>,
}

impl SoraServiceDeploymentStateV1 {
    /// Move the deployment at its original key, preserving every service obligation.
    ///
    /// This projection has no chain identity and therefore requires production
    /// support. State restore still checks history and active bundle bindings.
    ///
    /// # Errors
    /// Rejects a different key, an unrepresentable lease or invalid successor state.
    pub fn migrate(
        self,
        key: &Name,
    ) -> Result<current::SoraServiceDeploymentStateV1, MigrationError> {
        if key != &self.service_name {
            return Err(MigrationError::WrongKey);
        }
        let deployment = current::SoraServiceDeploymentStateV1 {
            schema_version: self.schema_version,
            service_name: self.service_name,
            current_service_version: self.current_service_version,
            current_service_manifest_hash: self.current_service_manifest_hash,
            current_container_manifest_hash: self.current_container_manifest_hash,
            revision_count: self.revision_count,
            process_generation: self.process_generation,
            process_started_sequence: self.process_started_sequence,
            config_generation: self.config_generation,
            secret_generation: self.secret_generation,
            service_configs: self.service_configs,
            service_secrets: self.service_secrets,
            fhe_policy_records: self.fhe_policy_records,
            active_rollout: self.active_rollout,
            last_rollout: self.last_rollout,
            service_lease: self
                .service_lease
                .map(SoraServiceLeaseStateV1::migrate)
                .transpose()?,
            lease_volume_states: self.lease_volume_states,
        };
        deployment.require_production_support()?;
        deployment.validate()?;
        // Check the successor's per-slot quota as well as the stored aggregate.
        if let Some(lease) = &deployment.service_lease {
            let storage = deployment
                .accounted_storage_bytes()
                .map_err(|_| MigrationError::StorageOverflow)?;
            lease.validate_egress_allocation(storage)?;
        }
        Ok(deployment)
    }
}

impl SoraServiceLeaseStateV1 {
    // The enclosing deployment validates the lease, including the aggregate
    // against its retained checkpoints. Never recompute or reset that total.
    fn migrate(self) -> Result<current::SoraServiceLeaseStateV1, MigrationError> {
        let status = match self.status {
            SoraServiceLeaseStatusV1::Active => current::SoraServiceLeaseStatusV1::Active,
            SoraServiceLeaseStatusV1::Expired => current::SoraServiceLeaseStatusV1::Expired,
            SoraServiceLeaseStatusV1::Exhausted => current::SoraServiceLeaseStatusV1::Exhausted,
            SoraServiceLeaseStatusV1::Suspended => return Err(MigrationError::SuspendedLease),
        };
        Ok(current::SoraServiceLeaseStateV1 {
            schema_version: self.schema_version,
            economic_clock: self.economic_clock,
            status,
            quota_class: self.quota_class,
            replica_count: self.replica_count,
            deployment_deposit: self.deployment_deposit,
            prepaid_runtime_balance: self.prepaid_runtime_balance,
            runtime_price_per_block: self.runtime_price_per_block,
            storage_price_per_gib_block: self.storage_price_per_gib_block,
            egress_price_per_mib: self.egress_price_per_mib,
            lease_started_height: self.lease_started_height,
            lease_expires_height: self.lease_expires_height,
            reporting_epoch: self.reporting_epoch,
            settled_egress_bytes: self.settled_egress_bytes,
            egress_reporter_checkpoints: self.egress_reporter_checkpoints,
            accounted_egress_bytes: self.accounted_egress_bytes,
            last_status_reason: self.last_status_reason,
        })
    }
}

impl SoraInrouReplicaRuntimeStateV1 {
    /// Check the key even when a deletion or migration cursor has no value.
    /// Callers fund the service name's canonical validation scratch.
    ///
    /// # Errors
    /// Rejects an invalid service name, version token or slot spelling. Slots
    /// are positive `u16` values stored as exact decimal strings.
    pub fn validate_storage_key(key: &(String, String, String)) -> Result<(), MigrationError> {
        Name::validate_canonical(&key.0).map_err(|_| MigrationError::WrongKey)?;
        Self::checked_slot(key)?;
        Ok(())
    }

    fn checked_slot(key: &(String, String, String)) -> Result<u16, MigrationError> {
        current::validate_exact_token(
            "sora inrou replica runtime state",
            "service_version",
            &key.1,
        )
        .map_err(|_| MigrationError::WrongKey)?;
        let slot = key
            .2
            .parse::<NonZeroU16>()
            .map_err(|_| MigrationError::WrongKey)?;
        if slot.to_string() != key.2 {
            return Err(MigrationError::WrongKey);
        }
        Ok(slot.get())
    }

    /// Check an installed replica key before the governed transition.
    ///
    /// # Errors
    /// A mismatched key is invalid. Every retained observation must be drained
    /// under the installed definition. Neither the placement incarnation nor the
    /// reporting epoch identifies the process and config observed by the validator.
    pub fn migrate(
        self,
        key: &(String, String, String),
    ) -> Result<current::SoraInrouReplicaRuntimeStateV1, MigrationError> {
        // The decoded Name has already paid for canonical validation.
        if key.0 != self.service_name.as_ref()
            || key.1 != self.service_version
            || Self::checked_slot(key)? != self.replica_slot
        {
            return Err(MigrationError::WrongKey);
        }
        Err(MigrationError::LiveReplica)
    }
}

#[cfg(test)]
mod tests;
