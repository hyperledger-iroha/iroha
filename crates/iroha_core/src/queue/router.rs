//! Lane and dataspace routing utilities for the transaction queue.
//!
//! These helpers translate pending transactions into the lane/dataspace
//! identifiers that the Nexus scheduler expects, based on the runtime
//! configuration. The router abstraction keeps the queue decoupled from the
//! exact routing policy while allowing metrics to reflect the real
//! assignments instead of collapsing metrics to the primary lane.

use std::{collections::BTreeSet, str::FromStr, sync::Arc};

use iroha_config::parameters::actual::{
    LaneRoutingMatcher, LaneRoutingPolicy, LaneRoutingRule, Nexus,
};
use iroha_crypto::{Hash, HashOf};
use iroha_data_model::{
    account::{AccountAlias, AccountId},
    asset::{AssetBalancePolicy, AssetDefinition, AssetDefinitionAlias, AssetDefinitionId},
    domain::DomainId,
    isi::{
        BurnBox, CustomInstruction, GrantBox, Instruction, InstructionBox, MintBox, RegisterBox,
        RemoveKeyValueBox, RevokeBox, SetKeyValueBox, TransferBox, UnregisterBox,
        asset_alias::SetAssetDefinitionBalancePolicy,
        contract_alias::SetContractAlias,
        musubi::{
            AssertMusubiReleaseExists, PublishMusubiRelease, SetMusubiShortAlias, YankMusubiRelease,
        },
        offline::{RedeemKagemushaRecursiveV4, TopUpKagemushaRecursiveV4},
        settlement::{
            DvpIsi, FxCorridorPolicy, FxCorridorPolicyRegistry, PvpIsi, SetFxCorridorPolicy,
            SettleFxCorridor, SettlementInstructionBox,
        },
        smart_contract_code::{
            ActivateContractInstance, CommitContractDeployment, DeactivateContractInstance,
            FinalizeSmartContractCodeUpload, RegisterSmartContractBytes, RegisterSmartContractCode,
            UploadSmartContractCodeChunk,
        },
        space_directory::{
            ExpireSpaceDirectoryManifest, PublishSpaceDirectoryManifest,
            RevokeSpaceDirectoryManifest,
        },
        zk::{
            CancelConfidentialPolicyTransition, RegisterZkAsset,
            ScheduleConfidentialPolicyTransition, Shield, Unshield, ZkTransfer,
        },
    },
    metadata::Metadata,
    musubi::{MusubiNamespace, MusubiPackageId},
    name::Name,
    nexus::{
        AUTOSCALE_META_COMMITTEE, AUTOSCALE_META_CREATED_HEIGHT, AUTOSCALE_META_DRAIN_STATE,
        AUTOSCALE_META_MANAGED, DataSpaceCatalog, DataSpaceId, LaneCatalog, LaneId,
    },
    permission::Permission,
    smart_contract::ContractAddress,
    state_path::StatePath,
    transaction::{Executable, ExecutableBatchItem, signed::TransactionPayload},
};
use iroha_executor_data_model::isi::multisig::{
    MultisigApprove, MultisigInstructionBox, MultisigProposalState, MultisigPropose,
};
use iroha_executor_data_model::permission::{
    account::{
        AccountAliasPermissionScope, CanDelegateAccountAliasResolution, CanManageAccountAlias,
        CanResolveAccountAlias,
    },
    asset::{
        CanBurnAssetWithDefinition, CanMintAssetWithDefinition,
        CanModifyAssetMetadataWithDefinition, CanTransferAssetWithDefinition,
    },
    asset_definition::{CanModifyAssetDefinitionMetadata, CanUnregisterAssetDefinition},
    nexus::{
        CanEnrollFeeSponsorProgram, CanManageFeeSponsorProgram, CanPublishSpaceDirectoryManifest,
        CanPublishSpaceDirectoryManifestForAccountDomain, CanPublishSpaceDirectoryManifestForUaid,
        CanWithdrawFeeSponsorProgram,
    },
};
use mv::storage::StorageReadOnly;
use norito::codec::{Decode, Encode};

use crate::{
    state::{State, StateReadOnly, StateView, WorldReadOnly},
    tx::AcceptedTransaction,
};
use thiserror::Error;

const AMX_POLICY_METADATA_KEY: &str = "amx_policy";
const AMX_POLICY_REJECT_CROSS_DATASPACE: &str = "reject_cross_dataspace";

/// Read-only transaction fields consumed by deterministic lane and dataspace routing.
///
/// Both accepted transactions and canonical unsigned payloads implement this view so
/// quote discovery and queue admission execute the same routing code. Signatures and
/// envelope attachments deliberately do not participate in routing.
pub trait TransactionRoutingView {
    /// Return the authority when this entrypoint has one.
    fn authority_opt(&self) -> Option<&AccountId>;

    /// Return routing metadata when this entrypoint has it.
    fn metadata(&self) -> Option<&Metadata>;

    /// Return the executable used for native routing inspection.
    fn executable(&self) -> Option<&Executable>;

    /// Evaluate a predicate over the instruction batch used by matcher rules.
    fn any_matching_instruction(&self, predicate: &mut dyn FnMut(&dyn Instruction) -> bool)
    -> bool;

    /// Return the signature-independent hash used for elastic default-lane sharding.
    fn routing_hash(&self) -> Hash;
}

fn executable_any_matching_instruction(
    executable: &Executable,
    predicate: &mut dyn FnMut(&dyn Instruction) -> bool,
) -> bool {
    executable
        .explicit_instructions()
        .any(|instruction| predicate(&**instruction))
}

impl TransactionRoutingView for AcceptedTransaction<'_> {
    fn authority_opt(&self) -> Option<&AccountId> {
        AcceptedTransaction::authority_opt(self)
    }

    fn metadata(&self) -> Option<&Metadata> {
        AcceptedTransaction::metadata(self)
    }

    fn executable(&self) -> Option<&Executable> {
        match self.entrypoint() {
            iroha_data_model::transaction::TransactionEntrypoint::External(signed) => {
                Some(signed.instructions())
            }
            iroha_data_model::transaction::TransactionEntrypoint::SealedReveal(reveal) => {
                Some(reveal.signed_transaction().instructions())
            }
            iroha_data_model::transaction::TransactionEntrypoint::SealedCommitment(_)
            | iroha_data_model::transaction::TransactionEntrypoint::PrivateKaigi(_)
            | iroha_data_model::transaction::TransactionEntrypoint::Time(_) => None,
        }
    }

    fn any_matching_instruction(
        &self,
        predicate: &mut dyn FnMut(&dyn Instruction) -> bool,
    ) -> bool {
        match self.entrypoint() {
            iroha_data_model::transaction::TransactionEntrypoint::External(signed) => {
                executable_any_matching_instruction(signed.instructions(), predicate)
            }
            iroha_data_model::transaction::TransactionEntrypoint::SealedReveal(reveal) => {
                executable_any_matching_instruction(
                    reveal.signed_transaction().instructions(),
                    predicate,
                )
            }
            iroha_data_model::transaction::TransactionEntrypoint::PrivateKaigi(private) => {
                crate::smartcontracts::isi::kaigi::private_instruction_box(private)
                    .is_ok_and(|instruction| predicate(&*instruction))
            }
            iroha_data_model::transaction::TransactionEntrypoint::SealedCommitment(_)
            | iroha_data_model::transaction::TransactionEntrypoint::Time(_) => false,
        }
    }

    fn routing_hash(&self) -> Hash {
        self.external().map_or_else(
            || self.hash_as_entrypoint().into(),
            |signed| HashOf::new(signed.payload()).into(),
        )
    }
}

impl TransactionRoutingView for TransactionPayload {
    fn authority_opt(&self) -> Option<&AccountId> {
        Some(&self.authority)
    }

    fn metadata(&self) -> Option<&Metadata> {
        Some(&self.metadata)
    }

    fn executable(&self) -> Option<&Executable> {
        Some(&self.instructions)
    }

    fn any_matching_instruction(
        &self,
        predicate: &mut dyn FnMut(&dyn Instruction) -> bool,
    ) -> bool {
        executable_any_matching_instruction(&self.instructions, predicate)
    }

    fn routing_hash(&self) -> Hash {
        HashOf::new(self).into()
    }
}
/// Routing decision returned by a [`LaneRouter`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Encode, Decode)]
pub struct RoutingDecision {
    /// Lane assigned to the transaction.
    pub lane_id: LaneId,
    /// Dataspace assigned to the transaction.
    pub dataspace_id: DataSpaceId,
}

impl RoutingDecision {
    /// Create a new routing decision.
    #[must_use]
    pub const fn new(lane_id: LaneId, dataspace_id: DataSpaceId) -> Self {
        Self {
            lane_id,
            dataspace_id,
        }
    }
}

impl Default for RoutingDecision {
    fn default() -> Self {
        Self::new(LaneId::SINGLE, DataSpaceId::UNIVERSAL)
    }
}

/// Role of one route in a transaction routing plan.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Encode, Decode)]
pub enum RouteLegRole {
    /// The route coordinates final admission and commit ordering for the plan.
    Coordinator,
    /// The route prepares or commits one dataspace-local leg of the plan.
    Participant,
}

/// One lane/dataspace leg in a transaction routing plan.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Encode, Decode)]
pub struct RouteLeg {
    /// Lane and dataspace selected for this leg.
    pub route: RoutingDecision,
    /// Plan role assigned to the leg.
    pub role: RouteLegRole,
}

impl RouteLeg {
    /// Construct a new route leg.
    #[must_use]
    pub const fn new(route: RoutingDecision, role: RouteLegRole) -> Self {
        Self { route, role }
    }
}

/// Native AMX routing plan for a transaction that touches multiple dataspaces.
#[derive(Clone, Debug, PartialEq, Eq, Encode, Decode)]
pub struct NativeAmxRoutingPlan {
    /// Stable digest of the coordinator and participant route set.
    pub plan_digest: Hash,
    /// Coordinator route for the native AMX plan.
    pub coordinator: RouteLeg,
    /// Dataspace-local participant routes sorted by dataspace and lane id.
    pub participants: Vec<RouteLeg>,
}

/// Complete routing plan for a transaction.
#[derive(Clone, Debug, PartialEq, Eq, Encode, Decode)]
pub enum RoutingPlan {
    /// The transaction executes on one lane/dataspace route.
    Single(RouteLeg),
    /// The transaction requires native AMX coordination across dataspaces.
    NativeAmx(NativeAmxRoutingPlan),
}

impl RoutingPlan {
    /// Construct a single-route coordinator plan.
    #[must_use]
    pub const fn single(route: RoutingDecision) -> Self {
        Self::Single(RouteLeg::new(route, RouteLegRole::Coordinator))
    }

    /// Construct a canonical native AMX plan.
    #[must_use]
    pub fn native_amx(coordinator: RoutingDecision, mut participants: Vec<RouteLeg>) -> Self {
        participants.sort_by_key(|leg| (leg.route.dataspace_id, leg.route.lane_id));
        participants.dedup_by_key(|leg| (leg.route.dataspace_id, leg.route.lane_id));
        for leg in &mut participants {
            leg.role = RouteLegRole::Participant;
        }
        let plan_digest = native_amx_plan_digest(coordinator, &participants);
        Self::NativeAmx(NativeAmxRoutingPlan {
            plan_digest,
            coordinator: RouteLeg::new(coordinator, RouteLegRole::Coordinator),
            participants,
        })
    }

    /// Return the route that existing single-route queue machinery should use as coordinator.
    #[must_use]
    pub const fn coordinator_route(&self) -> RoutingDecision {
        match self {
            Self::Single(leg) => leg.route,
            Self::NativeAmx(plan) => plan.coordinator.route,
        }
    }

    /// Return the coordinator leg.
    #[must_use]
    pub const fn coordinator_leg(&self) -> RouteLeg {
        match self {
            Self::Single(leg) => *leg,
            Self::NativeAmx(plan) => plan.coordinator,
        }
    }

    /// Return all plan legs in deterministic coordinator-first order.
    #[must_use]
    pub fn legs(&self) -> Vec<RouteLeg> {
        match self {
            Self::Single(leg) => vec![*leg],
            Self::NativeAmx(plan) => {
                let mut legs = Vec::with_capacity(plan.participants.len().saturating_add(1));
                legs.push(plan.coordinator);
                legs.extend(plan.participants.iter().copied());
                legs
            }
        }
    }

    /// Return the deterministic digest for the plan.
    #[must_use]
    pub fn digest(&self) -> Hash {
        match self {
            Self::Single(leg) => routing_plan_digest(&[leg.route]),
            Self::NativeAmx(plan) => plan.plan_digest,
        }
    }
}

/// Deterministic routing resolution failure against configured Nexus catalogs.
#[derive(Clone, Debug, PartialEq, Eq, Error)]
pub enum RoutingResolveError {
    /// lane {lane_id} is not present in the lane catalog
    #[error("lane {lane_id} is not present in the lane catalog")]
    UnknownLane {
        /// Lane selected by the routing policy.
        lane_id: LaneId,
    },
    /// dataspace {dataspace_id} is not present in the dataspace catalog
    #[error("dataspace {dataspace_id} is not present in the dataspace catalog")]
    UnknownDataspace {
        /// Dataspace selected by the routing policy.
        dataspace_id: DataSpaceId,
    },
    /// lane {lane_id} is bound to dataspace {lane_dataspace_id}, but resolved dataspace is {dataspace_id}
    #[error(
        "lane {lane_id} is bound to dataspace {lane_dataspace_id}, but resolved dataspace is {dataspace_id}"
    )]
    LaneDataspaceMismatch {
        /// Lane selected by the routing policy.
        lane_id: LaneId,
        /// Dataspace configured for the resolved lane.
        lane_dataspace_id: DataSpaceId,
        /// Dataspace selected by the routing policy.
        dataspace_id: DataSpaceId,
    },
    /// lane {lane_id} is not active for dataspace {dataspace_id} at the current block height
    #[error(
        "lane {lane_id} is not active for dataspace {dataspace_id} at the current block height"
    )]
    InactiveLane {
        /// Lane selected by the routing policy.
        lane_id: LaneId,
        /// Dataspace selected by the routing policy.
        dataspace_id: DataSpaceId,
    },
    /// no lane is bound to dataspace {dataspace_id}
    #[error("no lane is bound to dataspace {dataspace_id}")]
    NoLaneForDataspace {
        /// Dataspace selected by the routing policy.
        dataspace_id: DataSpaceId,
    },
    /// routing rule lane {lane_id} uses reserved autoscale metadata and cannot be an explicit rule target
    #[error(
        "routing rule lane {lane_id} uses reserved autoscale metadata and cannot be an explicit rule target"
    )]
    AutoscaleOwnedRuleLane {
        /// Lane selected by the matched routing rule.
        lane_id: LaneId,
    },
    /// default lane {lane_id} uses reserved autoscale metadata and cannot be the default route anchor
    #[error(
        "default lane {lane_id} uses reserved autoscale metadata and cannot be the default route anchor"
    )]
    AutoscaleOwnedDefaultLane {
        /// Lane selected by the default routing policy.
        lane_id: LaneId,
    },
    /// transaction mixes dataspace-scoped permission targets {first_dataspace_id} and {second_dataspace_id}
    #[error(
        "transaction mixes dataspace-scoped permission targets {first_dataspace_id} and {second_dataspace_id}"
    )]
    ConflictingDataspaceScopedPermissions {
        /// First dataspace target found in the transaction.
        first_dataspace_id: DataSpaceId,
        /// Conflicting dataspace target found in the transaction.
        second_dataspace_id: DataSpaceId,
    },
    /// transaction mixes dataspace-routed write targets {first_dataspace_id} and {second_dataspace_id}
    #[error(
        "transaction mixes dataspace-routed write targets {first_dataspace_id} and {second_dataspace_id}"
    )]
    ConflictingTransactionDataspaceTargets {
        /// First dataspace-routed write target found in the transaction.
        first_dataspace_id: DataSpaceId,
        /// Conflicting dataspace-routed write target found in the transaction.
        second_dataspace_id: DataSpaceId,
    },
    /// FX corridor routing requires a world snapshot containing governed policy state.
    #[error("FX corridor policy `{policy_id}` cannot be routed without governed policy state")]
    FxCorridorPolicyStateUnavailable {
        /// Policy selected by the settlement instruction.
        policy_id: Name,
    },
    /// The protected FX corridor policy registry has not been initialized.
    #[error("the protected FX corridor policy registry is missing")]
    FxCorridorPolicyRegistryMissing,
    /// The protected FX corridor policy registry payload is malformed.
    #[error("the protected FX corridor policy registry is malformed")]
    FxCorridorPolicyRegistryMalformed,
    /// The selected FX corridor policy does not exist.
    #[error("FX corridor policy `{policy_id}` was not found")]
    FxCorridorPolicyNotFound {
        /// Policy selected by the settlement instruction.
        policy_id: Name,
    },
    /// provided routing plan does not match the current Nexus routing policy
    #[error("provided routing plan does not match the current Nexus routing policy")]
    StaleRoutingPlan,
}

impl RoutingResolveError {
    /// Stable telemetry label for deterministic routing failures.
    #[must_use]
    pub const fn as_label(&self) -> &'static str {
        match self {
            Self::UnknownLane { .. } => "unknown_lane",
            Self::UnknownDataspace { .. } => "unknown_dataspace",
            Self::LaneDataspaceMismatch { .. } => "lane_dataspace_mismatch",
            Self::InactiveLane { .. } => "inactive_lane",
            Self::NoLaneForDataspace { .. } => "no_lane_for_dataspace",
            Self::AutoscaleOwnedRuleLane { .. } => "autoscale_owned_rule_lane",
            Self::AutoscaleOwnedDefaultLane { .. } => "autoscale_owned_default_lane",
            Self::ConflictingDataspaceScopedPermissions { .. } => {
                "conflicting_dataspace_scoped_permissions"
            }
            Self::ConflictingTransactionDataspaceTargets { .. } => {
                "conflicting_transaction_dataspace_targets"
            }
            Self::FxCorridorPolicyStateUnavailable { .. } => "fx_corridor_policy_state_unavailable",
            Self::FxCorridorPolicyRegistryMissing => "fx_corridor_policy_registry_missing",
            Self::FxCorridorPolicyRegistryMalformed => "fx_corridor_policy_registry_malformed",
            Self::FxCorridorPolicyNotFound { .. } => "fx_corridor_policy_not_found",
            Self::StaleRoutingPlan => "stale_routing_plan",
        }
    }
}

/// Evaluate the configured routing policy for a transaction, returning the lane and dataspace.
///
/// This does not validate the decision against the lane or dataspace catalogs. Use
/// [`evaluate_policy_with_catalog`] when catalog alignment is required.
pub fn evaluate_policy(
    policy: &LaneRoutingPolicy,
    tx: &dyn TransactionRoutingView,
) -> RoutingDecision {
    if let Some(decision) =
        dataspace_scoped_permission_routing_decision(tx, None, None, None).unwrap_or(None)
    {
        return decision;
    }
    if let Some(decision) = settlement_routing_decision_without_catalog(tx) {
        return decision;
    }
    if let Some(account_id) = account_permission_holder_routing_target(tx) {
        return evaluate_query_policy_with_view(policy, account_id, None);
    }
    let target_dataspace = transaction_dataspace_routing_target(tx, None, None).unwrap_or(None);
    let matched_rule = policy
        .rules
        .iter()
        .find(|rule| rule_matches(rule, tx, None));
    let lane_id = matched_rule.map_or(policy.default_lane, |rule| rule.lane);
    let dataspace_id = matched_rule
        .and_then(|rule| rule.dataspace)
        .or(target_dataspace)
        .unwrap_or(policy.default_dataspace);
    RoutingDecision::new(lane_id, dataspace_id)
}

fn fail_closed_policy_route_with_view(
    policy: &LaneRoutingPolicy,
    tx: &dyn TransactionRoutingView,
    state_view: &StateView<'_>,
) -> RoutingDecision {
    let nexus = state_view.nexus();
    let target_dataspace = if let Some(account_id) = account_permission_holder_routing_target(tx) {
        account_dataspace_target(
            Some(state_view.world()),
            account_id,
            Some(state_view_ledger_time_ms(state_view)),
        )
    } else {
        let mut target = transaction_dataspace_routing_target_info(
            tx,
            Some(&nexus.dataspace_catalog),
            Some(state_view),
        )
        .unwrap_or_default();
        let matched_rule = policy
            .rules
            .iter()
            .find(|rule| rule_matches(rule, tx, Some(state_view)));
        apply_authority_dataspace_target(
            &mut target,
            authority_dataspace_target(Some(state_view), tx),
            matched_rule.is_some_and(|rule| rule.matcher.account.is_some()),
        );
        target.dataspace_id
    }
    .unwrap_or(policy.default_dataspace);

    canonical_dataspace_route(
        target_dataspace,
        &nexus.lane_catalog,
        &nexus.dataspace_catalog,
    )
    .or_else(|_| {
        canonical_dataspace_route(
            policy.default_dataspace,
            &nexus.lane_catalog,
            &nexus.dataspace_catalog,
        )
    })
    .unwrap_or_else(|_| RoutingDecision::new(LaneId::SINGLE, DataSpaceId::UNIVERSAL))
}

/// Evaluate the routing policy and resolve it against the configured catalogs.
pub fn evaluate_policy_with_catalog(
    policy: &LaneRoutingPolicy,
    lane_catalog: &LaneCatalog,
    dataspace_catalog: &DataSpaceCatalog,
    tx: &dyn TransactionRoutingView,
) -> Result<RoutingDecision, RoutingResolveError> {
    if let Some(decision) = direct_routing_decision(tx, lane_catalog, dataspace_catalog, None)? {
        return Ok(decision);
    }
    if let Some(account_id) = account_permission_holder_routing_target(tx) {
        return resolve_query_routing_decision(
            policy,
            lane_catalog,
            dataspace_catalog,
            account_id,
            None,
        );
    }
    let target = transaction_dataspace_routing_target_info(tx, Some(dataspace_catalog), None)?;
    let matched_rule = policy
        .rules
        .iter()
        .find(|rule| rule_matches(rule, tx, None));
    resolve_policy_routing_decision(
        policy,
        matched_rule,
        target.dataspace_id,
        target.coordinator_route,
        lane_catalog,
        dataspace_catalog,
        Some(tx),
        None,
    )
}

/// Evaluate the routing policy and resolve the full routing plan against the configured catalogs.
pub fn evaluate_policy_plan_with_catalog(
    policy: &LaneRoutingPolicy,
    lane_catalog: &LaneCatalog,
    dataspace_catalog: &DataSpaceCatalog,
    tx: &dyn TransactionRoutingView,
) -> Result<RoutingPlan, RoutingResolveError> {
    if let Some(decision) = direct_routing_decision(tx, lane_catalog, dataspace_catalog, None)? {
        return Ok(RoutingPlan::single(decision));
    }
    if let Some(account_id) = account_permission_holder_routing_target(tx) {
        return resolve_query_routing_decision(
            policy,
            lane_catalog,
            dataspace_catalog,
            account_id,
            None,
        )
        .map(RoutingPlan::single);
    }
    let target = transaction_dataspace_routing_target_info(tx, Some(dataspace_catalog), None)?;
    let matched_rule = policy
        .rules
        .iter()
        .find(|rule| rule_matches(rule, tx, None));
    resolve_policy_routing_plan(
        policy,
        matched_rule,
        target,
        lane_catalog,
        dataspace_catalog,
        Some(tx),
        None,
    )
}

/// Evaluate the routing policy against catalogs, resolving opaque dataspace-scoped
/// permissions from the current world snapshot when possible.
pub fn evaluate_policy_with_catalog_and_world<W: WorldReadOnly>(
    policy: &LaneRoutingPolicy,
    lane_catalog: &LaneCatalog,
    dataspace_catalog: &DataSpaceCatalog,
    tx: &dyn TransactionRoutingView,
    world: &W,
) -> Result<RoutingDecision, RoutingResolveError> {
    evaluate_policy_with_catalog_and_world_at_opt(
        policy,
        lane_catalog,
        dataspace_catalog,
        tx,
        world,
        None,
    )
}

/// Evaluate the routing policy against catalogs and the current world at a deterministic ledger time.
pub fn evaluate_policy_with_catalog_and_world_at<W: WorldReadOnly>(
    policy: &LaneRoutingPolicy,
    lane_catalog: &LaneCatalog,
    dataspace_catalog: &DataSpaceCatalog,
    tx: &dyn TransactionRoutingView,
    world: &W,
    ledger_time_ms: u64,
) -> Result<RoutingDecision, RoutingResolveError> {
    evaluate_policy_with_catalog_and_world_at_opt(
        policy,
        lane_catalog,
        dataspace_catalog,
        tx,
        world,
        Some(ledger_time_ms),
    )
}

fn evaluate_policy_with_catalog_and_world_at_opt<W: WorldReadOnly>(
    policy: &LaneRoutingPolicy,
    lane_catalog: &LaneCatalog,
    dataspace_catalog: &DataSpaceCatalog,
    tx: &dyn TransactionRoutingView,
    world: &W,
    ledger_time_ms: Option<u64>,
) -> Result<RoutingDecision, RoutingResolveError> {
    if transaction_contains_fx_corridor_settlement(tx)
        && let Some(decision) = settlement_routing_decision_with_world(
            tx,
            lane_catalog,
            dataspace_catalog,
            world,
            ledger_time_ms,
        )?
    {
        return Ok(decision);
    }
    if let Some(decision) = dataspace_scoped_permission_routing_decision_with_world(
        tx,
        Some(lane_catalog),
        Some(dataspace_catalog),
        world,
        ledger_time_ms,
    )? {
        return Ok(decision);
    }
    if let Some(decision) = settlement_routing_decision_with_world(
        tx,
        lane_catalog,
        dataspace_catalog,
        world,
        ledger_time_ms,
    )? {
        return Ok(decision);
    }
    if let Some(account_id) = account_permission_holder_routing_target(tx) {
        return resolve_query_routing_decision_with_world(
            policy,
            lane_catalog,
            dataspace_catalog,
            account_id,
            world,
            ledger_time_ms,
            None,
        );
    }
    let mut target = transaction_dataspace_routing_target_info_with_world(
        tx,
        Some(dataspace_catalog),
        world,
        ledger_time_ms,
    )?;
    let matched_rule = policy
        .rules
        .iter()
        .find(|rule| rule_matches_with_world(rule, tx, dataspace_catalog, world, ledger_time_ms));
    apply_authority_dataspace_target(
        &mut target,
        authority_dataspace_target_with_world(Some(world), tx, ledger_time_ms),
        matched_rule.is_some_and(|rule| rule.matcher.account.is_some()),
    );
    resolve_policy_routing_decision(
        policy,
        matched_rule,
        target.dataspace_id,
        target.coordinator_route,
        lane_catalog,
        dataspace_catalog,
        Some(tx),
        None,
    )
}

/// Evaluate the routing policy and resolve the full routing plan against catalogs/world state.
pub fn evaluate_policy_plan_with_catalog_and_world<W: WorldReadOnly>(
    policy: &LaneRoutingPolicy,
    lane_catalog: &LaneCatalog,
    dataspace_catalog: &DataSpaceCatalog,
    tx: &dyn TransactionRoutingView,
    world: &W,
) -> Result<RoutingPlan, RoutingResolveError> {
    evaluate_policy_plan_with_catalog_and_world_at_opt(
        policy,
        lane_catalog,
        dataspace_catalog,
        tx,
        world,
        None,
        None,
    )
}

/// Evaluate the routing policy and resolve the full plan at a deterministic ledger time.
pub fn evaluate_policy_plan_with_catalog_and_world_at<W: WorldReadOnly>(
    policy: &LaneRoutingPolicy,
    lane_catalog: &LaneCatalog,
    dataspace_catalog: &DataSpaceCatalog,
    tx: &dyn TransactionRoutingView,
    world: &W,
    ledger_time_ms: u64,
) -> Result<RoutingPlan, RoutingResolveError> {
    evaluate_policy_plan_with_catalog_and_world_at_opt(
        policy,
        lane_catalog,
        dataspace_catalog,
        tx,
        world,
        Some(ledger_time_ms),
        None,
    )
}

/// Evaluate the active Nexus routing policy and resolve the full plan at a deterministic ledger
/// time.
///
/// Autoscale elastic default-route sharding requires a candidate block height; this heightless
/// helper therefore fails closed to non-elastic/default routing for no-target default traffic.
pub fn evaluate_policy_plan_with_nexus_and_world_at<W: WorldReadOnly>(
    nexus: &Nexus,
    tx: &dyn TransactionRoutingView,
    world: &W,
    ledger_time_ms: u64,
) -> Result<RoutingPlan, RoutingResolveError> {
    evaluate_policy_plan_with_catalog_and_world_at_opt(
        &nexus.routing_policy,
        &nexus.lane_catalog,
        &nexus.dataspace_catalog,
        tx,
        world,
        Some(ledger_time_ms),
        None,
    )
}

/// Evaluate the active Nexus routing policy and resolve the full plan at a deterministic ledger
/// time and block height.
pub fn evaluate_policy_plan_with_nexus_and_world_at_block_height<W: WorldReadOnly>(
    nexus: &Nexus,
    tx: &dyn TransactionRoutingView,
    world: &W,
    ledger_time_ms: u64,
    block_height: u64,
) -> Result<RoutingPlan, RoutingResolveError> {
    evaluate_policy_plan_with_catalog_and_world_at_opt(
        &nexus.routing_policy,
        &nexus.lane_catalog,
        &nexus.dataspace_catalog,
        tx,
        world,
        Some(ledger_time_ms),
        Some(AutoscaleElasticRange::from_nexus_at_height(
            nexus,
            block_height,
        )),
    )
}

