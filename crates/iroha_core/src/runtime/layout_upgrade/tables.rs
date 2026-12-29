//! Closed, typed row transformations. The storage owner supplies complete
//! bare compact V1 leaves, including for the owned projection of a data trigger.
//! Old and new network keys have identical bytes on the source domain.

use std::cmp::Ordering;

use iroha_data_model::{
    NetworkId,
    account::AccountId,
    bridge::SccpNetworkV1,
    events::data::prelude::DataEventFilter,
    isi::{installed_sccp as old, installed_soracloud, installed_sponsor},
    nexus::{FeeSponsorProgramRevision, FeeSponsorProgramRevisionKey},
    sccp,
    smart_contract::{ContractArtifactId, manifest::ContractManifest},
    trigger::TriggerId,
};
use iroha_model_base::name::Name;
use norito::{NoritoDeserialize, NoritoSerialize};

use super::{
    MigrationError, classify, copy_leaf, evidence,
    preflight::{Attempt, RowError, manifest_bound, verify_pair},
    source,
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

// Check the original five-network domain before interpreting the destination.
// Restore also requires the typed proposal fingerprint, operator and height.
// The status and attempt lineage need the entire authenticated snapshot cut.
fn verify_proposal<E: RowError>(network: &NetworkId, key: &[u8], value: &[u8]) -> Result<(), E> {
    use MigrationError::{InvalidSource, InvalidTarget};

    let id = E::read::<[u8; 32]>(key, InvalidSource)?;
    if let old::ProposalKind::SccpRouteGovernance(route) =
        E::read::<GovernanceProposalRecord>(value, InvalidSource)?.kind
        && route.proposal.network_id != *network
    {
        return Err(InvalidSource.into());
    }
    let row = E::read::<state::GovernanceProposalRecord>(value, InvalidTarget)?;
    if row.first_release_exact_json_u64_invariant_error().is_some()
        || row
            .kind
            .proposal_operator_v1()
            .is_some_and(|operator| operator != &row.proposer)
        || row
            .kind
            .checked_fingerprint_v1()
            .map_err(|cause| E::from_decode(cause, InvalidSource))?
            != id
    {
        return Err(InvalidSource.into());
    }
    Ok(())
}

fn project_sccp(
    network: &NetworkId,
    namespace: &str,
    key: &[u8],
    value: &[u8],
) -> Result<Vec<u8>, MigrationError> {
    use old::storage::{MigrationError as Refusal, TABLES};
    let projection = TABLES
        .iter()
        .find(|table| table.namespace() == namespace)
        .ok_or(MigrationError::UnknownTable)?;
    let (_, verified) = projection
        .project(network, key, value)
        .map_err(|reason| match reason {
            Refusal::Source(e) => classify(e, MigrationError::InvalidSource),
            Refusal::Target(e) => classify(e, MigrationError::InvalidTarget),
            Refusal::RouteMismatch | Refusal::LightClientMismatch => MigrationError::InvalidSource,
        })?;
    copy_leaf(verified)
}

fn compare<K: Ord + norito::codec::Decode>(
    key: &[u8],
    other: &[u8],
) -> Result<Ordering, MigrationError> {
    Ok(source::<K>(key)?.cmp(&source::<K>(other)?))
}

// Cursors and deletions have no value against which to check the revision.
// Revision zero is reserved, including during the post-cutover drain.
fn compare_sponsor_keys(key: &[u8], other: &[u8]) -> Result<Ordering, MigrationError> {
    let read = |bytes: &[u8]| {
        let key = source::<FeeSponsorProgramRevisionKey>(bytes)?;
        if key.revision == 0 {
            return Err(MigrationError::InvalidSource);
        }
        Ok(key)
    };
    let left = read(key)?;
    if key == other {
        return Ok(Ordering::Equal);
    }
    Ok(left.cmp(&read(other)?))
}

// The storage owner orders the string tuple lexically, including the slot.
// Deletions and cursors have no replica value to validate the key against.
fn compare_replica_keys(key: &[u8], other: &[u8]) -> Result<Ordering, MigrationError> {
    let read = |bytes: &[u8]| {
        let tuple = source::<(String, String, String)>(bytes)?;
        norito::core::classify_decode_attempt(|| {
            norito::core::reserve_decode_allocation(Name::canonical_validation_scratch_bytes(
                &tuple.0,
            ))
        })
        .map_err(|cause| classify(cause, MigrationError::InvalidSource))?;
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

type Transform = fn(&NetworkId, &str, &[u8], &[u8]) -> Result<Vec<u8>, MigrationError>;
type Preflight = fn(&NetworkId, &str, &[u8], &[u8]) -> Result<(), Attempt>;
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
    // These projections retain the key type and the exact value bytes.
    (retained $name:literal, $k:ty, $v:ty => $new_v:ty, $bound:expr) => {
        table!($name, false, true, $k => $k, $v => $new_v,
            |_, _, key, value| {
                verify_pair::<$k, $v, $new_v, MigrationError>(key, value, $bound)?;
                copy_leaf(value)
            },
            Some(|_, _, key, value| verify_pair::<$k, $v, $new_v, Attempt>(key, value, $bound)))
    };
    (sccp $name:literal, $key:literal, $value:literal, $k:ty => $new_k:ty, $v:ty => $new_v:ty) => {
        table!($name, $key, $value, $k => $new_k, $v => $new_v, project_sccp, None)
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
            transform: |_, namespace, key, value| evidence::migrate(namespace, key, value),
            preflight: Some(|_, namespace, key, value| evidence::check(namespace, key, value)),
            compare: compare::<$k>,
            #[cfg(test)]
            key: pair::<$k,$k>,
            #[cfg(test)]
            value: || evidence::schemas($name).expect("evidence value codec"),
        }
    };
}

pub(super) static TABLES: &[Table] = &[
    table!(retained "triggers.data", TriggerId, LoadedActionDto<old::DataEventFilter> => LoadedActionDto<DataEventFilter>, |_, _| true),
    table!(retained "world.contract_manifests", ContractArtifactId, old::ContractManifest => ContractManifest, manifest_bound),
    // Preserve the exact bytes of the installed revision. New selector tags
    // belong only to the successor and cannot appear in a source leaf.
    Table {
        compare: compare_sponsor_keys,
        ..table!(retained "world.fee_sponsor_program_revisions", FeeSponsorProgramRevisionKey,
            installed_sponsor::FeeSponsorProgramRevision => FeeSponsorProgramRevision,
            |key, value| key.revision != 0 && key.revision == value.revision && key.program_id == value.program_id)
    },
    table!(
        "world.governance_proposals",
        false,
        true,
        [u8; 32] => [u8; 32],
        GovernanceProposalRecord => state::GovernanceProposalRecord,
        |network, _, key, value| {
            verify_proposal::<MigrationError>(network, key, value)?;
            copy_leaf(value)
        },
        Some(|network, _, key, value| verify_proposal::<Attempt>(network, key, value))
    ),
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
    table!(sccp "world.sccp_block_leaves", false, true, (u64, u32) => (u64, u32), old::SccpLeafRefV1 => sccp::control::SccpLeafRefV1),
    table!(sccp "world.sccp_control_messages", true, false, (old::SccpNetworkV1, u32, u64) => (SccpNetworkV1, u32, u64), sccp::control::SccpControlRecordV1 => sccp::control::SccpControlRecordV1),
    table!(sccp "world.sccp_destination_words", false, true, [u8; 32] => [u8; 32], (old::SccpNetworkV1, u32) => (SccpNetworkV1, u32)),
    table!(sccp "world.sccp_fast_pause_rounds", true, false, (old::SccpNetworkV1, sccp::fast_pause::SccpPanelRoleV1) => (SccpNetworkV1, sccp::fast_pause::SccpPanelRoleV1), sccp::fast_pause::SccpFastPauseRoundV1 => sccp::fast_pause::SccpFastPauseRoundV1),
    table!(sccp "world.sccp_fast_pause_suspended_until_ms", true, false, old::SccpNetworkV1 => SccpNetworkV1, u64 => u64),
    table!(sccp "world.sccp_fast_pauses", true, false, old::SccpNetworkV1 => SccpNetworkV1, sccp::fast_pause::SccpFastPauseV1 => sccp::fast_pause::SccpFastPauseV1),
    table!(sccp "world.sccp_governance_revisions", true, false, old::SccpGovernanceSubjectV1 => sccp::governance::SccpGovernanceSubjectV1, u64 => u64),
    table!(sccp "world.sccp_inbound_messages", false, true, [u8; 32] => [u8; 32], old::SccpInboundRecordV1 => sccp::inbound::SccpInboundRecordV1),
    table!(sccp "world.sccp_light_client_checkpoints", true, false, (old::SccpNetworkV1, u64) => (SccpNetworkV1, u64), sccp::light_client::SccpLcCheckpointV1 => sccp::light_client::SccpLcCheckpointV1),
    table!(sccp "world.sccp_light_client_profiles", true, false, (old::SccpNetworkV1, u32) => (SccpNetworkV1, u32), sccp::light_client::SccpLcProfileActivationV1 => sccp::light_client::SccpLcProfileActivationV1),
    table!(sccp "world.sccp_light_client_sets", true, false, (old::SccpNetworkV1, u64) => (SccpNetworkV1, u64), sccp::light_client::SccpLcConsensusSetV1 => sccp::light_client::SccpLcConsensusSetV1),
    table!(sccp "world.sccp_light_client_stride_index", true, false, (old::SccpNetworkV1, u64) => (SccpNetworkV1, u64), u64 => u64),
    table!(sccp "world.sccp_light_clients", true, true, old::SccpNetworkV1 => SccpNetworkV1, old::SccpLightClientV1 => sccp::light_client::SccpLightClientV1),
    table!(sccp "world.sccp_outbound_by_nonce", true, false, (old::SccpNetworkV1, u32, u64) => (SccpNetworkV1, u32, u64), [u8; 32] => [u8; 32]),
    table!(sccp "world.sccp_outbound_messages", false, true, [u8; 32] => [u8; 32], old::SccpOutboundMessageRecordV1 => sccp::outbound::SccpOutboundMessageRecordV1),
    table!(sccp "world.sccp_pending_counts", true, false, (old::SccpNetworkV1, u32) => (SccpNetworkV1, u32), (u64, u64) => (u64, u64)),
    table!(sccp "world.sccp_pending_refund_amount", true, false, (old::SccpNetworkV1, u32) => (SccpNetworkV1, u32), u128 => u128),
    table!(sccp "world.sccp_reconciliation_proven", true, false, (old::SccpNetworkV1, u32, [u8; 32]) => (SccpNetworkV1, u32, [u8; 32]), u128 => u128),
    table!(sccp "world.sccp_reconciliations", true, false, (old::SccpNetworkV1, u32) => (SccpNetworkV1, u32), sccp::reconciliation::SccpReconciliationStateV1 => sccp::reconciliation::SccpReconciliationStateV1),
    table!(sccp "world.sccp_routes", true, true, old::SccpNetworkV1 => SccpNetworkV1, old::SccpRouteV1 => sccp::registry::SccpRouteV1),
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
