//! Installed proposal graph. The base revisions and every action share one network domain.
use super::*;
use crate::{
    governance::types::{
        ContractEmergencyHoldProposalV1, ContractLifecycleGovernanceProposalV1,
        DeployContractProposal, GlobalDataTriggerPermissionGovernanceProposalV1,
        RuntimeUpgradeProposal, SorafsProviderGovernanceProposal,
        ValidationFeePayoutLifecycleProposal, ValidationFeePolicyProposal,
    },
    musubi::MusubiParliamentActionV1,
};

/// Installed SccpGovernanceSubjectV1 with the original five-network domain.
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
#[norito_schema(name = "iroha_data_model::sccp::governance::SccpGovernanceSubjectV1")]
pub enum SccpGovernanceSubjectV1 {
    /// Route lifecycle of one external network: registry, revisions, activation, stranded value.
    #[codec(index = 0)]
    #[norito(rename = "route")]
    Route(SccpNetworkV1),
    /// Destination pause state (`destination_paused`, `next_control_nonce`) of one route.
    #[codec(index = 1)]
    #[norito(rename = "route_control")]
    RouteControl(SccpNetworkV1),
    /// Light client of one external network, including its active compiled profile version.
    #[codec(index = 2)]
    #[norito(rename = "light_client")]
    LightClient(SccpNetworkV1),
    /// SCCP consensus parameters.
    #[codec(index = 3)]
    #[norito(rename = "parameters")]
    Parameters,
    /// Permanent evidence holds, destination progress and quarantine of one network.
    #[codec(index = 5)]
    #[norito(rename = "forgery_hold")]
    ForgeryHold(SccpNetworkV1),
    /// Automatic emergency pause head; no Parliament action directly changes it.
    #[codec(index = 6)]
    #[norito(rename = "fast_hold")]
    FastHold(SccpNetworkV1),
    /// Parliament control over emergency pause suspension.
    #[codec(index = 7)]
    #[norito(rename = "fast_pause_control")]
    FastPauseControl(SccpNetworkV1),
}

/// Installed SccpAttestDeploymentProgressActionV1 with the original five-network domain.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Encode, Decode, IntoSchema, norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::sccp::governance::SccpAttestDeploymentProgressActionV1")]
pub struct SccpAttestDeploymentProgressActionV1 {
    /// External destination network.
    pub network: SccpNetworkV1,
    /// Registered revision whose floor is raised.
    pub revision: u32,
    /// Fact certified by the Parliament effect; not a destination proof by itself.
    pub at: SccpDeploymentProgressV1,
}

/// Installed SccpOpenReconciliationActionV1 with the original five-network domain.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Encode, Decode, IntoSchema, norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::sccp::governance::SccpOpenReconciliationActionV1")]
pub struct SccpOpenReconciliationActionV1 {
    /// External destination network.
    pub network: SccpNetworkV1,
    /// Permanently quarantined route revision.
    pub revision: u32,
    /// Nonzero proof-window duration, added with overflow checking at enactment.
    pub window_ms: u64,
}

/// Installed SccpSetFastPauseSuspendedActionV1 with the original five-network domain.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Encode, Decode, IntoSchema, norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::sccp::governance::SccpSetFastPauseSuspendedActionV1")]
pub struct SccpSetFastPauseSuspendedActionV1 {
    /// External destination network.
    pub network: SccpNetworkV1,
    /// Duration from enactment, at most three maximum pause periods; zero clears suspension.
    pub duration_ms: u64,
}

/// Installed SccpRegisterRouteActionV1 with the original five-network domain.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Encode, Decode, IntoSchema, norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::sccp::governance::SccpRegisterRouteActionV1")]
pub struct SccpRegisterRouteActionV1 {
    /// External network of the route.
    pub network: SccpNetworkV1,
    /// New revision; must be the route's latest revision plus one at enactment.
    pub revision: u32,
    /// Deployed destination contract.
    pub deployment: SccpDeploymentV1,
    /// Required native committee installed by the actual destination deployment.
    pub initial_committee: SccpCommitteePinV1,
    /// Supply cap in Taira units (equal to token units); equals the contract cap.
    pub max_wrapped_supply: u128,
}

/// Installed SccpRouteRevisionActionV1 with the original five-network domain.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Encode, Decode, IntoSchema, norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::sccp::governance::SccpRouteRevisionActionV1")]
pub struct SccpRouteRevisionActionV1 {
    /// External network of the route.
    pub network: SccpNetworkV1,
    /// Revision acted on.
    pub revision: u32,
}