fn evaluate_policy_plan_with_catalog_and_world_at_opt<W: WorldReadOnly>(
    policy: &LaneRoutingPolicy,
    lane_catalog: &LaneCatalog,
    dataspace_catalog: &DataSpaceCatalog,
    tx: &dyn TransactionRoutingView,
    world: &W,
    ledger_time_ms: Option<u64>,
    autoscale_range: Option<AutoscaleElasticRange>,
) -> Result<RoutingPlan, RoutingResolveError> {
    let matched_rule = policy
        .rules
        .iter()
        .find(|rule| rule_matches_with_world(rule, tx, dataspace_catalog, world, ledger_time_ms));
    if let Some(plan) = native_amx_fx_routing_plan_with_world(
        tx,
        matched_rule,
        lane_catalog,
        dataspace_catalog,
        world,
        ledger_time_ms,
    )? {
        return Ok(plan);
    }
    if let Some(decision) = dataspace_scoped_permission_routing_decision_with_world(
        tx,
        Some(lane_catalog),
        Some(dataspace_catalog),
        world,
        ledger_time_ms,
    )? {
        return Ok(RoutingPlan::single(decision));
    }
    if let Some(decision) = settlement_routing_decision_with_world(
        tx,
        lane_catalog,
        dataspace_catalog,
        world,
        ledger_time_ms,
    )? {
        return Ok(RoutingPlan::single(decision));
    }
    if let Some(account_id) = account_permission_holder_routing_target(tx) {
        return resolve_query_routing_decision_with_world(
            policy,
            lane_catalog,
            dataspace_catalog,
            account_id,
            world,
            ledger_time_ms,
            autoscale_range,
        )
        .map(RoutingPlan::single);
    }
    let mut target = transaction_dataspace_routing_target_info_with_world(
        tx,
        Some(dataspace_catalog),
        world,
        ledger_time_ms,
    )?;
    apply_authority_dataspace_target(
        &mut target,
        authority_dataspace_target_with_world(Some(world), tx, ledger_time_ms),
        matched_rule.is_some_and(|rule| rule.matcher.account.is_some()),
    );
    resolve_policy_routing_plan(
        policy,
        matched_rule,
        target,
        lane_catalog,
        dataspace_catalog,
        Some(tx),
        autoscale_range,
    )
}

fn dataspace_scoped_permission_routing_decision(
    tx: &dyn TransactionRoutingView,
    lane_catalog: Option<&LaneCatalog>,
    dataspace_catalog: Option<&DataSpaceCatalog>,
    state_view: Option<&StateView<'_>>,
) -> Result<Option<RoutingDecision>, RoutingResolveError> {
    let mut target_dataspace: Option<DataSpaceId> = None;
    let reject_cross_dataspace = amx_policy_rejects_cross_dataspace(tx);
    let Some(executable) = transaction_executable(tx) else {
        return Ok(None);
    };

    match executable {
        Executable::Instructions(instructions) => {
            for instruction in instructions {
                merge_native_target_dataspace(
                    &mut target_dataspace,
                    instruction_dataspace_scoped_permission_target(
                        &**instruction,
                        dataspace_catalog,
                        state_view,
                    ),
                    reject_cross_dataspace,
                    NativeDataspaceConflict::Permission,
                )?;
            }
        }
        Executable::ContractCall(call) => {
            merge_native_target_dataspace(
                &mut target_dataspace,
                contract_address_dataspace_target(&call.contract_address),
                reject_cross_dataspace,
                NativeDataspaceConflict::Transaction,
            )?;
        }
        Executable::Batch(items) => {
            // A mixed native/contract batch must be routed from the complete target set below.
            // Returning the contract target from this permission shortcut would discard ordinary
            // native targets and collapse a cross-dataspace batch onto the contract lane.
            if items
                .iter()
                .any(|item| matches!(item, ExecutableBatchItem::ContractCall(_)))
            {
                return Ok(None);
            }
            for item in items {
                let ExecutableBatchItem::Instruction(instruction) = item else {
                    unreachable!("contract-call batches return before the permission shortcut");
                };
                merge_native_target_dataspace(
                    &mut target_dataspace,
                    instruction_dataspace_scoped_permission_target(
                        &**instruction,
                        dataspace_catalog,
                        state_view,
                    ),
                    reject_cross_dataspace,
                    NativeDataspaceConflict::Permission,
                )?;
            }
        }
        Executable::Ivm(_) => {}
        Executable::IvmProved(proved) => {
            for instruction in &proved.overlay {
                merge_native_target_dataspace(
                    &mut target_dataspace,
                    instruction_dataspace_scoped_permission_target(
                        &**instruction,
                        dataspace_catalog,
                        state_view,
                    ),
                    reject_cross_dataspace,
                    NativeDataspaceConflict::Permission,
                )?;
            }
        }
    }

    let Some(dataspace_id) = target_dataspace else {
        return Ok(None);
    };

    match (lane_catalog, dataspace_catalog) {
        (Some(lane_catalog), Some(dataspace_catalog)) => {
            canonical_dataspace_route(dataspace_id, lane_catalog, dataspace_catalog).map(Some)
        }
        _ => Ok(None),
    }
}

fn direct_routing_decision(
    tx: &dyn TransactionRoutingView,
    lane_catalog: &LaneCatalog,
    dataspace_catalog: &DataSpaceCatalog,
    state_view: Option<&StateView<'_>>,
) -> Result<Option<RoutingDecision>, RoutingResolveError> {
    if transaction_contains_fx_corridor_settlement(tx)
        && let Some(decision) =
            settlement_routing_decision(tx, lane_catalog, dataspace_catalog, state_view)?
    {
        return Ok(Some(decision));
    }
    if let Some(decision) = dataspace_scoped_permission_routing_decision(
        tx,
        Some(lane_catalog),
        Some(dataspace_catalog),
        state_view,
    )? {
        return Ok(Some(decision));
    }
    settlement_routing_decision(tx, lane_catalog, dataspace_catalog, state_view)
}

fn dataspace_scoped_permission_routing_decision_with_world<W: WorldReadOnly>(
    tx: &dyn TransactionRoutingView,
    lane_catalog: Option<&LaneCatalog>,
    dataspace_catalog: Option<&DataSpaceCatalog>,
    world: &W,
    ledger_time_ms: Option<u64>,
) -> Result<Option<RoutingDecision>, RoutingResolveError> {
    let mut target_dataspace: Option<DataSpaceId> = None;
    let reject_cross_dataspace = amx_policy_rejects_cross_dataspace(tx);
    let Some(executable) = transaction_executable(tx) else {
        return Ok(None);
    };

    match executable {
        Executable::Instructions(instructions) => {
            for instruction in instructions {
                merge_native_target_dataspace(
                    &mut target_dataspace,
                    instruction_dataspace_scoped_permission_target_with_world(
                        &**instruction,
                        dataspace_catalog,
                        world,
                        ledger_time_ms,
                    ),
                    reject_cross_dataspace,
                    NativeDataspaceConflict::Permission,
                )?;
            }
        }
        Executable::ContractCall(call) => {
            merge_native_target_dataspace(
                &mut target_dataspace,
                contract_address_dataspace_target(&call.contract_address),
                reject_cross_dataspace,
                NativeDataspaceConflict::Transaction,
            )?;
        }
        Executable::Batch(items) => {
            // A mixed native/contract batch must be routed from the complete target set below.
            // Returning the contract target from this permission shortcut would discard ordinary
            // native targets and collapse a cross-dataspace batch onto the contract lane.
            if items
                .iter()
                .any(|item| matches!(item, ExecutableBatchItem::ContractCall(_)))
            {
                return Ok(None);
            }
            for item in items {
                let ExecutableBatchItem::Instruction(instruction) = item else {
                    unreachable!("contract-call batches return before the permission shortcut");
                };
                merge_native_target_dataspace(
                    &mut target_dataspace,
                    instruction_dataspace_scoped_permission_target_with_world(
                        &**instruction,
                        dataspace_catalog,
                        world,
                        ledger_time_ms,
                    ),
                    reject_cross_dataspace,
                    NativeDataspaceConflict::Permission,
                )?;
            }
        }
        Executable::Ivm(_) => {}
        Executable::IvmProved(proved) => {
            for instruction in &proved.overlay {
                merge_native_target_dataspace(
                    &mut target_dataspace,
                    instruction_dataspace_scoped_permission_target_with_world(
                        &**instruction,
                        dataspace_catalog,
                        world,
                        ledger_time_ms,
                    ),
                    reject_cross_dataspace,
                    NativeDataspaceConflict::Permission,
                )?;
            }
        }
    }

    let Some(dataspace_id) = target_dataspace else {
        return Ok(None);
    };

    match (lane_catalog, dataspace_catalog) {
        (Some(lane_catalog), Some(dataspace_catalog)) => {
            canonical_dataspace_route(dataspace_id, lane_catalog, dataspace_catalog).map(Some)
        }
        _ => Ok(None),
    }
}

fn settlement_routing_decision_without_catalog(
    tx: &dyn TransactionRoutingView,
) -> Option<RoutingDecision> {
    if transaction_contains_fx_corridor_settlement(tx) {
        return Some(RoutingDecision::new(LaneId::SINGLE, DataSpaceId::UNIVERSAL));
    }
    let dataspace_id = settlement_transaction_dataspace_target(tx, None, None).ok()??;
    (dataspace_id == DataSpaceId::UNIVERSAL)
        .then(|| RoutingDecision::new(LaneId::SINGLE, DataSpaceId::UNIVERSAL))
}

fn settlement_routing_decision(
    tx: &dyn TransactionRoutingView,
    lane_catalog: &LaneCatalog,
    dataspace_catalog: &DataSpaceCatalog,
    state_view: Option<&StateView<'_>>,
) -> Result<Option<RoutingDecision>, RoutingResolveError> {
    let Some(dataspace_id) =
        settlement_transaction_dataspace_target(tx, Some(dataspace_catalog), state_view)?
    else {
        return Ok(None);
    };
    canonical_dataspace_route(dataspace_id, lane_catalog, dataspace_catalog).map(Some)
}

fn settlement_routing_decision_with_world<W: WorldReadOnly>(
    tx: &dyn TransactionRoutingView,
    lane_catalog: &LaneCatalog,
    dataspace_catalog: &DataSpaceCatalog,
    world: &W,
    ledger_time_ms: Option<u64>,
) -> Result<Option<RoutingDecision>, RoutingResolveError> {
    let Some(dataspace_id) = settlement_transaction_dataspace_target_with_world(
        tx,
        Some(dataspace_catalog),
        world,
        ledger_time_ms,
    )?
    else {
        return Ok(None);
    };
    canonical_dataspace_route(dataspace_id, lane_catalog, dataspace_catalog).map(Some)
}

fn native_amx_fx_routing_plan_with_world<W: WorldReadOnly>(
    tx: &dyn TransactionRoutingView,
    matched_rule: Option<&LaneRoutingRule>,
    lane_catalog: &LaneCatalog,
    dataspace_catalog: &DataSpaceCatalog,
    world: &W,
    ledger_time_ms: Option<u64>,
) -> Result<Option<RoutingPlan>, RoutingResolveError> {
    if !transaction_contains_fx_corridor_settlement(tx) {
        return Ok(None);
    }

    let coordinator_route =
        canonical_dataspace_route(DataSpaceId::UNIVERSAL, lane_catalog, dataspace_catalog)?;
    let mut participant_dataspaces = native_amx_participant_dataspaces_with_world_at(
        tx,
        dataspace_catalog,
        world,
        ledger_time_ms,
    )?;
    if amx_policy_rejects_cross_dataspace(tx) && participant_dataspaces.len() > 1 {
        return Err(native_dataspace_conflict_error(
            NativeDataspaceConflict::Transaction,
            participant_dataspaces[0],
            participant_dataspaces[1],
        ));
    }
    if let Some(policy_dataspace) = smart_contract_deploy_policy_dataspace(matched_rule) {
        participant_dataspaces.push(policy_dataspace);
        participant_dataspaces.sort_unstable();
        participant_dataspaces.dedup();
    }
    let participants = participant_dataspaces
        .into_iter()
        .map(|dataspace_id| {
            canonical_dataspace_route(dataspace_id, lane_catalog, dataspace_catalog)
                .map(|route| RouteLeg::new(route, RouteLegRole::Participant))
        })
        .collect::<Result<Vec<_>, _>>()?;

    Ok(Some(RoutingPlan::native_amx(
        coordinator_route,
        participants,
    )))
}

fn merge_settlement_target_dataspace(
    target_dataspace: &mut Option<DataSpaceId>,
    candidate: Option<DataSpaceId>,
) {
    let Some(candidate) = candidate else {
        return;
    };

    match *target_dataspace {
        Some(existing) if existing != candidate => {
            // Mixed settlement legs require a deterministic coordinator route instead of being
            // captured by the transaction authority's ordinary account rule.
            *target_dataspace = Some(DataSpaceId::UNIVERSAL);
        }
        Some(_) => {}
        None => *target_dataspace = Some(candidate),
    }
}

fn settlement_pair_dataspace_target(
    first: Option<DataSpaceId>,
    second: Option<DataSpaceId>,
) -> Option<DataSpaceId> {
    match (first, second) {
        (Some(first), Some(second)) if first == second => Some(first),
        (Some(_), Some(_)) => Some(DataSpaceId::UNIVERSAL),
        (Some(dataspace), None) | (None, Some(dataspace)) => Some(dataspace),
        (None, None) => None,
    }
}

fn fx_corridor_policy_with_world<W: WorldReadOnly>(
    world: &W,
    policy_id: &Name,
) -> Result<FxCorridorPolicy, RoutingResolveError> {
    let custom = world
        .parameters()
        .custom()
        .get(&FxCorridorPolicyRegistry::parameter_id())
        .ok_or(RoutingResolveError::FxCorridorPolicyRegistryMissing)?;
    FxCorridorPolicyRegistry::from_custom_parameter(custom)
        .map_err(|_| RoutingResolveError::FxCorridorPolicyRegistryMalformed)?
        .ok_or(RoutingResolveError::FxCorridorPolicyRegistryMalformed)?
        .get(policy_id)
        .cloned()
        .ok_or_else(|| RoutingResolveError::FxCorridorPolicyNotFound {
            policy_id: policy_id.clone(),
        })
}

fn fx_corridor_policy_with_state(
    state_view: Option<&StateView<'_>>,
    policy_id: &Name,
) -> Result<FxCorridorPolicy, RoutingResolveError> {
    let state_view =
        state_view.ok_or_else(|| RoutingResolveError::FxCorridorPolicyStateUnavailable {
            policy_id: policy_id.clone(),
        })?;
    fx_corridor_policy_with_world(state_view.world(), policy_id)
}

