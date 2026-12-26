//! Closed, typed row transformations. The storage owner supplies complete
//! canonical frames, including for the owned projection of a data trigger.
//! Old and new network keys have identical bytes on the source domain.

use std::cmp::Ordering;

use iroha_data_model::{
    account::AccountId,
    bridge::SccpNetworkV1,
    events::data::prelude::DataEventFilter,
    isi::{installed_sccp as old, installed_soracloud},
    sccp,
    smart_contract::{ContractArtifactId, manifest::ContractManifest},
    trigger::TriggerId,
};
use iroha_model_base::name::Name;
use norito::{NoritoDeserialize, NoritoSerialize};

use super::{
    MigrationError, evidence,
    preflight::{Attempt, manifest_bound, verify_pair},
};
use crate::{
    private_settlement::global_state::PrivateSettlementStagedLockKeyV1,
    smartcontracts::isi::triggers::set::LoadedActionDto,
    state::{self, GovernanceProposalStatus},
};

#[derive(NoritoSerialize, NoritoDeserialize, norito::NoritoSchema)]
#[cfg_attr(test, derive(iroha_schema::IntoSchema))]
#[norito_schema(name = "iroha_core::state::GovernanceProposalRecord")]
struct GovernanceProposalRecord {
    proposer: AccountId,
    kind: old::ProposalKind,
    created_height: u64,
    status: GovernanceProposalStatus,
}

fn source<T: NoritoSerialize + for<'de> NoritoDeserialize<'de>>(
    bytes: &[u8],
) -> Result<T, MigrationError> {
    norito::decode_canonical(bytes).map_err(|_| MigrationError::InvalidSource)
}

fn target<T: NoritoSerialize + for<'de> NoritoDeserialize<'de>>(
    bytes: &[u8],
) -> Result<T, MigrationError> {
    norito::decode_canonical(bytes).map_err(|_| MigrationError::InvalidTarget)
}

fn unchanged<K, V, NewK, NewV>(_: &str, key: &[u8], value: &[u8]) -> Result<Vec<u8>, MigrationError>
where
    K: NoritoSerialize + for<'de> NoritoDeserialize<'de>,
    V: NoritoSerialize + for<'de> NoritoDeserialize<'de>,
    NewK: NoritoSerialize + for<'de> NoritoDeserialize<'de>,
    NewV: NoritoSerialize + for<'de> NoritoDeserialize<'de>,
{
    source::<K>(key)?;
    source::<V>(value)?;
    target::<NewK>(key)?;
    target::<NewV>(value)?;
    Ok(value.to_vec())
}

fn route(_: &str, key: &[u8], value: &[u8]) -> Result<Vec<u8>, MigrationError> {
    if source::<old::SccpNetworkV1>(key)? != source::<old::SccpRouteV1>(value)?.network {
        return Err(MigrationError::InvalidSource);
    }
    if target::<SccpNetworkV1>(key)? != target::<sccp::registry::SccpRouteV1>(value)?.network {
        return Err(MigrationError::InvalidTarget);
    }
    Ok(value.to_vec())
}

fn light_client(_: &str, key: &[u8], value: &[u8]) -> Result<Vec<u8>, MigrationError> {
    if source::<old::SccpNetworkV1>(key)? != source::<old::SccpLightClientV1>(value)?.params.network
    {
        return Err(MigrationError::InvalidSource);
    }
    if target::<SccpNetworkV1>(key)?
        != target::<sccp::light_client::SccpLightClientV1>(value)?
            .params
            .network
    {
        return Err(MigrationError::InvalidTarget);
    }
    Ok(value.to_vec())
}

fn compare<K: Ord + NoritoSerialize + for<'de> NoritoDeserialize<'de>>(
    key: &[u8],
    other: &[u8],
) -> Result<Ordering, MigrationError> {
    Ok(source::<K>(key)?.cmp(&source::<K>(other)?))
}

// The storage owner orders the string tuple lexically, including the slot.
// Deletions and cursors have no replica value to validate the key against.
fn compare_replica_keys(key: &[u8], other: &[u8]) -> Result<Ordering, MigrationError> {
    let read = |bytes: &[u8]| {
        let tuple = source::<(String, String, String)>(bytes)?;
        norito::core::reserve_decode_allocation(Name::canonical_validation_scratch_bytes(&tuple.0))
            .map_err(|_| MigrationError::InvalidSource)?;
        installed_soracloud::SoraInrouReplicaRuntimeStateV1::validate_storage_key(&tuple)
            .map_err(|_| MigrationError::InvalidSource)?;
        Ok::<_, MigrationError>(tuple)
    };
    let left = read(key)?;
    if key == other {
        return Ok(Ordering::Equal);
    }
    Ok(left.cmp(&read(other)?))
}