/// Installed SccpSwitchRevisionActionV1 with the original five-network domain.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Encode, Decode, IntoSchema, norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::sccp::governance::SccpSwitchRevisionActionV1")]
pub struct SccpSwitchRevisionActionV1 {
    /// External network of the route.
    pub network: SccpNetworkV1,
    /// Current `Bidirectional` or `Paused` revision.
    pub from: u32,
    /// `Staged` successor.
    pub to: u32,
}

/// Installed SccpReleaseStrandedActionV1 with the original five-network domain.
#[derive(Clone, Debug, PartialEq, Eq, Encode, Decode, IntoSchema, norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::sccp::governance::SccpReleaseStrandedActionV1")]
pub struct SccpReleaseStrandedActionV1 {
    /// External network of the route.
    pub network: SccpNetworkV1,
    /// Positive amount in Taira units, at most the route's `stranded` at enactment.
    pub amount: u128,
    /// Recipient account, registered at enactment if absent.
    pub recipient: AccountId,
    /// Public memo, at most `SCCP_GOVERNANCE_MEMO_MAX_BYTES_V1` UTF-8 bytes.
    pub memo: String,
}

/// Installed SccpSetTairaPausedActionV1 with the original five-network domain.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Encode, Decode, IntoSchema, norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::sccp::governance::SccpSetTairaPausedActionV1")]
pub struct SccpSetTairaPausedActionV1 {
    /// External network of the route.
    pub network: SccpNetworkV1,
    /// `true` pauses a `Bidirectional` revision; `false` resumes a `Paused` one.
    pub paused: bool,
}

/// Installed SccpSetDestinationPausedActionV1 with the original five-network domain.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Encode, Decode, IntoSchema, norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::sccp::governance::SccpSetDestinationPausedActionV1")]
pub struct SccpSetDestinationPausedActionV1 {
    /// External network of the route.
    pub network: SccpNetworkV1,
    /// Revision whose deployment receives the control.
    pub revision: u32,
    /// Minting pause state commanded to the destination.
    pub paused: bool,
}

/// Installed SccpInitializeLightClientActionV1 with the original five-network domain.
#[derive(Clone, Debug, PartialEq, Eq, Encode, Decode, IntoSchema, norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::sccp::governance::SccpInitializeLightClientActionV1")]
pub struct SccpInitializeLightClientActionV1 {
    /// External source chain.
    pub network: SccpNetworkV1,
    /// Light-client state required at enactment.
    pub expected: SccpLcInitExpectationV1,
    /// Parameters to store.
    pub params: SccpLightClientParamsV1,
    /// Bootstrap whose signing set must be fresh at the enactment block time.
    pub bootstrap: SccpLcBootstrapV1,
}

/// Installed SccpInstallTrustedCheckpointActionV1 with the original five-network domain.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Encode, Decode, IntoSchema, norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::sccp::governance::SccpInstallTrustedCheckpointActionV1")]
pub struct SccpInstallTrustedCheckpointActionV1 {
    /// External source chain.
    pub network: SccpNetworkV1,
    /// Checkpoint written with `origin: Parliament`.
    pub checkpoint: SccpLcCheckpointDataV1,
}

/// Installed SccpFreezeLightClientActionV1 with the original five-network domain.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Encode, Decode, IntoSchema, norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::sccp::governance::SccpFreezeLightClientActionV1")]
pub struct SccpFreezeLightClientActionV1 {
    /// External source chain.
    pub network: SccpNetworkV1,
}

/// Installed SccpActivateLightClientProfileActionV1 with the original five-network domain.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Encode, Decode, IntoSchema, norito::NoritoSchema)]
#[norito_schema(
    name = "iroha_data_model::sccp::governance::SccpActivateLightClientProfileActionV1"
)]
pub struct SccpActivateLightClientProfileActionV1 {
    /// External source chain.
    pub network: SccpNetworkV1,
    /// Compiled profile version; at least 2 and above the network's newest recorded version.
    pub version: u32,
    /// Keccak-256 of the version's canonical profile bytes; the enacting release must compile
    /// the version with exactly this hash.
    pub profile_hash: [u8; 32],
}