fn asset_id_explicit_dataspace_target(
    asset_id: &iroha_data_model::asset::AssetId,
) -> Option<DataSpaceId> {
    match asset_id.scope() {
        iroha_data_model::asset::AssetBalanceScope::Dataspace(dataspace) => Some(*dataspace),
        iroha_data_model::asset::AssetBalanceScope::Global => None,
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct AssetBalanceDefinitionRouteTarget {
    dataspace_id: Option<DataSpaceId>,
    balance_scope_policy: Option<AssetBalancePolicy>,
}

fn merge_instruction_dataspace_targets<I>(targets: I) -> Option<DataSpaceId>
where
    I: IntoIterator<Item = Option<DataSpaceId>>,
{
    targets.into_iter().flatten().fold(None, |acc, target| {
        settlement_pair_dataspace_target(acc, Some(target))
    })
}

fn trigger_executable_transaction_dataspace_target(
    executable: &Executable,
    dataspace_catalog: Option<&DataSpaceCatalog>,
    state_view: Option<&StateView<'_>>,
) -> Option<DataSpaceId> {
    match executable {
        Executable::ContractCall(call) => contract_address_dataspace_target(&call.contract_address),
        Executable::Instructions(instructions) => {
            merge_instruction_dataspace_targets(instructions.iter().map(|instruction| {
                instruction_transaction_dataspace_target(
                    &**instruction,
                    dataspace_catalog,
                    state_view,
                )
            }))
        }
        Executable::Batch(items) => {
            merge_instruction_dataspace_targets(items.iter().map(|item| match item {
                ExecutableBatchItem::Instruction(instruction) => {
                    instruction_transaction_dataspace_target(
                        &**instruction,
                        dataspace_catalog,
                        state_view,
                    )
                }
                ExecutableBatchItem::ContractCall(call) => {
                    contract_address_dataspace_target(&call.contract_address)
                }
            }))
        }
        Executable::Ivm(_) => None,
        Executable::IvmProved(proved) => {
            merge_instruction_dataspace_targets(proved.overlay.iter().map(|instruction| {
                instruction_transaction_dataspace_target(
                    &**instruction,
                    dataspace_catalog,
                    state_view,
                )
            }))
        }
    }
}

fn trigger_executable_transaction_dataspace_target_with_world<W: WorldReadOnly>(
    executable: &Executable,
    dataspace_catalog: Option<&DataSpaceCatalog>,
    world: &W,
    ledger_time_ms: Option<u64>,
) -> Option<DataSpaceId> {
    match executable {
        Executable::ContractCall(call) => contract_address_dataspace_target(&call.contract_address),
        Executable::Instructions(instructions) => {
            merge_instruction_dataspace_targets(instructions.iter().map(|instruction| {
                instruction_transaction_dataspace_target_with_world(
                    &**instruction,
                    dataspace_catalog,
                    world,
                    ledger_time_ms,
                )
            }))
        }
        Executable::Batch(items) => {
            merge_instruction_dataspace_targets(items.iter().map(|item| match item {
                ExecutableBatchItem::Instruction(instruction) => {
                    instruction_transaction_dataspace_target_with_world(
                        &**instruction,
                        dataspace_catalog,
                        world,
                        ledger_time_ms,
                    )
                }
                ExecutableBatchItem::ContractCall(call) => {
                    contract_address_dataspace_target(&call.contract_address)
                }
            }))
        }
        Executable::Ivm(_) => None,
        Executable::IvmProved(proved) => {
            merge_instruction_dataspace_targets(proved.overlay.iter().map(|instruction| {
                instruction_transaction_dataspace_target_with_world(
                    &**instruction,
                    dataspace_catalog,
                    world,
                    ledger_time_ms,
                )
            }))
        }
    }
}

fn asset_balance_operation_dataspace_target(
    asset_definition_target: AssetBalanceDefinitionRouteTarget,
    explicit_asset_target: Option<DataSpaceId>,
    account_targets: impl IntoIterator<Item = Option<DataSpaceId>>,
) -> Option<DataSpaceId> {
    let effective_definition_target = if explicit_asset_target.is_some()
        && asset_definition_target.dataspace_id == Some(DataSpaceId::UNIVERSAL)
        && asset_definition_target.balance_scope_policy != Some(AssetBalancePolicy::Global)
    {
        None
    } else {
        asset_definition_target.dataspace_id
    };

    let authoritative_asset_target =
        settlement_pair_dataspace_target(effective_definition_target, explicit_asset_target);
    let ignore_universal_account_fallbacks = asset_definition_target.balance_scope_policy
        == Some(AssetBalancePolicy::DataspaceRestricted)
        && authoritative_asset_target.is_some_and(|target| target != DataSpaceId::UNIVERSAL);
    let account_targets = account_targets.into_iter().map(|target| {
        if ignore_universal_account_fallbacks && target == Some(DataSpaceId::UNIVERSAL) {
            None
        } else {
            target
        }
    });

    merge_instruction_dataspace_targets(
        core::iter::once(effective_definition_target)
            .chain(core::iter::once(explicit_asset_target))
            .chain(account_targets),
    )
}

fn zk_asset_operation_dataspace_target(
    asset_definition_id: &AssetDefinitionId,
    account_targets: impl IntoIterator<Item = Option<DataSpaceId>>,
    dataspace_catalog: Option<&DataSpaceCatalog>,
    state_view: Option<&StateView<'_>>,
) -> Option<DataSpaceId> {
    asset_balance_operation_dataspace_target(
        asset_balance_definition_route_target(asset_definition_id, dataspace_catalog, state_view),
        None,
        account_targets,
    )
}

fn zk_asset_operation_dataspace_target_with_world<W: WorldReadOnly>(
    asset_definition_id: &AssetDefinitionId,
    account_targets: impl IntoIterator<Item = Option<DataSpaceId>>,
    dataspace_catalog: Option<&DataSpaceCatalog>,
    world: &W,
    ledger_time_ms: Option<u64>,
) -> Option<DataSpaceId> {
    asset_balance_operation_dataspace_target(
        asset_balance_definition_route_target_with_world(
            asset_definition_id,
            dataspace_catalog,
            world,
            ledger_time_ms,
        ),
        None,
        account_targets,
    )
}

fn asset_definition_requires_universal_coordinator(
    asset_definition_id: &AssetDefinitionId,
    dataspace_catalog: Option<&DataSpaceCatalog>,
    state_view: Option<&StateView<'_>>,
) -> bool {
    asset_balance_definition_route_target(asset_definition_id, dataspace_catalog, state_view)
        .balance_scope_policy
        == Some(AssetBalancePolicy::Global)
}

fn asset_definition_requires_universal_coordinator_with_world<W: WorldReadOnly>(
    asset_definition_id: &AssetDefinitionId,
    dataspace_catalog: Option<&DataSpaceCatalog>,
    world: &W,
    ledger_time_ms: Option<u64>,
) -> bool {
    asset_balance_definition_route_target_with_world(
        asset_definition_id,
        dataspace_catalog,
        world,
        ledger_time_ms,
    )
    .balance_scope_policy
        == Some(AssetBalancePolicy::Global)
}

fn settlement_transaction_dataspace_target(
    tx: &dyn TransactionRoutingView,
    dataspace_catalog: Option<&DataSpaceCatalog>,
    state_view: Option<&StateView<'_>>,
) -> Result<Option<DataSpaceId>, RoutingResolveError> {
    let Some(executable) = transaction_executable(tx) else {
        return Ok(None);
    };
    let mut target_dataspace = None;

    match executable {
        Executable::Instructions(instructions) => {
            for instruction in instructions {
                merge_settlement_target_dataspace(
                    &mut target_dataspace,
                    instruction_settlement_dataspace_target(
                        &**instruction,
                        dataspace_catalog,
                        state_view,
                    )?,
                );
            }
        }
        Executable::ContractCall(_) | Executable::Ivm(_) => {}
        Executable::Batch(items) => {
            for item in items {
                if let ExecutableBatchItem::Instruction(instruction) = item {
                    merge_settlement_target_dataspace(
                        &mut target_dataspace,
                        instruction_settlement_dataspace_target(
                            &**instruction,
                            dataspace_catalog,
                            state_view,
                        )?,
                    );
                }
            }
        }
        Executable::IvmProved(proved) => {
            for instruction in &proved.overlay {
                merge_settlement_target_dataspace(
                    &mut target_dataspace,
                    instruction_settlement_dataspace_target(
                        &**instruction,
                        dataspace_catalog,
                        state_view,
                    )?,
                );
            }
        }
    }

    Ok(target_dataspace)
}

fn settlement_transaction_dataspace_target_with_world<W: WorldReadOnly>(
    tx: &dyn TransactionRoutingView,
    dataspace_catalog: Option<&DataSpaceCatalog>,
    world: &W,
    ledger_time_ms: Option<u64>,
) -> Result<Option<DataSpaceId>, RoutingResolveError> {
    let Some(executable) = transaction_executable(tx) else {
        return Ok(None);
    };
    let mut target_dataspace = None;

    match executable {
        Executable::Instructions(instructions) => {
            for instruction in instructions {
                merge_settlement_target_dataspace(
                    &mut target_dataspace,
                    instruction_settlement_dataspace_target_with_world(
                        &**instruction,
                        dataspace_catalog,
                        world,
                        ledger_time_ms,
                    )?,
                );
            }
        }
        Executable::ContractCall(_) | Executable::Ivm(_) => {}
        Executable::Batch(items) => {
            for item in items {
                if let ExecutableBatchItem::Instruction(instruction) = item {
                    merge_settlement_target_dataspace(
                        &mut target_dataspace,
                        instruction_settlement_dataspace_target_with_world(
                            &**instruction,
                            dataspace_catalog,
                            world,
                            ledger_time_ms,
                        )?,
                    );
                }
            }
        }
        Executable::IvmProved(proved) => {
            for instruction in &proved.overlay {
                merge_settlement_target_dataspace(
                    &mut target_dataspace,
                    instruction_settlement_dataspace_target_with_world(
                        &**instruction,
                        dataspace_catalog,
                        world,
                        ledger_time_ms,
                    )?,
                );
            }
        }
    }

    Ok(target_dataspace)
}

fn instruction_settlement_dataspace_target(
    instruction: &dyn Instruction,
    dataspace_catalog: Option<&DataSpaceCatalog>,
    state_view: Option<&StateView<'_>>,
) -> Result<Option<DataSpaceId>, RoutingResolveError> {
    let any = instruction.as_any();

    if let Some(dvp) = any.downcast_ref::<DvpIsi>() {
        return Ok(settlement_pair_dataspace_target(
            asset_balance_definition_dataspace_target(
                dvp.delivery_leg().asset_definition_id(),
                dataspace_catalog,
                state_view,
            ),
            asset_balance_definition_dataspace_target(
                dvp.payment_leg().asset_definition_id(),
                dataspace_catalog,
                state_view,
            ),
        ));
    }

    if let Some(pvp) = any.downcast_ref::<PvpIsi>() {
        return Ok(settlement_pair_dataspace_target(
            asset_balance_definition_dataspace_target(
                pvp.primary_leg().asset_definition_id(),
                dataspace_catalog,
                state_view,
            ),
            asset_balance_definition_dataspace_target(
                pvp.counter_leg().asset_definition_id(),
                dataspace_catalog,
                state_view,
            ),
        ));
    }

    if any.downcast_ref::<SetFxCorridorPolicy>().is_some() {
        return Ok(Some(DataSpaceId::UNIVERSAL));
    }

    if let Some(fx) = any.downcast_ref::<SettleFxCorridor>() {
        let policy = fx_corridor_policy_with_state(state_view, &fx.policy_id)?;
        return Ok(settlement_pair_dataspace_target(
            Some(policy.source_dataspace),
            Some(policy.destination_dataspace),
        ));
    }

    if let Some(settlement) = any.downcast_ref::<SettlementInstructionBox>() {
        return Ok(match settlement {
            SettlementInstructionBox::Dvp(dvp) => settlement_pair_dataspace_target(
                asset_balance_definition_dataspace_target(
                    dvp.delivery_leg().asset_definition_id(),
                    dataspace_catalog,
                    state_view,
                ),
                asset_balance_definition_dataspace_target(
                    dvp.payment_leg().asset_definition_id(),
                    dataspace_catalog,
                    state_view,
                ),
            ),
            SettlementInstructionBox::Pvp(pvp) => settlement_pair_dataspace_target(
                asset_balance_definition_dataspace_target(
                    pvp.primary_leg().asset_definition_id(),
                    dataspace_catalog,
                    state_view,
                ),
                asset_balance_definition_dataspace_target(
                    pvp.counter_leg().asset_definition_id(),
                    dataspace_catalog,
                    state_view,
                ),
            ),
            SettlementInstructionBox::SetFxCorridorPolicy(_) => Some(DataSpaceId::UNIVERSAL),
            SettlementInstructionBox::SettleFxCorridor(fx) => {
                let policy = fx_corridor_policy_with_state(state_view, &fx.policy_id)?;
                settlement_pair_dataspace_target(
                    Some(policy.source_dataspace),
                    Some(policy.destination_dataspace),
                )
            }
        });
    }

    Ok(None)
}

fn instruction_settlement_dataspace_target_with_world<W: WorldReadOnly>(
    instruction: &dyn Instruction,
    dataspace_catalog: Option<&DataSpaceCatalog>,
    world: &W,
    ledger_time_ms: Option<u64>,
) -> Result<Option<DataSpaceId>, RoutingResolveError> {
    let any = instruction.as_any();

    if let Some(dvp) = any.downcast_ref::<DvpIsi>() {
        return Ok(settlement_pair_dataspace_target(
            asset_balance_definition_dataspace_target_with_world(
                dvp.delivery_leg().asset_definition_id(),
                dataspace_catalog,
                world,
                ledger_time_ms,
            ),
            asset_balance_definition_dataspace_target_with_world(
                dvp.payment_leg().asset_definition_id(),
                dataspace_catalog,
                world,
                ledger_time_ms,
            ),
        ));
    }

    if let Some(pvp) = any.downcast_ref::<PvpIsi>() {
        return Ok(settlement_pair_dataspace_target(
            asset_balance_definition_dataspace_target_with_world(
                pvp.primary_leg().asset_definition_id(),
                dataspace_catalog,
                world,
                ledger_time_ms,
            ),
            asset_balance_definition_dataspace_target_with_world(
                pvp.counter_leg().asset_definition_id(),
                dataspace_catalog,
                world,
                ledger_time_ms,
            ),
        ));
    }

    if any.downcast_ref::<SetFxCorridorPolicy>().is_some() {
        return Ok(Some(DataSpaceId::UNIVERSAL));
    }

    if let Some(fx) = any.downcast_ref::<SettleFxCorridor>() {
        let policy = fx_corridor_policy_with_world(world, &fx.policy_id)?;
        return Ok(settlement_pair_dataspace_target(
            Some(policy.source_dataspace),
            Some(policy.destination_dataspace),
        ));
    }

    if let Some(settlement) = any.downcast_ref::<SettlementInstructionBox>() {
        return Ok(match settlement {
            SettlementInstructionBox::Dvp(dvp) => settlement_pair_dataspace_target(
                asset_balance_definition_dataspace_target_with_world(
                    dvp.delivery_leg().asset_definition_id(),
                    dataspace_catalog,
                    world,
                    ledger_time_ms,
                ),
                asset_balance_definition_dataspace_target_with_world(
                    dvp.payment_leg().asset_definition_id(),
                    dataspace_catalog,
                    world,
                    ledger_time_ms,
                ),
            ),
            SettlementInstructionBox::Pvp(pvp) => settlement_pair_dataspace_target(
                asset_balance_definition_dataspace_target_with_world(
                    pvp.primary_leg().asset_definition_id(),
                    dataspace_catalog,
                    world,
                    ledger_time_ms,
                ),
                asset_balance_definition_dataspace_target_with_world(
                    pvp.counter_leg().asset_definition_id(),
                    dataspace_catalog,
                    world,
                    ledger_time_ms,
                ),
            ),
            SettlementInstructionBox::SetFxCorridorPolicy(_) => Some(DataSpaceId::UNIVERSAL),
            SettlementInstructionBox::SettleFxCorridor(fx) => {
                let policy = fx_corridor_policy_with_world(world, &fx.policy_id)?;
                settlement_pair_dataspace_target(
                    Some(policy.source_dataspace),
                    Some(policy.destination_dataspace),
                )
            }
        });
    }

    Ok(None)
}

fn transaction_contains_fx_corridor_settlement(tx: &dyn TransactionRoutingView) -> bool {
    let Some(executable) = transaction_executable(tx) else {
        return false;
    };
    let contains = |instruction: &InstructionBox| {
        let any = instruction.as_any();
        any.downcast_ref::<SettleFxCorridor>().is_some()
            || matches!(
                any.downcast_ref::<SettlementInstructionBox>(),
                Some(SettlementInstructionBox::SettleFxCorridor(_))
            )
    };
    match executable {
        Executable::Instructions(instructions) => instructions.iter().any(contains),
        Executable::IvmProved(proved) => proved.overlay.iter().any(contains),
        Executable::Batch(items) => items.iter().any(|item| match item {
            ExecutableBatchItem::Instruction(instruction) => contains(instruction),
            ExecutableBatchItem::ContractCall(_) => false,
        }),
        Executable::ContractCall(_) | Executable::Ivm(_) => false,
    }
}

fn transaction_executable(tx: &dyn TransactionRoutingView) -> Option<&Executable> {
    tx.executable()
}

fn amx_policy_rejects_cross_dataspace(tx: &dyn TransactionRoutingView) -> bool {
    tx.metadata()
        .and_then(|metadata| metadata.get(AMX_POLICY_METADATA_KEY))
        .and_then(|raw| raw.try_into_any_norito::<String>().ok())
        .is_some_and(|policy| {
            policy
                .trim()
                .eq_ignore_ascii_case(AMX_POLICY_REJECT_CROSS_DATASPACE)
        })
}

#[derive(Clone, Copy)]
enum NativeDataspaceConflict {
    Permission,
    Transaction,
}

fn native_dataspace_conflict_error(
    kind: NativeDataspaceConflict,
    first_dataspace_id: DataSpaceId,
    second_dataspace_id: DataSpaceId,
) -> RoutingResolveError {
    match kind {
        NativeDataspaceConflict::Permission => {
            RoutingResolveError::ConflictingDataspaceScopedPermissions {
                first_dataspace_id,
                second_dataspace_id,
            }
        }
        NativeDataspaceConflict::Transaction => {
            RoutingResolveError::ConflictingTransactionDataspaceTargets {
                first_dataspace_id,
                second_dataspace_id,
            }
        }
    }
}

fn merge_native_target_dataspace(
    target_dataspace: &mut Option<DataSpaceId>,
    candidate: Option<DataSpaceId>,
    reject_cross_dataspace: bool,
    conflict_kind: NativeDataspaceConflict,
) -> Result<(), RoutingResolveError> {
    // Participant descriptors are collected on `TransactionDataspaceTarget::participants` and
    // later committed through `RoutingPlan::NativeAmx` plus block execution-context receipts.
    // This merge only decides whether the coordinator must fall back to the universal route.
    let Some(candidate) = candidate else {
        return Ok(());
    };

    match *target_dataspace {
        Some(existing) if existing == candidate => {}
        Some(existing) if existing == DataSpaceId::UNIVERSAL => {}
        Some(_) if candidate == DataSpaceId::UNIVERSAL => {
            *target_dataspace = Some(DataSpaceId::UNIVERSAL);
        }
        Some(existing) => {
            if reject_cross_dataspace {
                return Err(native_dataspace_conflict_error(
                    conflict_kind,
                    existing,
                    candidate,
                ));
            }
            *target_dataspace = Some(DataSpaceId::UNIVERSAL);
        }
        None => *target_dataspace = Some(candidate),
    }

    Ok(())
}

#[derive(Clone, Debug, Default)]
struct TransactionDataspaceTarget {
    dataspace_id: Option<DataSpaceId>,
    coordinator_route: bool,
    participants: BTreeSet<DataSpaceId>,
}

struct SameTransactionMultisigProposalTarget {
    account: AccountId,
    instructions_hash: HashOf<Vec<InstructionBox>>,
    dataspace_id: Option<DataSpaceId>,
    concrete_dataspaces: BTreeSet<DataSpaceId>,
    requires_universal_coordinator: bool,
}

fn merge_transaction_target_dataspace(
    target: &mut TransactionDataspaceTarget,
    candidate: Option<DataSpaceId>,
    reject_cross_dataspace: bool,
) -> Result<(), RoutingResolveError> {
    let Some(candidate) = candidate else {
        return Ok(());
    };
    if candidate != DataSpaceId::UNIVERSAL {
        target.participants.insert(candidate);
    }

    match target.dataspace_id {
        Some(existing) if existing == candidate => {}
        Some(existing) => {
            if reject_cross_dataspace {
                return Err(native_dataspace_conflict_error(
                    NativeDataspaceConflict::Transaction,
                    existing,
                    candidate,
                ));
            }
            target.dataspace_id = Some(DataSpaceId::UNIVERSAL);
            target.coordinator_route =
                existing == DataSpaceId::UNIVERSAL || candidate == DataSpaceId::UNIVERSAL;
        }
        None => {
            target.dataspace_id = Some(candidate);
        }
    }

    Ok(())
}

fn merge_transaction_concrete_or_collapsed_dataspaces(
    target: &mut TransactionDataspaceTarget,
    concrete_dataspaces: Option<BTreeSet<DataSpaceId>>,
    collapsed_dataspace: Option<DataSpaceId>,
    reject_cross_dataspace: bool,
) -> Result<(), RoutingResolveError> {
    if let Some(concrete_dataspaces) =
        concrete_dataspaces.filter(|dataspaces| !dataspaces.is_empty())
    {
        for dataspace in concrete_dataspaces {
            merge_transaction_target_dataspace(target, Some(dataspace), reject_cross_dataspace)?;
        }
        return Ok(());
    }

    merge_transaction_target_dataspace(target, collapsed_dataspace, reject_cross_dataspace)
}

fn apply_authority_dataspace_target(
    target: &mut TransactionDataspaceTarget,
    authority_target: Option<DataSpaceId>,
    allow_universal_override: bool,
) {
    let Some(authority_target) = authority_target else {
        return;
    };

    if target.dataspace_id.is_none() {
        target.dataspace_id = Some(authority_target);
        target.coordinator_route = authority_target == DataSpaceId::UNIVERSAL;
        return;
    }

    if target.dataspace_id == Some(DataSpaceId::UNIVERSAL)
        && authority_target != DataSpaceId::UNIVERSAL
        && allow_universal_override
        && !target.coordinator_route
        && target.participants.is_empty()
    {
        target.dataspace_id = Some(authority_target);
    }
}

fn transaction_dataspace_routing_target(
    tx: &dyn TransactionRoutingView,
    dataspace_catalog: Option<&DataSpaceCatalog>,
    state_view: Option<&StateView<'_>>,
) -> Result<Option<DataSpaceId>, RoutingResolveError> {
    transaction_dataspace_routing_target_info(tx, dataspace_catalog, state_view)
        .map(|target| target.dataspace_id)
}

fn transaction_dataspace_routing_target_info(
    tx: &dyn TransactionRoutingView,
    dataspace_catalog: Option<&DataSpaceCatalog>,
    state_view: Option<&StateView<'_>>,
) -> Result<TransactionDataspaceTarget, RoutingResolveError> {
    let Some(executable) = transaction_executable(tx) else {
        return Ok(TransactionDataspaceTarget::default());
    };
    let mut target = TransactionDataspaceTarget::default();
    let reject_cross_dataspace = amx_policy_rejects_cross_dataspace(tx);

    match executable {
        Executable::Instructions(instructions) => {
            let instruction_refs = instructions.iter().collect::<Vec<_>>();
            let same_transaction_multisig_proposals = same_transaction_multisig_proposal_targets(
                &instruction_refs,
                dataspace_catalog,
                state_view,
            );
            for instruction in instructions {
                let same_transaction_approve_target =
                    same_transaction_multisig_approve_route_target(
                        &same_transaction_multisig_proposals,
                        &**instruction,
                    );
                let instruction_target = same_transaction_approve_target.map_or_else(
                    || {
                        instruction_transaction_dataspace_target(
                            &**instruction,
                            dataspace_catalog,
                            state_view,
                        )
                    },
                    |target| target.dataspace_id,
                );
                merge_transaction_concrete_or_collapsed_dataspaces(
                    &mut target,
                    same_transaction_approve_target
                        .map(|proposal| proposal.concrete_dataspaces.clone())
                        .or_else(|| {
                            deferred_instruction_concrete_dataspace_targets(
                                &**instruction,
                                dataspace_catalog,
                                state_view,
                            )
                        }),
                    instruction_target,
                    reject_cross_dataspace,
                )?;
                let requires_universal_coordinator = same_transaction_approve_target.map_or_else(
                    || {
                        instruction_transaction_target_requires_universal_coordinator(
                            &**instruction,
                            dataspace_catalog,
                            state_view,
                        )
                    },
                    |target| target.requires_universal_coordinator,
                );
                if instruction_target == Some(DataSpaceId::UNIVERSAL)
                    && requires_universal_coordinator
                {
                    target.coordinator_route = true;
                }
            }
        }
        Executable::ContractCall(_) | Executable::Ivm(_) => {}
        Executable::Batch(items) => {
            for item in items {
                let item_target = match item {
                    ExecutableBatchItem::Instruction(instruction) => {
                        let instruction_target = instruction_transaction_dataspace_target(
                            &**instruction,
                            dataspace_catalog,
                            state_view,
                        );
                        merge_transaction_concrete_or_collapsed_dataspaces(
                            &mut target,
                            deferred_instruction_concrete_dataspace_targets(
                                &**instruction,
                                dataspace_catalog,
                                state_view,
                            ),
                            instruction_target,
                            reject_cross_dataspace,
                        )?;
                        if instruction_target == Some(DataSpaceId::UNIVERSAL)
                            && instruction_transaction_target_requires_universal_coordinator(
                                &**instruction,
                                dataspace_catalog,
                                state_view,
                            )
                        {
                            target.coordinator_route = true;
                        }
                        continue;
                    }
                    ExecutableBatchItem::ContractCall(call) => {
                        contract_address_dataspace_target(&call.contract_address)
                    }
                };
                merge_transaction_concrete_or_collapsed_dataspaces(
                    &mut target,
                    item_target.map(|dataspace| BTreeSet::from([dataspace])),
                    item_target,
                    reject_cross_dataspace,
                )?;
                if item_target == Some(DataSpaceId::UNIVERSAL) {
                    target.coordinator_route = true;
                }
            }
        }
        Executable::IvmProved(proved) => {
            for instruction in &proved.overlay {
                let instruction_target = instruction_transaction_dataspace_target(
                    &**instruction,
                    dataspace_catalog,
                    state_view,
                );
                merge_transaction_concrete_or_collapsed_dataspaces(
                    &mut target,
                    deferred_instruction_concrete_dataspace_targets(
                        &**instruction,
                        dataspace_catalog,
                        state_view,
                    ),
                    instruction_target,
                    reject_cross_dataspace,
                )?;
                if instruction_target == Some(DataSpaceId::UNIVERSAL)
                    && instruction_transaction_target_requires_universal_coordinator(
                        &**instruction,
                        dataspace_catalog,
                        state_view,
                    )
                {
                    target.coordinator_route = true;
                }
            }
        }
    }

    Ok(target)
}

fn transaction_dataspace_routing_target_info_with_world<W: WorldReadOnly>(
    tx: &dyn TransactionRoutingView,
    dataspace_catalog: Option<&DataSpaceCatalog>,
    world: &W,
    ledger_time_ms: Option<u64>,
) -> Result<TransactionDataspaceTarget, RoutingResolveError> {
    let Some(executable) = transaction_executable(tx) else {
        return Ok(TransactionDataspaceTarget::default());
    };
    let mut target = TransactionDataspaceTarget::default();
    let reject_cross_dataspace = amx_policy_rejects_cross_dataspace(tx);

    match executable {
        Executable::Instructions(instructions) => {
            let instruction_refs = instructions.iter().collect::<Vec<_>>();
            let same_transaction_multisig_proposals =
                same_transaction_multisig_proposal_targets_with_world(
                    &instruction_refs,
                    dataspace_catalog,
                    world,
                    ledger_time_ms,
                );
            for instruction in instructions {
                let same_transaction_approve_target =
                    same_transaction_multisig_approve_route_target(
                        &same_transaction_multisig_proposals,
                        &**instruction,
                    );
                let instruction_target = same_transaction_approve_target.map_or_else(
                    || {
                        instruction_transaction_dataspace_target_with_world(
                            &**instruction,
                            dataspace_catalog,
                            world,
                            ledger_time_ms,
                        )
                    },
                    |target| target.dataspace_id,
                );
                merge_transaction_concrete_or_collapsed_dataspaces(
                    &mut target,
                    same_transaction_approve_target
                        .map(|proposal| proposal.concrete_dataspaces.clone())
                        .or_else(|| {
                            deferred_instruction_concrete_dataspace_targets_with_world(
                                &**instruction,
                                dataspace_catalog,
                                world,
                                ledger_time_ms,
                            )
                        }),
                    instruction_target,
                    reject_cross_dataspace,
                )?;
                let requires_universal_coordinator = same_transaction_approve_target.map_or_else(
                    || {
                        instruction_transaction_target_requires_universal_coordinator_with_world(
                            &**instruction,
                            dataspace_catalog,
                            world,
                            ledger_time_ms,
                        )
                    },
                    |target| target.requires_universal_coordinator,
                );
                if instruction_target == Some(DataSpaceId::UNIVERSAL)
                    && requires_universal_coordinator
                {
                    target.coordinator_route = true;
                }
            }
        }
        Executable::ContractCall(_) | Executable::Ivm(_) => {}
        Executable::Batch(items) => {
            for item in items {
                let item_target = match item {
                    ExecutableBatchItem::Instruction(instruction) => {
                        let instruction_target =
                            instruction_transaction_dataspace_target_with_world(
                                &**instruction,
                                dataspace_catalog,
                                world,
                                ledger_time_ms,
                            );
                        merge_transaction_concrete_or_collapsed_dataspaces(
                            &mut target,
                            deferred_instruction_concrete_dataspace_targets_with_world(
                                &**instruction,
                                dataspace_catalog,
                                world,
                                ledger_time_ms,
                            ),
                            instruction_target,
                            reject_cross_dataspace,
                        )?;
                        if instruction_target == Some(DataSpaceId::UNIVERSAL)
                            && instruction_transaction_target_requires_universal_coordinator_with_world(
                                &**instruction,
                                dataspace_catalog,
                                world,
                                ledger_time_ms,
                            )
                        {
                            target.coordinator_route = true;
                        }
                        continue;
                    }
                    ExecutableBatchItem::ContractCall(call) => {
                        contract_address_dataspace_target(&call.contract_address)
                    }
                };
                merge_transaction_concrete_or_collapsed_dataspaces(
                    &mut target,
                    item_target.map(|dataspace| BTreeSet::from([dataspace])),
                    item_target,
                    reject_cross_dataspace,
                )?;
                if item_target == Some(DataSpaceId::UNIVERSAL) {
                    target.coordinator_route = true;
                }
            }
        }
        Executable::IvmProved(proved) => {
            for instruction in &proved.overlay {
                let instruction_target = instruction_transaction_dataspace_target_with_world(
                    &**instruction,
                    dataspace_catalog,
                    world,
                    ledger_time_ms,
                );
                merge_transaction_concrete_or_collapsed_dataspaces(
                    &mut target,
                    deferred_instruction_concrete_dataspace_targets_with_world(
                        &**instruction,
                        dataspace_catalog,
                        world,
                        ledger_time_ms,
                    ),
                    instruction_target,
                    reject_cross_dataspace,
                )?;
                if instruction_target == Some(DataSpaceId::UNIVERSAL)
                    && instruction_transaction_target_requires_universal_coordinator_with_world(
                        &**instruction,
                        dataspace_catalog,
                        world,
                        ledger_time_ms,
                    )
                {
                    target.coordinator_route = true;
                }
            }
        }
    }

    Ok(target)
}

/// Return the concrete dataspace participants of a native AMX candidate.
///
/// This is intentionally narrower than route resolution: it preserves the
/// per-dataspace legs that make a native transaction require a coordinator
/// route so block commitments can expose deterministic prepare/commit evidence.
#[allow(dead_code)]
pub(crate) fn native_amx_participant_dataspaces_with_world<W: WorldReadOnly>(
    tx: &dyn TransactionRoutingView,
    dataspace_catalog: &DataSpaceCatalog,
    world: &W,
) -> Vec<DataSpaceId> {
    native_amx_participant_dataspaces_with_world_at(tx, dataspace_catalog, world, None)
        .unwrap_or_default()
}

fn native_amx_participant_dataspaces_with_world_at<W: WorldReadOnly>(
    tx: &dyn TransactionRoutingView,
    dataspace_catalog: &DataSpaceCatalog,
    world: &W,
    ledger_time_ms: Option<u64>,
) -> Result<Vec<DataSpaceId>, RoutingResolveError> {
    let mut dataspaces = std::collections::BTreeSet::new();
    let Some(executable) = transaction_executable(tx) else {
        return Ok(Vec::new());
    };

    match executable {
        Executable::Instructions(instructions) => {
            let instruction_refs = instructions.iter().collect::<Vec<_>>();
            let same_transaction_multisig_proposals =
                same_transaction_multisig_proposal_targets_with_world(
                    &instruction_refs,
                    Some(dataspace_catalog),
                    world,
                    ledger_time_ms,
                );
            for instruction in instructions {
                if let Some(proposal) = same_transaction_multisig_approve_route_target(
                    &same_transaction_multisig_proposals,
                    &**instruction,
                ) && !proposal.concrete_dataspaces.is_empty()
                {
                    for dataspace in &proposal.concrete_dataspaces {
                        insert_native_amx_participant(&mut dataspaces, Some(*dataspace));
                    }
                    continue;
                }
                collect_instruction_native_amx_participants(
                    &**instruction,
                    dataspace_catalog,
                    world,
                    ledger_time_ms,
                    &mut dataspaces,
                )?;
            }
        }
        Executable::ContractCall(call) => {
            insert_native_amx_participant(
                &mut dataspaces,
                contract_address_dataspace_target(&call.contract_address),
            );
        }
        Executable::Batch(items) => {
            for item in items {
                match item {
                    ExecutableBatchItem::Instruction(instruction) => {
                        collect_instruction_native_amx_participants(
                            &**instruction,
                            dataspace_catalog,
                            world,
                            ledger_time_ms,
                            &mut dataspaces,
                        )?;
                    }
                    ExecutableBatchItem::ContractCall(call) => {
                        insert_native_amx_participant(
                            &mut dataspaces,
                            contract_address_dataspace_target(&call.contract_address),
                        );
                    }
                }
            }
        }
        Executable::Ivm(_) => {}
        Executable::IvmProved(proved) => {
            for instruction in &proved.overlay {
                collect_instruction_native_amx_participants(
                    &**instruction,
                    dataspace_catalog,
                    world,
                    ledger_time_ms,
                    &mut dataspaces,
                )?;
            }
        }
    }

    Ok(dataspaces.into_iter().collect())
}

fn insert_native_amx_participant(
    dataspaces: &mut std::collections::BTreeSet<DataSpaceId>,
    target: Option<DataSpaceId>,
) {
    if let Some(dataspace) = target
        && dataspace != DataSpaceId::UNIVERSAL
    {
        dataspaces.insert(dataspace);
    }
}

fn collect_asset_balance_native_amx_participants<I>(
    dataspaces: &mut std::collections::BTreeSet<DataSpaceId>,
    definition_target: AssetBalanceDefinitionRouteTarget,
    explicit_asset_target: Option<DataSpaceId>,
    account_targets: I,
) where
    I: IntoIterator<Item = Option<DataSpaceId>>,
{
    insert_native_amx_participant(dataspaces, definition_target.dataspace_id);
    if definition_target.balance_scope_policy == Some(AssetBalancePolicy::Global) {
        return;
    }
    insert_native_amx_participant(dataspaces, explicit_asset_target);
    for account_target in account_targets {
        insert_native_amx_participant(dataspaces, account_target);
    }
}

fn collect_settlement_pair_native_amx_participants<W: WorldReadOnly>(
    dataspaces: &mut std::collections::BTreeSet<DataSpaceId>,
    first_asset_definition: &AssetDefinitionId,
    second_asset_definition: &AssetDefinitionId,
    dataspace_catalog: &DataSpaceCatalog,
    world: &W,
    ledger_time_ms: Option<u64>,
) {
    for asset_definition in [first_asset_definition, second_asset_definition] {
        insert_native_amx_participant(
            dataspaces,
            asset_balance_definition_dataspace_target_with_world(
                asset_definition,
                Some(dataspace_catalog),
                world,
                ledger_time_ms,
            ),
        );
    }
}

fn collect_trigger_executable_native_amx_participants<W: WorldReadOnly>(
    executable: &Executable,
    dataspace_catalog: &DataSpaceCatalog,
    world: &W,
    ledger_time_ms: Option<u64>,
    dataspaces: &mut BTreeSet<DataSpaceId>,
) -> Result<(), RoutingResolveError> {
    match executable {
        Executable::ContractCall(call) => {
            insert_native_amx_participant(
                dataspaces,
                contract_address_dataspace_target(&call.contract_address),
            );
        }
        Executable::Instructions(instructions) => {
            for instruction in instructions {
                collect_instruction_native_amx_participants(
                    &**instruction,
                    dataspace_catalog,
                    world,
                    ledger_time_ms,
                    dataspaces,
                )?;
            }
        }
        Executable::Batch(items) => {
            for item in items {
                match item {
                    ExecutableBatchItem::Instruction(instruction) => {
                        collect_instruction_native_amx_participants(
                            &**instruction,
                            dataspace_catalog,
                            world,
                            ledger_time_ms,
                            dataspaces,
                        )?;
                    }
                    ExecutableBatchItem::ContractCall(call) => {
                        insert_native_amx_participant(
                            dataspaces,
                            contract_address_dataspace_target(&call.contract_address),
                        );
                    }
                }
            }
        }
        Executable::Ivm(_) => {}
        Executable::IvmProved(proved) => {
            for instruction in &proved.overlay {
                collect_instruction_native_amx_participants(
                    &**instruction,
                    dataspace_catalog,
                    world,
                    ledger_time_ms,
                    dataspaces,
                )?;
            }
        }
    }
    Ok(())
}

fn collect_instruction_native_amx_participants<W: WorldReadOnly>(
    instruction: &dyn Instruction,
    dataspace_catalog: &DataSpaceCatalog,
    world: &W,
    ledger_time_ms: Option<u64>,
    dataspaces: &mut std::collections::BTreeSet<DataSpaceId>,
) -> Result<(), RoutingResolveError> {
    insert_native_amx_participant(
        dataspaces,
        instruction_dataspace_scoped_permission_target_with_world(
            instruction,
            Some(dataspace_catalog),
            world,
            ledger_time_ms,
        ),
    );

    let any = instruction.as_any();
    if let Some(primary) =
        any.downcast_ref::<iroha_data_model::isi::alias_setup::CompareAndSetPrimaryAccountAlias>()
    {
        let alias_dataspaces = compare_and_set_primary_account_alias_dataspace_targets(primary);
        if alias_dataspaces.is_empty() {
            insert_native_amx_participant(
                dataspaces,
                account_dataspace_target(Some(world), &primary.account, ledger_time_ms),
            );
        } else {
            for dataspace in alias_dataspaces {
                insert_native_amx_participant(dataspaces, Some(dataspace));
            }
        }
        return Ok(());
    }

    if let Some(multisig) = multisig_instruction(instruction) {
        let (account, instructions) = match multisig {
            MultisigInstructionBox::Propose(propose) => {
                (Some(propose.account), Some(propose.instructions))
            }
            MultisigInstructionBox::Approve(approve) => (
                Some(approve.account.clone()),
                multisig_proposal_state(world, &approve.account, &approve.instructions_hash)
                    .map(|proposal| proposal.instructions),
            ),
            MultisigInstructionBox::Register(_) | MultisigInstructionBox::Cancel(_) => (None, None),
        };
        let mut nested_dataspaces = BTreeSet::new();
        if let Some(instructions) = instructions {
            for nested in &instructions {
                collect_instruction_native_amx_participants(
                    &**nested,
                    dataspace_catalog,
                    world,
                    ledger_time_ms,
                    &mut nested_dataspaces,
                )?;
            }
        }
        if nested_dataspaces.is_empty() {
            insert_native_amx_participant(
                &mut nested_dataspaces,
                account.as_ref().and_then(|account| {
                    account_dataspace_target(Some(world), account, ledger_time_ms)
                }),
            );
        }
        dataspaces.extend(nested_dataspaces);
        return Ok(());
    }

    if let Some(RegisterBox::Trigger(register)) = any.downcast_ref::<RegisterBox>() {
        return collect_trigger_executable_native_amx_participants(
            register.object.action().executable(),
            dataspace_catalog,
            world,
            ledger_time_ms,
            dataspaces,
        );
    }

    let fx_instruction = any.downcast_ref::<SettleFxCorridor>().or_else(|| {
        any.downcast_ref::<SettlementInstructionBox>()
            .and_then(|settlement| match settlement {
                SettlementInstructionBox::SettleFxCorridor(fx) => Some(fx),
                SettlementInstructionBox::Dvp(_)
                | SettlementInstructionBox::Pvp(_)
                | SettlementInstructionBox::SetFxCorridorPolicy(_) => None,
            })
    });
    if let Some(fx) = fx_instruction {
        let policy = fx_corridor_policy_with_world(world, &fx.policy_id)?;
        insert_native_amx_participant(dataspaces, Some(policy.source_dataspace));
        insert_native_amx_participant(dataspaces, Some(policy.destination_dataspace));
        return Ok(());
    }

    let settlement_pair = if let Some(dvp) = any.downcast_ref::<DvpIsi>() {
        Some((
            dvp.delivery_leg().asset_definition_id(),
            dvp.payment_leg().asset_definition_id(),
        ))
    } else if let Some(pvp) = any.downcast_ref::<PvpIsi>() {
        Some((
            pvp.primary_leg().asset_definition_id(),
            pvp.counter_leg().asset_definition_id(),
        ))
    } else {
        any.downcast_ref::<SettlementInstructionBox>()
            .and_then(|settlement| match settlement {
                SettlementInstructionBox::Dvp(dvp) => Some((
                    dvp.delivery_leg().asset_definition_id(),
                    dvp.payment_leg().asset_definition_id(),
                )),
                SettlementInstructionBox::Pvp(pvp) => Some((
                    pvp.primary_leg().asset_definition_id(),
                    pvp.counter_leg().asset_definition_id(),
                )),
                SettlementInstructionBox::SetFxCorridorPolicy(_)
                | SettlementInstructionBox::SettleFxCorridor(_) => None,
            })
    };
    if let Some((first_asset_definition, second_asset_definition)) = settlement_pair {
        collect_settlement_pair_native_amx_participants(
            dataspaces,
            first_asset_definition,
            second_asset_definition,
            dataspace_catalog,
            world,
            ledger_time_ms,
        );
        return Ok(());
    }

    if let Some(transfer) = any.downcast_ref::<TransferBox>() {
        if let TransferBox::Asset(transfer) = transfer {
            collect_asset_balance_native_amx_participants(
                dataspaces,
                asset_balance_definition_route_target_with_world(
                    &transfer.source.definition,
                    Some(dataspace_catalog),
                    world,
                    ledger_time_ms,
                ),
                asset_id_explicit_dataspace_target(&transfer.source),
                [
                    account_dataspace_target(Some(world), &transfer.source.account, ledger_time_ms),
                    account_dataspace_target(Some(world), &transfer.destination, ledger_time_ms),
                ],
            );
            return Ok(());
        }
    }

    if let Some(mint) = any.downcast_ref::<MintBox>() {
        if let MintBox::Asset(mint) = mint {
            collect_asset_balance_native_amx_participants(
                dataspaces,
                asset_balance_definition_route_target_with_world(
                    &mint.destination.definition,
                    Some(dataspace_catalog),
                    world,
                    ledger_time_ms,
                ),
                asset_id_explicit_dataspace_target(&mint.destination),
                [account_dataspace_target(
                    Some(world),
                    &mint.destination.account,
                    ledger_time_ms,
                )],
            );
            return Ok(());
        }
    }

    if let Some(burn) = any.downcast_ref::<BurnBox>() {
        if let BurnBox::Asset(burn) = burn {
            collect_asset_balance_native_amx_participants(
                dataspaces,
                asset_balance_definition_route_target_with_world(
                    &burn.destination.definition,
                    Some(dataspace_catalog),
                    world,
                    ledger_time_ms,
                ),
                asset_id_explicit_dataspace_target(&burn.destination),
                [account_dataspace_target(
                    Some(world),
                    &burn.destination.account,
                    ledger_time_ms,
                )],
            );
            return Ok(());
        }
    }

    if let Some(shield) = any.downcast_ref::<Shield>() {
        collect_asset_balance_native_amx_participants(
            dataspaces,
            asset_balance_definition_route_target_with_world(
                &shield.asset,
                Some(dataspace_catalog),
                world,
                ledger_time_ms,
            ),
            None,
            [account_dataspace_target(
                Some(world),
                &shield.from,
                ledger_time_ms,
            )],
        );
        return Ok(());
    }

    if let Some(unshield) = any.downcast_ref::<Unshield>() {
        collect_asset_balance_native_amx_participants(
            dataspaces,
            asset_balance_definition_route_target_with_world(
                &unshield.asset,
                Some(dataspace_catalog),
                world,
                ledger_time_ms,
            ),
            None,
            [account_dataspace_target(
                Some(world),
                &unshield.to,
                ledger_time_ms,
            )],
        );
        return Ok(());
    }

    insert_native_amx_participant(
        dataspaces,
        instruction_transaction_dataspace_target_with_world(
            instruction,
            Some(dataspace_catalog),
            world,
            ledger_time_ms,
        ),
    );
    Ok(())
}

enum AccountPermissionHolderTarget<'account> {
    Holder(&'account AccountId),
    Skip,
    Abort,
}

fn account_permission_holder_routing_target<'tx>(
    tx: &'tx dyn TransactionRoutingView,
) -> Option<&'tx AccountId> {
    let Some(executable) = transaction_executable(tx) else {
        return None;
    };

    match executable {
        Executable::Instructions(instructions) => account_permission_holder_from_instructions(
            instructions.iter().map(|instruction| &**instruction),
        ),
        Executable::ContractCall(_) | Executable::Ivm(_) => None,
        Executable::IvmProved(proved) => account_permission_holder_from_instructions(
            proved.overlay.iter().map(|instruction| &**instruction),
        ),
        Executable::Batch(items) => account_permission_holder_from_instructions(
            items.iter().filter_map(|item| match item {
                ExecutableBatchItem::Instruction(instruction) => Some(&**instruction),
                ExecutableBatchItem::ContractCall(_) => None,
            }),
        ),
    }
}