type Transform = fn(&str, &[u8], &[u8]) -> Result<Vec<u8>, MigrationError>;
type Preflight = fn(&str, &[u8], &[u8]) -> Result<(), Attempt>;
type Compare = fn(&[u8], &[u8]) -> Result<Ordering, MigrationError>;
#[cfg(test)]
type SchemaPair = fn() -> (iroha_schema::MetaMap, iroha_schema::MetaMap);

pub(super) struct Table {
    pub(super) source: &'static str,
    pub(super) destination: &'static str,
    pub(super) key_changed: bool,
    pub(super) value_changed: bool,
    pub(super) target_key: fn() -> std::borrow::Cow<'static, str>,
    pub(super) target_value: fn() -> std::borrow::Cow<'static, str>,
    pub(super) transform: Transform,
    pub(super) preflight: Option<Preflight>,
    pub(super) compare: Compare,
    #[cfg(test)]
    pub(super) key: SchemaPair,
    #[cfg(test)]
    pub(super) value: SchemaPair,
}

#[cfg(test)]
fn pair<S: iroha_schema::IntoSchema, T: iroha_schema::IntoSchema>()
-> (iroha_schema::MetaMap, iroha_schema::MetaMap) {
    (S::schema(), T::schema())
}

macro_rules! table {
    ($name:literal, $key:literal, $value:literal, $k:ty => $new_k:ty, $v:ty => $new_v:ty, retained) => {
        table!($name, $key, $value, $k => $new_k, $v => $new_v, retained, |_, _| true)
    };
    ($name:literal, $key:literal, $value:literal, $k:ty => $new_k:ty, $v:ty => $new_v:ty, retained, $bound:expr) => {
        table!($name, $key, $value, $k => $new_k, $v => $new_v,
            |_, key, value| {
                verify_pair::<$k,$v,$new_k,$new_v,MigrationError>(key, value, $bound)?;
                Ok(value.to_vec())
            },
            Some(|_, key, value| verify_pair::<$k,$v,$new_k,$new_v,Attempt>(key, value, $bound)))
    };
    ($name:literal, $key:literal, $value:literal, $k:ty => $new_k:ty, $v:ty => $new_v:ty) => {
        table!($name, $key, $value, $k => $new_k, $v => $new_v, unchanged::<$k,$v,$new_k,$new_v>)
    };
    ($name:literal, $key:literal, $value:literal, $k:ty => $new_k:ty, $v:ty => $new_v:ty, $transform:expr) => {
        table!($name, $key, $value, $k => $new_k, $v => $new_v, $transform, None)
    };
    ($name:literal, $key:literal, $value:literal, $k:ty => $new_k:ty, $v:ty => $new_v:ty, $transform:expr, $preflight:expr) => {
        Table {
            source: $name,
            destination: concat!($name, "_governed_v1"),
            key_changed:$key, value_changed:$value,
            target_key:norito::schema::identity::nominal_name::<$new_k>,
            target_value:norito::schema::identity::nominal_name::<$new_v>,
            transform: $transform,
            preflight: $preflight,
            compare: compare::<$k>,
            #[cfg(test)]
            key: pair::<$k, $new_k>,
            #[cfg(test)]
            value: pair::<$v, $new_v>,
        }
    };
    ($name:literal, $k:ty, $v:ty) => {
        Table {
            source: $name,
            destination: concat!($name, "_governed_v1"),
            key_changed:false, value_changed:true,
            target_key:norito::schema::identity::nominal_name::<$k>,
            target_value:norito::schema::identity::nominal_name::<$v>,
            transform: evidence::migrate,
            preflight: Some(evidence::check),
            compare: compare::<$k>,
            #[cfg(test)]
            key: pair::<$k,$k>,
            #[cfg(test)]
            value: || evidence::schemas($name).expect("evidence value codec"),
        }
    };
}