/// Installed SccpGovernanceActionV1 with the original five-network domain.
#[derive(Clone, Debug, PartialEq, Eq, Encode, Decode, IntoSchema, norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::sccp::governance::SccpGovernanceActionV1")]
pub enum SccpGovernanceActionV1 {
    /// New `Staged` revision (subject `Route`).
    #[codec(index = 0)]
    #[norito(rename = "register_route")]
    RegisterRoute(SccpRegisterRouteActionV1),
    /// `Staged` → `Bidirectional` (subject `Route`).
    #[codec(index = 1)]
    #[norito(rename = "activate_revision")]
    ActivateRevision(SccpRouteRevisionActionV1),
    /// `from` → `InboundOnly`, `to`: `Staged` → `Bidirectional` (subject `Route`).
    #[codec(index = 2)]
    #[norito(rename = "switch_revision")]
    SwitchRevision(SccpSwitchRevisionActionV1),
    /// `Bidirectional` | `Paused` → `InboundOnly` (subject `Route`).
    #[codec(index = 3)]
    #[norito(rename = "deactivate_outbound")]
    DeactivateOutbound(SccpRouteRevisionActionV1),
    /// `InboundOnly` → `Retired` (subject `Route`).
    #[codec(index = 4)]
    #[norito(rename = "retire_revision")]
    RetireRevision(SccpRouteRevisionActionV1),
    /// Remove a never-activated `Staged` revision (subject `Route`).
    #[codec(index = 5)]
    #[norito(rename = "remove_staged")]
    RemoveStaged(SccpRouteRevisionActionV1),
    /// Release stranded route value (subject `Route`).
    #[codec(index = 6)]
    #[norito(rename = "release_stranded")]
    ReleaseStranded(SccpReleaseStrandedActionV1),
    /// Ensure `Bidirectional` ⇄ `Paused` on Taira (subject `Route`).
    #[codec(index = 7)]
    #[norito(rename = "set_taira_paused")]
    SetTairaPaused(SccpSetTairaPausedActionV1),
    /// Record a destination control message (subject `RouteControl`).
    #[codec(index = 8)]
    #[norito(rename = "set_destination_paused")]
    SetDestinationPaused(SccpSetDestinationPausedActionV1),
    /// Install or re-install a light client (subject `LightClient`).
    #[codec(index = 9)]
    #[norito(rename = "initialize_light_client")]
    InitializeLightClient(SccpInitializeLightClientActionV1),
    /// Install a Parliament checkpoint (subject `LightClient`).
    #[codec(index = 10)]
    #[norito(rename = "install_trusted_checkpoint")]
    InstallTrustedCheckpoint(SccpInstallTrustedCheckpointActionV1),
    /// Freeze a light client (subject `LightClient`).
    #[codec(index = 11)]
    #[norito(rename = "freeze_light_client")]
    FreezeLightClient(SccpFreezeLightClientActionV1),
    /// Replace the SCCP parameters (subject `Parameters`).
    #[codec(index = 12)]
    #[norito(rename = "set_parameters")]
    SetParameters(SccpSetParametersActionV1),
    /// Activate a compiled light-client profile version (subject `LightClient`).
    #[codec(index = 14)]
    #[norito(rename = "activate_light_client_profile")]
    ActivateLightClientProfile(SccpActivateLightClientProfileActionV1),
    /// Raise a revision's monotone forgery floor (subject `ForgeryHold`).
    #[codec(index = 15)]
    #[norito(rename = "attest_deployment_progress")]
    AttestSccpDeploymentProgress(SccpAttestDeploymentProgressActionV1),
    /// Permanently quarantine a captured revision (subject `ForgeryHold`).
    #[codec(index = 16)]
    #[norito(rename = "quarantine_revision")]
    QuarantineSccpRevision(SccpRouteRevisionActionV1),
    /// Open a quarantined revision's only reconciliation window (subject `ForgeryHold`).
    #[codec(index = 17)]
    #[norito(rename = "open_reconciliation")]
    OpenSccpReconciliation(SccpOpenReconciliationActionV1),
    /// Suspend or restore the emergency pause pipeline of one external network.
    #[codec(index = 18)]
    #[norito(rename = "set_fast_pause_suspended")]
    SetFastPauseSuspended(SccpSetFastPauseSuspendedActionV1),
}

/// Installed SccpGovernanceBaseRevisionV1 with the original five-network domain.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Encode, Decode, IntoSchema, norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::sccp::governance::SccpGovernanceBaseRevisionV1")]
pub struct SccpGovernanceBaseRevisionV1 {
    /// Subject of the proposal.
    pub subject: SccpGovernanceSubjectV1,
    /// `sccp_governance_revisions[subject]` as seen by the proposer (0 when absent).
    pub revision: u64,
}