fn account_permission_holder_from_instructions<'instruction, I>(
    instructions: I,
) -> Option<&'instruction AccountId>
where
    I: IntoIterator<Item = &'instruction dyn Instruction>,
{
    let mut holder: Option<&AccountId> = None;
    let mut saw_account_permission = false;

    for instruction in instructions {
        match instruction_account_permission_holder(instruction) {
            AccountPermissionHolderTarget::Holder(candidate) => {
                saw_account_permission = true;
                match holder {
                    Some(existing) if existing != candidate => return None,
                    Some(_) => {}
                    None => {
                        holder = Some(candidate);
                    }
                }
            }
            AccountPermissionHolderTarget::Skip | AccountPermissionHolderTarget::Abort => {
                return None;
            }
        }
    }

    if saw_account_permission { holder } else { None }
}

fn instruction_account_permission_holder(
    instruction: &dyn Instruction,
) -> AccountPermissionHolderTarget<'_> {
    let any = instruction.as_any();

    if let Some(grant) = any.downcast_ref::<GrantBox>() {
        return match grant {
            GrantBox::Permission(grant) => {
                if dataspace_scoped_permission_target(&grant.object, None, None).is_some() {
                    AccountPermissionHolderTarget::Skip
                } else {
                    AccountPermissionHolderTarget::Holder(&grant.destination)
                }
            }
            GrantBox::Role(_) | GrantBox::RolePermission(_) => AccountPermissionHolderTarget::Abort,
        };
    }

    if let Some(revoke) = any.downcast_ref::<RevokeBox>() {
        return match revoke {
            RevokeBox::Permission(revoke) => {
                if dataspace_scoped_permission_target(&revoke.object, None, None).is_some() {
                    AccountPermissionHolderTarget::Skip
                } else {
                    AccountPermissionHolderTarget::Holder(&revoke.destination)
                }
            }
            RevokeBox::Role(_) | RevokeBox::RolePermission(_) => {
                AccountPermissionHolderTarget::Abort
            }
        };
    }

    AccountPermissionHolderTarget::Abort
}

fn compare_and_set_primary_account_alias_dataspace_targets(
    primary: &iroha_data_model::isi::alias_setup::CompareAndSetPrimaryAccountAlias,
) -> BTreeSet<DataSpaceId> {
    primary
        .expected_alias
        .iter()
        .chain(primary.new_alias.iter())
        .map(|alias| alias.dataspace_id)
        .collect()
}

fn compare_and_set_primary_account_alias_dataspace_target(
    primary: &iroha_data_model::isi::alias_setup::CompareAndSetPrimaryAccountAlias,
) -> Option<DataSpaceId> {
    merge_instruction_dataspace_targets(
        compare_and_set_primary_account_alias_dataspace_targets(primary)
            .into_iter()
            .map(Some),
    )
}

fn instruction_transaction_dataspace_target(
    instruction: &dyn Instruction,
    dataspace_catalog: Option<&DataSpaceCatalog>,
    state_view: Option<&StateView<'_>>,
) -> Option<DataSpaceId> {
    let any = instruction.as_any();

    if let Some(dataspace_id) = explicit_instruction_dataspace_target(any) {
        return Some(dataspace_id);
    }
    if let Some(primary) =
        any.downcast_ref::<iroha_data_model::isi::alias_setup::CompareAndSetPrimaryAccountAlias>()
    {
        return compare_and_set_primary_account_alias_dataspace_target(primary).or_else(|| {
            account_dataspace_target(
                state_view.map(StateView::world),
                &primary.account,
                state_view.map(state_view_ledger_time_ms),
            )
        });
    }

    if let Some(multisig) = multisig_instruction(instruction) {
        return match &multisig {
            MultisigInstructionBox::Propose(propose) => {
                multisig_propose_transaction_dataspace_target(
                    propose,
                    dataspace_catalog,
                    state_view,
                )
            }
            MultisigInstructionBox::Approve(approve) => {
                multisig_approve_transaction_dataspace_target(
                    approve,
                    dataspace_catalog,
                    state_view,
                )
            }
            MultisigInstructionBox::Register(_) | MultisigInstructionBox::Cancel(_) => None,
        };
    }

    if let Some(propose) = any.downcast_ref::<MultisigPropose>() {
        return multisig_propose_transaction_dataspace_target(
            propose,
            dataspace_catalog,
            state_view,
        );
    }

    if let Some(approve) = any.downcast_ref::<MultisigApprove>() {
        return multisig_approve_transaction_dataspace_target(
            approve,
            dataspace_catalog,
            state_view,
        );
    }

    if let Some(grant) = any.downcast_ref::<GrantBox>() {
        return match grant {
            GrantBox::Permission(grant) => {
                dataspace_scoped_permission_target(&grant.object, dataspace_catalog, state_view)
                    .or_else(|| {
                        account_dataspace_target(
                            state_view.map(StateView::world),
                            &grant.destination,
                            state_view.map(state_view_ledger_time_ms),
                        )
                    })
            }
            GrantBox::RolePermission(grant) => {
                dataspace_scoped_permission_target(&grant.object, dataspace_catalog, state_view)
            }
            GrantBox::Role(_) => None,
        };
    }

    if let Some(revoke) = any.downcast_ref::<RevokeBox>() {
        return match revoke {
            RevokeBox::Permission(revoke) => {
                dataspace_scoped_permission_target(&revoke.object, dataspace_catalog, state_view)
                    .or_else(|| {
                        account_dataspace_target(
                            state_view.map(StateView::world),
                            &revoke.destination,
                            state_view.map(state_view_ledger_time_ms),
                        )
                    })
            }
            RevokeBox::RolePermission(revoke) => {
                dataspace_scoped_permission_target(&revoke.object, dataspace_catalog, state_view)
            }
            RevokeBox::Role(_) => None,
        };
    }

    if let Some(register) = any.downcast_ref::<RegisterBox>() {
        return match register {
            RegisterBox::Domain(register) => domain_dataspace_target_with_state(
                &register.object.id,
                dataspace_catalog,
                state_view,
            ),
            RegisterBox::Account(register) => {
                register.object.label.as_ref().map(|alias| alias.dataspace)
            }
            RegisterBox::AssetDefinition(register) => asset_definition_dataspace_target(
                &register.object.id,
                register.object.alias.as_ref(),
                Some(register.object.balance_scope_policy),
                dataspace_catalog,
                state_view,
            ),
            RegisterBox::Trigger(register) => trigger_executable_transaction_dataspace_target(
                register.object.action().executable(),
                dataspace_catalog,
                state_view,
            ),
            RegisterBox::Peer(_) | RegisterBox::Nft(_) | RegisterBox::Role(_) => None,
        };
    }

    if let Some(unregister) = any.downcast_ref::<UnregisterBox>() {
        return match unregister {
            UnregisterBox::Domain(unregister) => domain_dataspace_target_with_state(
                &unregister.object,
                dataspace_catalog,
                state_view,
            ),
            UnregisterBox::AssetDefinition(unregister) => asset_definition_dataspace_target(
                &unregister.object,
                None,
                None,
                dataspace_catalog,
                state_view,
            ),
            UnregisterBox::Peer(_)
            | UnregisterBox::Account(_)
            | UnregisterBox::Nft(_)
            | UnregisterBox::Role(_)
            | UnregisterBox::Trigger(_) => None,
        };
    }

    if let Some(set_key_value) = any.downcast_ref::<SetKeyValueBox>() {
        return match set_key_value {
            SetKeyValueBox::Domain(set) => {
                domain_dataspace_target_with_state(&set.object, dataspace_catalog, state_view)
            }
            SetKeyValueBox::Account(set) => account_dataspace_target(
                state_view.map(StateView::world),
                &set.object,
                state_view.map(state_view_ledger_time_ms),
            ),
            SetKeyValueBox::AssetDefinition(set) => asset_definition_dataspace_target(
                &set.object,
                None,
                None,
                dataspace_catalog,
                state_view,
            ),
            SetKeyValueBox::Nft(_) | SetKeyValueBox::Trigger(_) => None,
        };
    }

    if let Some(remove_key_value) = any.downcast_ref::<RemoveKeyValueBox>() {
        return match remove_key_value {
            RemoveKeyValueBox::Domain(remove) => {
                domain_dataspace_target_with_state(&remove.object, dataspace_catalog, state_view)
            }
            RemoveKeyValueBox::Account(remove) => account_dataspace_target(
                state_view.map(StateView::world),
                &remove.object,
                state_view.map(state_view_ledger_time_ms),
            ),
            RemoveKeyValueBox::AssetDefinition(remove) => asset_definition_dataspace_target(
                &remove.object,
                None,
                None,
                dataspace_catalog,
                state_view,
            ),
            RemoveKeyValueBox::Nft(_) | RemoveKeyValueBox::Trigger(_) => None,
        };
    }

    if let Some(transfer) = any.downcast_ref::<TransferBox>() {
        return match transfer {
            TransferBox::Domain(transfer) => {
                domain_dataspace_target_with_state(&transfer.object, dataspace_catalog, state_view)
            }
            TransferBox::AssetDefinition(transfer) => asset_definition_dataspace_target(
                &transfer.object,
                None,
                None,
                dataspace_catalog,
                state_view,
            ),
            TransferBox::Asset(transfer) => asset_balance_operation_dataspace_target(
                asset_balance_definition_route_target(
                    &transfer.source.definition,
                    dataspace_catalog,
                    state_view,
                ),
                asset_id_explicit_dataspace_target(&transfer.source),
                [
                    account_dataspace_target(
                        state_view.map(StateView::world),
                        &transfer.source.account,
                        state_view.map(state_view_ledger_time_ms),
                    ),
                    account_dataspace_target(
                        state_view.map(StateView::world),
                        &transfer.destination,
                        state_view.map(state_view_ledger_time_ms),
                    ),
                ],
            ),
            TransferBox::Nft(_) => None,
        };
    }

    if let Some(mint) = any.downcast_ref::<MintBox>() {
        return match mint {
            MintBox::Asset(mint) => asset_balance_operation_dataspace_target(
                asset_balance_definition_route_target(
                    &mint.destination.definition,
                    dataspace_catalog,
                    state_view,
                ),
                asset_id_explicit_dataspace_target(&mint.destination),
                [account_dataspace_target(
                    state_view.map(StateView::world),
                    &mint.destination.account,
                    state_view.map(state_view_ledger_time_ms),
                )],
            ),
            MintBox::TriggerRepetitions(_) => None,
        };
    }

    if let Some(burn) = any.downcast_ref::<BurnBox>() {
        return match burn {
            BurnBox::Asset(burn) => asset_balance_operation_dataspace_target(
                asset_balance_definition_route_target(
                    &burn.destination.definition,
                    dataspace_catalog,
                    state_view,
                ),
                asset_id_explicit_dataspace_target(&burn.destination),
                [account_dataspace_target(
                    state_view.map(StateView::world),
                    &burn.destination.account,
                    state_view.map(state_view_ledger_time_ms),
                )],
            ),
            BurnBox::TriggerRepetitions(_) => None,
        };
    }

    if let Some(set_policy) = any.downcast_ref::<SetAssetDefinitionBalancePolicy>() {
        return asset_definition_dataspace_target(
            &set_policy.asset_definition_id,
            None,
            None,
            dataspace_catalog,
            state_view,
        );
    }

    if let Some(register_zk_asset) = any.downcast_ref::<RegisterZkAsset>() {
        return asset_balance_definition_dataspace_target(
            &register_zk_asset.asset,
            dataspace_catalog,
            state_view,
        );
    }

    if let Some(schedule_transition) = any.downcast_ref::<ScheduleConfidentialPolicyTransition>() {
        return asset_balance_definition_dataspace_target(
            &schedule_transition.asset,
            dataspace_catalog,
            state_view,
        );
    }

    if let Some(cancel_transition) = any.downcast_ref::<CancelConfidentialPolicyTransition>() {
        return asset_balance_definition_dataspace_target(
            &cancel_transition.asset,
            dataspace_catalog,
            state_view,
        );
    }

    if let Some(shield) = any.downcast_ref::<Shield>() {
        return zk_asset_operation_dataspace_target(
            &shield.asset,
            [account_dataspace_target(
                state_view.map(StateView::world),
                &shield.from,
                state_view.map(state_view_ledger_time_ms),
            )],
            dataspace_catalog,
            state_view,
        );
    }

    if let Some(transfer) = any.downcast_ref::<ZkTransfer>() {
        return asset_balance_definition_dataspace_target(
            &transfer.asset,
            dataspace_catalog,
            state_view,
        );
    }

    if let Some(unshield) = any.downcast_ref::<Unshield>() {
        return zk_asset_operation_dataspace_target(
            &unshield.asset,
            [account_dataspace_target(
                state_view.map(StateView::world),
                &unshield.to,
                state_view.map(state_view_ledger_time_ms),
            )],
            dataspace_catalog,
            state_view,
        );
    }

    if let Some(publish) = any.downcast_ref::<PublishMusubiRelease>() {
        return musubi_package_dataspace_target_with_state(
            &publish.release.package.package,
            dataspace_catalog,
            state_view,
        );
    }

    if let Some(yank) = any.downcast_ref::<YankMusubiRelease>() {
        return musubi_package_dataspace_target_with_state(
            &yank.package.package,
            dataspace_catalog,
            state_view,
        );
    }

    if let Some(set_alias) = any.downcast_ref::<SetMusubiShortAlias>() {
        return musubi_package_dataspace_target_with_state(
            &set_alias.alias.target,
            dataspace_catalog,
            state_view,
        );
    }

    if let Some(assert_release) = any.downcast_ref::<AssertMusubiReleaseExists>() {
        return musubi_package_dataspace_target_with_state(
            &assert_release.package,
            dataspace_catalog,
            state_view,
        );
    }

    if let Some(asset_definition_id) = confidential_asset_definition_target(any) {
        return asset_definition_dataspace_target(
            asset_definition_id,
            None,
            None,
            dataspace_catalog,
            state_view,
        );
    }

    None
}

fn instruction_transaction_dataspace_target_with_world<W: WorldReadOnly>(
    instruction: &dyn Instruction,
    dataspace_catalog: Option<&DataSpaceCatalog>,
    world: &W,
    ledger_time_ms: Option<u64>,
) -> Option<DataSpaceId> {
    let any = instruction.as_any();

    if let Some(dataspace_id) = explicit_instruction_dataspace_target(any) {
        return Some(dataspace_id);
    }
    if let Some(primary) =
        any.downcast_ref::<iroha_data_model::isi::alias_setup::CompareAndSetPrimaryAccountAlias>()
    {
        return compare_and_set_primary_account_alias_dataspace_target(primary)
            .or_else(|| account_dataspace_target(Some(world), &primary.account, ledger_time_ms));
    }

    if let Some(multisig) = multisig_instruction(instruction) {
        return match &multisig {
            MultisigInstructionBox::Propose(propose) => {
                multisig_propose_transaction_dataspace_target_with_world(
                    propose,
                    dataspace_catalog,
                    world,
                    ledger_time_ms,
                )
            }
            MultisigInstructionBox::Approve(approve) => {
                multisig_approve_transaction_dataspace_target_with_world(
                    approve,
                    dataspace_catalog,
                    world,
                    ledger_time_ms,
                )
            }
            MultisigInstructionBox::Register(_) | MultisigInstructionBox::Cancel(_) => None,
        };
    }

    if let Some(propose) = any.downcast_ref::<MultisigPropose>() {
        return multisig_propose_transaction_dataspace_target_with_world(
            propose,
            dataspace_catalog,
            world,
            ledger_time_ms,
        );
    }

    if let Some(approve) = any.downcast_ref::<MultisigApprove>() {
        return multisig_approve_transaction_dataspace_target_with_world(
            approve,
            dataspace_catalog,
            world,
            ledger_time_ms,
        );
    }

    if let Some(grant) = any.downcast_ref::<GrantBox>() {
        return match grant {
            GrantBox::Permission(grant) => dataspace_scoped_permission_target_with_world(
                &grant.object,
                dataspace_catalog,
                world,
                ledger_time_ms,
            )
            .or_else(|| account_dataspace_target(Some(world), &grant.destination, ledger_time_ms)),
            GrantBox::RolePermission(grant) => dataspace_scoped_permission_target_with_world(
                &grant.object,
                dataspace_catalog,
                world,
                ledger_time_ms,
            ),
            GrantBox::Role(_) => None,
        };
    }

    if let Some(revoke) = any.downcast_ref::<RevokeBox>() {
        return match revoke {
            RevokeBox::Permission(revoke) => dataspace_scoped_permission_target_with_world(
                &revoke.object,
                dataspace_catalog,
                world,
                ledger_time_ms,
            )
            .or_else(|| account_dataspace_target(Some(world), &revoke.destination, ledger_time_ms)),
            RevokeBox::RolePermission(revoke) => dataspace_scoped_permission_target_with_world(
                &revoke.object,
                dataspace_catalog,
                world,
                ledger_time_ms,
            ),
            RevokeBox::Role(_) => None,
        };
    }

    if let Some(register) = any.downcast_ref::<RegisterBox>() {
        return match register {
            RegisterBox::Domain(register) => domain_dataspace_target_with_world(
                &register.object.id,
                dataspace_catalog,
                world,
                ledger_time_ms,
            ),
            RegisterBox::Account(register) => {
                register.object.label.as_ref().map(|alias| alias.dataspace)
            }
            RegisterBox::AssetDefinition(register) => asset_definition_dataspace_target_with_world(
                &register.object.id,
                register.object.alias.as_ref(),
                Some(register.object.balance_scope_policy),
                dataspace_catalog,
                world,
                ledger_time_ms,
            ),
            RegisterBox::Trigger(register) => {
                trigger_executable_transaction_dataspace_target_with_world(
                    register.object.action().executable(),
                    dataspace_catalog,
                    world,
                    ledger_time_ms,
                )
            }
            RegisterBox::Peer(_) | RegisterBox::Nft(_) | RegisterBox::Role(_) => None,
        };
    }

    if let Some(unregister) = any.downcast_ref::<UnregisterBox>() {
        return match unregister {
            UnregisterBox::Domain(unregister) => domain_dataspace_target_with_world(
                &unregister.object,
                dataspace_catalog,
                world,
                ledger_time_ms,
            ),
            UnregisterBox::AssetDefinition(unregister) => {
                asset_definition_dataspace_target_with_world(
                    &unregister.object,
                    None,
                    None,
                    dataspace_catalog,
                    world,
                    ledger_time_ms,
                )
            }
            UnregisterBox::Peer(_)
            | UnregisterBox::Account(_)
            | UnregisterBox::Nft(_)
            | UnregisterBox::Role(_)
            | UnregisterBox::Trigger(_) => None,
        };
    }

    if let Some(set_key_value) = any.downcast_ref::<SetKeyValueBox>() {
        return match set_key_value {
            SetKeyValueBox::Domain(set) => domain_dataspace_target_with_world(
                &set.object,
                dataspace_catalog,
                world,
                ledger_time_ms,
            ),
            SetKeyValueBox::Account(set) => {
                account_dataspace_target(Some(world), &set.object, ledger_time_ms)
            }
            SetKeyValueBox::AssetDefinition(set) => asset_definition_dataspace_target_with_world(
                &set.object,
                None,
                None,
                dataspace_catalog,
                world,
                ledger_time_ms,
            ),
            SetKeyValueBox::Nft(_) | SetKeyValueBox::Trigger(_) => None,
        };
    }

    if let Some(remove_key_value) = any.downcast_ref::<RemoveKeyValueBox>() {
        return match remove_key_value {
            RemoveKeyValueBox::Domain(remove) => domain_dataspace_target_with_world(
                &remove.object,
                dataspace_catalog,
                world,
                ledger_time_ms,
            ),
            RemoveKeyValueBox::Account(remove) => {
                account_dataspace_target(Some(world), &remove.object, ledger_time_ms)
            }
            RemoveKeyValueBox::AssetDefinition(remove) => {
                asset_definition_dataspace_target_with_world(
                    &remove.object,
                    None,
                    None,
                    dataspace_catalog,
                    world,
                    ledger_time_ms,
                )
            }
            RemoveKeyValueBox::Nft(_) | RemoveKeyValueBox::Trigger(_) => None,
        };
    }

    if let Some(transfer) = any.downcast_ref::<TransferBox>() {
        return match transfer {
            TransferBox::Domain(transfer) => domain_dataspace_target_with_world(
                &transfer.object,
                dataspace_catalog,
                world,
                ledger_time_ms,
            ),
            TransferBox::AssetDefinition(transfer) => asset_definition_dataspace_target_with_world(
                &transfer.object,
                None,
                None,
                dataspace_catalog,
                world,
                ledger_time_ms,
            ),
            TransferBox::Asset(transfer) => asset_balance_operation_dataspace_target(
                asset_balance_definition_route_target_with_world(
                    &transfer.source.definition,
                    dataspace_catalog,
                    world,
                    ledger_time_ms,
                ),
                asset_id_explicit_dataspace_target(&transfer.source),
                [
                    account_dataspace_target(Some(world), &transfer.source.account, ledger_time_ms),
                    account_dataspace_target(Some(world), &transfer.destination, ledger_time_ms),
                ],
            ),
            TransferBox::Nft(_) => None,
        };
    }

    if let Some(mint) = any.downcast_ref::<MintBox>() {
        return match mint {
            MintBox::Asset(mint) => asset_balance_operation_dataspace_target(
                asset_balance_definition_route_target_with_world(
                    &mint.destination.definition,
                    dataspace_catalog,
                    world,
                    ledger_time_ms,
                ),
                asset_id_explicit_dataspace_target(&mint.destination),
                [account_dataspace_target(
                    Some(world),
                    &mint.destination.account,
                    ledger_time_ms,
                )],
            ),
            MintBox::TriggerRepetitions(_) => None,
        };
    }

    if let Some(burn) = any.downcast_ref::<BurnBox>() {
        return match burn {
            BurnBox::Asset(burn) => asset_balance_operation_dataspace_target(
                asset_balance_definition_route_target_with_world(
                    &burn.destination.definition,
                    dataspace_catalog,
                    world,
                    ledger_time_ms,
                ),
                asset_id_explicit_dataspace_target(&burn.destination),
                [account_dataspace_target(
                    Some(world),
                    &burn.destination.account,
                    ledger_time_ms,
                )],
            ),
            BurnBox::TriggerRepetitions(_) => None,
        };
    }

    if let Some(set_policy) = any.downcast_ref::<SetAssetDefinitionBalancePolicy>() {
        return asset_definition_dataspace_target_with_world(
            &set_policy.asset_definition_id,
            None,
            None,
            dataspace_catalog,
            world,
            ledger_time_ms,
        );
    }

    if let Some(register_zk_asset) = any.downcast_ref::<RegisterZkAsset>() {
        return asset_balance_definition_dataspace_target_with_world(
            &register_zk_asset.asset,
            dataspace_catalog,
            world,
            ledger_time_ms,
        );
    }

    if let Some(schedule_transition) = any.downcast_ref::<ScheduleConfidentialPolicyTransition>() {
        return asset_balance_definition_dataspace_target_with_world(
            &schedule_transition.asset,
            dataspace_catalog,
            world,
            ledger_time_ms,
        );
    }

    if let Some(cancel_transition) = any.downcast_ref::<CancelConfidentialPolicyTransition>() {
        return asset_balance_definition_dataspace_target_with_world(
            &cancel_transition.asset,
            dataspace_catalog,
            world,
            ledger_time_ms,
        );
    }

    if let Some(shield) = any.downcast_ref::<Shield>() {
        return zk_asset_operation_dataspace_target_with_world(
            &shield.asset,
            [account_dataspace_target(
                Some(world),
                &shield.from,
                ledger_time_ms,
            )],
            dataspace_catalog,
            world,
            ledger_time_ms,
        );
    }

    if let Some(transfer) = any.downcast_ref::<ZkTransfer>() {
        return asset_balance_definition_dataspace_target_with_world(
            &transfer.asset,
            dataspace_catalog,
            world,
            ledger_time_ms,
        );
    }

    if let Some(unshield) = any.downcast_ref::<Unshield>() {
        return zk_asset_operation_dataspace_target_with_world(
            &unshield.asset,
            [account_dataspace_target(
                Some(world),
                &unshield.to,
                ledger_time_ms,
            )],
            dataspace_catalog,
            world,
            ledger_time_ms,
        );
    }

    if let Some(publish) = any.downcast_ref::<PublishMusubiRelease>() {
        return musubi_package_dataspace_target_with_world(
            &publish.release.package.package,
            dataspace_catalog,
            world,
            ledger_time_ms,
        );
    }

    if let Some(yank) = any.downcast_ref::<YankMusubiRelease>() {
        return musubi_package_dataspace_target_with_world(
            &yank.package.package,
            dataspace_catalog,
            world,
            ledger_time_ms,
        );
    }

    if let Some(set_alias) = any.downcast_ref::<SetMusubiShortAlias>() {
        return musubi_package_dataspace_target_with_world(
            &set_alias.alias.target,
            dataspace_catalog,
            world,
            ledger_time_ms,
        );
    }

    if let Some(assert_release) = any.downcast_ref::<AssertMusubiReleaseExists>() {
        return musubi_package_dataspace_target_with_world(
            &assert_release.package,
            dataspace_catalog,
            world,
            ledger_time_ms,
        );
    }

    if let Some(asset_definition_id) = confidential_asset_definition_target(any) {
        return asset_definition_dataspace_target_with_world(
            asset_definition_id,
            None,
            None,
            dataspace_catalog,
            world,
            ledger_time_ms,
        );
    }

    None
}

fn multisig_instruction(instruction: &dyn Instruction) -> Option<MultisigInstructionBox> {
    let any = instruction.as_any();
    if let Some(multisig) = instruction
        .as_any()
        .downcast_ref::<MultisigInstructionBox>()
    {
        return Some(multisig.clone());
    }
    if let Some(propose) = any.downcast_ref::<MultisigPropose>() {
        return Some(MultisigInstructionBox::Propose(propose.clone()));
    }
    if let Some(approve) = any.downcast_ref::<MultisigApprove>() {
        return Some(MultisigInstructionBox::Approve(approve.clone()));
    }
    any.downcast_ref::<CustomInstruction>().and_then(|custom| {
        MultisigInstructionBox::try_from(custom.payload())
            .ok()
            .or_else(|| {
                custom
                    .payload()
                    .try_into_any_norito::<MultisigPropose>()
                    .ok()
                    .map(MultisigInstructionBox::Propose)
            })
            .or_else(|| {
                custom
                    .payload()
                    .try_into_any_norito::<MultisigApprove>()
                    .ok()
                    .map(MultisigInstructionBox::Approve)
            })
    })
}

