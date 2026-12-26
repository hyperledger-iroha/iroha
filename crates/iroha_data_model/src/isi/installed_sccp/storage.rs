//! Byte-preserving row transforms for the SCCP network-domain expansion.
//!
//! A migration stage and its write barrier must use the same transform on
//! authenticated source rows. The source accepts only the five installed
//! profiles, including inside composite keys. Both layouts must canonically
//! encode the exact input bytes. A failure on either side aborts the transform.
//! This module neither authenticates the source State nor authorizes cutover.

use iroha_schema::{IntoSchema, MetaMap};
use norito::{
    codec,
    core::{DecodeAttemptError, WireLayout, classify_decode_attempt},
};

use super::{
    SccpGovernanceSubjectV1 as Subject, SccpInboundRecordV1 as Inbound, SccpLeafRefV1 as Leaf,
    SccpLightClientV1 as Client, SccpNetworkV1 as Network, SccpOutboundMessageRecordV1 as Outbound,
    SccpRouteV1 as Route,
};
use crate::{
    NetworkId,
    bridge::SccpNetworkV1 as Expanded,
    sccp::{
        control::{SccpControlRecordV1, SccpLeafRefV1},
        escrow::sccp_network_escrow_account_id_v1,
        fast_pause::{SccpFastPauseRoundV1, SccpFastPauseV1, SccpPanelRoleV1},
        governance::SccpGovernanceSubjectV1,
        inbound::SccpInboundRecordV1,
        light_client::{
            SccpLcCheckpointV1, SccpLcConsensusSetV1, SccpLcProfileActivationV1, SccpLightClientV1,
        },
        outbound::SccpOutboundMessageRecordV1,
        reconciliation::SccpReconciliationStateV1,
        registry::{SccpRouteV1, route_id_for},
    },
};

/// Refusal to stage an SCCP row under the expanded network domain.
#[derive(Debug, thiserror::Error)]
pub enum MigrationError {
    /// The source key or value failed its declared canonical codec.
    #[error("invalid installed SCCP row")]
    Source(#[source] DecodeAttemptError),
    /// The expanded codec cannot reproduce the exact source bytes.
    #[error("expanded SCCP codec cannot preserve the installed row")]
    Target(#[source] DecodeAttemptError),
    /// A stored route does not belong to this key and network.
    #[error("installed SCCP route key, route ID or escrow mismatch")]
    RouteMismatch,
    /// A light client must remain under its original source chain.
    #[error("installed SCCP light client key or parameters mismatch")]
    LightClientMismatch,
}

type RowCheck = fn(&NetworkId, &[u8], &[u8]) -> Result<(), MigrationError>;

/// One closed pairing of installed and expanded key and value codecs.
#[derive(Debug, Clone, Copy)]
pub struct Table {
    namespace: &'static str,
    source: fn() -> (MetaMap, MetaMap),
    target: fn() -> (MetaMap, MetaMap),
    check: RowCheck,
}

impl Table {
    /// Installed World namespace. The migration owner must bind it to the
    /// selected source definition and a distinct, governed destination.
    #[must_use]
    pub const fn namespace(&self) -> &'static str {
        self.namespace
    }

    /// Recursive key and value layouts of the selected source.
    #[must_use]
    pub fn installed_layouts(&self) -> (MetaMap, MetaMap) {
        (self.source)()
    }

    /// Recursive key and value layouts required of the destination.
    #[must_use]
    pub fn expanded_layouts(&self) -> (MetaMap, MetaMap) {
        (self.target)()
    }

    /// Validate one authenticated row and borrow its exact successor bytes.
    /// Supply the two bare compact V1 State leaves, without transport headers.
    ///
    /// The caller supplies the source root's network ID, as used to derive the
    /// route escrows. Source authentication and cross-table invariants remain
    /// with the owner of the migration. No route, nonce or credit is created.
    ///
    /// # Errors
    /// Refuses any noncanonical key or value, successor-only network, or
    /// inconsistent route or light-client identity.
    pub fn project<'a>(
        &self,
        network: &NetworkId,
        key: &'a [u8],
        value: &'a [u8],
    ) -> Result<(&'a [u8], &'a [u8]), MigrationError> {
        (self.check)(network, key, value)?;
        Ok((key, value))
    }
}

fn check_route(
    network: &NetworkId,
    key: Expanded,
    value: &SccpRouteV1,
) -> Result<(), MigrationError> {
    if value.network != key
        || route_id_for(key) != Some(value.route_id.as_str())
        || sccp_network_escrow_account_id_v1(network, key).as_ref() != Some(&value.escrow)
    {
        return Err(MigrationError::RouteMismatch);
    }
    Ok(())
}

