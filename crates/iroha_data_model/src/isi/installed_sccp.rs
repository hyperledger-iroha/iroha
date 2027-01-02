//! Source codecs for retained SCCP rows and instructions.
//!
//! The five-variant network is closed even inside event filters, proposal
//! revisions and light-client bootstrap evidence, and so are the two deployment
//! families of its routes. Reading a source frame cannot introduce a network or
//! a deployment that only the successor knows. Unaffected fields share their
//! original codecs.

use crate::{
    NetworkId,
    account::AccountId,
    isi::sccp::SccpSettleInboundV1,
    sccp::{
        control::SccpTransferLeafRefV1,
        deployment::{SccpCommitteePinV1, SccpEvmDeploymentV1, SccpTonDeploymentV1},
        governance::{SccpDeploymentProgressV1, SccpSetParametersActionV1},
        inbound::{SccpInboundStatusV1, SccpSourceLocatorV1, SccpSourceProofBytesV1},
        light_client::{
            SccpLcAdvanceBytesV1, SccpLcCheckpointDataV1, SccpLcEvidenceBytesV1,
            SccpLcFreezeReasonV1, SccpLcHeadV1, SccpLcInitExpectationV1,
        },
        native::SccpQuarantineV1,
        outbound::SccpOutboundStatusV1,
        registry::SccpRouteActivationV1,
    },
};
use iroha_primitives::numeric::Numeric;
use iroha_schema::IntoSchema;
use norito::codec::{Decode, Encode};
use std::collections::BTreeMap;

macro_rules! instruction {
    ($ty:ty) => {
        impl crate::seal::Instruction for $ty {}
        impl PartialOrd for $ty {
            fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
                Some(self.encode().cmp(&other.encode()))
            }
        }
    };
}

mod governance;
mod registration;
pub mod storage;
pub use governance::*;
pub use registration::*;

/// Installed SccpNetworkV1 with the original five-network domain.
#[derive(
    Clone,
    Debug,
    PartialEq,
    Eq,
    Encode,
    Decode,
    IntoSchema,
    norito::NoritoSchema,
    Copy,
    PartialOrd,
    Ord,
)]
#[norito_schema(name = "iroha_data_model::bridge::sccp::SccpNetworkV1")]
pub enum SccpNetworkV1 {
    /// The SORA Taira endpoint.
    #[codec(index = 64)]
    #[norito(rename = "sora_taira")]
    SoraTaira,
    /// Ethereum mainnet.
    #[codec(index = 65)]
    #[norito(rename = "ethereum_mainnet")]
    EthereumMainnet,
    /// BNB Smart Chain mainnet.
    #[codec(index = 66)]
    #[norito(rename = "bsc_mainnet")]
    BscMainnet,
    /// TON mainnet (global id −239).
    #[codec(index = 68)]
    #[norito(rename = "ton_mainnet")]
    TonMainnet,
    /// TON testnet (global id −3).
    #[codec(index = 69)]
    #[norito(rename = "ton_testnet")]
    TonTestnet,
}

/// Installed SccpControlLeafRefV1 with the original five-network domain.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Encode, Decode, IntoSchema, norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::sccp::control::SccpControlLeafRefV1")]
pub struct SccpControlLeafRefV1 {
    /// External network the control targets.
    pub network: SccpNetworkV1,
    /// Route revision whose deployment receives the control.
    pub revision: u32,
    /// Control nonce, `≥ 1` and strictly increasing per `(network, revision)`.
    pub control_nonce: u64,
}

/// Installed SccpLeafRefV1 with the original five-network domain.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Encode, Decode, IntoSchema, norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::sccp::control::SccpLeafRefV1")]
pub enum SccpLeafRefV1 {
    /// Outbound transfer (§4.4).
    #[codec(index = 0)]
    #[norito(rename = "transfer")]
    Transfer(SccpTransferLeafRefV1),
    /// Destination control message (§4.14.6).
    #[codec(index = 1)]
    #[norito(rename = "control")]
    Control(SccpControlLeafRefV1),
}