fn multisig_proposal_state_key(
    multisig_account: &AccountId,
    instructions_hash: &HashOf<Vec<InstructionBox>>,
) -> StatePath {
    const DELIMITER: char = '/';
    const MULTISIG: &str = "multisig";
    const MULTISIG_PROPOSAL_STATE: &str = "proposal";

    StatePath::from_str(&format!(
        "{MULTISIG}{DELIMITER}{MULTISIG_PROPOSAL_STATE}{DELIMITER}{}{DELIMITER}{}",
        HashOf::new(multisig_account),
        instructions_hash
    ))
    .expect("multisig proposal state path must be valid")
}

fn multisig_proposal_state<W: WorldReadOnly>(
    world: &W,
    multisig_account: &AccountId,
    instructions_hash: &HashOf<Vec<InstructionBox>>,
) -> Option<MultisigProposalState> {
    let key = multisig_proposal_state_key(multisig_account, instructions_hash);
    let bytes = world.smart_contract_state().get(&key)?;
    norito::decode_from_bytes::<MultisigProposalState>(bytes).ok()
}

fn extend_instruction_concrete_dataspace_targets(
    targets: &mut BTreeSet<DataSpaceId>,
    instruction: &dyn Instruction,
    dataspace_catalog: Option<&DataSpaceCatalog>,
    state_view: Option<&StateView<'_>>,
) {
    if let Some(nested_targets) =
        deferred_instruction_concrete_dataspace_targets(instruction, dataspace_catalog, state_view)
        && !nested_targets.is_empty()
    {
        targets.extend(nested_targets);
        return;
    }

    if let Some(target) =
        instruction_transaction_dataspace_target(instruction, dataspace_catalog, state_view)
    {
        targets.insert(target);
    }
}

fn trigger_executable_concrete_dataspace_targets(
    executable: &Executable,
    dataspace_catalog: Option<&DataSpaceCatalog>,
    state_view: Option<&StateView<'_>>,
) -> BTreeSet<DataSpaceId> {
    let mut targets = BTreeSet::new();
    match executable {
        Executable::ContractCall(call) => {
            if let Some(target) = contract_address_dataspace_target(&call.contract_address) {
                targets.insert(target);
            }
        }
        Executable::Instructions(instructions) => {
            for instruction in instructions {
                extend_instruction_concrete_dataspace_targets(
                    &mut targets,
                    &**instruction,
                    dataspace_catalog,
                    state_view,
                );
            }
        }
        Executable::Batch(items) => {
            for item in items {
                match item {
                    ExecutableBatchItem::Instruction(instruction) => {
                        extend_instruction_concrete_dataspace_targets(
                            &mut targets,
                            &**instruction,
                            dataspace_catalog,
                            state_view,
                        );
                    }
                    ExecutableBatchItem::ContractCall(call) => {
                        if let Some(target) =
                            contract_address_dataspace_target(&call.contract_address)
                        {
                            targets.insert(target);
                        }
                    }
                }
            }
        }
        Executable::Ivm(_) => {}
        Executable::IvmProved(proved) => {
            for instruction in &proved.overlay {
                extend_instruction_concrete_dataspace_targets(
                    &mut targets,
                    &**instruction,
                    dataspace_catalog,
                    state_view,
                );
            }
        }
    }
    targets
}

fn deferred_instruction_concrete_dataspace_targets(
    instruction: &dyn Instruction,
    dataspace_catalog: Option<&DataSpaceCatalog>,
    state_view: Option<&StateView<'_>>,
) -> Option<BTreeSet<DataSpaceId>> {
    if let Some(primary) = instruction
        .as_any()
        .downcast_ref::<iroha_data_model::isi::alias_setup::CompareAndSetPrimaryAccountAlias>(
    ) {
        return Some(compare_and_set_primary_account_alias_dataspace_targets(
            primary,
        ));
    }

    if let Some(multisig) = multisig_instruction(instruction) {
        return match &multisig {
            MultisigInstructionBox::Propose(propose) => {
                let mut targets = BTreeSet::new();
                for nested in &propose.instructions {
                    extend_instruction_concrete_dataspace_targets(
                        &mut targets,
                        &**nested,
                        dataspace_catalog,
                        state_view,
                    );
                }
                Some(targets)
            }
            MultisigInstructionBox::Approve(approve) => {
                let mut targets = BTreeSet::new();
                if let Some(proposal) = state_view.and_then(|view| {
                    multisig_proposal_state(
                        view.world(),
                        &approve.account,
                        &approve.instructions_hash,
                    )
                }) {
                    for nested in &proposal.instructions {
                        extend_instruction_concrete_dataspace_targets(
                            &mut targets,
                            &**nested,
                            dataspace_catalog,
                            state_view,
                        );
                    }
                }
                Some(targets)
            }
            MultisigInstructionBox::Register(_) | MultisigInstructionBox::Cancel(_) => None,
        };
    }

    let register = instruction.as_any().downcast_ref::<RegisterBox>()?;
    let RegisterBox::Trigger(register) = register else {
        return None;
    };
    Some(trigger_executable_concrete_dataspace_targets(
        register.object.action().executable(),
        dataspace_catalog,
        state_view,
    ))
}

fn extend_instruction_concrete_dataspace_targets_with_world<W: WorldReadOnly>(
    targets: &mut BTreeSet<DataSpaceId>,
    instruction: &dyn Instruction,
    dataspace_catalog: Option<&DataSpaceCatalog>,
    world: &W,
    ledger_time_ms: Option<u64>,
) {
    if let Some(nested_targets) = deferred_instruction_concrete_dataspace_targets_with_world(
        instruction,
        dataspace_catalog,
        world,
        ledger_time_ms,
    ) && !nested_targets.is_empty()
    {
        targets.extend(nested_targets);
        return;
    }

    if let Some(target) = instruction_transaction_dataspace_target_with_world(
        instruction,
        dataspace_catalog,
        world,
        ledger_time_ms,
    ) {
        targets.insert(target);
    }
}

fn trigger_executable_concrete_dataspace_targets_with_world<W: WorldReadOnly>(
    executable: &Executable,
    dataspace_catalog: Option<&DataSpaceCatalog>,
    world: &W,
    ledger_time_ms: Option<u64>,
) -> BTreeSet<DataSpaceId> {
    let mut targets = BTreeSet::new();
    match executable {
        Executable::ContractCall(call) => {
            if let Some(target) = contract_address_dataspace_target(&call.contract_address) {
                targets.insert(target);
            }
        }
        Executable::Instructions(instructions) => {
            for instruction in instructions {
                extend_instruction_concrete_dataspace_targets_with_world(
                    &mut targets,
                    &**instruction,
                    dataspace_catalog,
                    world,
                    ledger_time_ms,
                );
            }
        }
        Executable::Batch(items) => {
            for item in items {
                match item {
                    ExecutableBatchItem::Instruction(instruction) => {
                        extend_instruction_concrete_dataspace_targets_with_world(
                            &mut targets,
                            &**instruction,
                            dataspace_catalog,
                            world,
                            ledger_time_ms,
                        );
                    }
                    ExecutableBatchItem::ContractCall(call) => {
                        if let Some(target) =
                            contract_address_dataspace_target(&call.contract_address)
                        {
                            targets.insert(target);
                        }
                    }
                }
            }
        }
        Executable::Ivm(_) => {}
        Executable::IvmProved(proved) => {
            for instruction in &proved.overlay {
                extend_instruction_concrete_dataspace_targets_with_world(
                    &mut targets,
                    &**instruction,
                    dataspace_catalog,
                    world,
                    ledger_time_ms,
                );
            }
        }
    }
    targets
}

fn deferred_instruction_concrete_dataspace_targets_with_world<W: WorldReadOnly>(
    instruction: &dyn Instruction,
    dataspace_catalog: Option<&DataSpaceCatalog>,
    world: &W,
    ledger_time_ms: Option<u64>,
) -> Option<BTreeSet<DataSpaceId>> {
    if let Some(primary) = instruction
        .as_any()
        .downcast_ref::<iroha_data_model::isi::alias_setup::CompareAndSetPrimaryAccountAlias>(
    ) {
        return Some(compare_and_set_primary_account_alias_dataspace_targets(
            primary,
        ));
    }

    if let Some(multisig) = multisig_instruction(instruction) {
        let instructions = match &multisig {
            MultisigInstructionBox::Propose(propose) => Some(propose.instructions.clone()),
            MultisigInstructionBox::Approve(approve) => {
                multisig_proposal_state(world, &approve.account, &approve.instructions_hash)
                    .map(|proposal| proposal.instructions)
            }
            MultisigInstructionBox::Register(_) | MultisigInstructionBox::Cancel(_) => None,
        };

        return match instructions {
            Some(instructions) => {
                let mut targets = BTreeSet::new();
                for nested in &instructions {
                    extend_instruction_concrete_dataspace_targets_with_world(
                        &mut targets,
                        &**nested,
                        dataspace_catalog,
                        world,
                        ledger_time_ms,
                    );
                }
                Some(targets)
            }
            None => match multisig {
                MultisigInstructionBox::Approve(_) => Some(BTreeSet::new()),
                MultisigInstructionBox::Propose(_)
                | MultisigInstructionBox::Register(_)
                | MultisigInstructionBox::Cancel(_) => None,
            },
        };
    }

    let register = instruction.as_any().downcast_ref::<RegisterBox>()?;
    let RegisterBox::Trigger(register) = register else {
        return None;
    };
    Some(trigger_executable_concrete_dataspace_targets_with_world(
        register.object.action().executable(),
        dataspace_catalog,
        world,
        ledger_time_ms,
    ))
}

fn same_transaction_multisig_proposal_targets(
    instructions: &[&InstructionBox],
    dataspace_catalog: Option<&DataSpaceCatalog>,
    state_view: Option<&StateView<'_>>,
) -> Vec<SameTransactionMultisigProposalTarget> {
    instructions
        .iter()
        .copied()
        .filter_map(|instruction| match multisig_instruction(&**instruction)? {
            MultisigInstructionBox::Propose(propose) => {
                let dataspace_id = multisig_propose_transaction_dataspace_target(
                    &propose,
                    dataspace_catalog,
                    state_view,
                );
                let mut concrete_dataspaces = BTreeSet::new();
                for nested in &propose.instructions {
                    extend_instruction_concrete_dataspace_targets(
                        &mut concrete_dataspaces,
                        &**nested,
                        dataspace_catalog,
                        state_view,
                    );
                }
                let requires_universal_coordinator = propose.instructions.iter().any(|nested| {
                    instruction_transaction_target_requires_universal_coordinator(
                        &**nested,
                        dataspace_catalog,
                        state_view,
                    )
                });
                Some(SameTransactionMultisigProposalTarget {
                    account: propose.account,
                    instructions_hash: HashOf::new(&propose.instructions),
                    dataspace_id,
                    concrete_dataspaces,
                    requires_universal_coordinator,
                })
            }
            MultisigInstructionBox::Approve(_)
            | MultisigInstructionBox::Register(_)
            | MultisigInstructionBox::Cancel(_) => None,
        })
        .collect()
}

fn same_transaction_multisig_proposal_targets_with_world<W: WorldReadOnly>(
    instructions: &[&InstructionBox],
    dataspace_catalog: Option<&DataSpaceCatalog>,
    world: &W,
    ledger_time_ms: Option<u64>,
) -> Vec<SameTransactionMultisigProposalTarget> {
    instructions
        .iter()
        .copied()
        .filter_map(|instruction| match multisig_instruction(&**instruction)? {
            MultisigInstructionBox::Propose(propose) => {
                let dataspace_id = multisig_propose_transaction_dataspace_target_with_world(
                    &propose,
                    dataspace_catalog,
                    world,
                    ledger_time_ms,
                );
                let mut concrete_dataspaces = BTreeSet::new();
                for nested in &propose.instructions {
                    extend_instruction_concrete_dataspace_targets_with_world(
                        &mut concrete_dataspaces,
                        &**nested,
                        dataspace_catalog,
                        world,
                        ledger_time_ms,
                    );
                }
                let requires_universal_coordinator = propose.instructions.iter().any(|nested| {
                    instruction_transaction_target_requires_universal_coordinator_with_world(
                        &**nested,
                        dataspace_catalog,
                        world,
                        ledger_time_ms,
                    )
                });
                Some(SameTransactionMultisigProposalTarget {
                    account: propose.account,
                    instructions_hash: HashOf::new(&propose.instructions),
                    dataspace_id,
                    concrete_dataspaces,
                    requires_universal_coordinator,
                })
            }
            MultisigInstructionBox::Approve(_)
            | MultisigInstructionBox::Register(_)
            | MultisigInstructionBox::Cancel(_) => None,
        })
        .collect()
}

fn same_transaction_multisig_approve_route_target<'a>(
    proposals: &'a [SameTransactionMultisigProposalTarget],
    instruction: &dyn Instruction,
) -> Option<&'a SameTransactionMultisigProposalTarget> {
    let approve = match multisig_instruction(instruction)? {
        MultisigInstructionBox::Approve(approve) => approve,
        MultisigInstructionBox::Propose(_)
        | MultisigInstructionBox::Register(_)
        | MultisigInstructionBox::Cancel(_) => return None,
    };
    proposals.iter().find(|proposal| {
        proposal.account == approve.account
            && proposal.instructions_hash == approve.instructions_hash
    })
}

fn multisig_propose_transaction_dataspace_target(
    propose: &MultisigPropose,
    dataspace_catalog: Option<&DataSpaceCatalog>,
    state_view: Option<&StateView<'_>>,
) -> Option<DataSpaceId> {
    merge_instruction_dataspace_targets(propose.instructions.iter().map(|instruction| {
        instruction_transaction_dataspace_target(&**instruction, dataspace_catalog, state_view)
    }))
    .or_else(|| {
        account_dataspace_target(
            state_view.map(StateView::world),
            &propose.account,
            state_view.map(state_view_ledger_time_ms),
        )
    })
}

fn multisig_approve_transaction_dataspace_target(
    approve: &MultisigApprove,
    dataspace_catalog: Option<&DataSpaceCatalog>,
    state_view: Option<&StateView<'_>>,
) -> Option<DataSpaceId> {
    let world = state_view.map(StateView::world)?;
    multisig_proposal_state(world, &approve.account, &approve.instructions_hash)
        .and_then(|proposal_state| {
            merge_instruction_dataspace_targets(proposal_state.instructions.iter().map(
                |instruction| {
                    instruction_transaction_dataspace_target(
                        &**instruction,
                        dataspace_catalog,
                        state_view,
                    )
                },
            ))
        })
        .or_else(|| {
            account_dataspace_target(
                Some(world),
                &approve.account,
                state_view.map(state_view_ledger_time_ms),
            )
        })
}

fn multisig_approve_transaction_dataspace_target_with_world<W: WorldReadOnly>(
    approve: &MultisigApprove,
    dataspace_catalog: Option<&DataSpaceCatalog>,
    world: &W,
    ledger_time_ms: Option<u64>,
) -> Option<DataSpaceId> {
    multisig_proposal_state(world, &approve.account, &approve.instructions_hash)
        .and_then(|proposal_state| {
            merge_instruction_dataspace_targets(proposal_state.instructions.iter().map(
                |instruction| {
                    instruction_transaction_dataspace_target_with_world(
                        &**instruction,
                        dataspace_catalog,
                        world,
                        ledger_time_ms,
                    )
                },
            ))
        })
        .or_else(|| account_dataspace_target(Some(world), &approve.account, ledger_time_ms))
}

fn multisig_propose_transaction_dataspace_target_with_world<W: WorldReadOnly>(
    propose: &MultisigPropose,
    dataspace_catalog: Option<&DataSpaceCatalog>,
    world: &W,
    ledger_time_ms: Option<u64>,
) -> Option<DataSpaceId> {
    merge_instruction_dataspace_targets(propose.instructions.iter().map(|instruction| {
        instruction_transaction_dataspace_target_with_world(
            &**instruction,
            dataspace_catalog,
            world,
            ledger_time_ms,
        )
    }))
    .or_else(|| account_dataspace_target(Some(world), &propose.account, ledger_time_ms))
}

fn confidential_asset_definition_target(any: &dyn std::any::Any) -> Option<&AssetDefinitionId> {
    if let Some(topup) = any.downcast_ref::<TopUpKagemushaRecursiveV4>() {
        return Some(topup.request.asset.definition());
    }
    if let Some(redeem) = any.downcast_ref::<RedeemKagemushaRecursiveV4>() {
        return Some(&redeem.request.bundle.statement.asset);
    }
    privacy_transfer_asset_definition_target(any)
}

fn privacy_transfer_asset_definition_target(any: &dyn std::any::Any) -> Option<&AssetDefinitionId> {
    if let Some(shield) = any.downcast_ref::<Shield>() {
        return Some(&shield.asset);
    }
    if let Some(transfer) = any.downcast_ref::<ZkTransfer>() {
        return Some(&transfer.asset);
    }
    if let Some(unshield) = any.downcast_ref::<Unshield>() {
        return Some(&unshield.asset);
    }
    None
}

fn zk_policy_asset_definition_target(any: &dyn std::any::Any) -> Option<&AssetDefinitionId> {
    if let Some(register) = any.downcast_ref::<RegisterZkAsset>() {
        return Some(&register.asset);
    }
    if let Some(schedule) = any.downcast_ref::<ScheduleConfidentialPolicyTransition>() {
        return Some(&schedule.asset);
    }
    if let Some(cancel) = any.downcast_ref::<CancelConfidentialPolicyTransition>() {
        return Some(&cancel.asset);
    }
    privacy_transfer_asset_definition_target(any)
}

fn explicit_instruction_dataspace_target(any: &dyn std::any::Any) -> Option<DataSpaceId> {
    if let Some(ensure) = any.downcast_ref::<iroha_data_model::isi::alias_setup::EnsureAlias>() {
        return Some(ensure.intent.target().dataspace_id());
    }
    if let Some(renew) = any.downcast_ref::<iroha_data_model::isi::alias_setup::RenewAliasLease>() {
        return Some(renew.target.dataspace_id());
    }
    if let Some(configure) =
        any.downcast_ref::<iroha_data_model::isi::alias_setup::ConfigureAliasAutoRenew>()
    {
        return Some(configure.target.dataspace_id());
    }
    if let Some(rebind) =
        any.downcast_ref::<iroha_data_model::isi::alias_setup::RebindAccountAlias>()
    {
        return Some(rebind.alias.dataspace_id);
    }
    if let Some(publish) = any.downcast_ref::<PublishSpaceDirectoryManifest>() {
        return Some(publish.manifest.dataspace);
    }
    if let Some(revoke) = any.downcast_ref::<RevokeSpaceDirectoryManifest>() {
        return Some(revoke.dataspace);
    }
    if let Some(expire) = any.downcast_ref::<ExpireSpaceDirectoryManifest>() {
        return Some(expire.dataspace);
    }
    if let Some(activate) = any.downcast_ref::<ActivateContractInstance>() {
        return contract_address_dataspace_target(&activate.contract_address);
    }
    if let Some(commit) = any.downcast_ref::<CommitContractDeployment>() {
        return contract_address_dataspace_target(&commit.contract_address);
    }
    if let Some(deactivate) = any.downcast_ref::<DeactivateContractInstance>() {
        return contract_address_dataspace_target(&deactivate.contract_address);
    }
    if let Some(set_alias) = any.downcast_ref::<SetContractAlias>() {
        return contract_address_dataspace_target(&set_alias.contract_address);
    }
    None
}

fn asset_value_operation_definition_target(any: &dyn std::any::Any) -> Option<&AssetDefinitionId> {
    if let Some(TransferBox::Asset(transfer)) = any.downcast_ref::<TransferBox>() {
        return Some(&transfer.source.definition);
    }
    if let Some(MintBox::Asset(mint)) = any.downcast_ref::<MintBox>() {
        return Some(&mint.destination.definition);
    }
    if let Some(BurnBox::Asset(burn)) = any.downcast_ref::<BurnBox>() {
        return Some(&burn.destination.definition);
    }
    None
}

fn trigger_executable_requires_universal_coordinator(
    executable: &Executable,
    dataspace_catalog: Option<&DataSpaceCatalog>,
    state_view: Option<&StateView<'_>>,
) -> bool {
    match executable {
        Executable::ContractCall(call) => {
            contract_address_dataspace_target(&call.contract_address)
                == Some(DataSpaceId::UNIVERSAL)
        }
        Executable::Instructions(instructions) => {
            trigger_executable_concrete_dataspace_targets(executable, dataspace_catalog, state_view)
                .len()
                > 1
                || instructions.iter().any(|instruction| {
                    instruction_transaction_target_requires_universal_coordinator(
                        &**instruction,
                        dataspace_catalog,
                        state_view,
                    )
                })
        }
        Executable::Batch(items) => {
            trigger_executable_concrete_dataspace_targets(executable, dataspace_catalog, state_view)
                .len()
                > 1
                || items.iter().any(|item| match item {
                    ExecutableBatchItem::Instruction(instruction) => {
                        instruction_transaction_target_requires_universal_coordinator(
                            &**instruction,
                            dataspace_catalog,
                            state_view,
                        )
                    }
                    ExecutableBatchItem::ContractCall(call) => {
                        contract_address_dataspace_target(&call.contract_address)
                            == Some(DataSpaceId::UNIVERSAL)
                    }
                })
        }
        Executable::Ivm(_) => false,
        Executable::IvmProved(proved) => {
            trigger_executable_concrete_dataspace_targets(executable, dataspace_catalog, state_view)
                .len()
                > 1
                || proved.overlay.iter().any(|instruction| {
                    instruction_transaction_target_requires_universal_coordinator(
                        &**instruction,
                        dataspace_catalog,
                        state_view,
                    )
                })
        }
    }
}

fn trigger_executable_requires_universal_coordinator_with_world<W: WorldReadOnly>(
    executable: &Executable,
    dataspace_catalog: Option<&DataSpaceCatalog>,
    world: &W,
    ledger_time_ms: Option<u64>,
) -> bool {
    match executable {
        Executable::ContractCall(call) => {
            contract_address_dataspace_target(&call.contract_address)
                == Some(DataSpaceId::UNIVERSAL)
        }
        Executable::Instructions(instructions) => {
            trigger_executable_concrete_dataspace_targets_with_world(
                executable,
                dataspace_catalog,
                world,
                ledger_time_ms,
            )
            .len()
                > 1
                || instructions.iter().any(|instruction| {
                    instruction_transaction_target_requires_universal_coordinator_with_world(
                        &**instruction,
                        dataspace_catalog,
                        world,
                        ledger_time_ms,
                    )
                })
        }
        Executable::Batch(items) => {
            trigger_executable_concrete_dataspace_targets_with_world(
                executable,
                dataspace_catalog,
                world,
                ledger_time_ms,
            )
            .len()
                > 1
                || items.iter().any(|item| match item {
                    ExecutableBatchItem::Instruction(instruction) => {
                        instruction_transaction_target_requires_universal_coordinator_with_world(
                            &**instruction,
                            dataspace_catalog,
                            world,
                            ledger_time_ms,
                        )
                    }
                    ExecutableBatchItem::ContractCall(call) => {
                        contract_address_dataspace_target(&call.contract_address)
                            == Some(DataSpaceId::UNIVERSAL)
                    }
                })
        }
        Executable::Ivm(_) => false,
        Executable::IvmProved(proved) => {
            trigger_executable_concrete_dataspace_targets_with_world(
                executable,
                dataspace_catalog,
                world,
                ledger_time_ms,
            )
            .len()
                > 1
                || proved.overlay.iter().any(|instruction| {
                    instruction_transaction_target_requires_universal_coordinator_with_world(
                        &**instruction,
                        dataspace_catalog,
                        world,
                        ledger_time_ms,
                    )
                })
        }
    }
}

fn instruction_transaction_target_requires_universal_coordinator(
    instruction: &dyn Instruction,
    dataspace_catalog: Option<&DataSpaceCatalog>,
    state_view: Option<&StateView<'_>>,
) -> bool {
    let any = instruction.as_any();

    if let Some(multisig) = multisig_instruction(instruction) {
        let instructions = match multisig {
            MultisigInstructionBox::Propose(propose) => Some(propose.instructions),
            MultisigInstructionBox::Approve(approve) => state_view
                .and_then(|view| {
                    multisig_proposal_state(
                        view.world(),
                        &approve.account,
                        &approve.instructions_hash,
                    )
                })
                .map(|proposal| proposal.instructions),
            MultisigInstructionBox::Register(_) | MultisigInstructionBox::Cancel(_) => None,
        };
        let Some(instructions) = instructions else {
            return false;
        };
        let mut concrete_dataspaces = BTreeSet::new();
        for nested in &instructions {
            extend_instruction_concrete_dataspace_targets(
                &mut concrete_dataspaces,
                &**nested,
                dataspace_catalog,
                state_view,
            );
        }
        return concrete_dataspaces.len() > 1
            || instructions.iter().any(|nested| {
                instruction_transaction_target_requires_universal_coordinator(
                    &**nested,
                    dataspace_catalog,
                    state_view,
                )
            });
    }

    if let Some(RegisterBox::Trigger(register)) = any.downcast_ref::<RegisterBox>() {
        return trigger_executable_requires_universal_coordinator(
            register.object.action().executable(),
            dataspace_catalog,
            state_view,
        );
    }

    if let Some(fx) = any.downcast_ref::<SettleFxCorridor>() {
        return fx_corridor_policy_with_state(state_view, &fx.policy_id)
            .is_ok_and(|policy| policy.source_dataspace != policy.destination_dataspace);
    }
    if let Some(SettlementInstructionBox::SettleFxCorridor(fx)) =
        any.downcast_ref::<SettlementInstructionBox>()
    {
        return fx_corridor_policy_with_state(state_view, &fx.policy_id)
            .is_ok_and(|policy| policy.source_dataspace != policy.destination_dataspace);
    }

    if let Some(asset_definition_id) = asset_value_operation_definition_target(any) {
        return asset_balance_definition_route_target(
            asset_definition_id,
            dataspace_catalog,
            state_view,
        )
        .balance_scope_policy
            == Some(AssetBalancePolicy::Global);
    }

    if let Some(asset_definition_id) = zk_policy_asset_definition_target(any) {
        return asset_definition_requires_universal_coordinator(
            asset_definition_id,
            dataspace_catalog,
            state_view,
        );
    }

    false
}

fn instruction_transaction_target_requires_universal_coordinator_with_world<W: WorldReadOnly>(
    instruction: &dyn Instruction,
    dataspace_catalog: Option<&DataSpaceCatalog>,
    world: &W,
    ledger_time_ms: Option<u64>,
) -> bool {
    let any = instruction.as_any();

    if let Some(multisig) = multisig_instruction(instruction) {
        let instructions = match multisig {
            MultisigInstructionBox::Propose(propose) => Some(propose.instructions),
            MultisigInstructionBox::Approve(approve) => {
                multisig_proposal_state(world, &approve.account, &approve.instructions_hash)
                    .map(|proposal| proposal.instructions)
            }
            MultisigInstructionBox::Register(_) | MultisigInstructionBox::Cancel(_) => None,
        };
        let Some(instructions) = instructions else {
            return false;
        };
        let mut concrete_dataspaces = BTreeSet::new();
        for nested in &instructions {
            extend_instruction_concrete_dataspace_targets_with_world(
                &mut concrete_dataspaces,
                &**nested,
                dataspace_catalog,
                world,
                ledger_time_ms,
            );
        }
        return concrete_dataspaces.len() > 1
            || instructions.iter().any(|nested| {
                instruction_transaction_target_requires_universal_coordinator_with_world(
                    &**nested,
                    dataspace_catalog,
                    world,
                    ledger_time_ms,
                )
            });
    }

    if let Some(RegisterBox::Trigger(register)) = any.downcast_ref::<RegisterBox>() {
        return trigger_executable_requires_universal_coordinator_with_world(
            register.object.action().executable(),
            dataspace_catalog,
            world,
            ledger_time_ms,
        );
    }

    if let Some(fx) = any.downcast_ref::<SettleFxCorridor>() {
        return fx_corridor_policy_with_world(world, &fx.policy_id)
            .is_ok_and(|policy| policy.source_dataspace != policy.destination_dataspace);
    }
    if let Some(SettlementInstructionBox::SettleFxCorridor(fx)) =
        any.downcast_ref::<SettlementInstructionBox>()
    {
        return fx_corridor_policy_with_world(world, &fx.policy_id)
            .is_ok_and(|policy| policy.source_dataspace != policy.destination_dataspace);
    }

    if let Some(asset_definition_id) = asset_value_operation_definition_target(any) {
        return asset_balance_definition_route_target_with_world(
            asset_definition_id,
            dataspace_catalog,
            world,
            ledger_time_ms,
        )
        .balance_scope_policy
            == Some(AssetBalancePolicy::Global);
    }

    if let Some(asset_definition_id) = zk_policy_asset_definition_target(any) {
        return asset_definition_requires_universal_coordinator_with_world(
            asset_definition_id,
            dataspace_catalog,
            world,
            ledger_time_ms,
        );
    }

    false
}