pub(super) static TABLES: &[Table] = &[
    table!("triggers.data", false, true, TriggerId => TriggerId, LoadedActionDto<old::DataEventFilter> => LoadedActionDto<DataEventFilter>, retained),
    table!("world.contract_manifests", false, true, ContractArtifactId => ContractArtifactId, old::ContractManifest => ContractManifest, retained, manifest_bound),
    table!("world.governance_proposals", false, true, [u8;32] => [u8;32], GovernanceProposalRecord => state::GovernanceProposalRecord, retained),
    table!(
        "world.private_settlement_receipts",
        iroha_crypto::Hash,
        iroha_data_model::isi::installed_settlement::PrivateSettlementReceiptRecordV1
    ),
    table!(
        "world.private_settlement_staged_locks",
        PrivateSettlementStagedLockKeyV1,
        crate::private_settlement::global_state::PrivateSettlementStagedLockRecordV1
    ),
    table!("world.sccp_block_leaves", false, true, (u64, u32) => (u64, u32), old::SccpLeafRefV1 => sccp::control::SccpLeafRefV1),
    table!("world.sccp_control_messages", true, false, (old::SccpNetworkV1, u32, u64) => (SccpNetworkV1, u32, u64), sccp::control::SccpControlRecordV1 => sccp::control::SccpControlRecordV1),
    table!("world.sccp_destination_words", false, true, [u8; 32] => [u8; 32], (old::SccpNetworkV1, u32) => (SccpNetworkV1, u32)),
    table!("world.sccp_fast_pause_rounds", true, false, (old::SccpNetworkV1, sccp::fast_pause::SccpPanelRoleV1) => (SccpNetworkV1, sccp::fast_pause::SccpPanelRoleV1), sccp::fast_pause::SccpFastPauseRoundV1 => sccp::fast_pause::SccpFastPauseRoundV1),
    table!("world.sccp_fast_pause_suspended_until_ms", true, false, old::SccpNetworkV1 => SccpNetworkV1, u64 => u64),
    table!("world.sccp_fast_pauses", true, false, old::SccpNetworkV1 => SccpNetworkV1, sccp::fast_pause::SccpFastPauseV1 => sccp::fast_pause::SccpFastPauseV1),
    table!("world.sccp_governance_revisions", true, false, old::SccpGovernanceSubjectV1 => sccp::governance::SccpGovernanceSubjectV1, u64 => u64),
    table!("world.sccp_inbound_messages", false, true, [u8; 32] => [u8; 32], old::SccpInboundRecordV1 => sccp::inbound::SccpInboundRecordV1),
    table!("world.sccp_light_client_checkpoints", true, false, (old::SccpNetworkV1, u64) => (SccpNetworkV1, u64), sccp::light_client::SccpLcCheckpointV1 => sccp::light_client::SccpLcCheckpointV1),
    table!("world.sccp_light_client_profiles", true, false, (old::SccpNetworkV1, u32) => (SccpNetworkV1, u32), sccp::light_client::SccpLcProfileActivationV1 => sccp::light_client::SccpLcProfileActivationV1),
    table!("world.sccp_light_client_sets", true, false, (old::SccpNetworkV1, u64) => (SccpNetworkV1, u64), sccp::light_client::SccpLcConsensusSetV1 => sccp::light_client::SccpLcConsensusSetV1),
    table!("world.sccp_light_client_stride_index", true, false, (old::SccpNetworkV1, u64) => (SccpNetworkV1, u64), u64 => u64),
    table!("world.sccp_light_clients", true, true, old::SccpNetworkV1 => SccpNetworkV1, old::SccpLightClientV1 => sccp::light_client::SccpLightClientV1, light_client),
    table!("world.sccp_outbound_by_nonce", true, false, (old::SccpNetworkV1, u32, u64) => (SccpNetworkV1, u32, u64), [u8; 32] => [u8; 32]),
    table!("world.sccp_outbound_messages", false, true, [u8; 32] => [u8; 32], old::SccpOutboundMessageRecordV1 => sccp::outbound::SccpOutboundMessageRecordV1),
    table!("world.sccp_pending_counts", true, false, (old::SccpNetworkV1, u32) => (SccpNetworkV1, u32), (u64, u64) => (u64, u64)),
    table!("world.sccp_pending_refund_amount", true, false, (old::SccpNetworkV1, u32) => (SccpNetworkV1, u32), u128 => u128),
    table!("world.sccp_reconciliation_proven", true, false, (old::SccpNetworkV1, u32, [u8; 32]) => (SccpNetworkV1, u32, [u8; 32]), u128 => u128),
    table!("world.sccp_reconciliations", true, false, (old::SccpNetworkV1, u32) => (SccpNetworkV1, u32), sccp::reconciliation::SccpReconciliationStateV1 => sccp::reconciliation::SccpReconciliationStateV1),
    table!("world.sccp_routes", true, true, old::SccpNetworkV1 => SccpNetworkV1, old::SccpRouteV1 => sccp::registry::SccpRouteV1, route),
    Table {
        compare: compare_replica_keys,
        ..table!(
            "world.soracloud_inrou_replica_runtime",
            (String, String, String),
            iroha_data_model::soracloud::SoraInrouReplicaRuntimeStateV1
        )
    },
    table!(
        "world.soracloud_service_deployments",
        Name,
        iroha_data_model::soracloud::SoraServiceDeploymentStateV1
    ),
];
