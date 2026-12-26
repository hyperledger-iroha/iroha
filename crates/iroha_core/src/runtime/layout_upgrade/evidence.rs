//! Governed row transforms for installed private settlement and SoraCloud evidence.
//!
//! Each input is a canonical key or value frame from the selected source table.
//! A row carries no authority to recreate missing attestations or release a lock.

use iroha_crypto::Hash;
use iroha_data_model::{
    escrow::EscrowId,
    isi::{
        installed_settlement::{
            PrivateSettlementPrepareBarrierV1, PrivateSettlementReceiptRecordV1,
            PrivateSettlementReceiptV1,
        },
        installed_soracloud as cloud,
    },
};
use iroha_model_base::name::Name;
use norito::{
    NoritoDeserialize, NoritoSerialize,
    codec::{Decode, Encode},
    derive::{JsonDeserialize, JsonSerialize},
};

use super::MigrationError;
use crate::private_settlement::global_state::PrivateSettlementStagedLockKeyV1;

const RECEIPTS: &str = "world.private_settlement_receipts";
const LOCKS: &str = "world.private_settlement_staged_locks";
const DEPLOYMENTS: &str = "world.soracloud_service_deployments";
const REPLICAS: &str = "world.soracloud_inrou_replica_runtime";

/// Canonical value stored under a private-settlement staged-lock key.
#[derive(Clone, Debug, PartialEq, Eq, Decode, Encode, JsonDeserialize, JsonSerialize)]
#[norito(tag = "kind", content = "record", deny_unknown_fields)]
#[derive(norito::NoritoSchema)]
#[norito_schema(
    name = "iroha_core::private_settlement::global_state::PrivateSettlementStagedLockRecordV1"
)]
#[expect(
    clippy::large_enum_variant,
    reason = "The canonical staged-lock schema retains the complete barrier in its bundle variant"
)]
#[derive(iroha_schema::IntoSchema)]
enum PrivateSettlementStagedLockRecordV1 {
    /// Complete public all-Prepare barrier and its global registration height.
    Bundle {
        /// Exact barrier bytes authorized by the sponsor.
        barrier: PrivateSettlementPrepareBarrierV1,
        /// Height at which the control-lock carrier committed globally.
        registered_at_height: u64,
        /// Funding locks pinned at Register, in debit order. Empty unless the
        /// barrier's deltas carry an ordinary-account plan digest; then one per leg.
        pinned_locks: Vec<EscrowId>,
    },
    /// Compact owner reference for one resource row.
    Resource {
        /// Opaque owner bundle identity.
        bundle_id: Hash,
        /// Exact complete-bundle Prepare digest.
        prepared_bundle_digest: Hash,
        /// Canonical leg owning this resource. For an `AccountLock` row it is the
        /// lock's debit index instead: a leg ordinal would pair the lock's asset with
        /// the leg's pool and disclose the confidential pool-to-asset mapping.
        leg_ordinal: u8,
    },
}

// Norito's canonical decoder compares the complete re-encoded frame to its
// input, including the header, declared layout, nested fields and final byte.
fn source<T>(frame: &[u8]) -> Result<T, MigrationError>
where
    T: NoritoSerialize + for<'de> NoritoDeserialize<'de>,
{
    norito::decode_canonical(frame).map_err(|_| MigrationError::InvalidSource)
}

fn target<T>(value: &T) -> Result<Vec<u8>, MigrationError>
where
    T: NoritoSerialize + for<'de> NoritoDeserialize<'de> + PartialEq,
{
    let frame = norito::encode_canonical(value).map_err(|_| MigrationError::InvalidTarget)?;
    let restored =
        norito::decode_canonical::<T>(&frame).map_err(|_| MigrationError::InvalidTarget)?;
    if &restored != value {
        return Err(MigrationError::InvalidTarget);
    }
    Ok(frame)
}

fn cloud_error(error: cloud::MigrationError) -> MigrationError {
    match error {
        cloud::MigrationError::SuspendedLease | cloud::MigrationError::LiveReplica => {
            MigrationError::DrainRequired
        }
        cloud::MigrationError::InvalidDeployment(_) => MigrationError::InvalidTarget,
        _ => MigrationError::InvalidSource,
    }
}