fn account_dataspace_target<W: WorldReadOnly>(
    world: Option<&W>,
    account_id: &AccountId,
    ledger_time_ms: Option<u64>,
) -> Option<DataSpaceId> {
    let world = world?;
    // A persisted scope-directory entry is the committed routing view. Do not
    // let a partial alias index narrow or override it.
    if world.account_scope_directory().get(account_id).is_some() {
        let hierarchy = world.account_scope_hierarchy(account_id).ok()?;
        let mut dataspaces = hierarchy.keys();
        let dataspace_id = *dataspaces.next()?;
        if dataspaces.next().is_some() {
            return Some(DataSpaceId::UNIVERSAL);
        }
        return (dataspace_id != DataSpaceId::UNIVERSAL).then_some(dataspace_id);
    }

    let account = world.accounts().get(account_id)?;
    let mut dataspaces = BTreeSet::new();
    let mut primary_dataspace = None;

    if let Some(now_ms) = ledger_time_ms {
        if let Some(label) = account.as_ref().label()
            && crate::sns::resolve_active_account_alias(
                world,
                world.dataspace_catalog(),
                label,
                now_ms,
            )
            .as_ref()
                == Some(account_id)
        {
            primary_dataspace = Some(label.dataspace);
            dataspaces.insert(label.dataspace);
        }
        for alias in world.bound_account_aliases(account_id) {
            if crate::sns::resolve_active_account_alias(
                world,
                world.dataspace_catalog(),
                &alias,
                now_ms,
            )
            .as_ref()
                == Some(account_id)
            {
                dataspaces.insert(alias.dataspace);
            }
        }
    }

    if let Some(uaid) = account.as_ref().uaid().copied()
        && let Some(bindings) = world.uaid_dataspaces().get(&uaid)
    {
        dataspaces.extend(bindings.iter().filter_map(|(dataspace, accounts)| {
            accounts.contains(account_id).then_some(*dataspace)
        }));
    }

    if primary_dataspace.is_none_or(|dataspace| dataspace == DataSpaceId::UNIVERSAL) {
        dataspaces.insert(DataSpaceId::UNIVERSAL);
    }
    if dataspaces.len() > 1 {
        return Some(DataSpaceId::UNIVERSAL);
    }
    let dataspace_id = *dataspaces.iter().next()?;
    (dataspace_id != DataSpaceId::UNIVERSAL).then_some(dataspace_id)
}

fn authority_dataspace_target(
    state_view: Option<&StateView<'_>>,
    tx: &dyn TransactionRoutingView,
) -> Option<DataSpaceId> {
    tx.authority_opt().and_then(|authority| {
        account_dataspace_target(
            state_view.map(StateView::world),
            authority,
            state_view.map(state_view_ledger_time_ms),
        )
    })
}

fn authority_dataspace_target_with_world<W: WorldReadOnly>(
    world: Option<&W>,
    tx: &dyn TransactionRoutingView,
    ledger_time_ms: Option<u64>,
) -> Option<DataSpaceId> {
    tx.authority_opt()
        .and_then(|authority| account_dataspace_target(world, authority, ledger_time_ms))
}

fn domain_dataspace_target_with_state(
    domain_id: &DomainId,
    dataspace_catalog: Option<&DataSpaceCatalog>,
    state_view: Option<&StateView<'_>>,
) -> Option<DataSpaceId> {
    dataspace_alias_target_with_state(
        domain_id.dataspace().as_ref(),
        dataspace_catalog,
        state_view,
    )
}

fn domain_dataspace_target_with_world<W: WorldReadOnly>(
    domain_id: &DomainId,
    dataspace_catalog: Option<&DataSpaceCatalog>,
    world: &W,
    ledger_time_ms: Option<u64>,
) -> Option<DataSpaceId> {
    dataspace_alias_target_with_world(
        domain_id.dataspace().as_ref(),
        dataspace_catalog,
        world,
        ledger_time_ms,
    )
}

fn contract_address_dataspace_target(contract_address: &ContractAddress) -> Option<DataSpaceId> {
    contract_address.dataspace_id().ok()
}

fn musubi_namespace_dataspace_target_with_state(
    namespace: &MusubiNamespace,
    dataspace_catalog: Option<&DataSpaceCatalog>,
    state_view: Option<&StateView<'_>>,
) -> Option<DataSpaceId> {
    dataspace_alias_target_with_state(namespace.dataspace_segment(), dataspace_catalog, state_view)
}

fn musubi_namespace_dataspace_target_with_world<W: WorldReadOnly>(
    namespace: &MusubiNamespace,
    dataspace_catalog: Option<&DataSpaceCatalog>,
    world: &W,
    ledger_time_ms: Option<u64>,
) -> Option<DataSpaceId> {
    dataspace_alias_target_with_world(
        namespace.dataspace_segment(),
        dataspace_catalog,
        world,
        ledger_time_ms,
    )
}

fn dataspace_alias_target(
    dataspace_alias: &str,
    dataspace_catalog: Option<&DataSpaceCatalog>,
) -> Option<DataSpaceId> {
    if dataspace_alias.eq_ignore_ascii_case("universal") {
        return Some(DataSpaceId::UNIVERSAL);
    }
    dataspace_catalog?
        .by_alias(dataspace_alias)
        .map(|entry| entry.id)
}

fn dataspace_alias_target_with_state(
    dataspace_alias: &str,
    dataspace_catalog: Option<&DataSpaceCatalog>,
    state_view: Option<&StateView<'_>>,
) -> Option<DataSpaceId> {
    let Some(view) = state_view else {
        return dataspace_alias_target(dataspace_alias, dataspace_catalog);
    };
    let catalog = dataspace_catalog?;
    crate::sns::active_dataspace_id_by_alias(
        view.world(),
        catalog,
        dataspace_alias,
        state_view_ledger_time_ms(view),
    )
    .or_else(|| dataspace_alias_target(dataspace_alias, Some(catalog)))
}

fn dataspace_alias_target_with_world<W: WorldReadOnly>(
    dataspace_alias: &str,
    dataspace_catalog: Option<&DataSpaceCatalog>,
    world: &W,
    ledger_time_ms: Option<u64>,
) -> Option<DataSpaceId> {
    let catalog = dataspace_catalog?;
    ledger_time_ms
        .and_then(|now_ms| {
            crate::sns::active_dataspace_id_by_alias(world, catalog, dataspace_alias, now_ms)
        })
        .or_else(|| dataspace_alias_target(dataspace_alias, Some(catalog)))
}

fn state_view_ledger_time_ms(state_view: &StateView<'_>) -> u64 {
    state_view
        .latest_block()
        .as_ref()
        .map(|block| u64::try_from(block.header().creation_time().as_millis()).unwrap_or(u64::MAX))
        .unwrap_or(0)
}

fn musubi_package_dataspace_target_with_state(
    package: &MusubiPackageId,
    dataspace_catalog: Option<&DataSpaceCatalog>,
    state_view: Option<&StateView<'_>>,
) -> Option<DataSpaceId> {
    musubi_namespace_dataspace_target_with_state(&package.namespace, dataspace_catalog, state_view)
}

fn musubi_package_dataspace_target_with_world<W: WorldReadOnly>(
    package: &MusubiPackageId,
    dataspace_catalog: Option<&DataSpaceCatalog>,
    world: &W,
    ledger_time_ms: Option<u64>,
) -> Option<DataSpaceId> {
    musubi_namespace_dataspace_target_with_world(
        &package.namespace,
        dataspace_catalog,
        world,
        ledger_time_ms,
    )
}

fn asset_definition_target_from_parts_with_state(
    asset_definition_id: &AssetDefinitionId,
    alias: Option<&AssetDefinitionAlias>,
    balance_scope_policy: Option<AssetBalancePolicy>,
    dataspace_catalog: Option<&DataSpaceCatalog>,
    state_view: Option<&StateView<'_>>,
) -> Option<DataSpaceId> {
    let dataspace_alias = alias
        .map(|alias| alias.dataspace_segment().to_owned())
        .or_else(|| {
            asset_definition_id
                .try_domain()
                .map(|domain| domain.dataspace().as_ref().to_owned())
        });
    let Some(dataspace_alias) = dataspace_alias else {
        return balance_scope_policy
            .is_some_and(|policy| policy == AssetBalancePolicy::Global)
            .then_some(DataSpaceId::UNIVERSAL);
    };
    dataspace_alias_target_with_state(&dataspace_alias, dataspace_catalog, state_view)
}

fn asset_definition_target_from_parts_with_world<W: WorldReadOnly>(
    asset_definition_id: &AssetDefinitionId,
    alias: Option<&AssetDefinitionAlias>,
    balance_scope_policy: Option<AssetBalancePolicy>,
    dataspace_catalog: Option<&DataSpaceCatalog>,
    world: &W,
    ledger_time_ms: Option<u64>,
) -> Option<DataSpaceId> {
    let dataspace_alias = alias
        .map(|alias| alias.dataspace_segment().to_owned())
        .or_else(|| {
            asset_definition_id
                .try_domain()
                .map(|domain| domain.dataspace().as_ref().to_owned())
        });
    let Some(dataspace_alias) = dataspace_alias else {
        return balance_scope_policy
            .is_some_and(|policy| policy == AssetBalancePolicy::Global)
            .then_some(DataSpaceId::UNIVERSAL);
    };
    dataspace_alias_target_with_world(&dataspace_alias, dataspace_catalog, world, ledger_time_ms)
}

fn trigger_executable_transaction_target_needs_state(executable: &Executable) -> bool {
    match executable {
        Executable::Instructions(instructions) => instructions.iter().any(|instruction| {
            instruction_transaction_dataspace_target_needs_state(&**instruction)
        }),
        Executable::ContractCall(_) | Executable::Ivm(_) => false,
        Executable::Batch(items) => items.iter().any(|item| match item {
            ExecutableBatchItem::Instruction(instruction) => {
                instruction_transaction_dataspace_target_needs_state(&**instruction)
            }
            ExecutableBatchItem::ContractCall(_) => false,
        }),
        Executable::IvmProved(proved) => proved.overlay.iter().any(|instruction| {
            instruction_transaction_dataspace_target_needs_state(&**instruction)
        }),
    }
}

fn instruction_transaction_dataspace_target_needs_state(instruction: &dyn Instruction) -> bool {
    let any = instruction.as_any();

    if any.downcast_ref::<SettleFxCorridor>().is_some() {
        return true;
    }

    if let Some(settlement) = any.downcast_ref::<SettlementInstructionBox>()
        && matches!(settlement, SettlementInstructionBox::SettleFxCorridor(_))
    {
        return true;
    }

    if let Some(multisig) = multisig_instruction(instruction) {
        return match multisig {
            MultisigInstructionBox::Propose(_) | MultisigInstructionBox::Approve(_) => true,
            MultisigInstructionBox::Register(_) | MultisigInstructionBox::Cancel(_) => false,
        };
    }

    if any.downcast_ref::<MultisigPropose>().is_some() {
        return true;
    }

    if any.downcast_ref::<MultisigApprove>().is_some() {
        return true;
    }

    if let Some(RegisterBox::Trigger(register)) = any.downcast_ref::<RegisterBox>() {
        return trigger_executable_transaction_target_needs_state(
            register.object.action().executable(),
        );
    }

    if let Some(grant) = any.downcast_ref::<GrantBox>() {
        return match grant {
            GrantBox::Permission(grant) => {
                dataspace_scoped_permission_target_needs_state(&grant.object)
            }
            GrantBox::RolePermission(grant) => {
                dataspace_scoped_permission_target_needs_state(&grant.object)
            }
            GrantBox::Role(_) => false,
        };
    }

    if let Some(revoke) = any.downcast_ref::<RevokeBox>() {
        return match revoke {
            RevokeBox::Permission(revoke) => {
                dataspace_scoped_permission_target_needs_state(&revoke.object)
            }
            RevokeBox::RolePermission(revoke) => {
                dataspace_scoped_permission_target_needs_state(&revoke.object)
            }
            RevokeBox::Role(_) => false,
        };
    }

    if let Some(dvp) = any.downcast_ref::<DvpIsi>() {
        return dvp
            .delivery_leg()
            .asset_definition_id()
            .is_opaque_canonical()
            || dvp
                .payment_leg()
                .asset_definition_id()
                .is_opaque_canonical();
    }

    if let Some(pvp) = any.downcast_ref::<PvpIsi>() {
        return pvp
            .primary_leg()
            .asset_definition_id()
            .is_opaque_canonical()
            || pvp
                .counter_leg()
                .asset_definition_id()
                .is_opaque_canonical();
    }

    if let Some(settlement) = any.downcast_ref::<SettlementInstructionBox>() {
        return match settlement {
            SettlementInstructionBox::Dvp(dvp) => {
                dvp.delivery_leg()
                    .asset_definition_id()
                    .is_opaque_canonical()
                    || dvp
                        .payment_leg()
                        .asset_definition_id()
                        .is_opaque_canonical()
            }
            SettlementInstructionBox::Pvp(pvp) => {
                pvp.primary_leg()
                    .asset_definition_id()
                    .is_opaque_canonical()
                    || pvp
                        .counter_leg()
                        .asset_definition_id()
                        .is_opaque_canonical()
            }
            SettlementInstructionBox::SetFxCorridorPolicy(_) => false,
            SettlementInstructionBox::SettleFxCorridor(_) => true,
        };
    }

    if let Some(unregister) = any.downcast_ref::<UnregisterBox>() {
        return matches!(unregister, UnregisterBox::AssetDefinition(_));
    }

    if let Some(set_key_value) = any.downcast_ref::<SetKeyValueBox>() {
        return matches!(set_key_value, SetKeyValueBox::Account(_))
            || matches!(set_key_value, SetKeyValueBox::AssetDefinition(_));
    }

    if let Some(remove_key_value) = any.downcast_ref::<RemoveKeyValueBox>() {
        return matches!(remove_key_value, RemoveKeyValueBox::Account(_))
            || matches!(remove_key_value, RemoveKeyValueBox::AssetDefinition(_));
    }

    if let Some(transfer) = any.downcast_ref::<TransferBox>() {
        return match transfer {
            TransferBox::AssetDefinition(_) | TransferBox::Asset(_) => true,
            TransferBox::Domain(_) | TransferBox::Nft(_) => false,
        };
    }

    if let Some(mint) = any.downcast_ref::<MintBox>() {
        return matches!(mint, MintBox::Asset(_));
    }

    if let Some(burn) = any.downcast_ref::<BurnBox>() {
        return matches!(burn, BurnBox::Asset(_));
    }

    if any
        .downcast_ref::<SetAssetDefinitionBalancePolicy>()
        .is_some()
    {
        return true;
    }

    if any.downcast_ref::<RegisterZkAsset>().is_some()
        || any
            .downcast_ref::<ScheduleConfidentialPolicyTransition>()
            .is_some()
        || any
            .downcast_ref::<CancelConfidentialPolicyTransition>()
            .is_some()
        || any.downcast_ref::<Shield>().is_some()
        || any.downcast_ref::<ZkTransfer>().is_some()
        || any.downcast_ref::<Unshield>().is_some()
    {
        return true;
    }

    if let Some(asset_definition_id) = confidential_asset_definition_target(any) {
        return asset_definition_id.is_opaque_canonical();
    }

    false
}

fn instruction_dataspace_scoped_permission_target(
    instruction: &dyn Instruction,
    dataspace_catalog: Option<&DataSpaceCatalog>,
    state_view: Option<&StateView<'_>>,
) -> Option<DataSpaceId> {
    let any = instruction.as_any();

    if let Some(grant) = any.downcast_ref::<GrantBox>() {
        return match grant {
            GrantBox::Permission(grant) => {
                dataspace_scoped_permission_target(&grant.object, dataspace_catalog, state_view)
            }
            GrantBox::RolePermission(grant) => {
                dataspace_scoped_permission_target(&grant.object, dataspace_catalog, state_view)
            }
            GrantBox::Role(_) => None,
        };
    }

    if let Some(revoke) = any.downcast_ref::<RevokeBox>() {
        return match revoke {
            RevokeBox::Permission(revoke) => {
                dataspace_scoped_permission_target(&revoke.object, dataspace_catalog, state_view)
            }
            RevokeBox::RolePermission(revoke) => {
                dataspace_scoped_permission_target(&revoke.object, dataspace_catalog, state_view)
            }
            RevokeBox::Role(_) => None,
        };
    }

    None
}

fn instruction_dataspace_scoped_permission_target_with_world<W: WorldReadOnly>(
    instruction: &dyn Instruction,
    dataspace_catalog: Option<&DataSpaceCatalog>,
    world: &W,
    ledger_time_ms: Option<u64>,
) -> Option<DataSpaceId> {
    let any = instruction.as_any();

    if let Some(grant) = any.downcast_ref::<GrantBox>() {
        return match grant {
            GrantBox::Permission(grant) => dataspace_scoped_permission_target_with_world(
                &grant.object,
                dataspace_catalog,
                world,
                ledger_time_ms,
            ),
            GrantBox::RolePermission(grant) => dataspace_scoped_permission_target_with_world(
                &grant.object,
                dataspace_catalog,
                world,
                ledger_time_ms,
            ),
            GrantBox::Role(_) => None,
        };
    }

    if let Some(revoke) = any.downcast_ref::<RevokeBox>() {
        return match revoke {
            RevokeBox::Permission(revoke) => dataspace_scoped_permission_target_with_world(
                &revoke.object,
                dataspace_catalog,
                world,
                ledger_time_ms,
            ),
            RevokeBox::RolePermission(revoke) => dataspace_scoped_permission_target_with_world(
                &revoke.object,
                dataspace_catalog,
                world,
                ledger_time_ms,
            ),
            RevokeBox::Role(_) => None,
        };
    }

    None
}

fn asset_definition_dataspace_target(
    asset_definition_id: &AssetDefinitionId,
    alias: Option<&AssetDefinitionAlias>,
    balance_scope_policy: Option<AssetBalancePolicy>,
    dataspace_catalog: Option<&DataSpaceCatalog>,
    state_view: Option<&StateView<'_>>,
) -> Option<DataSpaceId> {
    let resolved = state_view
        .and_then(|view| asset_definition_for_routing(&view.world, asset_definition_id))
        .map(|definition| {
            let balance_scope_policy = definition.balance_scope_policy();
            (definition.id, balance_scope_policy, definition.alias)
        });
    let effective_id = resolved
        .as_ref()
        .map(|(resolved_id, _, _)| resolved_id)
        .unwrap_or(asset_definition_id);
    let effective_alias = resolved
        .as_ref()
        .and_then(|(_, _, resolved_alias)| resolved_alias.as_ref())
        .or(alias);
    let effective_policy = resolved
        .as_ref()
        .map(|(_, policy, _)| *policy)
        .or(balance_scope_policy);
    asset_definition_target_from_parts_with_state(
        effective_id,
        effective_alias,
        effective_policy,
        dataspace_catalog,
        state_view,
    )
}

fn asset_definition_dataspace_target_with_world<W: WorldReadOnly>(
    asset_definition_id: &AssetDefinitionId,
    alias: Option<&AssetDefinitionAlias>,
    balance_scope_policy: Option<AssetBalancePolicy>,
    dataspace_catalog: Option<&DataSpaceCatalog>,
    world: &W,
    ledger_time_ms: Option<u64>,
) -> Option<DataSpaceId> {
    let resolved = asset_definition_for_routing(world, asset_definition_id).map(|definition| {
        let balance_scope_policy = definition.balance_scope_policy();
        (definition.id, balance_scope_policy, definition.alias)
    });
    let effective_id = resolved
        .as_ref()
        .map(|(resolved_id, _, _)| resolved_id)
        .unwrap_or(asset_definition_id);
    let effective_alias = resolved
        .as_ref()
        .and_then(|(_, _, resolved_alias)| resolved_alias.as_ref())
        .or(alias);
    let effective_policy = resolved
        .as_ref()
        .map(|(_, policy, _)| *policy)
        .or(balance_scope_policy);
    asset_definition_target_from_parts_with_world(
        effective_id,
        effective_alias,
        effective_policy,
        dataspace_catalog,
        world,
        ledger_time_ms,
    )
}

fn asset_balance_definition_route_target(
    asset_definition_id: &AssetDefinitionId,
    dataspace_catalog: Option<&DataSpaceCatalog>,
    state_view: Option<&StateView<'_>>,
) -> AssetBalanceDefinitionRouteTarget {
    let resolved = state_view
        .and_then(|view| asset_definition_for_balance_routing(&view.world, asset_definition_id))
        .map(|definition| {
            let balance_scope_policy = definition.balance_scope_policy();
            (definition.id, balance_scope_policy, definition.alias)
        });
    let effective_id = resolved
        .as_ref()
        .map(|(resolved_id, _, _)| resolved_id)
        .unwrap_or(asset_definition_id);
    let effective_alias = resolved
        .as_ref()
        .and_then(|(_, _, resolved_alias)| resolved_alias.as_ref());
    let effective_policy = resolved.as_ref().map(|(_, policy, _)| *policy);
    let dataspace_id = if effective_policy == Some(AssetBalancePolicy::Global) {
        Some(DataSpaceId::UNIVERSAL)
    } else {
        asset_definition_target_from_parts_with_state(
            effective_id,
            effective_alias,
            effective_policy,
            dataspace_catalog,
            state_view,
        )
    };
    AssetBalanceDefinitionRouteTarget {
        dataspace_id,
        balance_scope_policy: effective_policy,
    }
}

fn asset_balance_definition_dataspace_target(
    asset_definition_id: &AssetDefinitionId,
    dataspace_catalog: Option<&DataSpaceCatalog>,
    state_view: Option<&StateView<'_>>,
) -> Option<DataSpaceId> {
    asset_balance_definition_route_target(asset_definition_id, dataspace_catalog, state_view)
        .dataspace_id
}

fn asset_balance_definition_route_target_with_world<W: WorldReadOnly>(
    asset_definition_id: &AssetDefinitionId,
    dataspace_catalog: Option<&DataSpaceCatalog>,
    world: &W,
    ledger_time_ms: Option<u64>,
) -> AssetBalanceDefinitionRouteTarget {
    let resolved =
        asset_definition_for_balance_routing(world, asset_definition_id).map(|definition| {
            let balance_scope_policy = definition.balance_scope_policy();
            (definition.id, balance_scope_policy, definition.alias)
        });
    let effective_id = resolved
        .as_ref()
        .map(|(resolved_id, _, _)| resolved_id)
        .unwrap_or(asset_definition_id);
    let effective_alias = resolved
        .as_ref()
        .and_then(|(_, _, resolved_alias)| resolved_alias.as_ref());
    let effective_policy = resolved.as_ref().map(|(_, policy, _)| *policy);
    let dataspace_id = if effective_policy == Some(AssetBalancePolicy::Global) {
        Some(DataSpaceId::UNIVERSAL)
    } else {
        asset_definition_target_from_parts_with_world(
            effective_id,
            effective_alias,
            effective_policy,
            dataspace_catalog,
            world,
            ledger_time_ms,
        )
    };
    AssetBalanceDefinitionRouteTarget {
        dataspace_id,
        balance_scope_policy: effective_policy,
    }
}

fn asset_balance_definition_dataspace_target_with_world<W: WorldReadOnly>(
    asset_definition_id: &AssetDefinitionId,
    dataspace_catalog: Option<&DataSpaceCatalog>,
    world: &W,
    ledger_time_ms: Option<u64>,
) -> Option<DataSpaceId> {
    asset_balance_definition_route_target_with_world(
        asset_definition_id,
        dataspace_catalog,
        world,
        ledger_time_ms,
    )
    .dataspace_id
}

fn asset_definition_for_routing<W: WorldReadOnly>(
    world: &W,
    asset_definition_id: &AssetDefinitionId,
) -> Option<AssetDefinition> {
    world
        .asset_definition(asset_definition_id)
        .ok()
        .or_else(|| {
            world
                .asset_definitions_iter()
                .find(|definition| definition.id == *asset_definition_id)
                .cloned()
                .map(|mut definition| {
                    definition.alias = world
                        .asset_definition_alias_bindings()
                        .get(&definition.id)
                        .map(|binding| binding.alias.clone());
                    definition
                })
        })
}

fn asset_definition_for_balance_routing<W: WorldReadOnly>(
    world: &W,
    asset_definition_id: &AssetDefinitionId,
) -> Option<AssetDefinition> {
    let mut definition = world
        .asset_definitions_iter()
        .find(|definition| definition.id == *asset_definition_id)
        .cloned()
        .or_else(|| world.asset_definition(asset_definition_id).ok())?;

    if definition.balance_scope_policy() == AssetBalancePolicy::Global {
        definition.alias = None;
    } else if definition.alias.is_none() {
        definition.alias = world
            .asset_definition_alias_bindings()
            .get(&definition.id)
            .map(|binding| binding.alias.clone());
    }

    Some(definition)
}

fn account_alias_permission_scope_dataspace_target_with_state(
    scope: &AccountAliasPermissionScope,
    dataspace_catalog: Option<&DataSpaceCatalog>,
    state_view: Option<&StateView<'_>>,
) -> Option<DataSpaceId> {
    match scope {
        AccountAliasPermissionScope::Domain(domain_id) => {
            domain_dataspace_target_with_state(domain_id, dataspace_catalog, state_view)
        }
        AccountAliasPermissionScope::Dataspace(dataspace_id) => Some(*dataspace_id),
        AccountAliasPermissionScope::Alias(alias) => Some(alias.dataspace_id),
    }
}

fn account_alias_permission_scope_dataspace_target_with_world<W: WorldReadOnly>(
    scope: &AccountAliasPermissionScope,
    dataspace_catalog: Option<&DataSpaceCatalog>,
    world: &W,
    ledger_time_ms: Option<u64>,
) -> Option<DataSpaceId> {
    match scope {
        AccountAliasPermissionScope::Domain(domain_id) => {
            domain_dataspace_target_with_world(domain_id, dataspace_catalog, world, ledger_time_ms)
        }
        AccountAliasPermissionScope::Dataspace(dataspace_id) => Some(*dataspace_id),
        AccountAliasPermissionScope::Alias(alias) => Some(alias.dataspace_id),
    }
}

enum PermissionRoutingTarget {
    AssetDefinition(AssetDefinitionId),
    AliasScope(AccountAliasPermissionScope),
    Account(AccountId),
    Dataspace(DataSpaceId),
}

fn permission_routing_target(permission: &Permission) -> Option<PermissionRoutingTarget> {
    let payload = permission.payload();
    match permission.name() {
        "CanMintAssetWithDefinition" => payload
            .try_into_any_norito::<CanMintAssetWithDefinition>()
            .ok()
            .map(|token| PermissionRoutingTarget::AssetDefinition(token.asset_definition)),
        "CanBurnAssetWithDefinition" => payload
            .try_into_any_norito::<CanBurnAssetWithDefinition>()
            .ok()
            .map(|token| PermissionRoutingTarget::AssetDefinition(token.asset_definition)),
        "CanTransferAssetWithDefinition" => payload
            .try_into_any_norito::<CanTransferAssetWithDefinition>()
            .ok()
            .map(|token| PermissionRoutingTarget::AssetDefinition(token.asset_definition)),
        "CanModifyAssetMetadataWithDefinition" => payload
            .try_into_any_norito::<CanModifyAssetMetadataWithDefinition>()
            .ok()
            .map(|token| PermissionRoutingTarget::AssetDefinition(token.asset_definition)),
        "CanUnregisterAssetDefinition" => payload
            .try_into_any_norito::<CanUnregisterAssetDefinition>()
            .ok()
            .map(|token| PermissionRoutingTarget::AssetDefinition(token.asset_definition)),
        "CanModifyAssetDefinitionMetadata" => payload
            .try_into_any_norito::<CanModifyAssetDefinitionMetadata>()
            .ok()
            .map(|token| PermissionRoutingTarget::AssetDefinition(token.asset_definition)),
        "CanManageAccountAlias" => payload
            .try_into_any_norito::<CanManageAccountAlias>()
            .ok()
            .map(|token| PermissionRoutingTarget::AliasScope(token.scope)),
        "CanResolveAccountAlias" => payload
            .try_into_any_norito::<CanResolveAccountAlias>()
            .ok()
            .map(|token| PermissionRoutingTarget::AliasScope(token.scope)),
        "CanDelegateAccountAliasResolution" => payload
            .try_into_any_norito::<CanDelegateAccountAliasResolution>()
            .ok()
            .map(|token| PermissionRoutingTarget::AliasScope(token.scope)),
        "CanManageFeeSponsorProgram" => payload
            .try_into_any_norito::<CanManageFeeSponsorProgram>()
            .ok()
            .map(|token| PermissionRoutingTarget::Account(token.sponsor)),
        "CanEnrollFeeSponsorProgram" => payload
            .try_into_any_norito::<CanEnrollFeeSponsorProgram>()
            .ok()
            .map(|token| PermissionRoutingTarget::Account(token.program_id.sponsor)),
        "CanWithdrawFeeSponsorProgram" => payload
            .try_into_any_norito::<CanWithdrawFeeSponsorProgram>()
            .ok()
            .map(|token| PermissionRoutingTarget::Account(token.program_id.sponsor)),
        "CanPublishSpaceDirectoryManifest" => payload
            .try_into_any_norito::<CanPublishSpaceDirectoryManifest>()
            .ok()
            .map(|token| PermissionRoutingTarget::Dataspace(token.dataspace)),
        "CanPublishSpaceDirectoryManifestForUaid" => payload
            .try_into_any_norito::<CanPublishSpaceDirectoryManifestForUaid>()
            .ok()
            .map(|token| PermissionRoutingTarget::Dataspace(token.dataspace)),
        "CanPublishSpaceDirectoryManifestForAccountDomain" => payload
            .try_into_any_norito::<CanPublishSpaceDirectoryManifestForAccountDomain>()
            .ok()
            .map(|token| PermissionRoutingTarget::Dataspace(token.dataspace)),
        _ => None,
    }
}