/// Installed SccpLightClientParamsV1 with the original five-network domain.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Encode, Decode, IntoSchema, norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::sccp::light_client::SccpLightClientParamsV1")]
pub struct SccpLightClientParamsV1 {
    /// External source chain.
    pub network: SccpNetworkV1,
    /// Weak-subjectivity bound: a signing set superseded longer ago is stale. TON uses 0, the
    /// bound being derived from key-block data (`utime_until + stake_held_for − margin`).
    pub ws_bound_ms: u64,
    /// Retention of a superseded validator set, at least `ws_bound_ms`.
    pub set_retention_ms: u64,
    /// Permanent-checkpoint stride in source blocks; TON uses 0 and keeps none.
    pub checkpoint_stride: u64,
    /// Age after which a non-permanent checkpoint is pruned.
    pub checkpoint_prune_after_ms: u64,
    /// Bound on finality updates carried by one advance.
    pub max_updates_per_advance: u32,
    /// Bound on headers in one authenticated segment.
    pub max_segment_headers: u32,
    /// Bound on ancestry headers in one inbound or void proof.
    pub max_ancestry_headers: u32,
    /// Bound on headers in one `Backfill` segment.
    pub max_backfill_headers: u32,
    /// Bound on the canonical bytes of one advance.
    pub max_advance_bytes: u32,
    /// Bound on the canonical bytes of one inbound or void proof.
    pub max_proof_bytes: u32,
}

/// Installed SccpLcBootstrapV1 with the original five-network domain.
#[derive(Clone, Debug, PartialEq, Eq, Encode, Decode, IntoSchema, norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::sccp::light_client::SccpLcBootstrapV1")]
pub struct SccpLcBootstrapV1 {
    /// External source chain the bootstrap belongs to.
    pub network: SccpNetworkV1,
    /// Opaque headered-Norito bootstrap frame.
    pub bytes: Vec<u8>,
}

/// Installed SccpLightClientV1 with the original five-network domain.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Encode, Decode, IntoSchema, norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::sccp::light_client::SccpLightClientV1")]
pub struct SccpLightClientV1 {
    /// Stored parameters.
    pub params: SccpLightClientParamsV1,
    /// Current head.
    pub head: SccpLcHeadV1,
    /// Freeze reason; a frozen light client accepts no advance or proof.
    #[norito(required)]
    pub frozen: Option<SccpLcFreezeReasonV1>,
    /// Keccak-256 of the canonical light-client state bytes; the wallets' CAS handle.
    pub state_hash: [u8; 32],
}

/// Installed SccpInboundRecordV1 with the original five-network domain.
#[derive(Clone, Debug, PartialEq, Eq, Encode, Decode, IntoSchema, norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::sccp::inbound::SccpInboundRecordV1")]
pub struct SccpInboundRecordV1 {
    /// External source network.
    pub network: SccpNetworkV1,
    /// Route revision whose deployment emitted the burn.
    pub revision: u32,
    /// Canonical §3.2 payload.
    pub payload: Vec<u8>,
    /// Source-chain position of the burn event.
    pub source_locator: SccpSourceLocatorV1,
    /// Taira height at which the proof was accepted.
    pub proven_at_height: u64,
    /// Self-claim fee charged once at release, strictly below the amount. Only a fee-exempt
    /// self-claim of the recipient sets it (§4.12.4); it is 0 for relayed proofs and for
    /// recipients that paid the ordinary fee.
    pub fee_due: u128,
    /// Lifecycle status.
    pub status: SccpInboundStatusV1,
}

/// Installed SccpOutboundMessageRecordV1 with the original five-network domain.
#[derive(Clone, Debug, PartialEq, Eq, Encode, Decode, IntoSchema, norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::sccp::outbound::SccpOutboundMessageRecordV1")]
pub struct SccpOutboundMessageRecordV1 {
    /// External target network.
    pub network: SccpNetworkV1,
    /// Route revision the message was recorded on.
    pub revision: u32,
    /// Dense per-revision nonce, starting at 0.
    pub nonce: u64,
    /// Recording Taira height.
    pub height: u64,
    /// Leaf index within that block.
    pub commitment_index: u32,
    /// Destination-time mint deadline.
    pub deadline_ms: u64,
    /// Sender account (the route escrow for a bounce).
    pub sender: AccountId,
    /// Amount in Taira units (equal to token units).
    pub amount: u128,
    /// Canonical §3.2 payload.
    pub payload: Vec<u8>,
    /// §3.4 transfer leaf.
    pub leaf: [u8; 32],
    /// Lifecycle status.
    pub status: SccpOutboundStatusV1,
}