fn staged_lock(
    key: PrivateSettlementStagedLockKeyV1,
    value: PrivateSettlementStagedLockRecordV1,
) -> Result<Vec<u8>, MigrationError> {
    use PrivateSettlementStagedLockKeyV1 as Key;
    use PrivateSettlementStagedLockRecordV1 as Value;

    // Even a standalone resource is a live exclusivity claim. Never project
    // it without its original barrier or infer that it was already released.
    match (key, value) {
        (
            Key::Bundle(id),
            Value::Bundle {
                barrier,
                registered_at_height,
                pinned_locks,
            },
        ) => {
            let bridged = barrier
                .deltas
                .iter()
                .any(|delta| delta.account_batch_digest.is_some());
            if id != barrier.manifest.bundle_id
                || registered_at_height == 0
                || registered_at_height < barrier.manifest.authority_context_height
                || registered_at_height >= barrier.manifest.expiry_height
                || pinned_locks.len() != if bridged { barrier.deltas.len() } else { 0 }
            {
                return Err(MigrationError::InvalidSource);
            }
        }
        (
            Key::Nullifier(_) | Key::Output(_) | Key::Recipient(_) | Key::AccountLock(_),
            Value::Resource {
                bundle_id,
                prepared_bundle_digest,
                leg_ordinal,
            },
        ) => {
            let reserved = Hash::prehashed([0; Hash::LENGTH]);
            if bundle_id == reserved || prepared_bundle_digest == reserved || leg_ordinal == u8::MAX
            {
                return Err(MigrationError::InvalidSource);
            }
        }
        _ => return Err(MigrationError::InvalidSource),
    }
    Err(MigrationError::DrainRequired)
}

/// Transform a single installed value while preserving the exact canonical key.
pub(super) fn migrate(
    namespace: &str,
    key: &[u8],
    value: &[u8],
) -> Result<Vec<u8>, MigrationError> {
    match namespace {
        RECEIPTS => {
            if value.len() > iroha_data_model::nexus::PRIVATE_SETTLEMENT_MAX_RECEIPT_BYTES_V1 {
                return Err(MigrationError::InvalidSource);
            }
            let id = source::<Hash>(key)?;
            let receipt = source::<PrivateSettlementReceiptV1>(value)?;
            let retained = receipt
                .migrate(&id)
                .map_err(|_| MigrationError::InvalidSource)?;
            match &retained {
                PrivateSettlementReceiptRecordV1::Installed(frame)
                    if frame.canonical_bytes() == value =>
                {
                    target(&retained)
                }
                _ => Err(MigrationError::InvalidTarget),
            }
        }
        LOCKS => staged_lock(source(key)?, source(value)?),
        DEPLOYMENTS => {
            let name = source::<Name>(key)?;
            let service = source::<cloud::SoraServiceDeploymentStateV1>(value)?;
            target(&service.migrate(&name).map_err(cloud_error)?)
        }
        REPLICAS => {
            let slot = source::<(String, String, String)>(key)?;
            let replica = source::<cloud::SoraInrouReplicaRuntimeStateV1>(value)?;
            target(&replica.migrate(&slot).map_err(cloud_error)?)
        }
        _ => Err(MigrationError::UnknownTable),
    }
}

/// Structural evidence for the selected installed and successor value codecs.
#[cfg(test)]
pub(super) fn schemas(namespace: &str) -> Option<(iroha_schema::MetaMap, iroha_schema::MetaMap)> {
    use crate::private_settlement::global_state as current;
    use iroha_data_model::soracloud;
    use iroha_schema::IntoSchema as _;

    Some(match namespace {
        RECEIPTS => (
            PrivateSettlementReceiptV1::schema(),
            PrivateSettlementReceiptRecordV1::schema(),
        ),
        LOCKS => (
            PrivateSettlementStagedLockRecordV1::schema(),
            current::PrivateSettlementStagedLockRecordV1::schema(),
        ),
        DEPLOYMENTS => (
            cloud::SoraServiceDeploymentStateV1::schema(),
            soracloud::SoraServiceDeploymentStateV1::schema(),
        ),
        REPLICAS => (
            cloud::SoraInrouReplicaRuntimeStateV1::schema(),
            soracloud::SoraInrouReplicaRuntimeStateV1::schema(),
        ),
        _ => return None,
    })
}

#[cfg(test)]
mod tests;