fn dataspace_scoped_permission_target_needs_state(permission: &Permission) -> bool {
    matches!(
        permission.name(),
        "CanMintAssetWithDefinition"
            | "CanBurnAssetWithDefinition"
            | "CanTransferAssetWithDefinition"
            | "CanModifyAssetMetadataWithDefinition"
            | "CanUnregisterAssetDefinition"
            | "CanModifyAssetDefinitionMetadata"
            | "CanManageFeeSponsorProgram"
            | "CanEnrollFeeSponsorProgram"
            | "CanWithdrawFeeSponsorProgram"
    ) && permission_routing_target(permission).is_some()
}

fn dataspace_scoped_permission_target(
    permission: &Permission,
    dataspace_catalog: Option<&DataSpaceCatalog>,
    state_view: Option<&StateView<'_>>,
) -> Option<DataSpaceId> {
    match permission_routing_target(permission)? {
        PermissionRoutingTarget::AssetDefinition(asset_definition_id) => {
            asset_definition_dataspace_target(
                &asset_definition_id,
                None,
                None,
                dataspace_catalog,
                state_view,
            )
        }
        PermissionRoutingTarget::AliasScope(scope) => {
            account_alias_permission_scope_dataspace_target_with_state(
                &scope,
                dataspace_catalog,
                state_view,
            )
        }
        PermissionRoutingTarget::Account(account_id) => account_dataspace_target(
            state_view.map(StateView::world),
            &account_id,
            state_view.map(state_view_ledger_time_ms),
        ),
        PermissionRoutingTarget::Dataspace(dataspace_id) => Some(dataspace_id),
    }
}

fn dataspace_scoped_permission_target_with_world<W: WorldReadOnly>(
    permission: &Permission,
    dataspace_catalog: Option<&DataSpaceCatalog>,
    world: &W,
    ledger_time_ms: Option<u64>,
) -> Option<DataSpaceId> {
    match permission_routing_target(permission)? {
        PermissionRoutingTarget::AssetDefinition(asset_definition_id) => {
            asset_definition_dataspace_target_with_world(
                &asset_definition_id,
                None,
                None,
                dataspace_catalog,
                world,
                ledger_time_ms,
            )
        }
        PermissionRoutingTarget::AliasScope(scope) => {
            account_alias_permission_scope_dataspace_target_with_world(
                &scope,
                dataspace_catalog,
                world,
                ledger_time_ms,
            )
        }
        PermissionRoutingTarget::Account(account_id) => {
            account_dataspace_target(Some(world), &account_id, ledger_time_ms)
        }
        PermissionRoutingTarget::Dataspace(dataspace_id) => Some(dataspace_id),
    }
}

fn instruction_dataspace_scoped_permission_target_needs_state(
    instruction: &dyn Instruction,
) -> bool {
    let any = instruction.as_any();

    if let Some(grant) = any.downcast_ref::<GrantBox>() {
        return match grant {
            GrantBox::Permission(grant) => {
                dataspace_scoped_permission_target_needs_state(&grant.object)
            }
            GrantBox::RolePermission(grant) => {
                dataspace_scoped_permission_target_needs_state(&grant.object)
            }
            GrantBox::Role(_) => false,
        };
    }

    if let Some(revoke) = any.downcast_ref::<RevokeBox>() {
        return match revoke {
            RevokeBox::Permission(revoke) => {
                dataspace_scoped_permission_target_needs_state(&revoke.object)
            }
            RevokeBox::RolePermission(revoke) => {
                dataspace_scoped_permission_target_needs_state(&revoke.object)
            }
            RevokeBox::Role(_) => false,
        };
    }

    false
}

fn dataspace_scoped_permission_routing_requires_state(tx: &dyn TransactionRoutingView) -> bool {
    let Some(executable) = transaction_executable(tx) else {
        return false;
    };

    match executable {
        Executable::Instructions(instructions) => instructions.iter().any(|instruction| {
            instruction_dataspace_scoped_permission_target_needs_state(&**instruction)
        }),
        Executable::ContractCall(_) | Executable::Ivm(_) => false,
        Executable::Batch(items) => items.iter().any(|item| match item {
            ExecutableBatchItem::Instruction(instruction) => {
                instruction_dataspace_scoped_permission_target_needs_state(&**instruction)
            }
            ExecutableBatchItem::ContractCall(_) => false,
        }),
        Executable::IvmProved(proved) => proved.overlay.iter().any(|instruction| {
            instruction_dataspace_scoped_permission_target_needs_state(&**instruction)
        }),
    }
}

fn canonical_dataspace_route(
    dataspace_id: DataSpaceId,
    lane_catalog: &LaneCatalog,
    dataspace_catalog: &DataSpaceCatalog,
) -> Result<RoutingDecision, RoutingResolveError> {
    let lane_id = lane_catalog
        .lanes()
        .iter()
        .filter(|lane| is_canonical_dataspace_lane(lane, dataspace_id))
        .map(|lane| lane.id)
        .min()
        .or_else(|| legacy_single_lane_for_dataspace(dataspace_id, lane_catalog))
        .ok_or(RoutingResolveError::NoLaneForDataspace { dataspace_id })?;

    resolve_routing_decision(
        RoutingDecision::new(lane_id, dataspace_id),
        lane_catalog,
        dataspace_catalog,
    )
}

fn is_canonical_dataspace_lane(
    lane: &iroha_data_model::nexus::LaneConfig,
    dataspace_id: DataSpaceId,
) -> bool {
    lane.dataspace_id == dataspace_id && !lane_uses_reserved_autoscale_metadata(lane)
}

fn lane_uses_reserved_autoscale_metadata(lane: &iroha_data_model::nexus::LaneConfig) -> bool {
    lane.metadata.contains_key(AUTOSCALE_META_MANAGED)
        || lane.metadata.contains_key(AUTOSCALE_META_CREATED_HEIGHT)
        || lane.metadata.contains_key(AUTOSCALE_META_DRAIN_STATE)
        || lane.metadata.contains_key(AUTOSCALE_META_COMMITTEE)
}

fn reject_autoscale_owned_rule_lane(
    rule: &LaneRoutingRule,
    lane_catalog: &LaneCatalog,
) -> Result<(), RoutingResolveError> {
    if lane_catalog
        .lanes()
        .iter()
        .any(|lane| lane.id == rule.lane && lane_uses_reserved_autoscale_metadata(lane))
    {
        return Err(RoutingResolveError::AutoscaleOwnedRuleLane { lane_id: rule.lane });
    }
    Ok(())
}

fn is_autoscale_managed_elastic_lane(lane: &iroha_data_model::nexus::LaneConfig) -> bool {
    lane.is_autoscale_managed_elastic()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct AutoscaleElasticRange {
    min_lanes: u32,
    max_lanes: u32,
    current_height: Option<u64>,
}

impl AutoscaleElasticRange {
    fn from_nexus(nexus: &iroha_config::parameters::actual::Nexus) -> Self {
        let min_lanes = nexus.autoscale.min_lanes.get();
        let mut max_lanes = min_lanes;
        if nexus.enabled && nexus.autoscale.enabled {
            let configured_max_lanes = nexus.autoscale.max_lanes.get();
            let default_lane = nexus.routing_policy.default_lane.as_u32();
            let cap = iroha_config::parameters::defaults::nexus::autoscale::MAX_LANES;
            if min_lanes < configured_max_lanes
                && configured_max_lanes <= cap
                && default_lane < min_lanes
            {
                max_lanes = configured_max_lanes;
            }
        }
        Self {
            min_lanes,
            max_lanes,
            current_height: None,
        }
    }

    fn from_nexus_at_height(
        nexus: &iroha_config::parameters::actual::Nexus,
        current_height: u64,
    ) -> Self {
        Self {
            current_height: Some(current_height),
            ..Self::from_nexus(nexus)
        }
    }

    const fn contains_lane(self, lane_id: LaneId) -> bool {
        let lane = lane_id.as_u32();
        lane >= self.min_lanes && lane < self.max_lanes
    }

    fn lane_created_height_active(self, lane: &iroha_data_model::nexus::LaneConfig) -> bool {
        self.current_height.is_none_or(|current_height| {
            lane.autoscale_created_height()
                .is_some_and(|created_height| created_height <= current_height)
        })
    }

    fn contains_active_elastic_lane(self, lane: &iroha_data_model::nexus::LaneConfig) -> bool {
        self.contains_lane(lane.id)
            && is_autoscale_managed_elastic_lane(lane)
            && self.lane_created_height_active(lane)
            && crate::state::autoscale_lane_accepts_proposal_height(
                lane,
                self.current_height.unwrap_or(u64::MAX),
            )
    }
}

fn default_route_elastic_candidates(
    policy: &LaneRoutingPolicy,
    lane_catalog: &LaneCatalog,
    autoscale_range: Option<AutoscaleElasticRange>,
) -> Vec<LaneId> {
    let Some(default_lane) = lane_catalog
        .lanes()
        .iter()
        .find(|lane| lane.id == policy.default_lane)
    else {
        return Vec::new();
    };
    if default_lane.dataspace_id != policy.default_dataspace {
        return Vec::new();
    }

    let Some(autoscale_range) = autoscale_range else {
        return vec![policy.default_lane];
    };

    if lane_catalog.lanes().iter().any(|lane| {
        lane.id != policy.default_lane
            && autoscale_range.contains_lane(lane.id)
            && (lane.dataspace_id != policy.default_dataspace
                || !autoscale_range.contains_active_elastic_lane(lane))
    }) {
        return vec![policy.default_lane];
    }

    let mut candidates = vec![policy.default_lane];
    candidates.extend(
        lane_catalog
            .lanes()
            .iter()
            .filter(|lane| {
                lane.id != policy.default_lane
                    && lane.dataspace_id == policy.default_dataspace
                    && autoscale_range.contains_active_elastic_lane(lane)
            })
            .map(|lane| lane.id),
    );
    candidates.sort_unstable();
    candidates.dedup();
    candidates
}

fn insert_height_active_routable_lane(
    lanes: &mut BTreeSet<LaneId>,
    route: RoutingDecision,
    nexus: &Nexus,
    block_height: u64,
) {
    if crate::state::nexus_active_lane_dataspace_at_height(route.lane_id, nexus, block_height)
        == Some(route.dataspace_id)
    {
        lanes.insert(route.lane_id);
    }
}

/// Resolve the set of lanes that the configured Nexus routing policy can select at a block height.
pub(crate) fn routable_lane_ids_for_nexus_at_height(
    nexus: &Nexus,
    block_height: u64,
) -> BTreeSet<LaneId> {
    let mut lane_ids = BTreeSet::new();
    if !nexus.enabled {
        return lane_ids;
    }

    let policy = &nexus.routing_policy;
    let lane_catalog = &nexus.lane_catalog;
    let dataspace_catalog = &nexus.dataspace_catalog;

    let default_lane_can_anchor = lane_catalog
        .lanes()
        .iter()
        .find(|lane| lane.id == policy.default_lane)
        .is_some_and(|lane| !lane_uses_reserved_autoscale_metadata(lane));
    if default_lane_can_anchor {
        for lane_id in default_route_elastic_candidates(
            policy,
            lane_catalog,
            Some(AutoscaleElasticRange::from_nexus_at_height(
                nexus,
                block_height,
            )),
        ) {
            if let Ok(route) = resolve_routing_decision(
                RoutingDecision::new(lane_id, policy.default_dataspace),
                lane_catalog,
                dataspace_catalog,
            ) {
                insert_height_active_routable_lane(&mut lane_ids, route, nexus, block_height);
            }
        }
    }

    for dataspace in dataspace_catalog.entries() {
        if let Ok(route) = canonical_dataspace_route(dataspace.id, lane_catalog, dataspace_catalog)
        {
            insert_height_active_routable_lane(&mut lane_ids, route, nexus, block_height);
        }
    }

    for rule in &policy.rules {
        if reject_autoscale_owned_rule_lane(rule, lane_catalog).is_err() {
            continue;
        }
        let dataspace_id = rule.dataspace.unwrap_or(policy.default_dataspace);
        if let Ok(route) = resolve_routing_decision(
            RoutingDecision::new(rule.lane, dataspace_id),
            lane_catalog,
            dataspace_catalog,
        ) {
            insert_height_active_routable_lane(&mut lane_ids, route, nexus, block_height);
        }
    }

    lane_ids
}

fn default_route_shard_index(tx: &dyn TransactionRoutingView, lane_count: usize) -> usize {
    let hash = tx.routing_hash();
    let mut bytes = [0_u8; core::mem::size_of::<u64>()];
    bytes.copy_from_slice(&hash.as_ref()[..core::mem::size_of::<u64>()]);
    let shard = u64::from_le_bytes(bytes);
    (shard % lane_count as u64) as usize
}

fn resolve_default_routing_decision(
    policy: &LaneRoutingPolicy,
    lane_catalog: &LaneCatalog,
    dataspace_catalog: &DataSpaceCatalog,
    tx: Option<&dyn TransactionRoutingView>,
    autoscale_range: Option<AutoscaleElasticRange>,
) -> Result<RoutingDecision, RoutingResolveError> {
    if lane_catalog
        .lanes()
        .iter()
        .any(|lane| lane.id == policy.default_lane && lane_uses_reserved_autoscale_metadata(lane))
    {
        return Err(RoutingResolveError::AutoscaleOwnedDefaultLane {
            lane_id: policy.default_lane,
        });
    }

    if let Some(tx) = tx {
        let candidates = default_route_elastic_candidates(policy, lane_catalog, autoscale_range);
        if candidates.len() > 1 {
            let lane_id = candidates[default_route_shard_index(tx, candidates.len())];
            return resolve_routing_decision(
                RoutingDecision::new(lane_id, policy.default_dataspace),
                lane_catalog,
                dataspace_catalog,
            );
        }
    }

    resolve_routing_decision(
        RoutingDecision::new(policy.default_lane, policy.default_dataspace),
        lane_catalog,
        dataspace_catalog,
    )
}

fn routing_plan_digest(routes: &[RoutingDecision]) -> Hash {
    let mut bytes = Vec::with_capacity(16 + routes.len() * 12);
    bytes.extend_from_slice(b"iroha:routing-plan:v1");
    for route in routes {
        bytes.extend_from_slice(&route.lane_id.as_u32().to_le_bytes());
        bytes.extend_from_slice(&route.dataspace_id.as_u64().to_le_bytes());
    }
    Hash::new(bytes)
}

fn native_amx_plan_digest(coordinator: RoutingDecision, participants: &[RouteLeg]) -> Hash {
    let mut bytes = Vec::with_capacity(24 + participants.len() * 13);
    bytes.extend_from_slice(b"iroha:native-amx-plan:v1");
    bytes.push(0);
    bytes.extend_from_slice(&coordinator.lane_id.as_u32().to_le_bytes());
    bytes.extend_from_slice(&coordinator.dataspace_id.as_u64().to_le_bytes());
    for participant in participants {
        bytes.push(1);
        bytes.extend_from_slice(&participant.route.lane_id.as_u32().to_le_bytes());
        bytes.extend_from_slice(&participant.route.dataspace_id.as_u64().to_le_bytes());
    }
    Hash::new(bytes)
}

fn resolve_policy_routing_plan(
    policy: &LaneRoutingPolicy,
    matched_rule: Option<&LaneRoutingRule>,
    mut target: TransactionDataspaceTarget,
    lane_catalog: &LaneCatalog,
    dataspace_catalog: &DataSpaceCatalog,
    tx: Option<&dyn TransactionRoutingView>,
    autoscale_range: Option<AutoscaleElasticRange>,
) -> Result<RoutingPlan, RoutingResolveError> {
    add_smart_contract_deploy_policy_participant(&mut target, matched_rule);

    if !target.participants.is_empty()
        && (target.participants.len() > 1 || target.coordinator_route)
    {
        let coordinator_dataspace = if target.coordinator_route {
            DataSpaceId::UNIVERSAL
        } else {
            *target
                .participants
                .iter()
                .next()
                .expect("non-empty participants has first dataspace")
        };
        let coordinator_route =
            canonical_dataspace_route(coordinator_dataspace, lane_catalog, dataspace_catalog)?;
        let participants = target
            .participants
            .iter()
            .copied()
            .map(|dataspace_id| {
                canonical_dataspace_route(dataspace_id, lane_catalog, dataspace_catalog)
                    .map(|route| RouteLeg::new(route, RouteLegRole::Participant))
            })
            .collect::<Result<Vec<_>, _>>()?;
        return Ok(RoutingPlan::native_amx(coordinator_route, participants));
    }

    let decision = resolve_policy_routing_decision(
        policy,
        matched_rule,
        target.dataspace_id,
        target.coordinator_route,
        lane_catalog,
        dataspace_catalog,
        tx,
        autoscale_range,
    )?;
    Ok(RoutingPlan::single(decision))
}

fn add_smart_contract_deploy_policy_participant(
    target: &mut TransactionDataspaceTarget,
    matched_rule: Option<&LaneRoutingRule>,
) {
    let Some(rule_dataspace) = smart_contract_deploy_policy_dataspace(matched_rule) else {
        return;
    };
    let target_is_universal = target.dataspace_id == Some(DataSpaceId::UNIVERSAL);
    if target.participants.is_empty() && !target_is_universal {
        return;
    }
    if !target.participants.is_empty()
        && target
            .participants
            .iter()
            .all(|participant| *participant == rule_dataspace)
    {
        return;
    }

    target.participants.insert(rule_dataspace);
    target.dataspace_id = Some(DataSpaceId::UNIVERSAL);
    if target_is_universal {
        target.coordinator_route = true;
    }
}

fn smart_contract_deploy_policy_dataspace(
    matched_rule: Option<&LaneRoutingRule>,
) -> Option<DataSpaceId> {
    let rule = matched_rule?;
    let dataspace = rule.dataspace?;
    (dataspace != DataSpaceId::UNIVERSAL && rule_matches_smart_contract_deploy(rule))
        .then_some(dataspace)
}

fn rule_matches_smart_contract_deploy(rule: &LaneRoutingRule) -> bool {
    rule.matcher.instruction.as_deref().is_some_and(|matcher| {
        let matcher = matcher.trim();
        matches_label(matcher, "smartcontract::deploy")
            || matches_label(matcher, "smart_contract::deploy")
    })
}

fn resolve_policy_routing_decision(
    policy: &LaneRoutingPolicy,
    matched_rule: Option<&LaneRoutingRule>,
    target_dataspace: Option<DataSpaceId>,
    target_is_coordinator_route: bool,
    lane_catalog: &LaneCatalog,
    dataspace_catalog: &DataSpaceCatalog,
    tx: Option<&dyn TransactionRoutingView>,
    autoscale_range: Option<AutoscaleElasticRange>,
) -> Result<RoutingDecision, RoutingResolveError> {
    if target_is_coordinator_route && target_dataspace == Some(DataSpaceId::UNIVERSAL) {
        return canonical_dataspace_route(DataSpaceId::UNIVERSAL, lane_catalog, dataspace_catalog);
    }

    if let Some(dataspace_id) = target_dataspace {
        if let Some(rule) = matched_rule {
            reject_autoscale_owned_rule_lane(rule, lane_catalog)?;
            let decision = RoutingDecision::new(rule.lane, dataspace_id);
            if !lane_catalog.lanes().iter().any(|lane| lane.id == rule.lane) {
                return resolve_routing_decision(decision, lane_catalog, dataspace_catalog);
            }
            if let Some(rule_dataspace) = rule.dataspace
                && rule_dataspace != dataspace_id
            {
                return Err(RoutingResolveError::LaneDataspaceMismatch {
                    lane_id: rule.lane,
                    lane_dataspace_id: rule_dataspace,
                    dataspace_id,
                });
            }
            return resolve_routing_decision(decision, lane_catalog, dataspace_catalog);
        }
        return canonical_dataspace_route(dataspace_id, lane_catalog, dataspace_catalog);
    }

    if let Some(rule) = matched_rule {
        reject_autoscale_owned_rule_lane(rule, lane_catalog)?;
        let decision = RoutingDecision::new(
            rule.lane,
            rule.dataspace.unwrap_or(policy.default_dataspace),
        );
        return resolve_routing_decision(decision, lane_catalog, dataspace_catalog);
    }

    resolve_default_routing_decision(policy, lane_catalog, dataspace_catalog, tx, autoscale_range)
}

fn evaluate_query_policy_with_view(
    policy: &LaneRoutingPolicy,
    authority: &AccountId,
    state_view: Option<&StateView<'_>>,
) -> RoutingDecision {
    let matched_rule = policy
        .rules
        .iter()
        .find(|rule| query_rule_matches(rule, authority, state_view));
    let lane_id = matched_rule.map_or(policy.default_lane, |rule| rule.lane);
    let dataspace_id = matched_rule
        .and_then(|rule| rule.dataspace)
        .unwrap_or(policy.default_dataspace);
    RoutingDecision::new(lane_id, dataspace_id)
}

/// Resolve the configured routing policy for a signed query authority.
///
/// Query routing intentionally ignores transaction-instruction matchers because
/// queries do not carry ISI batches. Rules without an instruction matcher still
/// participate, including account-scoped rules and explicit catch-all rules.
pub fn resolve_query_routing_decision(
    policy: &LaneRoutingPolicy,
    lane_catalog: &LaneCatalog,
    dataspace_catalog: &DataSpaceCatalog,
    authority: &AccountId,
    state_view: Option<&StateView<'_>>,
) -> Result<RoutingDecision, RoutingResolveError> {
    if let Some(state_view) = state_view {
        let matched_rule = policy
            .rules
            .iter()
            .find(|rule| query_rule_matches(rule, authority, Some(state_view)));
        let target_dataspace = account_dataspace_target(
            Some(state_view.world()),
            authority,
            Some(state_view_ledger_time_ms(state_view)),
        );
        return resolve_policy_routing_decision(
            policy,
            matched_rule,
            target_dataspace,
            target_dataspace == Some(DataSpaceId::UNIVERSAL),
            lane_catalog,
            dataspace_catalog,
            None,
            Some(AutoscaleElasticRange::from_nexus_at_height(
                state_view.nexus(),
                u64::try_from(state_view.height()).unwrap_or(u64::MAX),
            )),
        );
    }
    let matched_rule = policy
        .rules
        .iter()
        .find(|rule| query_rule_matches(rule, authority, None));
    resolve_policy_routing_decision(
        policy,
        matched_rule,
        None,
        false,
        lane_catalog,
        dataspace_catalog,
        None,
        None,
    )
}

fn resolve_query_routing_decision_with_world<W: WorldReadOnly>(
    policy: &LaneRoutingPolicy,
    lane_catalog: &LaneCatalog,
    dataspace_catalog: &DataSpaceCatalog,
    authority: &AccountId,
    world: &W,
    ledger_time_ms: Option<u64>,
    autoscale_range: Option<AutoscaleElasticRange>,
) -> Result<RoutingDecision, RoutingResolveError> {
    let matched_rule = policy.rules.iter().find(|rule| {
        query_rule_matches_with_world(rule, authority, dataspace_catalog, world, ledger_time_ms)
    });
    let target_dataspace = account_dataspace_target(Some(world), authority, ledger_time_ms);
    resolve_policy_routing_decision(
        policy,
        matched_rule,
        target_dataspace,
        target_dataspace == Some(DataSpaceId::UNIVERSAL),
        lane_catalog,
        dataspace_catalog,
        None,
        autoscale_range,
    )
}

/// Resolve a policy decision against lane/dataspace catalogs without fallback.
///
/// This function intentionally rejects unresolved or ambiguous combinations
/// instead of silently rewriting them to defaults.
pub fn resolve_routing_decision(
    decision: RoutingDecision,
    lane_catalog: &LaneCatalog,
    dataspace_catalog: &DataSpaceCatalog,
) -> Result<RoutingDecision, RoutingResolveError> {
    let Some(lane) = lane_catalog
        .lanes()
        .iter()
        .find(|lane| lane.id == decision.lane_id)
    else {
        return Err(RoutingResolveError::UnknownLane {
            lane_id: decision.lane_id,
        });
    };

    let dataspace_known = dataspace_catalog
        .entries()
        .iter()
        .any(|entry| entry.id == decision.dataspace_id);
    let default_public_lane_for_dynamic_dataspace = decision.dataspace_id != DataSpaceId::UNIVERSAL
        && lane.id == LaneId::SINGLE
        && lane.dataspace_id == DataSpaceId::UNIVERSAL;
    if !dataspace_known && !default_public_lane_for_dynamic_dataspace {
        return Err(RoutingResolveError::UnknownDataspace {
            dataspace_id: decision.dataspace_id,
        });
    }

    if lane.dataspace_id != decision.dataspace_id {
        if lane.id == LaneId::SINGLE
            && lane.dataspace_id == DataSpaceId::UNIVERSAL
            && legacy_single_lane_for_dataspace(decision.dataspace_id, lane_catalog).is_some()
        {
            return Ok(decision);
        }
        return Err(RoutingResolveError::LaneDataspaceMismatch {
            lane_id: lane.id,
            lane_dataspace_id: lane.dataspace_id,
            dataspace_id: decision.dataspace_id,
        });
    }

    Ok(decision)
}

fn legacy_single_lane_for_dataspace(
    dataspace_id: DataSpaceId,
    lane_catalog: &LaneCatalog,
) -> Option<LaneId> {
    if dataspace_id == DataSpaceId::UNIVERSAL {
        return None;
    }
    let has_dataspace_lane = lane_catalog
        .lanes()
        .iter()
        .any(|lane| lane.dataspace_id == dataspace_id);
    if has_dataspace_lane {
        return None;
    }
    lane_catalog
        .lanes()
        .iter()
        .find(|lane| {
            lane.id == LaneId::SINGLE
                && lane.dataspace_id == DataSpaceId::UNIVERSAL
                && !lane_uses_reserved_autoscale_metadata(lane)
        })
        .map(|lane| lane.id)
}

fn rule_matches(
    rule: &LaneRoutingRule,
    tx: &dyn TransactionRoutingView,
    state_view: Option<&StateView<'_>>,
) -> bool {
    let matcher = &rule.matcher;

    if let Some(account) = matcher.account.as_deref()
        && !tx
            .authority_opt()
            .is_some_and(|authority| account_matches(account, authority, state_view))
    {
        return false;
    }

    if let Some(instruction) = matcher.instruction.as_deref()
        && !instructions_match(instruction, tx, state_view)
    {
        return false;
    }

    true
}

fn rule_matches_with_world<W: WorldReadOnly>(
    rule: &LaneRoutingRule,
    tx: &dyn TransactionRoutingView,
    dataspace_catalog: &DataSpaceCatalog,
    world: &W,
    ledger_time_ms: Option<u64>,
) -> bool {
    let matcher = &rule.matcher;

    if let Some(account) = matcher.account.as_deref()
        && !tx.authority_opt().is_some_and(|authority| {
            account_matches_with_world(account, authority, dataspace_catalog, world, ledger_time_ms)
        })
    {
        return false;
    }

    if let Some(instruction) = matcher.instruction.as_deref()
        && !instructions_match_with_world(instruction, tx, dataspace_catalog, world, ledger_time_ms)
    {
        return false;
    }

    true
}

fn query_rule_matches(
    rule: &LaneRoutingRule,
    authority: &AccountId,
    state_view: Option<&StateView<'_>>,
) -> bool {
    if rule.matcher.instruction.is_some() {
        return false;
    }

    rule.matcher.account.as_deref().map_or(true, |account| {
        account_matches(account, authority, state_view)
    })
}

fn query_rule_matches_with_world<W: WorldReadOnly>(
    rule: &LaneRoutingRule,
    authority: &AccountId,
    dataspace_catalog: &DataSpaceCatalog,
    world: &W,
    ledger_time_ms: Option<u64>,
) -> bool {
    if rule.matcher.instruction.is_some() {
        return false;
    }

    rule.matcher.account.as_deref().map_or(true, |account| {
        account_matches_with_world(account, authority, dataspace_catalog, world, ledger_time_ms)
    })
}

fn account_matches_literal_or_encoded(pattern: &str, authority: &AccountId) -> bool {
    if authority.to_string() == pattern {
        return true;
    }
    iroha_data_model::account::AccountId::parse_encoded(pattern)
        .map(iroha_data_model::account::ParsedAccountId::into_account_id)
        .is_ok_and(|parsed| parsed == *authority)
}

fn account_matches(
    pattern: &str,
    authority: &iroha_data_model::account::AccountId,
    state_view: Option<&StateView<'_>>,
) -> bool {
    let pattern = pattern.trim();
    if pattern.is_empty() {
        return false;
    }

    if account_matches_literal_or_encoded(pattern, authority) {
        return true;
    }

    let Some(state_view) = state_view else {
        return false;
    };

    account_matches_with_world(
        pattern,
        authority,
        &state_view.nexus().dataspace_catalog,
        state_view.world(),
        Some(state_view_ledger_time_ms(state_view)),
    )
}

fn account_matches_with_world<W: WorldReadOnly>(
    pattern: &str,
    authority: &AccountId,
    dataspace_catalog: &DataSpaceCatalog,
    world: &W,
    ledger_time_ms: Option<u64>,
) -> bool {
    let pattern = pattern.trim();
    if pattern.is_empty() {
        return false;
    }

    if account_matches_literal_or_encoded(pattern, authority) {
        return true;
    }

    if let Some(scope) = pattern.strip_prefix("*@") {
        return account_matches_alias_scope_with_world(
            scope,
            authority,
            dataspace_catalog,
            world,
            ledger_time_ms,
        );
    }

    AccountAlias::from_literal(pattern, dataspace_catalog)
        .ok()
        .is_some_and(|alias| {
            ledger_time_ms.is_some_and(|now_ms| {
                crate::sns::resolve_active_account_alias(world, dataspace_catalog, &alias, now_ms)
                    .as_ref()
                    == Some(authority)
            })
        })
}

fn account_matches_alias_scope(
    scope: &str,
    account_id: &AccountId,
    state_view: &StateView<'_>,
) -> bool {
    account_matches_alias_scope_with_world(
        scope,
        account_id,
        &state_view.nexus().dataspace_catalog,
        state_view.world(),
        Some(state_view_ledger_time_ms(state_view)),
    )
}

fn account_matches_alias_scope_with_world<W: WorldReadOnly>(
    scope: &str,
    account_id: &AccountId,
    dataspace_catalog: &DataSpaceCatalog,
    world: &W,
    ledger_time_ms: Option<u64>,
) -> bool {
    let scope = scope.trim().to_ascii_lowercase();
    if scope.is_empty() {
        return false;
    }

    // When the committed directory has an entry, it is authoritative: malformed
    // or missing scope material must not fall through to a partial alias index.
    if world.account_scope_directory().get(account_id).is_some() {
        return world
            .account_scope_hierarchy(account_id)
            .ok()
            .is_some_and(|hierarchy| {
                hierarchy.into_iter().any(|(dataspace_id, domains)| {
                    dataspace_catalog
                        .by_id(dataspace_id)
                        .is_some_and(|entry| entry.alias.eq_ignore_ascii_case(scope.as_str()))
                        || domains
                            .into_iter()
                            .any(|domain| domain.to_string().eq_ignore_ascii_case(scope.as_str()))
                })
            });
    }

    let Some(now_ms) = ledger_time_ms else {
        return false;
    };
    world
        .bound_account_aliases(account_id)
        .into_iter()
        .any(|alias| {
            if crate::sns::resolve_active_account_alias(world, dataspace_catalog, &alias, now_ms)
                .as_ref()
                != Some(account_id)
            {
                return false;
            }
            alias
                .to_literal(dataspace_catalog)
                .ok()
                .and_then(|literal| {
                    literal
                        .rsplit_once('@')
                        .map(|(_, alias_scope)| alias_scope == scope.as_str())
                })
                .unwrap_or(false)
        })
}

fn instructions_match(
    matcher: &str,
    tx: &dyn TransactionRoutingView,
    state_view: Option<&StateView<'_>>,
) -> bool {
    let matcher_norm = matcher.trim().to_ascii_lowercase();
    if matcher_norm.is_empty() {
        return false;
    }
    let (matcher_label, destination_scope) = split_instruction_matcher(&matcher_norm);
    if matcher_label.is_empty() {
        return false;
    }

    tx.any_matching_instruction(&mut |instruction| {
        instruction_matches(matcher_label, destination_scope, instruction, state_view)
    })
}

fn instructions_match_with_world<W: WorldReadOnly>(
    matcher: &str,
    tx: &dyn TransactionRoutingView,
    dataspace_catalog: &DataSpaceCatalog,
    world: &W,
    ledger_time_ms: Option<u64>,
) -> bool {
    let matcher_norm = matcher.trim().to_ascii_lowercase();
    if matcher_norm.is_empty() {
        return false;
    }
    let (matcher_label, destination_scope) = split_instruction_matcher(&matcher_norm);
    if matcher_label.is_empty() {
        return false;
    }

    tx.any_matching_instruction(&mut |instruction| {
        instruction_matches_with_world(
            matcher_label,
            destination_scope,
            instruction,
            dataspace_catalog,
            world,
            ledger_time_ms,
        )
    })
}

fn split_instruction_matcher(matcher: &str) -> (&str, Option<&str>) {
    if let Some((label, domain)) = matcher.rsplit_once('@')
        && label.starts_with("transfer")
    {
        let label = label.trim();
        let domain = domain.trim();
        if !label.is_empty() && !domain.is_empty() {
            return (label, Some(domain));
        }
    }

    (matcher, None)
}

fn instruction_matches(
    matcher: &str,
    destination_scope: Option<&str>,
    instruction: &dyn Instruction,
    state_view: Option<&StateView<'_>>,
) -> bool {
    if destination_scope.is_some_and(|scope| {
        !transfer_destination_matches_alias_scope(instruction, scope, state_view)
    }) {
        return false;
    }

    if instruction_label_matches(matcher, instruction) {
        return true;
    }

    let id = Instruction::id(instruction).to_ascii_lowercase();
    if matches_label(matcher, &id) {
        return true;
    }

    id.split("::").any(|segment| {
        matches_label(matcher, segment)
            || segment
                .strip_suffix("box")
                .is_some_and(|trimmed| !trimmed.is_empty() && matches_label(matcher, trimmed))
    })
}

fn instruction_matches_with_world<W: WorldReadOnly>(
    matcher: &str,
    destination_scope: Option<&str>,
    instruction: &dyn Instruction,
    dataspace_catalog: &DataSpaceCatalog,
    world: &W,
    ledger_time_ms: Option<u64>,
) -> bool {
    if destination_scope.is_some_and(|scope| {
        !transfer_destination_matches_alias_scope_with_world(
            instruction,
            scope,
            dataspace_catalog,
            world,
            ledger_time_ms,
        )
    }) {
        return false;
    }

    if instruction_label_matches(matcher, instruction) {
        return true;
    }

    let id = Instruction::id(instruction).to_ascii_lowercase();
    if matches_label(matcher, &id) {
        return true;
    }

    id.split("::").any(|segment| {
        matches_label(matcher, segment)
            || segment
                .strip_suffix("box")
                .is_some_and(|trimmed| !trimmed.is_empty() && matches_label(matcher, trimmed))
    })
}

fn transfer_destination_matches_alias_scope(
    instruction: &dyn Instruction,
    scope: &str,
    state_view: Option<&StateView<'_>>,
) -> bool {
    let scope = scope.trim();
    if scope.is_empty() {
        return false;
    }

    let any = instruction.as_any();
    let Some(transfer) = any.downcast_ref::<TransferBox>() else {
        return false;
    };

    let destination = match transfer {
        TransferBox::Domain(transfer) => {
            return domain_scope_matches(scope, &transfer.object);
        }
        TransferBox::AssetDefinition(transfer) => {
            return asset_definition_scope_matches(scope, &transfer.object, state_view);
        }
        TransferBox::Asset(transfer) => &transfer.destination,
        TransferBox::Nft(transfer) => &transfer.destination,
    };
    let Some(state_view) = state_view else {
        return false;
    };
    account_matches_alias_scope(scope, destination, state_view)
}

fn transfer_destination_matches_alias_scope_with_world<W: WorldReadOnly>(
    instruction: &dyn Instruction,
    scope: &str,
    dataspace_catalog: &DataSpaceCatalog,
    world: &W,
    ledger_time_ms: Option<u64>,
) -> bool {
    let scope = scope.trim();
    if scope.is_empty() {
        return false;
    }

    let any = instruction.as_any();
    let Some(transfer) = any.downcast_ref::<TransferBox>() else {
        return false;
    };

    let destination = match transfer {
        TransferBox::Domain(transfer) => {
            return domain_scope_matches(scope, &transfer.object);
        }
        TransferBox::AssetDefinition(transfer) => {
            return asset_definition_scope_matches_with_world(scope, &transfer.object, world);
        }
        TransferBox::Asset(transfer) => &transfer.destination,
        TransferBox::Nft(transfer) => &transfer.destination,
    };
    account_matches_alias_scope_with_world(
        scope,
        destination,
        dataspace_catalog,
        world,
        ledger_time_ms,
    )
}

fn domain_scope_matches(scope: &str, domain_id: &DomainId) -> bool {
    scope.eq_ignore_ascii_case(domain_id.to_string().as_str())
        || scope.eq_ignore_ascii_case(domain_id.dataspace().as_ref())
}

fn asset_definition_scope_matches(
    scope: &str,
    asset_definition_id: &AssetDefinitionId,
    state_view: Option<&StateView<'_>>,
) -> bool {
    asset_definition_id
        .try_domain()
        .cloned()
        .or_else(|| {
            state_view.and_then(|view| {
                view.world
                    .asset_definition(asset_definition_id)
                    .ok()
                    .and_then(|definition| definition.id.try_domain().cloned())
            })
        })
        .is_some_and(|domain_id| domain_scope_matches(scope, &domain_id))
}

fn asset_definition_scope_matches_with_world<W: WorldReadOnly>(
    scope: &str,
    asset_definition_id: &AssetDefinitionId,
    world: &W,
) -> bool {
    asset_definition_id
        .try_domain()
        .cloned()
        .or_else(|| {
            world
                .asset_definition(asset_definition_id)
                .ok()
                .and_then(|definition| definition.id.try_domain().cloned())
        })
        .is_some_and(|domain_id| domain_scope_matches(scope, &domain_id))
}

fn instruction_label_matches(matcher: &str, instruction: &dyn Instruction) -> bool {
    let any = instruction.as_any();

    if let Some(register) = any.downcast_ref::<RegisterBox>() {
        let variant = match register {
            RegisterBox::Peer(_) => "register::peer",
            RegisterBox::Domain(_) => "register::domain",
            RegisterBox::Account(_) => "register::account",
            RegisterBox::AssetDefinition(_) => "register::asset_definition",
            RegisterBox::Nft(_) => "register::nft",
            RegisterBox::Role(_) => "register::role",
            RegisterBox::Trigger(_) => "register::trigger",
        };
        return matches_box_variant(matcher, "register", variant);
    }

    if let Some(unregister) = any.downcast_ref::<UnregisterBox>() {
        let variant = match unregister {
            UnregisterBox::Peer(_) => "unregister::peer",
            UnregisterBox::Domain(_) => "unregister::domain",
            UnregisterBox::Account(_) => "unregister::account",
            UnregisterBox::AssetDefinition(_) => "unregister::asset_definition",
            UnregisterBox::Nft(_) => "unregister::nft",
            UnregisterBox::Role(_) => "unregister::role",
            UnregisterBox::Trigger(_) => "unregister::trigger",
        };
        return matches_box_variant(matcher, "unregister", variant);
    }

    if let Some(mint) = any.downcast_ref::<MintBox>() {
        let variant = match mint {
            MintBox::Asset(_) => "mint::asset",
            MintBox::TriggerRepetitions(_) => "mint::trigger_repetitions",
        };
        return matches_box_variant(matcher, "mint", variant);
    }

    if let Some(burn) = any.downcast_ref::<BurnBox>() {
        let variant = match burn {
            BurnBox::Asset(_) => "burn::asset",
            BurnBox::TriggerRepetitions(_) => "burn::trigger_repetitions",
        };
        return matches_box_variant(matcher, "burn", variant);
    }

    if let Some(transfer) = any.downcast_ref::<TransferBox>() {
        let variant = match transfer {
            TransferBox::Domain(_) => "transfer::domain",
            TransferBox::AssetDefinition(_) => "transfer::asset_definition",
            TransferBox::Asset(_) => "transfer::asset",
            TransferBox::Nft(_) => "transfer::nft",
        };
        return matches_box_variant(matcher, "transfer", variant);
    }

    if let Some(set_key_value) = any.downcast_ref::<SetKeyValueBox>() {
        let variant = match set_key_value {
            SetKeyValueBox::Domain(_) => "set_key_value::domain",
            SetKeyValueBox::Account(_) => "set_key_value::account",
            SetKeyValueBox::AssetDefinition(_) => "set_key_value::asset_definition",
            SetKeyValueBox::Nft(_) => "set_key_value::nft",
            SetKeyValueBox::Trigger(_) => "set_key_value::trigger",
        };
        return matches_box_variant(matcher, "set_key_value", variant);
    }

    if let Some(remove_key_value) = any.downcast_ref::<RemoveKeyValueBox>() {
        let variant = match remove_key_value {
            RemoveKeyValueBox::Domain(_) => "remove_key_value::domain",
            RemoveKeyValueBox::Account(_) => "remove_key_value::account",
            RemoveKeyValueBox::AssetDefinition(_) => "remove_key_value::asset_definition",
            RemoveKeyValueBox::Nft(_) => "remove_key_value::nft",
            RemoveKeyValueBox::Trigger(_) => "remove_key_value::trigger",
        };
        return matches_box_variant(matcher, "remove_key_value", variant);
    }

    if let Some(grant) = any.downcast_ref::<GrantBox>() {
        let variant = match grant {
            GrantBox::Permission(_) => "grant::permission",
            GrantBox::Role(_) => "grant::role",
            GrantBox::RolePermission(_) => "grant::role_permission",
        };
        return matches_box_variant(matcher, "grant", variant);
    }

    if let Some(revoke) = any.downcast_ref::<RevokeBox>() {
        let variant = match revoke {
            RevokeBox::Permission(_) => "revoke::permission",
            RevokeBox::Role(_) => "revoke::role",
            RevokeBox::RolePermission(_) => "revoke::role_permission",
        };
        return matches_box_variant(matcher, "revoke", variant);
    }

    if any.is::<RegisterSmartContractCode>()
        || any.is::<RegisterSmartContractBytes>()
        || any.is::<UploadSmartContractCodeChunk>()
        || any.is::<FinalizeSmartContractCodeUpload>()
        || any.is::<CommitContractDeployment>()
    {
        return matches_label(matcher, "smartcontract::deploy")
            || matches_label(matcher, "smart_contract::deploy");
    }

    if any.is::<Shield>() {
        return matches_zk_instruction_label(matcher, "shield");
    }

    if any.is::<ZkTransfer>() {
        return matches_zk_instruction_label(matcher, "zk_transfer");
    }

    if any.is::<Unshield>() {
        return matches_zk_instruction_label(matcher, "unshield");
    }

    false
}

fn matches_box_variant(matcher: &str, base: &str, variant: &str) -> bool {
    matches_label(matcher, base) || matches_label(matcher, variant)
}

fn matches_zk_instruction_label(matcher: &str, variant: &str) -> bool {
    matches_label(matcher, "zk")
        || matches_label(matcher, variant)
        || matches_label(matcher, &format!("zk::{variant}"))
}

fn matches_label(matcher: &str, label: &str) -> bool {
    label == matcher || eq_ignoring_underscores(label, matcher)
}

fn eq_ignoring_underscores(left: &str, right: &str) -> bool {
    let mut left_iter = left.bytes().filter(|byte| *byte != b'_');
    let mut right_iter = right.bytes().filter(|byte| *byte != b'_');
    loop {
        match (left_iter.next(), right_iter.next()) {
            (None, None) => return true,
            (Some(left_byte), Some(right_byte)) if left_byte == right_byte => {}
            _ => return false,
        }
    }
}

/// Strategy object that derives lane/dataspace assignments for queued transactions.
pub trait LaneRouter: Send + Sync + 'static {
    /// Route the given transaction without requiring a state snapshot.
    fn route(&self, tx: &dyn TransactionRoutingView) -> RoutingDecision;

    /// Route the given transaction using an already acquired state view.
    ///
    /// Routers that require dynamic world-state can override this method and
    /// [`LaneRouter::route_without_state`].
    fn route_with_view(
        &self,
        tx: &dyn TransactionRoutingView,
        _state_view: &StateView<'_>,
    ) -> RoutingDecision {
        self.route(tx)
    }

    /// Route the given transaction with narrow state access when possible.
    ///
    /// The default implementation prefers [`LaneRouter::route_without_state`]
    /// and only falls back to taking a short-lived [`StateView`] when needed.
    fn route_with_state(&self, tx: &dyn TransactionRoutingView, state: &State) -> RoutingDecision {
        if let Some(decision) = self.route_without_state(tx) {
            return decision;
        }
        let state_view = state.view();
        self.route_with_view(tx, &state_view)
    }

    /// Route the given transaction without a state snapshot when possible.
    ///
    /// Routers that do not depend on dynamic world-state can override this to
    /// avoid taking a full [`StateView`] in hot requeue paths.
    fn route_without_state(&self, tx: &dyn TransactionRoutingView) -> Option<RoutingDecision> {
        Some(self.route(tx))
    }

    /// Route the given transaction and return deterministic route-resolution errors.
    fn try_route(
        &self,
        tx: &dyn TransactionRoutingView,
    ) -> Result<RoutingDecision, RoutingResolveError> {
        Ok(self.route(tx))
    }

    /// Route with an existing state view and return deterministic route-resolution errors.
    fn try_route_with_view(
        &self,
        tx: &dyn TransactionRoutingView,
        state_view: &StateView<'_>,
    ) -> Result<RoutingDecision, RoutingResolveError> {
        Ok(self.route_with_view(tx, state_view))
    }

    /// Route with narrow state access and return deterministic route-resolution errors.
    fn try_route_with_state(
        &self,
        tx: &dyn TransactionRoutingView,
        state: &State,
    ) -> Result<RoutingDecision, RoutingResolveError> {
        if let Some(decision) = self.try_route_without_state(tx)? {
            return Ok(decision);
        }
        let state_view = state.view();
        self.try_route_with_view(tx, &state_view)
    }

    /// Route without state snapshot when possible and return deterministic route errors.
    fn try_route_without_state(
        &self,
        tx: &dyn TransactionRoutingView,
    ) -> Result<Option<RoutingDecision>, RoutingResolveError> {
        Ok(self.route_without_state(tx))
    }

    /// Build the full routing plan for a transaction and return deterministic errors.
    fn try_route_plan(
        &self,
        tx: &dyn TransactionRoutingView,
    ) -> Result<RoutingPlan, RoutingResolveError> {
        self.try_route(tx)
            .map(|route| RoutingPlan::Single(RouteLeg::new(route, RouteLegRole::Coordinator)))
    }

    /// Build the full routing plan with an existing state view.
    fn try_route_plan_with_view(
        &self,
        tx: &dyn TransactionRoutingView,
        state_view: &StateView<'_>,
    ) -> Result<RoutingPlan, RoutingResolveError> {
        self.try_route_with_view(tx, state_view)
            .map(|route| RoutingPlan::Single(RouteLeg::new(route, RouteLegRole::Coordinator)))
    }

    /// Build the full routing plan with narrow state access when possible.
    fn try_route_plan_with_state(
        &self,
        tx: &dyn TransactionRoutingView,
        state: &State,
    ) -> Result<RoutingPlan, RoutingResolveError> {
        if let Some(plan) = self.try_route_plan_without_state(tx)? {
            return Ok(plan);
        }
        let state_view = state.view();
        self.try_route_plan_with_view(tx, &state_view)
    }

    /// Build the full routing plan without state when possible.
    fn try_route_plan_without_state(
        &self,
        tx: &dyn TransactionRoutingView,
    ) -> Result<Option<RoutingPlan>, RoutingResolveError> {
        Ok(self
            .try_route_without_state(tx)?
            .map(|route| RoutingPlan::Single(RouteLeg::new(route, RouteLegRole::Coordinator))))
    }
}