fn check_client(
    _: &NetworkId,
    key: Expanded,
    value: &SccpLightClientV1,
) -> Result<(), MigrationError> {
    if value.params.network != key || value.params.validate().is_err() {
        return Err(MigrationError::LightClientMismatch);
    }
    Ok(())
}

// The selected storage definition fixes the bare layout. Compare the full
// encoding by streaming it over the original, without another row-sized buffer.
fn decode_leaf<T: codec::Decode>(bytes: &[u8]) -> Result<T, DecodeAttemptError> {
    classify_decode_attempt(|| {
        let value = codec::decode_bare_with_layout(bytes, WireLayout::Compact)?;
        codec::verify_exact_payload_with_layout(&value, bytes, WireLayout::Compact)?;
        Ok(value)
    })
}

// Decode unchanged fields just once. For changed fields the source value is
// dropped before reading the destination, keeping at most one decoded row live.
macro_rules! field {
    (layout $source:ty => $target:ty) => {
        <$target>::schema()
    };
    (layout $source:ty) => {
        <$source>::schema()
    };
    ($bytes:expr, $source:ty => $target:ty) => {{
        decode_leaf::<$source>($bytes).map_err(MigrationError::Source)?;
        decode_leaf::<$target>($bytes).map_err(MigrationError::Target)?
    }};
    ($bytes:expr, $source:ty) => {
        decode_leaf::<$source>($bytes).map_err(MigrationError::Source)?
    };
}

macro_rules! table {
    ($name:literal, $key:ty $(=> $new_key:ty)?, $value:ty $(=> $new_value:ty)? $(, $check:ident)? $(,)?) => {
        Table {
            namespace: concat!("world.sccp_", $name),
            source: || (<$key>::schema(), <$value>::schema()),
            target: || (
                field!(layout $key $(=> $new_key)?),
                field!(layout $value $(=> $new_value)?),
            ),
            check: |network, key, value| {
                let key = field!(key, $key $(=> $new_key)?);
                let value = field!(value, $value $(=> $new_value)?);
                $($check(network, key, &value)?;)?
                let _ = (network, &key, &value);
                Ok(())
            },
        }
    };
}

/// Every SCCP table whose key or value reaches the network enum. Tables
/// outside this list have no transform here. In particular this projection
/// cannot install a new route or a second client for the same TON chain.
pub static TABLES: &[Table] = &[
    table!("block_leaves", (u64, u32), Leaf => SccpLeafRefV1),
    table!("control_messages", (Network, u32, u64) => (Expanded, u32, u64), SccpControlRecordV1),
    table!("destination_words", [u8; 32], (Network, u32) => (Expanded, u32)),
    table!("fast_pause_rounds", (Network, SccpPanelRoleV1) => (Expanded, SccpPanelRoleV1), SccpFastPauseRoundV1),
    table!("fast_pause_suspended_until_ms", Network => Expanded, u64),
    table!("fast_pauses", Network => Expanded, SccpFastPauseV1),
    table!("governance_revisions", Subject => SccpGovernanceSubjectV1, u64),
    table!("inbound_messages", [u8; 32], Inbound => SccpInboundRecordV1),
    table!("light_client_checkpoints", (Network, u64) => (Expanded, u64), SccpLcCheckpointV1),
    table!("light_client_profiles", (Network, u32) => (Expanded, u32), SccpLcProfileActivationV1),
    table!("light_client_sets", (Network, u64) => (Expanded, u64), SccpLcConsensusSetV1),
    table!("light_client_stride_index", (Network, u64) => (Expanded, u64), u64),
    table!("light_clients", Network => Expanded, Client => SccpLightClientV1, check_client),
    table!("outbound_by_nonce", (Network, u32, u64) => (Expanded, u32, u64), [u8; 32]),
    table!("outbound_messages", [u8; 32], Outbound => SccpOutboundMessageRecordV1),
    table!("pending_counts", (Network, u32) => (Expanded, u32), (u64, u64)),
    table!("pending_refund_amount", (Network, u32) => (Expanded, u32), u128),
    table!("reconciliation_proven", (Network, u32, [u8; 32]) => (Expanded, u32, [u8; 32]), u128),
    table!("reconciliations", (Network, u32) => (Expanded, u32), SccpReconciliationStateV1),
    table!("routes", Network => Expanded, Route => SccpRouteV1, check_route),
];

#[cfg(test)]
mod tests;