/// Installed SccpDeploymentV1 with the original two deployment families.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Encode, Decode, IntoSchema, norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::sccp::deployment::SccpDeploymentV1")]
pub enum SccpDeploymentV1 {
    /// Ethereum or BSC contract.
    #[codec(index = 0)]
    #[norito(rename = "evm")]
    Evm(SccpEvmDeploymentV1),
    /// TON Jetton master.
    #[codec(index = 2)]
    #[norito(rename = "ton")]
    Ton(SccpTonDeploymentV1),
}

/// Installed SccpRouteRevisionV1 with the original two deployment families.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Encode, Decode, IntoSchema, norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::sccp::registry::SccpRouteRevisionV1")]
pub struct SccpRouteRevisionV1 {
    /// Revision number, starting at 1.
    pub revision: u32,
    /// Bound destination deployment.
    pub deployment: SccpDeploymentV1,
    /// §3.4 destination word of the deployment.
    pub destination_word: [u8; 32],
    /// Independently authenticated initial native committee (§4.14.3 P1–P5).
    pub initial_committee: SccpCommitteePinV1,
    /// Activation state.
    pub activation: SccpRouteActivationV1,
    /// Set by a proven frozen void (§4.16).
    pub destination_frozen: bool,
    /// Pause state of the latest control message (§4.14.6).
    pub destination_paused: bool,
    /// Next control nonce; starts at 1.
    pub next_control_nonce: u64,
    /// Supply cap in Taira units (equal to token units); equals the contract cap.
    pub max_wrapped_supply: u128,
    /// XOR locked for this revision and not yet released or refunded.
    pub liability: u128,
    /// Next outbound nonce; dense from 0.
    pub next_outbound_nonce: u64,
    /// Taira height of the enacted `RegisterRoute`.
    pub registered_at_height: u64,
    /// Lowest generation whose forgery still holds this revision (§4.10).
    pub forgery_floor: u64,
    /// Permanent Parliament quarantine, retained even after reconciliation.
    #[norito(required)]
    pub quarantine: Option<SccpQuarantineV1>,
    /// Whether the revision ever left `Staged`; `RemoveStaged` requires `false`.
    pub ever_activated: bool,
}

/// Installed SccpRouteV1 with the original five-network domain.
#[derive(Clone, Debug, PartialEq, Eq, Encode, Decode, IntoSchema, norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::sccp::registry::SccpRouteV1")]
pub struct SccpRouteV1 {
    /// External network.
    pub network: SccpNetworkV1,
    /// Route id (`route_id_for`).
    pub route_id: String,
    /// Route escrow (`sccp_route_escrow_account_id_v1`, §4.15).
    pub escrow: AccountId,
    /// Value that can leave the escrow only through `ReleaseStranded` (§4.16).
    pub stranded: u128,
    /// Revisions by number.
    pub revisions: BTreeMap<u32, SccpRouteRevisionV1>,
}

/// Installed EndorseSccpFastPauseV1 with the original five-network domain.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Encode, Decode, IntoSchema, norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::isi::sccp::EndorseSccpFastPauseV1")]
pub struct EndorseSccpFastPauseV1 {
    /// Live chain network identity; a signature never crosses resets.
    pub network_id: crate::NetworkId,
    /// External route whose transfer activity is paused.
    pub network: SccpNetworkV1,
    /// Exact primary or backup panel identifier.
    pub panel_id: [u8; 32],
    /// Current `FastHold` subject revision, used as the endorsement nonce.
    pub head: u64,
    /// Nonzero public incident digest.
    pub incident_digest: [u8; 32],
}
instruction!(EndorseSccpFastPauseV1);

/// Installed RecordSccpMessage with the original five-network domain.
#[derive(Clone, Debug, PartialEq, Eq, Encode, Decode, IntoSchema, norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::isi::sccp::RecordSccpMessage")]
pub struct RecordSccpMessage {
    /// External target network.
    pub network: SccpNetworkV1,
    /// Revision the wallet verified; must be the route's `Bidirectional` revision.
    pub expected_revision: u32,
    /// XOR amount (§0); `taira_units(amount)` must be exact.
    pub amount: Numeric,
    /// Recipient bytes of the target's codec (§3.1).
    pub recipient: Vec<u8>,
}
instruction!(RecordSccpMessage);