/// Installed SccpGovernanceProposalV1 with the original five-network domain.
#[derive(Clone, Debug, PartialEq, Eq, Encode, Decode, IntoSchema, norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::sccp::governance::SccpGovernanceProposalV1")]
pub struct SccpGovernanceProposalV1 {
    /// Live Taira `NetworkId` the proposal is bound to.
    pub network_id: NetworkId,
    /// Exactly `S(P)` in ascending order, each with the `rev(s)` the proposer saw.
    pub base_revisions: Vec<SccpGovernanceBaseRevisionV1>,
    /// 1..=16 actions, applied atomically in this order.
    pub actions: Vec<SccpGovernanceActionV1>,
}

/// Installed ProposalKind with the original five-network domain.
#[derive(Clone, Debug, PartialEq, Eq, Encode, Decode, IntoSchema, norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::parliament_types::ProposalKind")]
pub enum ProposalKind {
    /// Deploy an IVM contract identified by its canonical public address and content hashes.
    #[codec(index = 0)]
    DeployContract(DeployContractProposal),
    /// Schedule a runtime upgrade manifest through governance.
    #[codec(index = 1)]
    RuntimeUpgrade(RuntimeUpgradeProposal),
    /// Apply one SCCP v1 governance proposal (`specs/sccp.md` §4.14.3).
    #[codec(index = 2)]
    SccpRouteGovernance(SccpRouteGovernanceProposal),
    /// Enact one validation-fee policy through SORA Parliament.
    #[codec(index = 3)]
    ValidationFeePolicy(ValidationFeePolicyProposal),
    /// Authorize one exact validation-fee treasury payout lifecycle.
    #[codec(index = 4)]
    ValidationFeePayoutLifecycle(ValidationFeePayoutLifecycleProposal),
    /// Enact one exact Musubi recovery, alias-retarget, takedown, or policy action.
    #[codec(index = 5)]
    MusubiRegistryGovernance(MusubiParliamentActionV1),
    /// Establish, replace, or remove one `SoraFS` provider owner through governance.
    #[codec(index = 6)]
    SorafsProviderGovernance(SorafsProviderGovernanceProposal),
    /// Apply one owner-consented contract lifecycle transition.
    #[codec(index = 7)]
    ContractLifecycleGovernance(ContractLifecycleGovernanceProposalV1),
    /// Impose one narrow, time-bounded emergency execution hold.
    #[codec(index = 8)]
    ContractEmergencyHold(ContractEmergencyHoldProposalV1),
    /// Grant or revoke one exact account's global data-trigger capability.
    #[codec(index = 9)]
    GlobalDataTriggerPermissionGovernance(GlobalDataTriggerPermissionGovernanceProposalV1),
}

/// Installed SccpRouteGovernanceProposal with the original five-network domain.
#[derive(Clone, Debug, PartialEq, Eq, Encode, Decode, IntoSchema, norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::parliament_types::SccpRouteGovernanceProposal")]
pub struct SccpRouteGovernanceProposal {
    /// Complete network-bound SCCP v1 proposal: base revisions and ordered actions.
    pub proposal: Box<SccpGovernanceProposalV1>,
}

/// Installed ProposeSccpRouteGovernance with the original five-network domain.
#[derive(Clone, Debug, PartialEq, Eq, Encode, Decode, IntoSchema, norito::NoritoSchema)]
#[norito_schema(name = "iroha_data_model::isi::governance::ProposeSccpRouteGovernance")]
pub struct ProposeSccpRouteGovernance {
    /// Complete network-bound SCCP v1 proposal: base revisions and 1..=16 ordered actions.
    pub proposal: SccpGovernanceProposalV1,
}
instruction!(ProposeSccpRouteGovernance);

/// Installed CreateParliamentGovernanceAttemptV1 with the original five-network domain.
#[derive(Clone, Debug, PartialEq, Eq, Encode, Decode, IntoSchema, norito::NoritoSchema)]
#[norito_schema(
    name = "iroha_data_model::isi::governance::parliament::CreateParliamentGovernanceAttemptV1"
)]
pub struct CreateParliamentGovernanceAttemptV1 {
    /// Exact typed proposal whose fingerprint is shared by every retry.
    pub proposal: ProposalKind,
    /// Zero-based end-to-end retry sequence for this proposal content.
    pub attempt_sequence: u32,
}
instruction!(CreateParliamentGovernanceAttemptV1);