/// Trivial router that keeps the single-lane/universal-dataspace behaviour.
#[derive(Copy, Clone, Debug, Default)]
pub struct SingleLaneRouter;

impl SingleLaneRouter {
    /// Create a router that always selects the default single lane/universal dataspace.
    #[must_use]
    pub const fn new() -> Self {
        Self
    }
}

impl LaneRouter for SingleLaneRouter {
    fn route(&self, _tx: &dyn TransactionRoutingView) -> RoutingDecision {
        RoutingDecision::new(LaneId::SINGLE, DataSpaceId::UNIVERSAL)
    }
}

/// Router that applies the declarative policy derived from configuration.
#[derive(Debug, Clone)]
pub struct ConfigLaneRouter {
    policy: Arc<LaneRoutingPolicy>,
    dataspace_catalog: Arc<DataSpaceCatalog>,
    lane_catalog: Arc<LaneCatalog>,
}

enum StatelessRoutingStatus {
    RequiresState,
    Direct(RoutingDecision),
    Policy,
}

impl ConfigLaneRouter {
    /// Build a router from the validated runtime configuration.
    #[must_use]
    pub fn new(
        policy: LaneRoutingPolicy,
        dataspace_catalog: DataSpaceCatalog,
        lane_catalog: LaneCatalog,
    ) -> Self {
        Self {
            policy: Arc::new(policy),
            dataspace_catalog: Arc::new(dataspace_catalog),
            lane_catalog: Arc::new(lane_catalog),
        }
    }

    fn stateless_routing_status(
        &self,
        tx: &dyn TransactionRoutingView,
    ) -> Result<StatelessRoutingStatus, RoutingResolveError> {
        // Corridor participants and state-derived targets must be resolved against a world view.
        if transaction_contains_fx_corridor_settlement(tx)
            || dataspace_scoped_permission_routing_requires_state(tx)
            || transaction_target_routing_requires_state(tx)
        {
            return Ok(StatelessRoutingStatus::RequiresState);
        }
        if let Some(decision) = direct_routing_decision(
            tx,
            self.lane_catalog.as_ref(),
            self.dataspace_catalog.as_ref(),
            None,
        )? {
            return Ok(StatelessRoutingStatus::Direct(decision));
        }
        if policy_needs_state(self.policy.as_ref()) {
            return Ok(StatelessRoutingStatus::RequiresState);
        }
        let target =
            transaction_dataspace_routing_target(tx, Some(self.dataspace_catalog.as_ref()), None)?;
        let matched_rule = self
            .policy
            .rules
            .iter()
            .any(|rule| rule_matches(rule, tx, None));
        if target.is_none() && !matched_rule {
            return Ok(StatelessRoutingStatus::RequiresState);
        }
        if let Some(account_id) = account_permission_holder_routing_target(tx)
            && !self
                .policy
                .rules
                .iter()
                .any(|rule| query_rule_matches(rule, account_id, None))
        {
            return Ok(StatelessRoutingStatus::RequiresState);
        }
        Ok(StatelessRoutingStatus::Policy)
    }
}

impl LaneRouter for ConfigLaneRouter {
    fn route(&self, tx: &dyn TransactionRoutingView) -> RoutingDecision {
        evaluate_policy(&self.policy, tx)
    }

    fn route_with_view(
        &self,
        tx: &dyn TransactionRoutingView,
        state_view: &StateView<'_>,
    ) -> RoutingDecision {
        self.try_route_with_view(tx, state_view)
            .unwrap_or_else(|_| {
                fail_closed_policy_route_with_view(
                    &state_view.nexus().routing_policy,
                    tx,
                    state_view,
                )
            })
    }

    fn route_without_state(&self, tx: &dyn TransactionRoutingView) -> Option<RoutingDecision> {
        self.try_route_without_state(tx).ok().flatten()
    }

    fn try_route(
        &self,
        tx: &dyn TransactionRoutingView,
    ) -> Result<RoutingDecision, RoutingResolveError> {
        evaluate_policy_with_catalog(
            self.policy.as_ref(),
            self.lane_catalog.as_ref(),
            self.dataspace_catalog.as_ref(),
            tx,
        )
    }

    fn try_route_plan(
        &self,
        tx: &dyn TransactionRoutingView,
    ) -> Result<RoutingPlan, RoutingResolveError> {
        evaluate_policy_plan_with_catalog(
            self.policy.as_ref(),
            self.lane_catalog.as_ref(),
            self.dataspace_catalog.as_ref(),
            tx,
        )
    }

    fn try_route_with_view(
        &self,
        tx: &dyn TransactionRoutingView,
        state_view: &StateView<'_>,
    ) -> Result<RoutingDecision, RoutingResolveError> {
        let nexus = state_view.nexus();
        if let Some(decision) = direct_routing_decision(
            tx,
            &nexus.lane_catalog,
            &nexus.dataspace_catalog,
            Some(state_view),
        )? {
            return Ok(decision);
        }
        if let Some(account_id) = account_permission_holder_routing_target(tx) {
            return resolve_query_routing_decision(
                &nexus.routing_policy,
                &nexus.lane_catalog,
                &nexus.dataspace_catalog,
                account_id,
                Some(state_view),
            );
        }
        let mut target = transaction_dataspace_routing_target_info(
            tx,
            Some(&nexus.dataspace_catalog),
            Some(state_view),
        )?;
        let matched_rule = nexus
            .routing_policy
            .rules
            .iter()
            .find(|rule| rule_matches(rule, tx, Some(state_view)));
        apply_authority_dataspace_target(
            &mut target,
            authority_dataspace_target(Some(state_view), tx),
            matched_rule.is_some_and(|rule| rule.matcher.account.is_some()),
        );
        resolve_policy_routing_decision(
            &nexus.routing_policy,
            matched_rule,
            target.dataspace_id,
            target.coordinator_route,
            &nexus.lane_catalog,
            &nexus.dataspace_catalog,
            Some(tx),
            Some(AutoscaleElasticRange::from_nexus_at_height(
                nexus,
                u64::try_from(state_view.height()).unwrap_or(u64::MAX),
            )),
        )
    }

    fn try_route_plan_with_view(
        &self,
        tx: &dyn TransactionRoutingView,
        state_view: &StateView<'_>,
    ) -> Result<RoutingPlan, RoutingResolveError> {
        let nexus = state_view.nexus();
        let matched_rule = nexus
            .routing_policy
            .rules
            .iter()
            .find(|rule| rule_matches(rule, tx, Some(state_view)));
        if let Some(plan) = native_amx_fx_routing_plan_with_world(
            tx,
            matched_rule,
            &nexus.lane_catalog,
            &nexus.dataspace_catalog,
            state_view.world(),
            Some(state_view_ledger_time_ms(state_view)),
        )? {
            return Ok(plan);
        }
        if let Some(decision) = direct_routing_decision(
            tx,
            &nexus.lane_catalog,
            &nexus.dataspace_catalog,
            Some(state_view),
        )? {
            return Ok(RoutingPlan::single(decision));
        }
        if let Some(account_id) = account_permission_holder_routing_target(tx) {
            return resolve_query_routing_decision(
                &nexus.routing_policy,
                &nexus.lane_catalog,
                &nexus.dataspace_catalog,
                account_id,
                Some(state_view),
            )
            .map(RoutingPlan::single);
        }
        let mut target = transaction_dataspace_routing_target_info(
            tx,
            Some(&nexus.dataspace_catalog),
            Some(state_view),
        )?;
        apply_authority_dataspace_target(
            &mut target,
            authority_dataspace_target(Some(state_view), tx),
            matched_rule.is_some_and(|rule| rule.matcher.account.is_some()),
        );
        resolve_policy_routing_plan(
            &nexus.routing_policy,
            matched_rule,
            target,
            &nexus.lane_catalog,
            &nexus.dataspace_catalog,
            Some(tx),
            Some(AutoscaleElasticRange::from_nexus_at_height(
                nexus,
                u64::try_from(state_view.height()).unwrap_or(u64::MAX),
            )),
        )
    }

    fn try_route_without_state(
        &self,
        tx: &dyn TransactionRoutingView,
    ) -> Result<Option<RoutingDecision>, RoutingResolveError> {
        match self.stateless_routing_status(tx)? {
            StatelessRoutingStatus::RequiresState => Ok(None),
            StatelessRoutingStatus::Direct(decision) => Ok(Some(decision)),
            StatelessRoutingStatus::Policy => self.try_route(tx).map(Some),
        }
    }

    fn try_route_plan_without_state(
        &self,
        tx: &dyn TransactionRoutingView,
    ) -> Result<Option<RoutingPlan>, RoutingResolveError> {
        match self.stateless_routing_status(tx)? {
            StatelessRoutingStatus::RequiresState => Ok(None),
            StatelessRoutingStatus::Direct(decision) => Ok(Some(RoutingPlan::single(decision))),
            StatelessRoutingStatus::Policy => self.try_route_plan(tx).map(Some),
        }
    }
}

fn policy_needs_state(policy: &LaneRoutingPolicy) -> bool {
    policy
        .rules
        .iter()
        .any(|rule| matcher_needs_state(&rule.matcher))
}

fn matcher_needs_state(matcher: &LaneRoutingMatcher) -> bool {
    let account_needs_state = matcher.account.as_deref().is_some_and(|account| {
        let account = account.trim();
        account.contains('@')
    });

    let instruction_needs_state = matcher.instruction.as_deref().is_some_and(|instruction| {
        let instruction = instruction.trim().to_ascii_lowercase();
        instruction.starts_with("transfer") && instruction.rsplit_once('@').is_some()
    });

    account_needs_state || instruction_needs_state
}

fn transaction_target_routing_requires_state(tx: &dyn TransactionRoutingView) -> bool {
    let Some(executable) = transaction_executable(tx) else {
        return false;
    };

    match executable {
        Executable::Instructions(instructions) => instructions.iter().any(|instruction| {
            instruction_transaction_dataspace_target_needs_state(&**instruction)
        }),
        Executable::ContractCall(_) | Executable::Ivm(_) => false,
        Executable::Batch(items) => items.iter().any(|item| match item {
            ExecutableBatchItem::Instruction(instruction) => {
                instruction_transaction_dataspace_target_needs_state(&**instruction)
            }
            ExecutableBatchItem::ContractCall(_) => false,
        }),
        Executable::IvmProved(proved) => proved.overlay.iter().any(|instruction| {
            instruction_transaction_dataspace_target_needs_state(&**instruction)
        }),
    }
}

#[cfg(test)]
mod tests;