/// Installed SubmitSccpInboundMessageV1 with the original five-network domain.
#[derive(Clone, Debug, PartialEq, Eq, Encode, Decode, IntoSchema, norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::isi::sccp::SubmitSccpInboundMessageV1")]
pub struct SubmitSccpInboundMessageV1 {
    /// External source network.
    pub network: SccpNetworkV1,
    /// Route revision whose deployment emitted the burn.
    pub revision: u32,
    /// Canonical §3.2 payload.
    pub payload: Vec<u8>,
    /// Per-chain source proof.
    pub proof: SccpSourceProofBytesV1,
}
instruction!(SubmitSccpInboundMessageV1);

/// Installed ProveSccpForgedMintV1 with the original five-network domain.
#[derive(Clone, Debug, PartialEq, Eq, Encode, Decode, IntoSchema, norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::isi::sccp::ProveSccpForgedMintV1")]
pub struct ProveSccpForgedMintV1 {
    /// External destination network.
    pub network: SccpNetworkV1,
    /// Quarantined route revision with an open reconciliation window.
    pub revision: u32,
    /// Authenticated finalization event and its message-id-bound payload preimage.
    pub proof: crate::sccp::reconciliation::SccpForgedMintProofV1,
}
instruction!(ProveSccpForgedMintV1);

/// Installed SccpSettleRefundV1 with the original five-network domain.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Encode, Decode, IntoSchema, norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::isi::sccp::SccpSettleRefundV1")]
pub struct SccpSettleRefundV1 {
    /// External network.
    pub network: SccpNetworkV1,
    /// Route revision.
    pub revision: u32,
    /// Voided outbound nonce.
    pub nonce: u64,
}

/// Installed SccpSettleTargetV1 with the original five-network domain.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Encode, Decode, IntoSchema, norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::isi::sccp::SccpSettleTargetV1")]
pub enum SccpSettleTargetV1 {
    /// A `Pending` inbound settlement.
    #[codec(index = 0)]
    #[norito(rename = "inbound")]
    Inbound(SccpSettleInboundV1),
    /// A pending outbound refund.
    #[codec(index = 1)]
    #[norito(rename = "refund")]
    Refund(SccpSettleRefundV1),
}

/// Installed SettleSccpV1 with the original five-network domain.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Encode, Decode, IntoSchema, norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::isi::sccp::SettleSccpV1")]
pub struct SettleSccpV1 {
    /// Record to settle.
    pub target: SccpSettleTargetV1,
}
instruction!(SettleSccpV1);

/// Installed SubmitSccpOutboundVoidV1 with the original five-network domain.
#[derive(Clone, Debug, PartialEq, Eq, Encode, Decode, IntoSchema, norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::isi::sccp::SubmitSccpOutboundVoidV1")]
pub struct SubmitSccpOutboundVoidV1 {
    /// External network of the destination.
    pub network: SccpNetworkV1,
    /// Route revision whose deployment emitted the void.
    pub revision: u32,
    /// Per-chain source proof of the void event.
    pub proof: SccpSourceProofBytesV1,
}
instruction!(SubmitSccpOutboundVoidV1);

/// Installed AdvanceSccpLightClientV1 with the original five-network domain.
#[derive(Clone, Debug, PartialEq, Eq, Encode, Decode, IntoSchema, norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::isi::sccp::AdvanceSccpLightClientV1")]
pub struct AdvanceSccpLightClientV1 {
    /// Source chain.
    pub network: SccpNetworkV1,
    /// Compare-and-swap guard on the light client's `state_hash`.
    #[norito(required)]
    pub expected_state_hash: Option<[u8; 32]>,
    /// Per-chain advance (including `Backfill`).
    pub advance: SccpLcAdvanceBytesV1,
}
instruction!(AdvanceSccpLightClientV1);

/// Installed ReportSccpLightClientEquivocationV1 with the original five-network domain.
#[derive(Clone, Debug, PartialEq, Eq, Encode, Decode, IntoSchema, norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::isi::sccp::ReportSccpLightClientEquivocationV1")]
pub struct ReportSccpLightClientEquivocationV1 {
    /// Source chain.
    pub network: SccpNetworkV1,
    /// First record.
    pub a: SccpLcEvidenceBytesV1,
    /// Conflicting record.
    pub b: SccpLcEvidenceBytesV1,
}
instruction!(ReportSccpLightClientEquivocationV1);

#[cfg(test)]
mod tests;
