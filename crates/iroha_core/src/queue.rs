//! Module with queue actor
//!
//! Handles transaction admission, TEU accounting, and per-lane telemetry
//! updates. Lane/dataspace routing is delegated to a pluggable router so the
//! queue can expose the actual Nexus assignments instead of single-lane
//! placeholders.
mod anonymous_ballots;
pub use anonymous_ballots::BallotAdmission;
mod payload_leases;
mod pending_order;
mod sumeragi_wake;
use pending_order::{GossipList, PendingOrderEntry, PendingOrderIndex};
pub(crate) use sumeragi_wake::SumeragiQueueRegistration;
use sumeragi_wake::SumeragiQueueReservation;
use sumeragi_wake::SumeragiQueueWake;
mod forgery_ingress;
use forgery_ingress::SubmissionOrigin;
pub use forgery_ingress::{ForgeryIngressError, SubmissionSource};
mod ingress_admission;
use ingress_admission::gossip_origin;
pub use ingress_admission::{IngressAdmission, IngressAdmissionUnavailable};
mod light_client_ingress;
mod pairing_bucket;
mod proof_ingress;
use proof_ingress::ProofCharge;
mod resident_owner;
pub(crate) use resident_owner::QueuedTransaction;
use resident_owner::{QueueResidentLedger, ResidentCounters, ResidentPartition};
mod router;
use crate::state::LaneLifecycleError;
#[cfg(feature = "telemetry")]
use crate::telemetry::{DataspaceTeuGaugeUpdate, LaneHeadroomCache, LaneTeuGaugeUpdate};
use crate::{
    EventsSender,
    compliance::{LaneComplianceContext, LaneComplianceEngine, LaneComplianceEvaluation},
    executor::{
        FeeAdmissionQuote, FeeChargeBound, FeeSponsorRelayLeaseCapacity, NexusFeeAdmissionError,
        quote_external_nexus_fee_admission,
    },
    gas,
    governance::manifest::{
        GovernanceGuardError, GovernanceRules, LaneManifestRegistry, LaneManifestRegistryHandle,
        LaneManifestStatus,
    },
    interlane::{LanePrivacyRegistry, verify_lane_privacy_proofs},
    nexus::space_directory::{
        LaneIdentityMetadataError,
        extract_authority_domains as extract_directory_authority_domains,
        extract_lane_identity_metadata as extract_directory_lane_identity_metadata,
    },
    prelude::*,
    publication_lock::PublicationMutex,
    state::{State, StateReadOnly, WorldReadOnly},
    status,
    sumeragi::lanes::routing::IngressFeeReads,
    telemetry::StateTelemetry,
    tx::{
        CheckedTransaction, allows_unregistered_authority_with_selection,
        instructions_allow_multisig_envelope_authority_with_selection,
    },
};
use core::time::Duration;
use dashmap::{DashMap, mapref::entry::Entry};
use eyre::Result;
#[cfg(test)]
use iroha_config::parameters::actual::LaneConfig as LaneGeometry;
use iroha_config::parameters::actual::{
    ConfidentialGas, GovernanceCatalog, LaneRegistry, LaneRoutingPolicy, Nexus, Pipeline,
    Queue as Config,
};
use iroha_crypto::{Hash, HashOf};
#[cfg(test)]
use iroha_data_model::block::BlockHeader;
use iroha_data_model::nexus::{
    DataSpaceCatalog, FeeDebitSource, FeeRejectionCode, FeeSponsorBeneficiaryEpochBudgetWindow,
    FeeSponsorBlockBudgetWindow, FeeSponsorBudgetCounterKey, FeeSponsorBudgetWindow,
    FeeSponsorProgramEpochBudgetWindow, FeeSponsorProgramId, LaneCatalog, LanePrivacyProof,
    UniversalAccountId,
};
#[cfg(test)]
use iroha_data_model::nexus::{LaneLifecyclePlan, LaneStorageProfile, LaneVisibility};
use iroha_data_model::{
    account::AccountId,
    asset::{AssetDefinitionId, AssetId},
    block::{ExternalExecutionContext, ExternalExecutionRouteLeg, ExternalExecutionRouteRole},
    events::pipeline::{TransactionEvent, TransactionStatus},
    isi::{
        InstructionBox,
        error::Mismatch,
        runtime_upgrade::{AttestRuntimeSupportV1, ContainRuntimeV1},
        smart_contract_code::{
            ActivateContractInstance, CommitContractDeployment, DeactivateContractInstance,
            FinalizeSmartContractCodeUpload, RegisterSmartContractBytes, RegisterSmartContractCode,
            RemoveSmartContractBytes, UploadSmartContractCodeChunk,
        },
    },
    transaction::{
        Executable, ExecutableBatchItem, SignedTransaction, TransactionDomain,
        TransactionEntrypoint, signed::TransactionPayload,
    },
};
use iroha_logger::{trace, warn};
use iroha_model_base::name::Name;
#[cfg(test)]
use iroha_model_base::peer::PeerId;
use iroha_model_base::{topology::DataSpaceId, topology::LaneId};
use iroha_primitives::{numeric::Quantity, time::TimeSource};
#[cfg(feature = "telemetry")]
use iroha_torii_shared::status::NexusLaneTeuBuckets;
use mv::storage::StorageReadOnly;
#[cfg(test)]
use norito::core as ncore;
use parking_lot::RwLock;
pub(crate) use payload_leases::{PendingPayloadLease, PendingPayloadSelection};
#[cfg(test)]
pub(crate) use router::account_pattern_refusal;
pub(crate) use router::{
    AccountLiteral, matchers_match_with_world, native_execution_target,
    native_instruction_execution_target, private_genesis_instruction_target,
};
pub use router::{
    ConfigLaneRouter, LaneRouter, NativeAmxRoutingPlan, RouteLeg, RouteLegRole, RoutingDecision,
    RoutingPlan, RoutingResolveError, TransactionRoutingView, evaluate_policy_plan_with_catalog,
    evaluate_policy_plan_with_catalog_and_world, evaluate_policy_plan_with_catalog_and_world_at,
    evaluate_policy_plan_with_nexus_and_world_at,
    evaluate_policy_plan_with_nexus_and_world_at_block_height, evaluate_policy_with_catalog,
    evaluate_policy_with_catalog_and_world, evaluate_policy_with_catalog_and_world_at,
    resolve_query_routing_decision, resolve_routing_decision,
};
#[cfg(test)]
use std::sync::mpsc;
use std::time::Instant;
use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    fmt,
    num::{NonZeroU64, NonZeroUsize},
    str::FromStr,
    sync::{
        Arc, LazyLock, OnceLock,
        atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering},
    },
};
use thiserror::Error;
use tokio::{
    sync::{Notify, watch},
    time::{MissedTickBehavior, interval},
};
pub(crate) mod policy_route;
type EntrypointHash = HashOf<TransactionEntrypoint>;
use crate::smartcontracts::isi::sccp::admission::{
    SccpAdmissionKeysV1, SccpExemptBlockBudgetV1, SccpExemptClassV1, SccpPendingClaimErrorV1,
    SccpPendingIndexV1,
};
#[cfg(test)]
fn queue_test_network_id() -> iroha_data_model::NetworkId {
    // Match the exact genesis hash in `iroha_config/iroha_test_config.toml` so
    // state-free queue fixtures remain in the same domain as `State::new`.
    let mut genesis_hash = [0; Hash::LENGTH];
    genesis_hash[Hash::LENGTH - 1] = 1;
    iroha_data_model::NetworkId::from_genesis_hash(HashOf::<BlockHeader>::from_untyped_unchecked(
        Hash::prehashed(genesis_hash),
    ))
}
/// Convert a queue routing plan into durable block execution-context legs.
#[must_use]
pub(crate) fn execution_context_legs_for_routing_plan(
    plan: &RoutingPlan,
) -> Vec<ExternalExecutionRouteLeg> {
    plan.legs()
        .into_iter()
        .map(|leg| {
            let role = match leg.role {
                RouteLegRole::Coordinator => ExternalExecutionRouteRole::Coordinator,
                RouteLegRole::Participant => ExternalExecutionRouteRole::Participant,
            };
            ExternalExecutionRouteLeg::new(leg.route.lane_id, leg.route.dataspace_id, role)
        })
        .collect()
}
/// Reconstruct the canonical routing plan and reject inconsistent redundant fields.
pub(crate) fn routing_plan_from_execution_context(
    context: &ExternalExecutionContext,
) -> Result<RoutingPlan, String> {
    let coordinator = context
        .routing_plan_legs
        .first()
        .ok_or_else(|| "execution context routing plan has no coordinator leg".to_owned())?;
    if coordinator.role != ExternalExecutionRouteRole::Coordinator
        || coordinator.lane_id != context.lane_id
        || coordinator.dataspace_id != context.dataspace_id
    {
        return Err(
            "execution context coordinator leg differs from its redundant route fields".to_owned(),
        );
    }
    let coordinator = RoutingDecision::new(coordinator.lane_id, coordinator.dataspace_id);
    let plan = if context.routing_plan_legs.len() == 1 {
        RoutingPlan::single(coordinator)
    } else {
        let participants = context
            .routing_plan_legs
            .iter()
            .skip(1)
            .map(|leg| {
                if leg.role != ExternalExecutionRouteRole::Participant {
                    return Err(
                        "execution context has a non-participant leg after its coordinator"
                            .to_owned(),
                    );
                }
                Ok(RouteLeg::new(
                    RoutingDecision::new(leg.lane_id, leg.dataspace_id),
                    RouteLegRole::Participant,
                ))
            })
            .collect::<Result<Vec<_>, String>>()?;
        RoutingPlan::native_amx(coordinator, participants)
    };
    if plan.digest() != context.routing_plan_digest
        || execution_context_legs_for_routing_plan(&plan) != context.routing_plan_legs
    {
        return Err(
            "execution context routing digest, roles, or leg order is noncanonical".to_owned(),
        );
    }
    Ok(plan)
}
/// Compare routing-plan topology while deliberately ignoring lane selection.
///
/// Roles, multiplicity, and plan variants remain significant.
#[must_use]
#[cfg(test)]
pub(crate) fn routing_plans_have_same_dataspace_role_topology(
    left: &RoutingPlan,
    right: &RoutingPlan,
) -> bool {
    if core::mem::discriminant(left) != core::mem::discriminant(right) {
        return false;
    }
    let topology = |plan: &RoutingPlan| {
        let mut legs = plan
            .legs()
            .into_iter()
            .map(|leg| {
                let role = u8::from(leg.role == RouteLegRole::Participant);
                (leg.route.dataspace_id, role)
            })
            .collect::<Vec<_>>();
        legs.sort_unstable();
        legs
    };
    topology(left) == topology(right)
}
/// Convert a queue routing plan into one durable external block execution context.
#[must_use]
#[cfg(test)]
pub(crate) fn execution_context_for_routing_plan(
    entrypoint_hash: HashOf<TransactionEntrypoint>,
    plan: &RoutingPlan,
) -> ExternalExecutionContext {
    let coordinator = plan.coordinator_route();
    ExternalExecutionContext::with_routing_plan(
        entrypoint_hash,
        coordinator.lane_id,
        coordinator.dataspace_id,
        plan.digest(),
        execution_context_legs_for_routing_plan(plan),
    )
}

/// Resolve every coordinator and participant leg in a full routing plan against active catalogs.
pub(crate) fn resolve_routing_plan_against_catalogs(
    plan: RoutingPlan,
    lane_catalog: &LaneCatalog,
    dataspace_catalog: &DataSpaceCatalog,
) -> Result<RoutingPlan, RoutingResolveError> {
    match plan {
        RoutingPlan::Single(leg) => {
            let route = resolve_routing_decision(leg.route, lane_catalog, dataspace_catalog)?;
            Ok(RoutingPlan::single(route))
        }
        RoutingPlan::NativeAmx(plan) => {
            let coordinator =
                resolve_routing_decision(plan.coordinator.route, lane_catalog, dataspace_catalog)?;
            let participants = plan
                .participants
                .into_iter()
                .map(|leg| {
                    resolve_routing_decision(leg.route, lane_catalog, dataspace_catalog)
                        .map(|route| RouteLeg::new(route, RouteLegRole::Participant))
                })
                .collect::<Result<Vec<_>, _>>()?;
            Ok(RoutingPlan::native_amx(coordinator, participants))
        }
    }
}

fn ensure_routing_plan_active_at_height(
    plan: &RoutingPlan,
    nexus: &Nexus,
    block_height: u64,
) -> Result<(), RoutingResolveError> {
    for leg in plan.legs() {
        let route = leg.route;
        if crate::state::consensus_lane_dataspace_at_height(route.lane_id, nexus, block_height)
            != Some(route.dataspace_id)
        {
            return Err(RoutingResolveError::InactiveLane {
                lane_id: route.lane_id,
                dataspace_id: route.dataspace_id,
            });
        }
    }
    Ok(())
}

fn resolve_routing_plan_against_nexus_at_height(
    plan: RoutingPlan,
    nexus: &Nexus,
    block_height: u64,
) -> Result<RoutingPlan, RoutingResolveError> {
    let plan =
        resolve_routing_plan_against_catalogs(plan, &nexus.lane_catalog, &nexus.dataspace_catalog)?;
    ensure_routing_plan_active_at_height(&plan, nexus, block_height)?;
    Ok(plan)
}

/// Validate the physical route against the applied catalog and the next proposal height.
/// Native logical lane selection is independently derived from `World.sumeragi_lanes`.
fn resolve_routing_plan_for_queue_admission(
    plan: RoutingPlan,
    nexus: &Nexus,
    committed_height: u64,
) -> Result<RoutingPlan, RoutingResolveError> {
    policy_route::resolve_plan_for_admission(plan, nexus, committed_height)
}

#[cfg(test)]
fn state_height_for_routing(state: &State) -> u64 {
    u64::try_from(state.committed_height()).unwrap_or(u64::MAX)
}

fn state_view_height_for_routing(state_view: &StateView<'_>) -> u64 {
    u64::try_from(state_view.height()).unwrap_or(u64::MAX)
}

fn nexus_with_route_catalogs(
    nexus: &Nexus,
    lane_catalog: &LaneCatalog,
    dataspace_catalog: &DataSpaceCatalog,
) -> Nexus {
    let mut nexus = nexus.clone();
    nexus.lane_catalog = lane_catalog.clone();
    nexus.dataspace_catalog = dataspace_catalog.clone();
    nexus.lane_config =
        iroha_config::parameters::actual::LaneConfig::from_catalog(&nexus.lane_catalog);
    nexus
}

/// Per-lane queue scheduling limits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LaneSchedulingLimits {
    /// TEU capacity per lane for telemetry snapshots.
    pub teu_capacity: u64,
    /// Starvation bound (slots) applied to dataspace metrics.
    pub starvation_bound_slots: u64,
}
impl LaneSchedulingLimits {
    /// Construct scheduling limits from explicit capacity and starvation configuration.
    pub const fn new(teu_capacity: u64, starvation_bound_slots: u64) -> Self {
        Self {
            teu_capacity,
            starvation_bound_slots,
        }
    }
}
/// Nexus-derived limits that influence queue telemetry and scheduling defaults.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct QueueLimits {
    fallback: LaneSchedulingLimits,
    per_lane: BTreeMap<LaneId, LaneSchedulingLimits>,
}
impl QueueLimits {
    fn fallback_from_nexus(nexus: &Nexus) -> LaneSchedulingLimits {
        LaneSchedulingLimits::new(
            u64::from(nexus.fusion.exit_teu),
            u64::from(nexus.da.rotation.window_slots.get()),
        )
    }
    /// Build limits using values from the runtime Nexus configuration.
    #[must_use]
    pub fn from_nexus(nexus: &Nexus) -> Self {
        let fallback = Self::fallback_from_nexus(nexus);
        let mut per_lane = BTreeMap::new();
        for lane in nexus.lane_catalog.lanes() {
            let limits = Self::lane_limits_from_policy(lane, fallback);
            per_lane.insert(lane.id, limits);
        }
        Self { fallback, per_lane }
    }
    /// Compare the complete projection without rebuilding its map for each admission.
    fn matches_policy(
        &self,
        fallback: LaneSchedulingLimits,
        lanes: &[iroha_data_model::nexus::LaneConfig],
    ) -> bool {
        // LaneCatalog guarantees unique IDs sorted in the same order as the map.
        // Compare in one pass, using exact membership if iteration order differs.
        self.fallback == fallback
            && self.per_lane.len() == lanes.len()
            && self.per_lane.iter().zip(lanes).all(|((id, stored), lane)| {
                let expected = Self::lane_limits_from_policy(lane, fallback);
                if *id == lane.id {
                    *stored == expected
                } else {
                    self.per_lane.get(&lane.id) == Some(&expected)
                }
            })
    }
    /// Derive lane-specific limits from typed overrides or fall back to the global defaults.
    pub(crate) fn lane_limits_from_policy(
        lane: &iroha_data_model::nexus::LaneConfig,
        fallback: LaneSchedulingLimits,
    ) -> LaneSchedulingLimits {
        let mut limits = fallback;
        if let Some(policy) = lane.scheduler.as_ref() {
            if let Some(teu_capacity) = policy.teu_capacity {
                limits.teu_capacity = teu_capacity.get();
            }
            if let Some(starvation_bound_slots) = policy.starvation_bound_slots {
                limits.starvation_bound_slots = starvation_bound_slots.get();
            }
        }
        limits
    }
    /// Return the scheduling limits associated with `lane`, falling back to the global defaults.
    #[must_use]
    pub fn for_lane(&self, lane: LaneId) -> LaneSchedulingLimits {
        self.per_lane.get(&lane).copied().unwrap_or(self.fallback)
    }
}
impl Default for QueueLimits {
    fn default() -> Self {
        Self::from_nexus(&Nexus::default())
    }
}
static GOV_CONTRACT_ADDRESS_METADATA_KEY: LazyLock<Name> = LazyLock::new(|| {
    Name::from_str("gov_contract_address").expect("static governance metadata key")
});
static GOV_APPROVERS_METADATA_KEY: LazyLock<Name> = LazyLock::new(|| {
    Name::from_str("gov_manifest_approvers").expect("static governance metadata key")
});
static CONTRACT_ADDRESS_METADATA_KEY: LazyLock<Name> =
    LazyLock::new(|| Name::from_str("contract_address").expect("static contract metadata key"));

/// Position within a lane builder's finite pass over the admission FIFO.
/// The first window freezes its upper bound so new arrivals cannot extend this pass.
#[derive(Clone, Copy, Default)]
pub(crate) struct PendingLaneCursor {
    from: u64,
    through: Option<u64>,
}

/// Queue for admitted transactions.
///
/// Producers publish under one mutation lock. Native lane and global payload builders sample
/// signed inputs without removing them; only applied global execution retires committed inputs.
pub struct Queue {
    events_sender: EventsSender,
    /// Resolves lane/dataspace assignments for queued transactions.
    router: RwLock<Arc<dyn LaneRouter>>,
    /// Optional lane compliance engine.
    lane_compliance: RwLock<Option<Arc<crate::compliance::LaneComplianceEngine>>>,
    /// Cached lane catalog for routing/telemetry.
    lane_catalog: RwLock<Arc<LaneCatalog>>,
    /// Cached dataspace catalog for routing/telemetry.
    dataspace_catalog: RwLock<Arc<DataSpaceCatalog>>,
    /// Cached routing policy used by the active router.
    routing_policy: RwLock<LaneRoutingPolicy>,
    /// Admission-ordered FIFO, expiry deadlines and canonical frame digests of every resident
    /// input, removed by key. Mutated only under `push_remove_lock`.
    pending_order: parking_lot::Mutex<PendingOrderIndex>,
    /// Accepted transactions addressed by `Hash`.
    /// Its exact shared control is prepaid from the original State pool and retains
    /// resident admission credit through its final original reader.
    txs: DashMap<EntrypointHash, QueuedTransaction>,
    /// Admission keys of every queued fee-exempt SCCP transaction (`specs/sccp.md` §4.19),
    /// maintained atomically with `txs` under `push_remove_lock`.
    pending_sccp_exempt: parking_lot::Mutex<SccpPendingIndexV1>,
    /// `(scope, nullifier)` of every resident signerless ballot: the verified pending holders
    /// of the ballot partition (`specs/parliament_private_ballot_design.md` §3.6). Claimed
    /// after a ballot verified and released when its carrier leaves the queue.
    pending_ballots: parking_lot::Mutex<anonymous_ballots::PendingBallotIndexV1>,
    /// Bounded in-flight and completed ballot proofs, rate and retry preference.
    ballot_verifiers: anonymous_ballots::BallotVerifiers,
    /// Node-local bounds of the ballot partition (`[queue.anonymous_ballots]`).
    ballot_bounds: iroha_config::parameters::actual::QueueAnonymousBallots,
    /// Node-wide SCCP forgery repeat cache (pairings in flight and refused signatures) and
    /// pairing bucket, shared by every ingress handle.
    forgery_ingress: parking_lot::Mutex<Option<forgery_ingress::ForgeryIngressState>>,
    /// Allowance of fee-exempt SCCP proof checks of each recent submission source.
    sccp_proof_ingress: parking_lot::Mutex<proof_ingress::ProofIngress>,
    /// Node-local pacing of those checks (`[queue.sccp_proofs]`).
    sccp_proof_bounds: iroha_config::parameters::actual::QueueSccpProofs,
    /// Light-client verification of keeper advances and self-claims that each source owes,
    /// shared by every ingress handle.
    light_client_ingress: parking_lot::Mutex<light_client_ingress::LightClientBucket>,
    /// Authoritative cached routing plan per entrypoint hash.
    routing_plans: DashMap<EntrypointHash, RoutingPlan>,
    /// Cached encoded length per queued transaction hash.
    tx_encoded_len: DashMap<EntrypointHash, usize>,
    /// Admission-time proposal gas cost, also used as the entry's TEU weight.
    /// Routing/catalog refresh transfers this same quote without repricing it. Runtime-dependent
    /// IVM executables use the signed gas bound, including proved overlays; native instructions
    /// use the committed schedule observed by admission.
    tx_gas_cost: DashMap<EntrypointHash, u64>,
    /// Canonical admission timestamp in milliseconds for tracked transactions.
    tx_enqueued_at_ms: DashMap<EntrypointHash, u64>,
    /// Live sponsor-program capacity holds keyed by canonical entrypoint hash.
    fee_admission_reservations: parking_lot::Mutex<FeeAdmissionReservationStore>,
    /// Sticky process-lifetime fault when accepted work exposes internally inconsistent immutable
    /// routing or fee-admission identity. Expected catalog retirement evicts affected work instead.
    accepted_work_validation_fault: AtomicBool,
    /// Process-lifetime emergency gate which prevents normal transaction admission.
    emergency_fast_startup: AtomicBool,
    /// Amount of transactions per user in the queue
    txs_per_user: DashMap<AccountId, usize>,
    /// Lock to synchronize push and remove operations
    push_remove_lock: PublicationMutex,
    /// Checked admission high-water; each original input stores its non-reusable incarnation.
    /// Admission attempts and removals advance it under the original mutation fence.
    pending_ownership_generation: AtomicU64,
    /// Serializes complete Nexus revalidation passes while their per-hash queue fences are
    /// released between the initial catalog rebuild and stable owner observations.
    nexus_revalidation_lock: parking_lot::Mutex<()>,
    /// One-shot notification immediately before a pending lookup acquires its State view.
    #[cfg(test)]
    pending_hash_state_view_handoff: parking_lot::Mutex<Option<mpsc::SyncSender<()>>>,
    /// One-shot handoff while the bounded selector has released the mutation fence between
    /// candidate chunks: it reports the release and waits for the reply before relocking.
    #[cfg(test)]
    selection_fence_handoff: parking_lot::Mutex<Option<(mpsc::SyncSender<()>, mpsc::Receiver<()>)>>,
    /// The maximum number of transactions in the queue
    capacity: NonZeroUsize,
    /// The maximum number of transactions in the queue per user. Used to apply throttling
    capacity_per_user: NonZeroUsize,
    /// Estimated maximum retained queue memory budget in bytes.
    max_retained_bytes: NonZeroU64,
    /// Original State-funded counters retained through the last shared accepted owner.
    resident_accounting: OnceLock<iroha_allocation::ChargedShared<QueueResidentLedger>>,
    /// Preserve the existing test-only override before its first real State admission.
    #[cfg(test)]
    retained_bytes_before_admission: AtomicU64,
    /// The time source used to check transaction against
    ///
    /// A mock time source is used in tests for determinism
    time_source: TimeSource,
    /// Length of time after which transactions are dropped.
    pub tx_time_to_live: Duration,
    /// Minimum interval between expired-transaction sweeps.
    expired_cull_interval: Duration,
    /// Maximum number of entries scanned per expired-transaction sweep.
    expired_cull_batch: NonZeroUsize,
    /// Last time (unix ms) we swept expired transactions.
    last_expired_cull_ms: AtomicU64,
    /// Broadcast queue load so producers can observe backpressure.
    backpressure_tx: watch::Sender<BackpressureState>,
    /// Age budget in milliseconds used to mark queue pressure as latency-saturated.
    pressure_age_budget_ms: AtomicU64,
    /// Optional wake handle for the Sumeragi worker when new transactions are enqueued.
    sumeragi_wake: parking_lot::Mutex<Option<SumeragiQueueWake>>,
    /// Wakes the transaction gossiper when admissions join the fresh gossip list. One stored
    /// permit coalesces every admission published while the gossiper is busy.
    fresh_gossip_wake: Arc<Notify>,
    sumeragi_start_ticket: AtomicU64,
    /// Observe the actual native worker's completed EMPTY answer, never a timer or hint.
    #[cfg(test)]
    empty_native_payloads: AtomicUsize,
    #[cfg(test)]
    empty_lane_payloads: AtomicUsize,
    /// Limits derived from Nexus configuration (TEU capacity, starvation bounds).
    nexus_limits: RwLock<QueueLimits>,
    /// Cached TEU metadata for queued transactions keyed by hash.
    #[cfg(feature = "telemetry")]
    tx_teu: DashMap<EntrypointHash, TxTeuInfo>,
    /// Aggregated TEU per lane for queued transactions.
    #[cfg(feature = "telemetry")]
    lane_teu_pending: DashMap<LaneId, PendingTeu>,
    /// Aggregated TEU per (lane, dataspace) for queued transactions.
    #[cfg(feature = "telemetry")]
    dataspace_teu_pending: DashMap<(LaneId, DataSpaceId), PendingTeu>,
    /// Governance manifest registry for Nexus lanes.
    lane_manifests: parking_lot::RwLock<LaneManifestRegistryHandle>,
    /// Privacy commitments advertised by lane manifests.
    lane_privacy_registry: parking_lot::RwLock<LanePrivacyRegistry>,
    /// Privacy registry derived from the exact manifest snapshot admission last observed,
    /// reused only for that same snapshot and original allocation pool.
    admission_privacy_registry:
        parking_lot::Mutex<Option<(LaneManifestRegistryHandle, LanePrivacyRegistry)>>,
    #[cfg(test)]
    vacant_entry_warnings: AtomicUsize,
}
impl fmt::Debug for Queue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Queue")
            .field("capacity", &self.capacity)
            .field("capacity_per_user", &self.capacity_per_user)
            .field("max_retained_bytes", &self.max_retained_bytes)
            .field("tx_time_to_live", &self.tx_time_to_live)
            .field("expired_cull_interval", &self.expired_cull_interval)
            .field("expired_cull_batch", &self.expired_cull_batch)
            .field("ballot_bounds", &self.ballot_bounds)
            .field(
                "pressure_age_budget_ms",
                &self.pressure_age_budget_ms.load(Ordering::Relaxed),
            )
            .finish_non_exhaustive()
    }
}
/// Maximum candidates the bounded selector checks per hold of the Queue mutation
/// fence. Every consulted candidate is checked and shared under the fence. Routing
/// and decisions about consuming another chunk run after its release.
pub(crate) const SELECTION_FENCE_CHUNK: usize = 256;

/// Whether the view holds each entrypoint, in the order of `hashes`. One ordered pass
/// over history answers all of them; a pool only divides that pass.
fn committed_entrypoints(
    view: &StateView<'_>,
    hashes: &[EntrypointHash],
    pool: Option<&rayon::ThreadPool>,
) -> Vec<bool> {
    use crate::state::TransactionsReadOnly as _;

    view.transactions
        .get_each(hashes, pool)
        .into_iter()
        .map(|height| height.is_some())
        .collect()
}

/// Only this exact external signed shape is independent of ballots, SCCP quotas,
/// forgery evidence and whole-window keepalive selection. This is a property of
/// the immutable admission, never a prediction from its current eligibility.
fn plain_transfer(entrypoint: &TransactionEntrypoint) -> bool {
    use iroha_data_model::{asset::instructions::TransferAsset, isi::TransferBox};

    let TransactionEntrypoint::External(signed) = entrypoint else {
        return false;
    };
    let Executable::Instructions(instructions) = signed.instructions() else {
        return false;
    };
    let [only] = instructions.as_ref() else {
        return false;
    };
    let value = only.as_any();
    value.is::<TransferAsset>()
        || matches!(
            value.downcast_ref::<TransferBox>(),
            Some(TransferBox::Asset(_))
        )
}

/// A bounded immutable list of original admission identities. Only an entirely
/// ordinary transfer window may have an unresolved tail. No Queue lock or shard
/// guard is lent to the proposer.
pub(crate) struct PendingInputWindow<'q, 'state> {
    queue: &'q Queue,
    view: &'q StateView<'state>,
    ready: VecDeque<QueuedTransaction>,
    remaining: std::vec::IntoIter<(u64, EntrypointHash)>,
    /// Whether the view holds each of the first carriers of `remaining`, at most
    /// one fence chunk ahead.
    committed: std::vec::IntoIter<bool>,
    sccp_budget: SccpExemptBlockBudgetV1,
    ballots: anonymous_ballots::BallotOfferV1,
    candidates: usize,
}

/// The Queue became unavailable between chunks. Discard the entire selection.
#[derive(Debug)]
pub(crate) struct SelectionWithdrawn;

impl PendingInputWindow<'_, '_> {
    /// Every possible keeper must already be materialized before global routing.
    pub(crate) fn keepalive_candidates(&self) -> impl Iterator<Item = &QueuedTransaction> {
        self.ready.iter()
    }

    /// Number of eligible handles actually materialized, including unused lookahead.
    pub(crate) fn candidates(&self) -> usize {
        self.candidates
    }

    /// Look up the next `count` carriers together, at most one fence chunk. The view
    /// never changes, so the answers are the same before and under the Queue fence.
    fn read_ahead(&mut self, count: usize) {
        let count = count.min(SELECTION_FENCE_CHUNK).min(self.remaining.len());
        if self.committed.len() < count {
            let next: Vec<EntrypointHash> = self.remaining.as_slice()[..count]
                .iter()
                .map(|(_, hash)| *hash)
                .collect();
            self.committed = committed_entrypoints(self.view, &next, None).into_iter();
        }
    }

    /// Continue the same FIFO snapshot on a skip, never a newly acquired window.
    pub(crate) fn next_candidate(
        &mut self,
    ) -> Result<Option<QueuedTransaction>, SelectionWithdrawn> {
        while self.ready.is_empty() && self.remaining.len() != 0 {
            let queue = self.queue;
            self.read_ahead(SELECTION_FENCE_CHUNK);
            let guard = queue.resume_selection().ok_or(SelectionWithdrawn)?;
            queue
                .collect_pending_inputs(guard, self, SELECTION_FENCE_CHUNK)
                .ok_or(SelectionWithdrawn)?;
        }
        Ok(self.ready.pop_front())
    }
}

const QUEUE_PRESSURE_MIN_AGE_BUDGET_MS: u64 = 2_000;
const QUEUE_PRESSURE_MAX_AGE_BUDGET_MS: u64 = 5_000;
/// Fixed queue/index overhead charged to every retained transaction.
///
/// Canonical bytes are charged separately with a conservative expansion factor so small
/// transactions do not each consume an arbitrary 128 KiB while large decoded payloads cannot
/// evade the retained-memory budget.
const TX_RETAINED_OVERHEAD_BYTES: u64 = 2 * 1024;
/// Conservative encoded-to-retained expansion for decoded transaction payloads and canonical
/// bytes kept across queue indexes.
const TX_RETAINED_DECODE_EXPANSION_FACTOR: u64 = 8;
/// Snapshot of queue pressure used by Torii admission and status reporting.
///
/// It describes the ordinary queue's budgets. The residents of the anonymous-ballot partition
/// (`specs/parliament_private_ballot_design.md` §3.6) have a count and byte budget of their
/// own and are in none of its counts, bytes, age or saturation signals.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct QueuePressureSnapshot {
    /// Number of ordinary transactions tracked by the queue (queued, in-flight, or durably
    /// owned while awaiting exact payload replay).
    pub tracked_tx_count: usize,
    /// Number of ordinary transactions still waiting in the queue.
    pub queued_tx_count: usize,
    /// Maximum queue capacity configured for the peer.
    pub capacity: NonZeroUsize,
    /// Estimated retained bytes for all pending ordinary transactions.
    pub retained_bytes: u64,
    /// Configured maximum estimated retained bytes for the queue.
    pub max_retained_bytes: NonZeroU64,
    /// Age in milliseconds of the oldest queue-resident transaction's local queue residence.
    pub oldest_queued_tx_age_ms: u64,
    /// Whether the queue saturated because the tracked count hit capacity.
    pub saturated_by_count: bool,
    /// Whether the queue saturated because the retained-byte budget is exhausted.
    pub saturated_by_bytes: bool,
    /// Whether the queue saturated because the oldest queued age exceeded the budget.
    pub saturated_by_age: bool,
}
impl QueuePressureSnapshot {
    /// Whether any saturation signal is active.
    #[must_use]
    pub const fn is_saturated(self) -> bool {
        self.saturated_by_count || self.saturated_by_bytes || self.saturated_by_age
    }
    /// Convert the richer pressure snapshot into the coarse backpressure state.
    ///
    /// Coarse backpressure gates admission and consensus pacing. Keep it tied to
    /// count/byte capacity saturation; age pressure stays available through the
    /// richer snapshot for status reporting and diagnostics.
    #[must_use]
    pub const fn into_backpressure(self) -> BackpressureState {
        if self.saturated_by_count || self.saturated_by_bytes {
            BackpressureState::Saturated {
                queued: self.queued_tx_count,
                capacity: self.capacity,
            }
        } else {
            BackpressureState::Healthy {
                queued: self.queued_tx_count,
                capacity: self.capacity,
            }
        }
    }
}
/// Snapshot of queue occupancy used to coordinate backpressure across Torii,
/// the gossiper, and consensus. Like [`QueuePressureSnapshot`], it describes the ordinary
/// queue: anonymous ballots are counted against their partition's own budget only.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BackpressureState {
    /// Queue has room for new transactions.
    Healthy {
        /// Number of ordinary transactions still waiting in the queue.
        queued: usize,
        /// Maximum queue capacity configured for the peer.
        capacity: NonZeroUsize,
    },
    /// Queue reached capacity; callers should defer submissions.
    Saturated {
        /// Number of ordinary transactions still waiting in the queue when saturation
        /// triggered.
        queued: usize,
        /// Maximum queue capacity configured for the peer.
        capacity: NonZeroUsize,
    },
}
impl BackpressureState {
    #[must_use]
    /// Whether the queue snapshot represents a saturated state.
    pub const fn is_saturated(self) -> bool {
        matches!(self, Self::Saturated { .. })
    }
    #[must_use]
    /// Number of ordinary transactions still waiting in the queue in the snapshot.
    pub const fn queued(self) -> usize {
        match self {
            Self::Healthy { queued, .. } | Self::Saturated { queued, .. } => queued,
        }
    }
    #[must_use]
    /// Queue capacity recorded in the snapshot.
    pub const fn capacity(self) -> NonZeroUsize {
        match self {
            Self::Healthy { capacity, .. } | Self::Saturated { capacity, .. } => capacity,
        }
    }
}
impl Default for BackpressureState {
    fn default() -> Self {
        Self::Healthy {
            queued: 0,
            capacity: NonZeroUsize::new(1).expect("capacity must be non-zero"),
        }
    }
}
/// Gossip payload paired with its routing metadata.
///
/// The queue retains the decoded transaction; gossip carries only its canonical identity and
/// the exact canonical entrypoint frame the queue already holds.
#[derive(Clone, Debug)]
pub struct GossipBatchEntry {
    /// Local admission identity. A later admission of the same hash is different.
    pub(crate) incarnation: u64,
    /// Canonical entrypoint identity of the queued transaction.
    pub hash: EntrypointHash,
    /// Lane/dataspace routing decision resolved for this gossip sample.
    pub routing: RoutingDecision,
    /// Full routing plan resolved for this gossip sample.
    pub routing_plan: RoutingPlan,
    /// Exact canonical transaction-entrypoint frame retained by the queue.
    pub payload: Arc<Vec<u8>>,
}
struct PreparedQueueAdmission {
    checked: CheckedTransaction<'static>,
    hash: EntrypointHash,
    /// SCCP exemption keys claimed with the transaction.
    sccp_exempt: Option<SccpAdmissionKeysV1>,
    routing_decision: RoutingDecision,
    routing_plan: RoutingPlan,
    encoded_len: usize,
    proposal_gas_cost: u64,
    enqueued_at_ms: u64,
    /// First instant at which queue residence expires, derived from the admission timestamp.
    expires_at: Option<Duration>,
    /// Digest of the exact canonical entrypoint frame, computed outside the mutation fence.
    frame_digest: Hash,
    fee_reservation: Option<FeeAdmissionReservation>,
    #[cfg(feature = "telemetry")]
    pending_teu: u64,
}
/// Failure deriving a signature-bound proposal gas limit.
#[derive(Clone, Debug, Error, PartialEq, Eq)]
pub(crate) enum ProposalGasCostError {
    /// An executable with runtime-dependent work omitted its signature-bound gas limit.
    #[error("runtime-dependent executable is missing its signed gas limit")]
    MissingSignedGasLimit,
}
/// Exact balance resource held by one queued fee component.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum FeeReservationAssetSource {
    Authority(AssetId),
    // A failed sale may have no XOR to pay for rejection. Only allow one
    // pending sale relying on future proceeds per authority in this queue.
    SwapOutput(AccountId),
    SponsorProgram {
        program_id: FeeSponsorProgramId,
        asset_definition_id: AssetDefinitionId,
        // A queue belongs to a single root. Bind private holds to the exact
        // monetary bucket too, independently of the transaction's route label.
        scope: iroha_data_model::asset::AssetBalanceScope,
    },
}
/// In-memory hold on fee-payer capacity for one admitted transaction.
///
/// Persisted budget counters remain authoritative. This reservation prevents
/// multiple live queue entries from independently passing against the same
/// pre-execution vault and budget snapshot.
#[derive(Clone, Debug)]
struct FeeAdmissionReservation {
    program_revision: Option<u64>,
    beneficiary: AccountId,
    asset_charges: BTreeMap<FeeReservationAssetSource, Quantity>,
    window_charges: BTreeMap<FeeSponsorBudgetCounterKey, Quantity>,
    relay_lease_charges: BTreeMap<Hash, Quantity>,
    asset_remaining: BTreeMap<FeeReservationAssetSource, Quantity>,
    window_remaining: BTreeMap<FeeSponsorBudgetCounterKey, Quantity>,
    relay_lease_remaining: BTreeMap<Hash, Quantity>,
}
fn sponsored_charge_totals(
    charges: &[FeeChargeBound],
) -> Result<BTreeMap<AssetDefinitionId, Quantity>, Error> {
    let mut totals = BTreeMap::<AssetDefinitionId, Quantity>::new();
    for charge in charges {
        let current = totals
            .get(&charge.asset_definition_id)
            .cloned()
            .unwrap_or_else(Quantity::zero);
        let total = FeeAdmissionReservationStore::checked_add(
            &current,
            &charge.max_bound,
            "per-asset charge",
        )?;
        totals.insert(charge.asset_definition_id.clone(), total);
    }
    Ok(totals)
}
type RelayLeaseReservationMaps = (BTreeMap<Hash, Quantity>, BTreeMap<Hash, Quantity>);

fn relay_lease_reservation_maps(
    program_id: &FeeSponsorProgramId,
    sponsor_charges: &BTreeMap<AssetDefinitionId, Quantity>,
    relay_leases: BTreeMap<AssetDefinitionId, FeeSponsorRelayLeaseCapacity>,
) -> Result<RelayLeaseReservationMaps, Error> {
    let mut relay_lease_charges = BTreeMap::<Hash, Quantity>::new();
    let mut relay_lease_remaining = BTreeMap::<Hash, Quantity>::new();
    for (asset_definition_id, selection) in relay_leases {
        let charge = sponsor_charges.get(&asset_definition_id).ok_or_else(|| {
            Error::NexusFeeAdmissionConfigInvalid {
                code: FeeRejectionCode::InvalidProgramConfiguration,
                reason: format!(
                    "sponsor program `{program_id}` quote selected spend lease `{}` for uncharged asset `{asset_definition_id}`",
                    selection.lease_id
                ),
            }
        })?;
        let current = relay_lease_charges
            .get(&selection.lease_id)
            .cloned()
            .unwrap_or_else(Quantity::zero);
        relay_lease_charges.insert(
            selection.lease_id,
            FeeAdmissionReservationStore::checked_add(&current, charge, "per-lease charge")?,
        );
        if let Some(previous) =
            relay_lease_remaining.insert(selection.lease_id, selection.remaining.clone())
            && previous != selection.remaining
        {
            return Err(Error::NexusFeeAdmissionConfigInvalid {
                code: FeeRejectionCode::InvalidProgramConfiguration,
                reason: format!(
                    "sponsor program `{program_id}` quote reported inconsistent remaining capacity for spend lease `{}`",
                    selection.lease_id
                ),
            });
        }
    }
    Ok((relay_lease_charges, relay_lease_remaining))
}
#[cfg(test)]
#[path = "queue/fee_hold_storage_tests.rs"]
mod fee_hold_storage_tests;
#[cfg(test)]
#[path = "queue/fee_total_tests.rs"]
mod fee_total_tests;
#[cfg(test)]
pub(crate) use fee_total_tests::{
    check_private_sponsor_hold_outlives_its_window, check_private_sponsor_reservation,
};

/// Per-resource sum of live positive charges. An unusually wide sum keeps the original
/// hash-ordered checked fold, including any intermediate decimal range error.
#[derive(Clone)]
struct LiveFeeTotals<K>(BTreeMap<K, (usize, Option<Quantity>)>);

impl<K> Default for LiveFeeTotals<K> {
    fn default() -> Self {
        Self(BTreeMap::new())
    }
}

impl<K: Ord + Clone> LiveFeeTotals<K> {
    fn required<'a>(
        &self,
        key: &K,
        amount: &Quantity,
        mut originals: impl Iterator<Item = &'a Quantity>,
        context: &'static str,
    ) -> Result<Quantity, Error> {
        let sum = match self.0.get(key) {
            None => Quantity::zero(),
            Some((_, Some(total))) => {
                return FeeAdmissionReservationStore::checked_add(total, amount, context);
            }
            Some((_, None)) => originals.try_fold(Quantity::zero(), |total, charge| {
                FeeAdmissionReservationStore::checked_add(&total, charge, context)
            })?,
        };
        FeeAdmissionReservationStore::checked_add(&sum, amount, context)
    }

    fn order_independent(total: &Quantity) -> bool {
        use iroha_primitives::numeric::{MAX_DECIMAL_SCALE, MAX_MANTISSA_BITS};
        // All charges are nonnegative. If this sum fits at the maximum scale,
        // every prefix in hash order and every removal fits too. 10^d <= 2^(4d).
        total.mantissa().bit_len() + 4 * ((MAX_DECIMAL_SCALE - total.scale()) as usize)
            < MAX_MANTISSA_BITS
    }

    fn add(&mut self, charges: &BTreeMap<K, Quantity>) {
        for (key, amount) in charges.iter().filter(|(_, amount)| !amount.is_zero()) {
            if let Some((count, cached)) = self.0.get_mut(key) {
                *count += 1;
                if let Some(sum) = cached {
                    *cached = sum.checked_add(amount).ok().filter(Self::order_independent);
                }
            } else {
                let cached = Self::order_independent(amount).then(|| amount.clone());
                self.0.insert(key.clone(), (1, cached));
            }
        }
    }

    fn release<'a>(&mut self, charges: impl IntoIterator<Item = (&'a K, &'a Quantity)>)
    where
        K: 'a,
    {
        for (key, amount) in charges.into_iter().filter(|(_, amount)| !amount.is_zero()) {
            let (count, cached) = self.0.get_mut(key).expect("indexed original fee hold");
            *count -= 1;
            if *count == 0 {
                self.0.remove(key);
            } else if let Some(sum) = cached {
                *cached = sum.checked_sub(amount).ok();
            }
        }
    }
}

#[derive(Clone, Default)]
struct FeeAdmissionReservationStore {
    assets: LiveFeeTotals<FeeReservationAssetSource>,
    windows: LiveFeeTotals<FeeSponsorBudgetCounterKey>,
    leases: LiveFeeTotals<Hash>,
    live_by_entrypoint: BTreeMap<EntrypointHash, LiveFeeHold>,
}

/// Only the charges need to survive admission. A new quote supplies the current
/// available balances, window capacities and lease capacities on each attempt.
#[derive(Clone)]
struct LiveFeeHold {
    // Most holds have one asset. Keep entries in their original key order without
    // retaining the spare key/value slots of a B-tree leaf for every payment.
    asset_charges: Box<[(FeeReservationAssetSource, Quantity)]>,
    window_charges: BTreeMap<FeeSponsorBudgetCounterKey, Quantity>,
    relay_lease_charges: BTreeMap<Hash, Quantity>,
}
impl LiveFeeHold {
    fn asset_charge(&self, source: &FeeReservationAssetSource) -> Option<&Quantity> {
        let index = self
            .asset_charges
            .binary_search_by(|(key, _)| key.cmp(source))
            .ok()?;
        Some(&self.asset_charges[index].1)
    }
}

// Keep a failed admission from identifying the scarce window, exposing an
// amount, or distinguishing a pending local hold from committed expenditure.
fn private_sponsor_capacity_refusal() -> Error {
    Error::NexusFeeAdmissionRejected {
        code: FeeRejectionCode::ProgramTransactionLimitExceeded,
        reason: "private sponsor cannot cover this draft".to_owned(),
    }
}

impl FeeAdmissionReservationStore {
    fn checked_add(
        lhs: &Quantity,
        rhs: &Quantity,
        context: &'static str,
    ) -> Result<Quantity, Error> {
        lhs.checked_add(rhs)
            .map_err(|_| Error::NexusFeeAdmissionConfigInvalid {
                code: FeeRejectionCode::InvalidProgramConfiguration,
                reason: format!("fee reservation {context} arithmetic overflow"),
            })
    }
    fn ensure_capacity(&self, reservation: &FeeAdmissionReservation) -> Result<(), Error> {
        for (source, amount) in &reservation.asset_charges {
            let required = self.assets.required(
                source,
                amount,
                self.live_by_entrypoint
                    .values()
                    .filter_map(|r| r.asset_charge(source)),
                "payer balance capacity",
            )?;
            let available = reservation
                .asset_remaining
                .get(source)
                .cloned()
                .unwrap_or_else(Quantity::zero);
            if required > available {
                if matches!(
                    source,
                    FeeReservationAssetSource::SponsorProgram {
                        scope: iroha_data_model::asset::AssetBalanceScope::Dataspace(_),
                        ..
                    }
                ) {
                    return Err(private_sponsor_capacity_refusal());
                }
                let (code, detail) = match source {
                    FeeReservationAssetSource::SwapOutput(payer) => (
                        FeeRejectionCode::AuthorityPayerInsufficient,
                        format!("pending swap into XOR for `{payer}`"),
                    ),
                    FeeReservationAssetSource::Authority(asset_id) => (
                        FeeRejectionCode::AuthorityPayerInsufficient,
                        format!(
                            "authority balance `{asset_id}` for `{}`",
                            reservation.beneficiary
                        ),
                    ),
                    FeeReservationAssetSource::SponsorProgram {
                        program_id,
                        asset_definition_id,
                        ..
                    } => (
                        FeeRejectionCode::VaultInsufficient,
                        format!(
                            "sponsor program `{program_id}` revision {} vault `{asset_definition_id}` for beneficiary `{}`",
                            reservation.program_revision.map_or_else(
                                || "unknown".to_owned(),
                                |revision| revision.to_string()
                            ),
                            reservation.beneficiary,
                        ),
                    ),
                };
                return Err(Error::NexusFeeAdmissionRejected {
                    code,
                    reason: format!(
                        "live queue reservations exhaust {detail}: requires {required}, available {available}"
                    ),
                });
            }
        }
        for (key, amount) in &reservation.window_charges {
            let required = self.windows.required(
                key,
                amount,
                self.live_by_entrypoint
                    .values()
                    .filter_map(|r| r.window_charges.get(key)),
                "budget-window capacity",
            )?;
            let available = reservation
                .window_remaining
                .get(key)
                .cloned()
                .unwrap_or_else(Quantity::zero);
            if required > available {
                let code = match &key.window {
                    FeeSponsorBudgetWindow::Block(_) => {
                        FeeRejectionCode::ProgramBlockBudgetExhausted
                    }
                    FeeSponsorBudgetWindow::ProgramEpoch(_) => {
                        FeeRejectionCode::ProgramEpochBudgetExhausted
                    }
                    FeeSponsorBudgetWindow::BeneficiaryEpoch(_) => {
                        FeeRejectionCode::BeneficiaryEpochBudgetExhausted
                    }
                };
                if reservation.asset_charges.keys().any(|source| {
                    matches!(
                        source,
                        FeeReservationAssetSource::SponsorProgram {
                            scope: iroha_data_model::asset::AssetBalanceScope::Dataspace(_),
                            ..
                        }
                    )
                }) {
                    return Err(private_sponsor_capacity_refusal());
                }
                return Err(Error::NexusFeeAdmissionRejected {
                    code,
                    reason: format!(
                        "live queue reservations exhaust sponsor program `{}` revision {} budget window for beneficiary `{}` and asset `{}`: requires {required}, available {available}",
                        key.program_id,
                        reservation
                            .program_revision
                            .map_or_else(|| "unknown".to_owned(), |revision| revision.to_string()),
                        reservation.beneficiary,
                        key.asset_definition_id,
                    ),
                });
            }
        }
        for (lease_id, amount) in &reservation.relay_lease_charges {
            let required = self.leases.required(
                lease_id,
                amount,
                self.live_by_entrypoint
                    .values()
                    .filter_map(|r| r.relay_lease_charges.get(lease_id)),
                "relay spend-lease capacity",
            )?;
            let available = reservation
                .relay_lease_remaining
                .get(lease_id)
                .cloned()
                .unwrap_or_else(Quantity::zero);
            if required > available {
                return Err(Error::NexusFeeAdmissionRejected {
                    code: FeeRejectionCode::RelayCapacityUnavailable,
                    reason: format!(
                        "live queue reservations exhaust sponsor spend lease `{lease_id}`: requires {required}, available {available}"
                    ),
                });
            }
        }
        Ok(())
    }
    fn reserve(
        &mut self,
        hash: EntrypointHash,
        reservation: FeeAdmissionReservation,
    ) -> Result<(), Error> {
        if self.live_by_entrypoint.contains_key(&hash) {
            return Err(Error::IsInQueue);
        }
        self.ensure_capacity(&reservation)?;
        self.assets.add(&reservation.asset_charges);
        self.windows.add(&reservation.window_charges);
        self.leases.add(&reservation.relay_lease_charges);
        self.live_by_entrypoint.insert(
            hash,
            LiveFeeHold {
                asset_charges: reservation.asset_charges.into_iter().collect(),
                window_charges: reservation.window_charges,
                relay_lease_charges: reservation.relay_lease_charges,
            },
        );
        Ok(())
    }
    fn release(&mut self, hash: &EntrypointHash) {
        if let Some(reservation) = self.live_by_entrypoint.remove(hash) {
            self.assets.release(
                reservation
                    .asset_charges
                    .iter()
                    .map(|(key, amount)| (key, amount)),
            );
            self.windows.release(&reservation.window_charges);
            self.leases.release(&reservation.relay_lease_charges);
        }
    }
}

struct QueueAdmissionNotification {
    hash: EntrypointHash,
    incarnation: u64,
    lane_id: LaneId,
    dataspace_id: DataSpaceId,
    signed_transaction_hash: Option<HashOf<iroha_data_model::transaction::SignedTransaction>>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum GossipEntryState {
    Pending,
    Committed,
    Other,
}
/// Batch-local encoder state. All gauges, counters and events still publish in removal order.
#[cfg(feature = "telemetry")]
struct DequeueTelemetry<'a> {
    telemetry: &'a StateTelemetry,
    headroom: LaneHeadroomCache,
}
#[cfg(feature = "telemetry")]
#[derive(Clone, Copy, Debug)]
struct TxTeuInfo {
    lane_id: LaneId,
    dataspace_id: DataSpaceId,
    teu: u64,
}
#[cfg(feature = "telemetry")]
#[derive(Clone, Copy, Debug, Default)]
struct PendingTeu {
    teu: u64,
    tx_count: usize,
}
/// Handle that observers can clone to subscribe to queue backpressure updates.
#[derive(Clone, Debug)]
pub struct BackpressureHandle {
    rx: watch::Receiver<BackpressureState>,
}
impl BackpressureHandle {
    #[must_use]
    /// Subscribe to backpressure state updates.
    pub fn subscribe(&self) -> watch::Receiver<BackpressureState> {
        self.rx.clone()
    }
    #[must_use]
    /// Return the most recent backpressure snapshot without subscribing.
    pub fn snapshot(&self) -> BackpressureState {
        *self.rx.borrow()
    }
}
/// Queue push error
#[derive(Error, Debug, displaydoc::Display)]
#[allow(variant_size_differences)]
pub enum Error {
    /// Local admission did not complete: {0}
    Deferred(crate::execution_attempt::ExecutionDeferred),
    /// Native SCCP evidence ingress did not admit this attempt: {0}
    SccpForgeryIngress(ForgeryIngressError),
    /// Queue is full
    Full,
    /// Queue latency budget is saturated
    LatencySaturated,
    /// Transaction expired
    Expired,
    /// Signed transaction domain does not match the committed admission State: {0}
    TransactionDomainMismatch(Mismatch<TransactionDomain>),
    /// Transaction is already applied
    InBlockchain,
    /// User reached maximum number of transactions in the queue
    MaximumTransactionsPerUser,
    /// The transaction is already in the queue
    IsInQueue,
    /// Transaction authority is not registered: {authority}
    UnregisteredAuthority {
        /// Authority that was absent from the committed world state.
        authority: AccountId,
    },
    /// Current consensus cannot execute this transaction admission: {reason}
    UnsupportedTransactionAdmission {
        /// Unsupported signed intent, resolved multi-route execution, or a transaction larger
        /// than any proposer of the committed chain can include.
        reason: String,
    },
    // `Executable::IvmProved`: no IVM execution relation is registered, so executing the
    // envelope commits `NotPermitted("zk_proof: IvmProved requires the complete native STARK
    // execution relation")` after its binding checks. Honest proposers never carry it.
    /// No profile of this release admits proved IVM execution
    ProvedExecutionUnavailable,
    // `Executable::Ivm` on a private root: consensus gives it no route, so it would hold its
    // place in the queue until it expires, and no block would ever say why.
    /// private roots require address-bound contract execution
    AddressBoundExecutionRequired,
    /// Transaction routing could not be resolved: {reason}
    UnresolvedRoute {
        /// Deterministic route-resolution failure reason.
        reason: String,
    },
    /// Lane governance manifest is missing or invalid: {0}
    Governance(GovernanceGuardError),
    /// Transaction not permitted by lane governance manifest: {alias} ({reason})
    GovernanceNotPermitted {
        /// Lane alias that triggered the governance rejection.
        alias: String,
        /// Explanation describing why the manifest rejected the transaction.
        reason: String,
    },
    /// Transaction violates lane compliance policy for {alias}: {reason}
    LaneComplianceDenied {
        /// Lane alias configured for the policy.
        alias: String,
        /// Reason describing why the policy denied the transaction.
        reason: String,
    },
    /// Lane privacy proof rejected for {alias}: {reason}
    LanePrivacyProofRejected {
        /// Lane alias configured for the policy.
        alias: String,
        /// Reason describing why the privacy proof failed.
        reason: String,
    },
    /// Nexus fee admission rejected the transaction before queueing [{code}]: {reason}
    NexusFeeAdmissionRejected {
        /// Stable machine-readable fee/sponsor rejection code.
        code: FeeRejectionCode,
        /// Reason describing why the transaction could not cover the Nexus fee bound.
        reason: String,
    },
    /// Nexus fee admission encountered invalid node configuration [{code}]: {reason}
    NexusFeeAdmissionConfigInvalid {
        /// Stable machine-readable invalid-configuration code.
        code: FeeRejectionCode,
        /// Reason describing which Nexus fee configuration entry is invalid.
        reason: String,
    },
    /// Queue admission indexes are inconsistent: {reason}
    AdmissionInvariant {
        /// Exact local invariant failure.
        reason: String,
    },
    // The first top-level envelope with an unbound wire ID or kept opaque, with the stable
    // rejection execution would commit (`specs/live_runtime_upgrades.md` §5.2).
    /// The committed runtime selection does not admit the transaction: {0}
    RuntimeRejected(iroha_data_model::runtime::lifecycle::RuntimeRejectionV1),
}

impl From<RoutingResolveError> for Error {
    fn from(error: RoutingResolveError) -> Self {
        match error {
            RoutingResolveError::Deferred(reason) => Self::Deferred(reason),
            error => Self::UnresolvedRoute {
                reason: error.to_string(),
            },
        }
    }
}

/// Require a single resolved route supported by the current consensus executor.
///
/// # Errors
/// Returns a permanent rejection for multi-route execution without a current owner.
pub fn validate_current_admission_route(plan: &RoutingPlan) -> Result<(), Error> {
    if !matches!(plan, RoutingPlan::Single(_)) {
        return Err(Error::UnsupportedTransactionAdmission {
            reason: "current consensus does not support multi-route transaction admission"
                .to_owned(),
        });
    }
    Ok(())
}

/// Failure that can pop up when pushing transaction into the queue
#[derive(Debug)]
pub struct Failure {
    /// Transaction failed to be pushed into the queue
    pub tx: Box<AcceptedTransaction<'static>>,
    /// Push failure reason
    pub err: Error,
}
/// Outcome of [`Queue::admit_gossip_with_state`] for one inbound gossip input.
#[derive(Debug)]
pub(crate) enum GossipAdmission {
    /// No local plan resolved; nothing was admitted.
    Unrouted(RoutingResolveError),
    /// The local plan differs from the advertised plan; nothing was admitted.
    PlanMismatch(RoutingPlan),
    /// Queue admission ran on the local plan with this result.
    Pushed(Result<RoutingDecision, Failure>),
}
/// A resolved local routing plan and, when the installed router derived it from the
/// admission view rather than its state-free probe, that router.
struct LocalRoutingPlan {
    plan: RoutingPlan,
    view_router: Option<Arc<dyn LaneRouter>>,
}
/// When a successful admission republishes the queue's TEU backlog gauges.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TeuBacklogPublication {
    /// Right after this admission is enqueued.
    AfterAdmission,
    /// Once after the caller's whole batch, through [`Queue::publish_teu_backlog_with_state`].
    AfterBatch,
}
/// Scratch borrowed for one admission against the caller's fenced view.
/// Privacy retirements are unique per operation. Shared reads live no
/// longer than the one committed view acquired for the ordered batch.
struct AdmissionResources<'a> {
    gossip_frame: Option<&'a crate::gossiper::GossipFrame<'a>>,
    retired: &'a mut QueuePrivacyRetirements,
    reads: &'a mut AdmissionReads,
}

#[derive(Default)]
struct AdmissionReads {
    fees: IngressFeeReads,
    manifest: Option<ManifestEligibility>,
}

/// Exactly one authority projection per view, replaced on a route change.
/// The lane set depends only on the committed catalog and next height. The
/// Queue's manifest registry can change independently of either.
struct ManifestEligibility {
    lane: LaneId,
    dataspace: DataSpaceId,
    lanes: BTreeSet<LaneId>,
    verified: std::cell::RefCell<Option<ManifestSnapshot>>,
}

impl ManifestEligibility {
    fn contains(&self, lane: &LaneId) -> bool {
        self.lanes.contains(lane)
    }
}

type ManifestSnapshot = (
    LaneManifestRegistryHandle,
    Option<Arc<LaneManifestStatus>>,
    ManifestAuthorityRules,
);

/// Own the resolved authority independently of the target status. A different
/// eligible lane can supply the authority even when the target has policy rules.
#[derive(Clone)]
struct ManifestAuthorityRules(Option<Arc<GovernanceRules>>);

impl ManifestAuthorityRules {
    fn as_ref(&self) -> Option<&GovernanceRules> {
        self.0.as_deref()
    }
}
/// Exact detached owners retained by the operation which owns the outer guards.
///
/// Each operation supplies a fresh slot for its one possible manifest publication
/// and one possible admission-cache replacement. Concurrent publications cannot
/// escape custody: the handles actually removed under the writers move here.
#[derive(Default)]
struct QueuePrivacyRetirements {
    published: Option<(
        LanePrivacyRegistry,
        Option<(LaneManifestRegistryHandle, LanePrivacyRegistry)>,
    )>,
    admission: Option<(LaneManifestRegistryHandle, LanePrivacyRegistry)>,
}

struct PreparedQueueManifestDiagnostics {
    manifests: LaneManifestRegistryHandle,
    previous_missing: BTreeSet<String>,
    current_missing: BTreeSet<String>,
    statuses: Vec<LaneManifestStatus>,
}
impl PreparedQueueManifestDiagnostics {
    fn new(current: &LaneManifestRegistry, manifests: &LaneManifestRegistryHandle) -> Self {
        Self {
            manifests: Arc::clone(manifests),
            previous_missing: current.missing_aliases(),
            current_missing: manifests.missing_aliases(),
            statuses: manifests.statuses(),
        }
    }
}
trait QueueAdmissionStateAccess {
    /// A gossip admission can lend the exact original transport measurement.
    fn gossip_frame(&self) -> Option<&crate::gossiper::GossipFrame<'_>> {
        None
    }
    /// Committed selection shared by every admission classification.
    fn runtime_selection(&self) -> &iroha_data_model::runtime::definition::RootSelectionV1;
    /// Check the committed payload grammar before any input can enter the queue.
    fn check_runtime_payload(&mut self, transaction: &AcceptedTransaction<'_>)
    -> Result<(), Error>;
    /// Original allocation pool retained by this exact committed observation.
    fn execution_budget(&self) -> iroha_allocation::AllocationBudget;
    fn authority_exists(&mut self, authority: &AccountId) -> bool;
    /// Check private carrier capacity on the same committed view as ordinary admission.
    fn check_private_settlement_carrier(
        &self,
        transaction: &SignedTransaction,
    ) -> Result<(), Error>;
    /// Verification gas schedule of the committed ZK validity policy the admission view holds.
    /// It prices the proposal gas of proof-bearing native instructions.
    fn verification_gas(&mut self) -> ConfidentialGas;
    /// The committed block gas limit.
    fn block_gas_limit(&self) -> u64;
    /// Whether the committed root executes contracts only through their exact address and
    /// `transaction` carries code without one (`executor::root_scope`).
    ///
    /// # Errors
    /// Returns the original local refusal when the committed root scope cannot be read.
    fn requires_address_bound_execution(
        &mut self,
        transaction: &AcceptedTransaction<'_>,
    ) -> Result<bool, crate::execution_attempt::ExecutionDeferred>;
    /// Whether a proposer of the committed chain can include `transaction` on its route
    /// (`sumeragi::payload::check_includable_transaction`).
    fn check_includable_transaction(
        &mut self,
        transaction: &AcceptedTransaction<'_>,
    ) -> Result<
        (),
        crate::execution_attempt::ExecutionAttemptError<
            iroha_data_model::parameter::system::TransactionNeverIncludable,
        >,
    >;
    /// The rejection of the first top-level envelope of `transaction` the committed selection
    /// would refuse: an unbound wire ID or an envelope kept opaque
    /// (`specs/live_runtime_upgrades.md` §5.2).
    fn first_inactive_envelope(
        &mut self,
        transaction: &AcceptedTransaction<'_>,
    ) -> Result<Option<iroha_data_model::runtime::lifecycle::RuntimeRejectionV1>, Error>;
    /// Classify an external signed transaction's SCCP exemption against committed state
    /// (`specs/sccp.md` §4.19).
    fn sccp_exempt_admission(
        &mut self,
        queue: &Queue,
        transaction: &SignedTransaction,
    ) -> Result<Option<SccpAdmissionKeysV1>, Error>;
    fn manifest_authority_eligible_lanes(
        &mut self,
        lane_id: LaneId,
        dataspace_id: DataSpaceId,
    ) -> &ManifestEligibility;
    fn recheck_external_nexus_fee_admission(
        &mut self,
        queue: &Queue,
        tx: &AcceptedTransaction<'static>,
        route_dataspace_id: Option<DataSpaceId>,
    ) -> Result<Option<FeeAdmissionReservation>, Error>;
    fn extract_lane_identity_metadata(
        &mut self,
        authority: &AccountId,
        dataspace_id: DataSpaceId,
        lane_alias: &str,
    ) -> Result<(Option<UniversalAccountId>, Vec<String>), Error>;
    fn extract_lane_authority_domains(
        &mut self,
        authority: &AccountId,
        lane_alias: &str,
    ) -> Result<Vec<iroha_model_base::domain::DomainId>, Error>;
}
struct EagerAdmissionStateAccess<'view, 'state> {
    gossip_frame: Option<&'view crate::gossiper::GossipFrame<'view>>,
    /// The actual committed observation shared by ordinary and native admission.
    view: &'view StateView<'state>,
    reads: Option<&'view mut AdmissionReads>,
    local_manifest: Option<ManifestEligibility>,
    next_block_height: u64,
    ledger_time_ms: u64,
    /// Who submits the transaction and the fee-exempt proof work done for it so far.
    proof_charge: ProofCharge,
}
impl EagerAdmissionStateAccess<'_, '_> {
    const fn new<'view, 'state>(
        view: &'view StateView<'state>,
        next_block_height: u64,
        ledger_time_ms: u64,
    ) -> EagerAdmissionStateAccess<'view, 'state> {
        EagerAdmissionStateAccess {
            gossip_frame: None,
            view,
            reads: None,
            local_manifest: None,
            next_block_height,
            ledger_time_ms,
            proof_charge: ProofCharge::new(SubmissionOrigin::Remote),
        }
    }
    const fn with_origin(mut self, origin: SubmissionOrigin) -> Self {
        self.proof_charge = ProofCharge::new(origin);
        self
    }
}
// Shared native progress is independent of installing SCCP. Its scheduled-time
// exemption still needs the exact committed parent, never the fee horizon or wall time.
fn exemption_needs_committed_time(
    world: &impl WorldReadOnly,
    payload: &TransactionPayload,
) -> bool {
    crate::smartcontracts::isi::sccp::keepalive::is_standalone(&payload.instructions)
        || (crate::smartcontracts::isi::sccp::store::parameters::get(world).is_some()
            && crate::smartcontracts::isi::sccp::admission::exempt_shape(payload).is_some())
}

impl QueueAdmissionStateAccess for EagerAdmissionStateAccess<'_, '_> {
    fn gossip_frame(&self) -> Option<&crate::gossiper::GossipFrame<'_>> {
        self.gossip_frame
    }
    fn runtime_selection(&self) -> &iroha_data_model::runtime::definition::RootSelectionV1 {
        self.view.world().runtime_selection()
    }
    fn check_runtime_payload(
        &mut self,
        transaction: &AcceptedTransaction<'_>,
    ) -> Result<(), Error> {
        if let Some(signed) = transaction.external() {
            crate::runtime::ironwood::admission::transaction(
                signed,
                self.view.world().runtime_selection(),
            )
            .map_err(|error| match error {
                crate::execution_attempt::ExecutionAttemptError::Rejected(reason) => {
                    Error::UnsupportedTransactionAdmission { reason }
                }
                crate::execution_attempt::ExecutionAttemptError::Deferred(original) => {
                    Error::Deferred(original)
                }
            })?;
        }
        Ok(())
    }
    fn execution_budget(&self) -> iroha_allocation::AllocationBudget {
        self.view.execution_budget()
    }
    fn authority_exists(&mut self, authority: &AccountId) -> bool {
        self.view.world().accounts().get(authority).is_some()
    }
    fn check_private_settlement_carrier(
        &self,
        transaction: &SignedTransaction,
    ) -> Result<(), Error> {
        use crate::{
            execution_attempt::ExecutionAttemptError,
            private_settlement::{carrier::signed_private_settlement_carrier_binding_v1, policy},
        };
        use iroha_data_model::{
            parameter::system::resource_coherence::validate_private_settlement_continuation_context,
            privacy::{
                PRIVATE_SETTLEMENT_MAX_CLEANUP_TRANSACTION_BYTES_V1, PrivacyProtocolPolicyKeyV1,
                PrivacyRuntimeProtocolIdV1,
            },
        };

        // Only an exact carrier needs policy or capacity checks. Execution will
        // derive its own one-shot binding against the candidate block.
        let reject = |reason| Error::UnsupportedTransactionAdmission { reason };
        let Some(binding) = signed_private_settlement_carrier_binding_v1(transaction).map_err(
            |error| match error {
                ExecutionAttemptError::Deferred(original) => Error::Deferred(original),
                ExecutionAttemptError::Rejected(
                    iroha_data_model::ValidationFail::InternalError(reason),
                ) => Error::AdmissionInvariant { reason },
                ExecutionAttemptError::Rejected(error) => reject(error.to_string()),
            },
        )?
        else {
            return Ok(());
        };
        let limit = if binding.is_continuation() {
            // A later Register policy cannot take away an existing lock's cleanup.
            PRIVATE_SETTLEMENT_MAX_CLEANUP_TRANSACTION_BYTES_V1
        } else {
            let world = self.view.world();
            let parameters = world.parameters();
            let key = PrivacyProtocolPolicyKeyV1::new(
                PrivacyRuntimeProtocolIdV1::IrohaIvmPrivateNoteStarkV1,
            );
            let policy = policy::read(
                parameters,
                world.privacy_protocol_policies().get(&key),
                state_view_height_for_routing(self.view),
            )
            .map_err(|error| match error {
                ExecutionAttemptError::Deferred(original) => Error::Deferred(original),
                ExecutionAttemptError::Rejected(reason) => reject(reason),
            })?;
            let limits = parameters.transaction();
            validate_private_settlement_continuation_context(
                limits.max_tx_bytes(),
                limits.max_signatures(),
                &policy.current_limits,
            )
            .map_err(|error| reject(error.to_string()))?;
            policy.current_limits.max_carrier_bytes
        };
        binding
            .check_size(limit)
            .map_err(|error| reject(error.to_string()))
    }
    fn verification_gas(&mut self) -> ConfidentialGas {
        self.view.zk.gas
    }
    fn block_gas_limit(&self) -> u64 {
        crate::state::gas_limit_from_parameters(self.view.world().parameters())
    }
    fn requires_address_bound_execution(
        &mut self,
        transaction: &AcceptedTransaction<'_>,
    ) -> Result<bool, crate::execution_attempt::ExecutionDeferred> {
        // Only code without an address asks for the scope. Every other input skips the read.
        let Some(executable @ (Executable::Ivm(_) | Executable::IvmProved(_))) =
            transaction.executable()
        else {
            return Ok(false);
        };
        Ok(
            crate::sumeragi::lanes::routing::read_routing_root_scope(self.view.world())?
                .is_some_and(|scope| {
                    crate::executor::root_scope::requires_address_bound_execution(scope, executable)
                }),
        )
    }
    fn check_includable_transaction(
        &mut self,
        transaction: &AcceptedTransaction<'_>,
    ) -> Result<
        (),
        crate::execution_attempt::ExecutionAttemptError<
            iroha_data_model::parameter::system::TransactionNeverIncludable,
        >,
    > {
        crate::sumeragi::payload::check_includable_transaction(
            self.view.world(),
            &self.view.nexus.dataspace_catalog,
            self.ledger_time_ms,
            self.next_block_height,
            transaction,
        )
    }
    fn first_inactive_envelope(
        &mut self,
        transaction: &AcceptedTransaction<'_>,
    ) -> Result<Option<iroha_data_model::runtime::lifecycle::RuntimeRejectionV1>, Error> {
        let signed = match transaction.entrypoint() {
            TransactionEntrypoint::External(signed) => signed,
            TransactionEntrypoint::SealedReveal(reveal) => reveal.signed_transaction(),
            TransactionEntrypoint::SealedCommitment(_)
            | TransactionEntrypoint::AnonymousBallot(_) => return Ok(None),
        };
        if matches!(transaction.entrypoint(), TransactionEntrypoint::External(_))
            && (crate::runtime::sorafs_repair::queue_admits(self.view, signed)
                || crate::runtime::taira_activation::queue_admits(self.view, signed)
                || crate::runtime::taira_keyed_state::queue_admits(self.view, signed))
        {
            return Ok(None);
        }
        if matches!(transaction.entrypoint(), TransactionEntrypoint::External(_)) {
            match crate::runtime::generic_carriers::admission::admit(
                self.view.world(),
                self.next_block_height,
                signed.instructions(),
            ) {
                Ok(true) => return Ok(None),
                Ok(false) => {}
                Err(crate::execution_attempt::ExecutionAttemptError::Deferred(original)) => {
                    return Err(Error::Deferred(original));
                }
                Err(crate::execution_attempt::ExecutionAttemptError::Rejected(
                    iroha_data_model::ValidationFail::InstructionFailed(
                        iroha_data_model::isi::error::InstructionExecutionError::Runtime(rejection),
                    ),
                )) => return Ok(Some(rejection)),
                Err(crate::execution_attempt::ExecutionAttemptError::Rejected(rejection)) => {
                    return Err(Error::UnsupportedTransactionAdmission {
                        reason: rejection.to_string(),
                    });
                }
            }
        }
        Ok(crate::runtime::envelope::first_unadmitted_envelope(
            self.view.world().runtime_selection.get(),
            signed.instructions(),
        ))
    }
    fn sccp_exempt_admission(
        &mut self,
        queue: &Queue,
        transaction: &SignedTransaction,
    ) -> Result<Option<SccpAdmissionKeysV1>, Error> {
        use crate::smartcontracts::isi::sccp::{admission::SccpExemptClassV1, fees};
        // Public pause endorsements need the original committed time even though
        // they are not fee-exempt. Ordinary inputs acquire no SCCP history.
        let pause_needs_time = matches!(transaction.instructions(), Executable::Instructions(instructions)
            if instructions.iter().any(|instruction| instruction.as_any().is::<iroha_data_model::isi::sccp::EndorseSccpFastPauseV1>()));
        let pause_time = if pause_needs_time
            || crate::smartcontracts::isi::sccp::keepalive::count(transaction.instructions()) != 0
        {
            crate::smartcontracts::isi::sccp::hold::committed_time_ms(self.view).map_err(
                |error| Error::AdmissionInvariant {
                    reason: error.to_string(),
                },
            )?
        } else {
            None
        };
        crate::smartcontracts::isi::sccp::fast_pause::admit(
            self.view.world(),
            *self.view.network_id(),
            transaction.payload(),
            pause_time,
            &self.view.gov.citizenship_bond_amount,
        )
        .map_err(|error| Error::NexusFeeAdmissionRejected {
            code: FeeRejectionCode::OperationNotAllowed,
            reason: error.to_string(),
        })?;
        let keepalive = crate::smartcontracts::isi::sccp::keepalive::admit(
            self.view.world(),
            transaction.payload(),
            pause_time,
            self.next_block_height,
            u64::try_from(queue.time_source.get_unix_time().as_millis()).unwrap_or(u64::MAX),
        )
        .map_err(|reject| Error::NexusFeeAdmissionRejected {
            code: FeeRejectionCode::OperationNotAllowed,
            reason: reject.to_string(),
        })?;
        if keepalive.is_some() {
            return Ok(keepalive);
        }
        // Match the canonical classifier: ordinary work has no SCCP exemption and
        // therefore needs no SCCP history acquisition. Eligible shapes still bind
        // the exact original committed time before any exemption is granted.
        if !cfg!(all(test, sumeragi_core_mutation = "HC345"))
            && (crate::smartcontracts::isi::sccp::store::parameters::get(self.view.world())
                .is_none()
                || crate::smartcontracts::isi::sccp::admission::exempt_shape(transaction.payload())
                    .is_none())
        {
            return Ok(None);
        }
        if matches!(
            fees::exempt_class(
                self.view.world(),
                transaction.payload(),
                crate::smartcontracts::isi::sccp::hold::committed_time_ms(self.view).map_err(
                    |error| Error::AdmissionInvariant {
                        reason: error.to_string()
                    }
                )?,
                self.next_block_height,
            ),
            Some(SccpExemptClassV1::ForgeryEvidence)
        ) {
            return queue
                .admit_forgery(self.view, transaction, self.proof_charge.origin())
                .map(Some);
        }
        let mut ingress =
            light_client_ingress::LightClientAdmission::new(queue, &mut self.proof_charge);
        crate::smartcontracts::isi::sccp::admission::classify_from(
            self.view.world(),
            self.view,
            self.next_block_height,
            transaction,
            &mut ingress,
        )
        .map_err(|reject| {
            if let Some(refusal) = ingress.into_refusal() {
                return refusal;
            }
            match reject.deferred {
                Some(original) => Error::Deferred(original),
                None => Error::NexusFeeAdmissionRejected {
                    code: FeeRejectionCode::OperationNotAllowed,
                    reason: reject.to_string(),
                },
            }
        })
    }
    fn manifest_authority_eligible_lanes(
        &mut self,
        lane_id: LaneId,
        dataspace_id: DataSpaceId,
    ) -> &ManifestEligibility {
        let slot = match self.reads.as_deref_mut() {
            Some(reads) => &mut reads.manifest,
            None => &mut self.local_manifest,
        };
        if slot
            .as_ref()
            .is_some_and(|prior| prior.lane != lane_id || prior.dataspace != dataspace_id)
        {
            *slot = None;
        }
        slot.get_or_insert_with(|| ManifestEligibility {
            lane: lane_id,
            dataspace: dataspace_id,
            lanes: crate::state::nexus_manifest_authority_eligible_lanes_at_height(
                lane_id,
                dataspace_id,
                &self.view.nexus,
                self.next_block_height,
            ),
            verified: Default::default(),
        })
    }
    fn recheck_external_nexus_fee_admission(
        &mut self,
        queue: &Queue,
        tx: &AcceptedTransaction<'static>,
        route_dataspace_id: Option<DataSpaceId>,
    ) -> Result<Option<FeeAdmissionReservation>, Error> {
        // Shared progress and SCCP exemption candidates consume original committed
        // time. Ordinary signed inputs still reach the exact Nexus fee quote below.
        let needs_sccp_time = tx.external().is_some_and(|transaction| {
            exemption_needs_committed_time(self.view.world(), transaction.payload())
        });
        let sccp_committed_time_ms = if needs_sccp_time {
            crate::smartcontracts::isi::sccp::hold::committed_time_ms(self.view).map_err(
                |error| Error::AdmissionInvariant {
                    reason: error.to_string(),
                },
            )?
        } else {
            None
        };
        queue.recheck_external_nexus_fee_admission(
            tx,
            self.view.world(),
            &self.view.nexus,
            &self.view.pipeline,
            &self.view.zk.gas,
            self.next_block_height,
            route_dataspace_id,
            sccp_committed_time_ms,
            self.reads.as_deref_mut().map(|reads| &mut reads.fees),
        )
    }
    fn extract_lane_identity_metadata(
        &mut self,
        authority: &AccountId,
        dataspace_id: DataSpaceId,
        lane_alias: &str,
    ) -> Result<(Option<UniversalAccountId>, Vec<String>), Error> {
        Queue::extract_lane_identity_metadata(
            self.view.world(),
            authority,
            dataspace_id,
            lane_alias,
        )
    }
    fn extract_lane_authority_domains(
        &mut self,
        authority: &AccountId,
        lane_alias: &str,
    ) -> Result<Vec<iroha_model_base::domain::DomainId>, Error> {
        Queue::extract_lane_authority_domains(
            self.view.world(),
            authority,
            lane_alias,
            self.ledger_time_ms,
        )
    }
}
/// Earliest eligible block time for a signed Keepalive on the newly applied
/// parent. No deadline means that no candidate time currently establishes K5.
pub(crate) struct KeepaliveRetirement {
    next_due_ms: Option<u64>,
}

impl Queue {
    /// Observe K5 once on the authenticated tip, before releasing its State
    /// view. An unavailable dependency gives no authority to retire anything.
    pub(crate) fn keepalive_retirement(
        &self,
        view: &StateView<'_>,
        scope: iroha_data_model::block::consensus::SumeragiRootScope,
    ) -> Option<KeepaliveRetirement> {
        use crate::smartcontracts::isi::sccp::{hold, keepalive, parliament_iface};
        use iroha_data_model::block::consensus::SumeragiRootScope;

        if self
            .pending_sccp_exempt
            .lock()
            .keepalive_holders(None)
            .next()
            .is_none()
        {
            return None;
        }
        let time = hold::committed_time_ms(view).ok()??;
        let next_height = u64::try_from(view.height()).ok()?.checked_add(1)?;
        let world = view.world();
        let governance = if scope == SumeragiRootScope::Global {
            parliament_iface::next_governance_progress_on_global_root(
                world,
                Some(time),
                next_height,
            )
            .ok()?
        } else {
            None
        };
        let next_due_ms = keepalive::next_progress_at_ms(world, Some(time), next_height)
            .into_iter()
            .chain(governance)
            .min();
        Some(KeepaliveRetirement { next_due_ms })
    }

    /// Apply K5 after exact committed inputs have left the queue. Due work
    /// starts at the inclusive deadline. Use each original signature's
    /// creation time plus one, independently of the local keeper and clock.
    pub(crate) fn retire_obsolete_keepalives(&self, tip: KeepaliveRetirement) -> usize {
        self.with_resident_refunds(
            || {
                let mut removed = 0;
                let mut after = None;
                loop {
                    // Release both read guards before removal. Resume strictly
                    // after that key without copying the pending transaction set.
                    let obsolete = self
                        .pending_sccp_exempt
                        .lock()
                        .keepalive_holders(after)
                        .find(|hash| {
                            let Some(queued) = self.txs.get(hash) else {
                                return false;
                            };
                            Self::sccp_signed_transaction(queued.as_accepted().entrypoint())
                                .and_then(|signed| signed.payload().creation_time_ms.checked_add(1))
                                .is_some_and(|candidate| {
                                    tip.next_due_ms.is_none_or(|due| candidate < due)
                                })
                        });
                    let Some(hash) = obsolete else { break };
                    after = Some(hash);
                    removed += usize::from(self.remove_pending_hash_locked(hash, None).is_some());
                }
                removed
            },
            |removed| {
                if removed != 0 {
                    self.publish_backpressure_state(None);
                }
                removed
            },
        )
    }

    /// Retain a fresh, still-due Keepalive or retire this authority's obsolete pending source.
    /// The normal removal owner releases its pending index, routing and fee reservations.
    /// # Errors
    /// Preserves unavailable clock policy. A carrier with unestablished due eligibility
    /// is locally retired so it cannot block a fresh, independently eligible signature.
    pub fn has_fresh_pending_keepalive(
        &self,
        view: &StateView<'_>,
        authority: &AccountId,
        wall_ms: u64,
    ) -> Result<bool, crate::smartcontracts::isi::sccp::keepalive::DueWorkUnavailable> {
        use crate::smartcontracts::isi::sccp::keepalive;
        let guard = self.push_remove_lock.lock();
        let holder = self.pending_sccp_exempt.lock().keepalive_holder(authority);
        let Some(hash) = holder else {
            return Ok(false);
        };
        let Some(queued) = self.txs.get(&hash) else {
            return Err(keepalive::DueWorkUnavailable);
        };
        let Some(signed) = Self::sccp_signed_transaction(queued.as_accepted().entrypoint()) else {
            return Err(keepalive::DueWorkUnavailable);
        };
        let candidate = signed
            .payload()
            .creation_time_ms
            .checked_add(1)
            .ok_or(keepalive::DueWorkUnavailable)?;
        let next_height = u64::try_from(view.height())
            .unwrap_or(u64::MAX)
            .saturating_add(1);
        let clock =
            keepalive::clock_parameters(view.world()).map_err(|_| keepalive::DueWorkUnavailable)?;
        let stale = keepalive::needs_fresh_carrier(candidate, wall_ms, clock.due_work_max_lag_ms);
        let retain = !stale
            && keepalive::due(
                view.world(),
                view.native_execution_tip()
                    .map(|tip| tip.creation_time_ms()),
                next_height,
                candidate,
            ) == Ok(true);
        drop(queued);
        if !retain {
            // The last resident shell can wake the original budget waiter
            // synchronously. Finish all queue mutations before refunding it.
            let removed = self.remove_pending_hash_locked(hash, None);
            drop(guard);
            drop(removed);
        }
        Ok(retain)
    }

    /// Whether any authority already supplies a fresh, provably-due signed shared carrier.
    /// Missing due observations grant no exemption and do not prevent a keeper from supplying
    /// its own independently due carrier. This local read never modifies another authority.
    pub fn has_any_fresh_pending_keepalive(&self, view: &StateView<'_>, wall_ms: u64) -> bool {
        use crate::smartcontracts::isi::sccp::keepalive;
        let Ok(clock) = keepalive::clock_parameters(view.world()) else {
            return false;
        };
        let _guard = self.push_remove_lock.lock();
        let pending = self.pending_sccp_exempt.lock();
        let height = u64::try_from(view.height())
            .unwrap_or(u64::MAX)
            .saturating_add(1);
        pending.keepalive_holders(None).any(|hash| {
            let Some(queued) = self.txs.get(&hash) else {
                return false;
            };
            // Only a carrier that a proposer may choose supplies the due work.
            let Some(payload) = keepalive::proposable(queued.as_accepted().entrypoint()) else {
                return false;
            };
            let Some(candidate) = payload.creation_time_ms.checked_add(1) else {
                return false;
            };
            payload.creation_time_ms <= wall_ms
                && !keepalive::needs_fresh_carrier(candidate, wall_ms, clock.due_work_max_lag_ms)
                && keepalive::due(
                    view.world(),
                    view.native_execution_tip()
                        .map(|tip| tip.creation_time_ms()),
                    height,
                    candidate,
                ) == Ok(true)
        })
    }

    /// Return the configured retained-byte budget for the queue.
    pub fn max_retained_bytes(&self) -> NonZeroU64 {
        self.max_retained_bytes
    }

    /// Checks if the transaction is waiting longer than its TTL or than the TTL from [`Config`].
    pub fn is_expired(&self, tx: &AcceptedTransaction<'static>) -> bool {
        self.is_expired_at(tx, self.time_source.get_unix_time())
    }

    /// Index one admitted input under its fresh incarnation while holding `push_remove_lock`.
    ///
    /// Returns `false`, indexing nothing, when the incarnation or exact frame is already indexed.
    fn insert_pending_order_locked(&self, incarnation: u64, entry: PendingOrderEntry) -> bool {
        let partition = entry.partition;
        if !self.pending_order.lock().insert(incarnation, entry) {
            return false;
        }
        self.track_queued_hash(partition);
        true
    }
    /// Remove one admission's FIFO, expiry and frame entries while holding `push_remove_lock`.
    /// The entry names the partition its admission counted it in.
    fn remove_pending_order_locked(&self, incarnation: u64) {
        let removed = self.pending_order.lock().remove(incarnation);
        if let Some(entry) = removed {
            self.untrack_queued_hash(entry.partition);
        }
    }
    fn remove_pending_hash_locked(
        &self,
        hash: EntrypointHash,
        #[cfg(feature = "telemetry")] telemetry: Option<&mut DequeueTelemetry<'_>>,
        #[cfg(not(feature = "telemetry"))] _telemetry: Option<&StateTelemetry>,
    ) -> Option<QueuedTransaction> {
        let removed = self.txs.remove(&hash).map(|(_, tx)| tx);
        if let Some(tx) = removed.as_ref() {
            let _ = self.advance_pending_ownership_generation(hash);
            self.remove_pending_order_locked(tx.incarnation());
        }
        self.remove_pending_sccp_exempt_locked(hash);
        self.pending_ballots.lock().release(&hash);
        self.fee_admission_reservations.lock().release(&hash);
        self.routing_plans.remove(&hash);
        #[cfg(all(test, sumeragi_core_mutation = "HC137"))]
        if let Some(tx) = removed.as_ref()
            && let Some(len) = self.tx_encoded_len.get(&hash)
        {
            self.resident_counters(ResidentPartition::of(tx.as_accepted()))
                .retained_bytes
                .fetch_sub(Self::retained_byte_cost(*len), Ordering::Relaxed);
        }
        self.remove_tx_encoded_len(&hash);
        self.tx_gas_cost.remove(&hash);
        self.tx_enqueued_at_ms.remove(&hash);
        if let Some(tx) = removed.as_ref() {
            self.untrack_active_transaction(ResidentPartition::of(tx.as_accepted()));
            if let Some(authority) = tx.as_ref().authority_opt() {
                self.decrease_per_user_tx_count(authority);
            }
            #[cfg(feature = "telemetry")]
            self.record_teu_dequeue(&hash, telemetry);
        }
        removed
    }
    /// Run a certified fixture's real admission and expiry checks against its original clock.
    #[cfg(any(test, feature = "iroha-core-tests"))]
    pub(crate) fn for_certified_fixture(time_source: TimeSource) -> Self {
        let mut queue = Self::from_config(Config::default(), tokio::sync::broadcast::channel(1).0);
        queue.time_source = time_source;
        queue
    }

    /// Inspect the bounded native pending-input window in component integration tests.
    ///
    /// This samples exactly as the production builders do, then copies the sampled inputs so
    /// fixtures outside this crate never hold the queue's resident shells.
    #[cfg(any(test, feature = "iroha-core-tests"))]
    pub fn bounded_pending_snapshot_for_testing(
        self: &Arc<Self>,
        state_view: &StateView<'_>,
        max_scan: NonZeroUsize,
    ) -> Option<Vec<AcceptedTransaction<'static>>> {
        self.bounded_pending_inputs(state_view, max_scan)
            .map(|pending| pending.iter().map(|tx| tx.as_accepted().clone()).collect())
    }

    /// Remove exact inputs after a test has published their genuinely certified block.
    /// The caller must authenticate and apply that original block before cleanup.
    #[cfg(any(test, feature = "iroha-core-tests"))]
    pub fn remove_committed_hashes_for_testing(
        &self,
        hashes: impl IntoIterator<Item = EntrypointHash>,
    ) -> usize {
        self.remove_committed_hashes(hashes, None)
    }

    /// Retire committed inputs and refresh the affected lane and data space
    /// gauges even if the node receives no further transactions.
    pub(crate) fn remove_committed_hashes_with_state(
        &self,
        hashes: impl IntoIterator<Item = EntrypointHash>,
        state: &State,
    ) -> usize {
        #[cfg(feature = "telemetry")]
        let telemetry = Some(&state.telemetry);
        #[cfg(not(feature = "telemetry"))]
        let telemetry = {
            let _ = state;
            None
        };
        self.remove_committed_hashes(hashes, telemetry)
    }

    /// Retire exact transaction identities after the authenticated G block is applied.
    ///
    /// Each identity is removed by key from every queue index; unrelated queued inputs are
    /// never visited.
    pub(crate) fn remove_committed_hashes(
        &self,
        hashes: impl IntoIterator<Item = EntrypointHash>,
        telemetry: Option<&StateTelemetry>,
    ) -> usize {
        self.with_resident_refunds(
            || {
                let mut removed = 0;
                #[cfg(feature = "telemetry")]
                let mut batch = telemetry.map(|telemetry| DequeueTelemetry {
                    telemetry,
                    headroom: LaneHeadroomCache::default(),
                });
                for hash in hashes {
                    #[cfg(feature = "telemetry")]
                    let telemetry = batch.as_mut();
                    removed +=
                        usize::from(self.remove_pending_hash_locked(hash, telemetry).is_some());
                }
                removed
            },
            |removed| {
                self.publish_backpressure_state(telemetry);
                removed
            },
        )
    }
    /// Retire fees charged by these entries under the State publication generation.
    /// Queue ownership, gossip and notifications remain with normal committed cleanup.
    pub(crate) fn release_published_fees(&self, hashes: &[EntrypointHash]) {
        let mut fees = self.fee_admission_reservations.lock();
        for hash in hashes {
            fees.release(hash);
        }
    }
    /// Clear local pending inputs and gossip when this node stops accepting work.
    pub fn clear_all(&self) {
        self.with_resident_refunds(
            || {
                let hashes = self.txs.iter().map(|row| *row.key()).collect::<Vec<_>>();
                for hash in hashes {
                    self.remove_pending_hash_locked(hash, None);
                }
            },
            |()| self.publish_backpressure_state(None),
        )
    }

    /// Admit an ordered batch, reporting the first failure after publishing its accepted prefix.
    ///
    /// # Errors
    /// Returns the first transaction whose supplied route is stale or invalid, or
    /// whose identity, inclusion, governance, privacy, fee, or queue-capacity checks
    /// fail. Local resource refusals remain typed; the accepted prefix stays queued.
    pub fn push_batch_with_lane_with_state_and_routing_plans(
        &self,
        txs: Vec<(AcceptedTransaction<'static>, RoutingPlan)>,
        state: &State,
    ) -> Result<usize, Failure> {
        if txs.is_empty() {
            return Ok(0);
        }
        state
            .ivm_execution_budget()
            .with_deferred_refund_notifications(|_| {
                // One exact retirement record per actual input: its sync may
                // publish once and its admission may replace the cache once.
                // Admit backing storage before taking the lifecycle fence.
                let mut retired = match iroha_allocation::ChargedBuffer::new(
                    txs.len(),
                    &state.ivm_execution_budget(),
                ) {
                    Ok(records) => records,
                    Err(error) => {
                        let original = match error {
                            iroha_allocation::ChargedBufferError::Admission(original) => {
                                original.into()
                            }
                            original @ iroha_allocation::ChargedBufferError::Allocator {
                                ..
                            } => iroha_allocation::AllocatorRefusal::try_from(original)
                                .expect("matched original allocator refusal")
                                .into(),
                        };
                        let (tx, _) = txs.into_iter().next().expect("nonempty batch");
                        return Err(Failure {
                            tx: Box::new(tx),
                            err: Error::Deferred(original),
                        });
                    }
                };
                for _ in 0..txs.len() {
                    retired.push_reserved(QueuePrivacyRetirements::default());
                }
                state.with_lane_admission_view(|view| {
                    let mut accepted = 0;
                    let mut reads = AdmissionReads::default();
                    for ((tx, plan), retired) in txs.into_iter().zip(retired.as_mut_slice()) {
                        if let Err(original) = self.sync_nexus_routing_with_view(view, retired) {
                            return Err(Failure {
                                tx: Box::new(tx),
                                err: Error::Deferred(original),
                            });
                        }
                        let plan = match self
                            .resolve_precomputed_routing_plan_with_view(&tx, view, plan)
                        {
                            Ok(plan) => plan,
                            Err(error) => {
                                return Err(Failure {
                                    tx: Box::new(tx),
                                    err: error.into(),
                                });
                            }
                        };
                        self.admit_in_view(
                            tx,
                            plan,
                            view,
                            AdmissionResources {
                                gossip_frame: None,
                                retired,
                                reads: &mut reads,
                            },
                            SubmissionOrigin::Remote,
                            TeuBacklogPublication::AfterAdmission,
                        )?;
                        accepted += 1;
                    }
                    Ok(accepted)
                })
            })
    }
    /// Number of locally pending inputs, anonymous ballots included.
    pub fn active_len(&self) -> usize {
        self.resident_accounting
            .get()
            .map_or(0, |ledger| ledger.active_count())
    }
    /// Whether local admission must wait for recovery of its original index owner.
    pub fn admission_faulted(&self) -> bool {
        self.accepted_work_validation_fault.load(Ordering::Acquire)
            || self.emergency_fast_startup.load(Ordering::Acquire)
    }
    /// Whether accepted transaction metadata failed exact identity validation.
    pub fn accepted_work_validation_faulted(&self) -> bool {
        self.accepted_work_validation_fault.load(Ordering::Acquire)
    }
    fn mark_accepted_work_validation_fault(
        &self,
        hash: EntrypointHash,
        stage: &str,
        reason: &(impl std::fmt::Display + ?Sized),
        telemetry: Option<&StateTelemetry>,
    ) {
        self.accepted_work_validation_fault
            .store(true, Ordering::Release);
        iroha_logger::error!(tx = %hash, stage, reason = %reason, "queue admission identity is inconsistent");
        self.publish_backpressure_state(telemetry);
    }
    fn pending_status(&self, tx: &CheckedTransaction<'static>, state_view: &StateView<'_>) -> bool {
        !tx.is_in_blockchain(state_view)
            && !self.is_expired(tx.as_accepted())
            && (!matches!(tx.entrypoint(), TransactionEntrypoint::AnonymousBallot(_))
                || !self.anonymous_ballot_decided(&tx.hash_as_entrypoint(), state_view))
    }

    /// The signed transaction whose SCCP exemption admission classifies: the transaction of an
    /// external or sealed-reveal entry point (`specs/sccp.md` §4.19).
    fn sccp_signed_transaction(entrypoint: &TransactionEntrypoint) -> Option<&SignedTransaction> {
        match entrypoint {
            TransactionEntrypoint::External(transaction) => Some(transaction),
            TransactionEntrypoint::SealedReveal(reveal) => Some(reveal.signed_transaction()),
            TransactionEntrypoint::SealedCommitment(_)
            | TransactionEntrypoint::AnonymousBallot(_) => None,
        }
    }

    /// Release the SCCP exemption claim of a transaction leaving the queue while holding
    /// `push_remove_lock`. Releasing a transaction without a claim is a no-op.
    fn remove_pending_sccp_exempt_locked(&self, hash: EntrypointHash) {
        self.pending_sccp_exempt.lock().release(&hash);
    }

    /// Map a refused SCCP pending claim onto the queue's admission errors: a transaction that
    /// adds nothing new is a duplicate, and a held pending limit is a full per-user share of the
    /// queue, which the next block frees.
    fn sccp_pending_claim_error(error: SccpPendingClaimErrorV1) -> Error {
        match error {
            SccpPendingClaimErrorV1::EntrypointClaimed | SccpPendingClaimErrorV1::NothingNew => {
                Error::IsInQueue
            }
            SccpPendingClaimErrorV1::ExclusiveHeld { .. } => Error::MaximumTransactionsPerUser,
        }
    }

    fn collect_lane_privacy_proofs(tx: &CheckedTransaction<'_>) -> Vec<LanePrivacyProof> {
        // Admission has validated every wrapped carrier; a malformed one
        // contributes no witness.
        tx.external()
            .map(|signed| signed.lane_privacy_proofs_v1().unwrap_or_default())
            .unwrap_or_default()
    }
    fn publishes_only_space_directory_manifests(tx: &CheckedTransaction<'_>) -> bool {
        let Some(signed) = tx.external() else {
            return false;
        };
        let is_publish = |instruction: &InstructionBox| {
            instruction
                .as_any()
                .downcast_ref::<
                    iroha_data_model::isi::space_directory::PublishSpaceDirectoryManifest,
                >()
                .is_some()
        };
        match signed.instructions() {
            Executable::Instructions(instructions) if !instructions.is_empty() => {
                instructions.iter().all(is_publish)
            }
            Executable::Batch(items) if !items.is_empty() => items.iter().all(|item| match item {
                ExecutableBatchItem::Instruction(instruction) => is_publish(instruction),
                ExecutableBatchItem::ContractCall(_) => false,
            }),
            _ => false,
        }
    }
    fn compute_tx_encoded_len(tx: &AcceptedTransaction<'_>) -> usize {
        tx.entrypoint_bytes().len()
    }
    fn retained_byte_cost(encoded_len: usize) -> u64 {
        u64::try_from(encoded_len)
            .unwrap_or(u64::MAX)
            .saturating_mul(TX_RETAINED_DECODE_EXPANSION_FACTOR)
            .saturating_add(TX_RETAINED_OVERHEAD_BYTES)
    }
    /// Return the minimum retained-byte estimate charged for `count` incoming transactions.
    ///
    /// This excludes canonical transaction bytes because Torii may not have decoded the
    /// payloads yet; it is intended for early admission shedding before expensive work.
    pub fn retained_byte_cost_floor_for_transactions(count: usize) -> u64 {
        u64::try_from(count)
            .unwrap_or(u64::MAX)
            .saturating_mul(TX_RETAINED_OVERHEAD_BYTES)
    }
    fn insert_tx_encoded_len(&self, hash: EntrypointHash, encoded_len: usize) {
        self.tx_encoded_len.insert(hash, encoded_len);
    }
    fn remove_tx_encoded_len(&self, hash: &EntrypointHash) {
        self.tx_encoded_len.remove(hash);
    }
    /// Digest of the exact canonical entrypoint frame retained for gossip.
    ///
    /// Gossip ingress uses it only to skip byte-identical frames this queue already holds;
    /// admission of any other frame still decodes it canonically and derives its identity.
    fn entrypoint_frame_digest(tx: &AcceptedTransaction<'_>) -> Hash {
        Hash::new(tx.entrypoint_bytes().as_slice())
    }
    /// Whether a resident input retains exactly this canonical entrypoint frame digest.
    pub(crate) fn holds_entrypoint_frame(&self, frame_digest: &Hash) -> bool {
        self.pending_order.lock().holds_frame(frame_digest)
    }
    /// The admitted identity of a resident input with this exact canonical frame digest.
    pub(crate) fn resident_hash_for_frame(&self, frame: &Hash) -> Option<EntrypointHash> {
        self.pending_order.lock().resident_hash_for_frame(frame)
    }
    /// Privacy projection of this manifest identity in the observed State pool.
    /// A refusal leaves the accepted source and owner unchanged.
    fn admission_privacy_registry_for(
        &self,
        manifests: &LaneManifestRegistryHandle,
        budget: &iroha_allocation::AllocationBudget,
        retired: &mut QueuePrivacyRetirements,
    ) -> Result<LanePrivacyRegistry, crate::execution_attempt::ExecutionDeferred> {
        budget.with_deferred_refund_notifications(|_| {
            let mut cache = self.admission_privacy_registry.lock();
            if let Some((source, registry)) = cache.as_ref()
                && Arc::ptr_eq(source, manifests)
                && registry.belongs_to(budget)
            {
                return Ok(registry.clone());
            }
            assert!(
                retired.admission.is_none(),
                "one cache replacement per retirement slot"
            );
            let registry = LanePrivacyRegistry::try_from_manifest_registry(manifests, budget)?;
            retired.admission = cache.replace((Arc::clone(manifests), registry.clone()));
            drop(cache);
            Ok(registry)
        })
    }
    /// Quarantine an empty queue while startup authenticates its State.
    ///
    /// # Errors
    /// Returns an I/O error when locally pending transactions make the queue
    /// nonempty; quarantine is not entered.
    pub fn enter_emergency_fast_startup(&self) -> std::io::Result<()> {
        let _guard = self.push_remove_lock.lock();
        if self.active_len() != 0 {
            return Err(std::io::Error::other(
                "startup quarantine requires an empty queue",
            ));
        }
        self.emergency_fast_startup.store(true, Ordering::Release);
        Ok(())
    }
}
impl Queue {
    fn signed_executable_proposal_gas_cost(
        signed: &iroha_data_model::transaction::SignedTransaction,
        zk_gas: &ConfidentialGas,
    ) -> Result<u64, crate::execution_attempt::ExecutionAttemptError<ProposalGasCostError>> {
        let executable = signed.instructions();
        if executable.requires_transaction_gas_limit() {
            return iroha_data_model::transaction::require_transaction_gas_limit(
                signed.fee_payment_intent(),
            )
            .map_err(|_| ProposalGasCostError::MissingSignedGasLimit.into());
        }
        match executable {
            Executable::Instructions(batch) => gas::meter_instructions(batch.as_ref(), zk_gas)
                .map_err(|original| {
                    crate::execution_attempt::ExecutionAttemptError::Deferred(original.into())
                }),
            // A batch containing a call already took the signed-limit path.
            // Meter the remaining instructions in order without cloning their payloads.
            Executable::Batch(_) => {
                gas::meter_instruction_iter(executable.explicit_instructions(), zk_gas).map_err(
                    |original| {
                        crate::execution_attempt::ExecutionAttemptError::Deferred(original.into())
                    },
                )
            }
            Executable::ContractCall(_) | Executable::Ivm(_) | Executable::IvmProved(_) => {
                Err(ProposalGasCostError::MissingSignedGasLimit.into())
            }
        }
    }
    /// Derive the deterministic upper bound charged to proposal gas selection.
    ///
    /// External transactions and sealed reveals with runtime-dependent executables are charged
    /// their signature-bound gas limit. Native instruction executables use the deterministic
    /// instruction meter; sealed commitments use their encoded-size accounting.
    ///
    /// # Errors
    ///
    /// Returns an error when an accepted runtime-dependent executable has no signed gas limit or
    /// when gas accounting cannot derive a deterministic upper bound.
    pub(crate) fn compute_proposal_gas_cost(
        tx: &AcceptedTransaction<'_>,
        zk_gas: &ConfidentialGas,
    ) -> Result<u64, crate::execution_attempt::ExecutionAttemptError<ProposalGasCostError>> {
        match tx.entrypoint() {
            // A signerless ballot pays no fee and spends no ordinary gas: the per-block ballot
            // budget (`B_work` reservations, `B_bytes` verifier-input bytes) bounds it instead
            // (`specs/parliament_private_ballot_design.md` §3.6).
            TransactionEntrypoint::AnonymousBallot(_) => Ok(0),
            iroha_data_model::transaction::TransactionEntrypoint::External(signed) => {
                Self::signed_executable_proposal_gas_cost(signed, zk_gas)
            }
            iroha_data_model::transaction::TransactionEntrypoint::SealedCommitment(_) => {
                Ok(gas::meter_sealed_transaction_commitment(tx.encoded_len()))
            }
            iroha_data_model::transaction::TransactionEntrypoint::SealedReveal(reveal) => {
                Self::signed_executable_proposal_gas_cost(reveal.signed_transaction(), zk_gas)
            }
        }
    }
    fn extract_lane_identity_metadata(
        world: &impl WorldReadOnly,
        authority: &AccountId,
        dataspace_id: DataSpaceId,
        lane_alias: &str,
    ) -> Result<(Option<UniversalAccountId>, Vec<String>), Error> {
        extract_directory_lane_identity_metadata(world, authority, dataspace_id).map_err(|err| {
            match err {
                LaneIdentityMetadataError::MissingDataspaceBinding { uaid, dataspace } => {
                    Error::LaneComplianceDenied {
                        alias: lane_alias.to_string(),
                        reason: format!(
                            "UAID {uaid} is not bound to dataspace {}",
                            dataspace.as_u64()
                        ),
                    }
                }
                LaneIdentityMetadataError::InactiveManifest { uaid, dataspace } => {
                    Error::LaneComplianceDenied {
                        alias: lane_alias.to_string(),
                        reason: format!(
                            "UAID {uaid} manifest for dataspace {} is not active",
                            dataspace.as_u64()
                        ),
                    }
                }
            }
        })
    }
    fn extract_lane_authority_domains(
        world: &impl WorldReadOnly,
        authority: &AccountId,
        lane_alias: &str,
        now_ms: u64,
    ) -> Result<Vec<iroha_model_base::domain::DomainId>, Error> {
        extract_directory_authority_domains(world, authority, now_ms).map_err(|err| {
            Error::LaneComplianceDenied {
                alias: lane_alias.to_string(),
                reason: format!("authority alias domain resolution failed: {err}"),
            }
        })
    }
    /// Install an arbitrary manifest snapshot into an isolated Queue fixture.
    ///
    /// # Errors
    /// Returns the original fixture pool's allocation refusal before changing Queue.
    #[cfg(any(test, feature = "iroha-core-tests"))]
    pub fn install_lane_manifests_for_testing(
        &self,
        manifests: &LaneManifestRegistryHandle,
        budget: &iroha_allocation::AllocationBudget,
    ) -> Result<(), crate::execution_attempt::ExecutionDeferred> {
        let mut retired = QueuePrivacyRetirements::default();
        budget.with_deferred_refund_notifications(|_| {
            let guard = self.lane_manifests.write();
            let prepared = PreparedQueueManifestDiagnostics::new(&guard, manifests);
            let privacy = LanePrivacyRegistry::try_from_manifest_registry(manifests, budget)?;
            self.publish_lane_manifest_projection(guard, prepared, privacy, &mut retired);
            Ok(())
        })
    }
    /// Install an empty Queue projection after entering emergency Fast quarantine.
    ///
    /// # Errors
    /// Refuses an ordinary or not-yet-quarantined Queue. This provisional
    /// projection cannot authorize transaction admission.
    pub fn install_provisional_empty_lane_manifests_for_emergency_fast_startup(
        &self,
    ) -> std::io::Result<()> {
        let mut retired = QueuePrivacyRetirements::default();
        if !self.emergency_fast_startup.load(Ordering::Acquire) {
            return Err(std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                "provisional Queue manifests require emergency Fast quarantine",
            ));
        }
        let manifests =
            Arc::new(LaneManifestRegistry::provisional_empty_for_emergency_fast_startup());
        let guard = self.lane_manifests.write();
        let prepared = PreparedQueueManifestDiagnostics::new(&guard, &manifests);
        self.publish_lane_manifest_projection(
            guard,
            prepared,
            LanePrivacyRegistry::empty(),
            &mut retired,
        );
        Ok(())
    }
    /// Install an arbitrary manifest snapshot into State and Queue test fixtures.
    #[cfg(any(test, feature = "iroha-core-tests"))]
    pub fn install_lane_manifests_with_state_for_testing(
        &self,
        manifests: &LaneManifestRegistryHandle,
        state: &State,
    ) {
        let mut retired = QueuePrivacyRetirements::default();
        state
            .ivm_execution_budget()
            .with_deferred_refund_notifications(|_| {
                let guard = self.lane_manifests.write();
                let prepared = PreparedQueueManifestDiagnostics::new(&guard, manifests);
                let privacy = state.install_lane_manifests_for_testing(manifests);
                self.publish_lane_manifest_projection(guard, prepared, privacy, &mut retired);
            })
    }
    /// Validate materialized startup authority and install this Queue projection
    /// while ingress is paused. Identical State authority keeps its original handles
    /// and generation; Queue receives refreshed local diagnostics and that exact owner.
    ///
    /// # Errors
    /// Rejects status-only, stale, or incomplete manifests, or returns the original
    /// resource refusal before changing Queue. The caller supplies the replay catalog.
    pub fn install_materialized_lane_manifests_with_state(
        &self,
        manifests: &LaneManifestRegistryHandle,
        state: &State,
        catalog: &LaneCatalog,
        governance: &GovernanceCatalog,
    ) -> Result<(), LaneLifecycleError> {
        let mut retired = QueuePrivacyRetirements::default();
        state
            .ivm_execution_budget()
            .with_deferred_refund_notifications(|_| {
                let guard = self.lane_manifests.write();
                let prepared = PreparedQueueManifestDiagnostics::new(&guard, manifests);
                let privacy = state.install_materialized_lane_manifests_for_catalog(
                    manifests, catalog, governance,
                )?;
                self.publish_lane_manifest_projection(guard, prepared, privacy, &mut retired);
                Ok(())
            })
    }
    #[cfg(test)]
    fn install_lane_manifests_if_consensus_compatible(
        &self,
        manifests: &LaneManifestRegistryHandle,
        budget: &iroha_allocation::AllocationBudget,
    ) -> bool {
        let mut retired = QueuePrivacyRetirements::default();
        budget.with_deferred_refund_notifications(|_| {
            let guard = self.lane_manifests.write();
            if guard.consensus_policy_digest() != manifests.consensus_policy_digest() {
                return false;
            }
            let prepared = PreparedQueueManifestDiagnostics::new(&guard, manifests);
            let Ok(privacy) = LanePrivacyRegistry::try_from_manifest_registry(manifests, budget)
            else {
                return false;
            };
            self.publish_lane_manifest_projection(guard, prepared, privacy, &mut retired);
            true
        })
    }
    fn install_lane_manifests_with_state_if_consensus_compatible(
        &self,
        manifests: &LaneManifestRegistryHandle,
        state: &State,
    ) -> bool {
        let mut retired = QueuePrivacyRetirements::default();
        state.ivm_execution_budget().with_deferred_refund_notifications(|_| {
        // Hold the Queue policy writer through State authentication. Prepare local
        // snapshots before that call; never build a second graph after publication.
        let guard = self.lane_manifests.write();
        let current_digest = guard.consensus_policy_digest();
        let candidate_digest = manifests.consensus_policy_digest();
        if current_digest != candidate_digest {
            iroha_logger::warn!(
                current_digest = %hex::encode(current_digest),
                candidate_digest = %hex::encode(candidate_digest),
                "rejecting lane-manifest hot reload with consensus-semantic drift; coordinated restart/config rollout required"
            );
            return false;
        }
        let prepared = PreparedQueueManifestDiagnostics::new(&guard, manifests);
        let privacy = match state.install_lane_manifests_if_consensus_compatible(manifests) {
            Ok(privacy) => privacy,
            Err(error) => {
                iroha_logger::warn!(reason = %error, "refusing lane-manifest hot reload");
                return false;
            }
        };
        self.publish_lane_manifest_projection(guard, prepared, privacy, &mut retired);
        true
            })
    }
    fn publish_lane_manifest_projection(
        &self,
        mut manifest_guard: parking_lot::RwLockWriteGuard<'_, LaneManifestRegistryHandle>,
        prepared: PreparedQueueManifestDiagnostics,
        privacy: LanePrivacyRegistry,
        retired: &mut QueuePrivacyRetirements,
    ) {
        assert!(
            retired.published.is_none(),
            "one publication per retirement slot"
        );
        let PreparedQueueManifestDiagnostics {
            manifests,
            previous_missing,
            current_missing,
            statuses,
        } = prepared;
        let cached = (Arc::clone(&manifests), privacy.clone());
        let mut privacy_guard = self.lane_privacy_registry.write();
        let mut admission_guard = self.admission_privacy_registry.lock();
        let retired_admission = admission_guard.replace(cached);
        let retired_privacy = core::mem::replace(&mut *privacy_guard, privacy);
        *manifest_guard = manifests;
        // Capture before releasing any guard or running diagnostics. The outer
        // owner drops this slot after its lifecycle fence, also during unwind.
        retired.published = Some((retired_privacy, retired_admission));
        drop(admission_guard);
        drop(privacy_guard);
        drop(manifest_guard);
        for alias in current_missing.difference(&previous_missing) {
            iroha_logger::warn!(
                lane = alias,
                "governance manifest missing; lane is sealed until a manifest is installed"
            );
        }
        for alias in previous_missing.difference(&current_missing) {
            iroha_logger::info!(lane = alias, "governance manifest loaded");
        }
        status::update_lane_governance_from_statuses(&statuses);
    }
    /// Snapshot of lane privacy commitments derived from manifests.
    #[must_use]
    pub fn lane_privacy_registry(&self) -> LanePrivacyRegistry {
        self.lane_privacy_registry.read().clone()
    }
    /// Reconstruct refreshed manifests from the static baseline and committed additions.
    fn refreshed_lane_manifest_registry(
        registry_cfg: &LaneRegistry,
        state: &State,
    ) -> Result<LaneManifestRegistryHandle, LaneLifecycleError> {
        let nexus = state.nexus_snapshot();
        let baseline = Arc::new(LaneManifestRegistry::from_config(
            &nexus.configured_lane_catalog,
            &nexus.governance,
            registry_cfg,
        ));
        state.lane_manifests_with_committed_catalog(&baseline, &nexus)
    }
    /// Refresh local manifest diagnostics on the configured schedule.
    ///
    /// Complete materialized State authority must remain unchanged; policy changes
    /// are rejected rather than installed by this watcher.
    pub async fn watch_lane_manifests_task(
        self: Arc<Self>,
        telemetry: Option<StateTelemetry>,
        registry_cfg: LaneRegistry,
        state: Arc<State>,
    ) {
        let initial = match Self::refreshed_lane_manifest_registry(&registry_cfg, &state) {
            Ok(registry) => registry,
            Err(err) => {
                iroha_logger::warn!(reason = %err, "refusing to install incomplete initial lane-manifest snapshot");
                return;
            }
        };
        let initial_applied =
            self.install_lane_manifests_with_state_if_consensus_compatible(&initial, &state);
        if initial_applied && let Some(telemetry_handle) = telemetry.as_ref() {
            telemetry_handle.set_lane_manifest_registry(Arc::clone(&initial));
        }
        if registry_cfg.poll_interval.is_zero() {
            return;
        }
        let mut ticker = interval(registry_cfg.poll_interval);
        ticker.set_missed_tick_behavior(MissedTickBehavior::Skip);
        loop {
            ticker.tick().await;
            let registry = match Self::refreshed_lane_manifest_registry(&registry_cfg, &state) {
                Ok(registry) => registry,
                Err(err) => {
                    iroha_logger::warn!(reason = %err, "refusing lane-manifest hot reload without exact active-lane coverage");
                    continue;
                }
            };
            let applied =
                self.install_lane_manifests_with_state_if_consensus_compatible(&registry, &state);
            if !applied {
                continue;
            }
            if let Some(telemetry_handle) = telemetry.as_ref() {
                telemetry_handle.set_lane_manifest_registry(Arc::clone(&registry));
            }
        }
    }
    fn lane_manifest_admission_snapshot(
        &self,
        lane_id: LaneId,
        dataspace_id: DataSpaceId,
        eligible: &ManifestEligibility,
    ) -> Result<ManifestSnapshot, GovernanceGuardError> {
        let source = Arc::clone(&self.lane_manifests.read());
        // Each operation observes the currently installed immutable registry.
        // A strong reference to the old owner prevents address reuse. Never
        // cache a refusal or any transaction-specific authorization decision.
        if eligible.lane == lane_id
            && eligible.dataspace == dataspace_id
            && let Some(previous) = eligible.verified.borrow().as_ref()
            && Arc::ptr_eq(&previous.0, &source)
        {
            return Ok(previous.clone());
        }
        source.ensure_lane_ready(lane_id)?;
        let status = source.status(lane_id).cloned().map(Arc::new);
        let authority_rules = ManifestAuthorityRules(
            source
                .dataspace_authority_rules_for_lanes(lane_id, dataspace_id, &eligible.lanes)?
                .cloned()
                .map(Arc::new),
        );
        let snapshot = (source, status, authority_rules);
        if eligible.lane == lane_id && eligible.dataspace == dataspace_id {
            eligible.verified.replace(Some(snapshot.clone()));
        }
        Ok(snapshot)
    }
    fn enforcement_error(alias: &str, reason: impl Into<String>) -> Error {
        Error::GovernanceNotPermitted {
            alias: alias.to_string(),
            reason: reason.into(),
        }
    }
    /// Queue admission and execution distinguish the same metadata refusal.
    fn governance_field<T: norito::json::JsonDeserializeOwned>(
        value: &iroha_primitives::json::Json,
        invalid: impl FnOnce(norito::Error) -> Error,
    ) -> Result<T, Error> {
        crate::execution_attempt::metadata_field(value, invalid).map_err(|error| match error {
            crate::execution_attempt::ExecutionAttemptError::Deferred(original) => {
                Error::Deferred(original)
            }
            crate::execution_attempt::ExecutionAttemptError::Rejected(completed) => completed,
        })
    }
    /// The refusal of an external transaction whose authority is absent from world state, if
    /// any: `None` when an exempt shape admits the absent authority.
    ///
    /// A local refusal while recognizing a multisig envelope is no verdict on the authority: it
    /// defers instead of refusing an unregistered signer.
    fn absent_authority_refusal(
        transaction: &SignedTransaction,
        selection: &iroha_data_model::runtime::definition::RootSelectionV1,
    ) -> Option<Error> {
        let authority = transaction.authority();
        match allows_unregistered_authority_with_selection(
            transaction.instructions(),
            authority,
            selection,
        ) {
            Ok(true) => None,
            Ok(false) => Some(Error::UnregisteredAuthority {
                authority: authority.clone(),
            }),
            Err(reason) => Some(Error::Deferred(reason)),
        }
    }
    /// The caller does not call this for a multisig envelope (and defers a local refusal while
    /// it recognizes one), so this only counts approvals.
    fn enforce_manifest_quorum(
        alias: &str,
        rules: &GovernanceRules,
        tx: &CheckedTransaction<'_>,
    ) -> Result<(), Error> {
        let Some(quorum) = rules.quorum else {
            return Ok(());
        };
        if quorum <= 1 {
            return Ok(());
        }
        if rules.validators.is_empty() {
            return Ok(());
        }
        let approvals = Self::collect_manifest_approvals(alias, tx)?;
        let validators = Self::canonical_manifest_validators(alias, rules)?;
        let approved = approvals
            .iter()
            .filter(|account| validators.contains(*account))
            .count();
        let required = usize::try_from(quorum).unwrap_or(usize::MAX);
        if approved < required {
            return Err(Self::enforcement_error(
                alias,
                format!(
                    "lane manifest quorum requires {quorum} validator approvals but {approved} were provided"
                ),
            ));
        }
        Ok(())
    }
    fn tx_contains_runtime_upgrade_instruction(tx: &CheckedTransaction<'_>) -> bool {
        let contains = |instruction: &InstructionBox| {
            instruction
                .as_any()
                .downcast_ref::<AttestRuntimeSupportV1>()
                .is_some()
                || instruction
                    .as_any()
                    .downcast_ref::<ContainRuntimeV1>()
                    .is_some()
                || instruction
                    .as_any()
                    .downcast_ref::<iroha_data_model::isi::governance::ProposeRuntimeUpgradeProposal>()
                    .is_some()
                || instruction
                    .as_any()
                    .downcast_ref::<iroha_data_model::isi::governance::ProposeEndorsedRuntimeUpgradeProposal>()
                    .is_some()
        };
        match tx.as_accepted().executable() {
            Some(Executable::Instructions(instructions)) => instructions.iter().any(contains),
            Some(Executable::Batch(items)) => items.iter().any(|item| match item {
                ExecutableBatchItem::Instruction(instruction) => contains(instruction),
                ExecutableBatchItem::ContractCall(_) => false,
            }),
            Some(Executable::ContractCall(_) | Executable::Ivm(_) | Executable::IvmProved(_))
            | None => false,
        }
    }
    fn tx_touches_manifest_protected_namespace_surface(tx: &CheckedTransaction<'_>) -> bool {
        let Some(signed) = tx.as_accepted().external() else {
            return false;
        };
        let metadata = signed.metadata();
        let has_governance_contract_address =
            metadata.get(&*GOV_CONTRACT_ADDRESS_METADATA_KEY).is_some();
        let has_contract_address_hint = metadata.get(&*CONTRACT_ADDRESS_METADATA_KEY).is_some();
        let mut contract_targets_seen = false;
        let mut register_code_seen = false;
        match signed.instructions() {
            Executable::Instructions(instructions) => {
                for instruction in instructions {
                    if instruction
                        .as_any()
                        .downcast_ref::<ActivateContractInstance>()
                        .is_some()
                        || instruction
                            .as_any()
                            .downcast_ref::<CommitContractDeployment>()
                            .is_some()
                        || instruction
                            .as_any()
                            .downcast_ref::<DeactivateContractInstance>()
                            .is_some()
                    {
                        contract_targets_seen = true;
                    } else {
                        let any = instruction.as_any();
                        if (any.is::<RegisterSmartContractCode>()
                            || any
                                .is::<iroha_data_model::ivm_c10::RegisterSmartContractCodeC10V1>())
                            || any.is::<RegisterSmartContractBytes>()
                            || any.is::<UploadSmartContractCodeChunk>()
                            || any.is::<FinalizeSmartContractCodeUpload>()
                            || any.is::<RemoveSmartContractBytes>()
                        {
                            register_code_seen = true;
                        }
                    }
                }
            }
            Executable::ContractCall(_) => {
                contract_targets_seen = true;
            }
            Executable::Batch(items) => {
                for item in items {
                    match item {
                        ExecutableBatchItem::ContractCall(_) => contract_targets_seen = true,
                        ExecutableBatchItem::Instruction(instruction) => {
                            if instruction
                                .as_any()
                                .downcast_ref::<ActivateContractInstance>()
                                .is_some()
                                || instruction
                                    .as_any()
                                    .downcast_ref::<CommitContractDeployment>()
                                    .is_some()
                                || instruction
                                    .as_any()
                                    .downcast_ref::<DeactivateContractInstance>()
                                    .is_some()
                            {
                                contract_targets_seen = true;
                            } else {
                                let any = instruction.as_any();
                                if (any.is::<RegisterSmartContractCode>() || any.is::<iroha_data_model::ivm_c10::RegisterSmartContractCodeC10V1>())
                                    || any.is::<RegisterSmartContractBytes>()
                                    || any.is::<UploadSmartContractCodeChunk>()
                                    || any.is::<FinalizeSmartContractCodeUpload>()
                                    || any.is::<RemoveSmartContractBytes>()
                                {
                                    register_code_seen = true;
                                }
                            }
                        }
                    }
                }
            }
            Executable::Ivm(_) | Executable::IvmProved(_) => {}
        }
        let ivm_with_contract_metadata = matches!(signed.instructions(), Executable::Ivm(_))
            && (has_governance_contract_address || has_contract_address_hint);
        register_code_seen || contract_targets_seen || ivm_with_contract_metadata
    }
    fn tx_requires_manifest_validator_gating(
        rules: &GovernanceRules,
        tx: &CheckedTransaction<'_>,
    ) -> bool {
        Self::tx_contains_runtime_upgrade_instruction(tx)
            || (!rules.protected_namespaces.is_empty()
                && Self::tx_touches_manifest_protected_namespace_surface(tx))
    }
    fn collect_manifest_approvals(
        alias: &str,
        tx: &CheckedTransaction<'_>,
    ) -> Result<BTreeSet<String>, Error> {
        let mut approvals = BTreeSet::new();
        if let Some(authority) = tx.as_ref().authority_opt() {
            let authority_i105 = authority.canonical_i105().map_err(|err| {
                Self::enforcement_error(
                    alias,
                    format!("failed to encode authority `{authority}` as i105: {err}"),
                )
            })?;
            approvals.insert(authority_i105);
        }
        let Some(metadata) = tx.as_ref().metadata() else {
            return Ok(approvals);
        };
        let Some(raw) = metadata.get(&*GOV_APPROVERS_METADATA_KEY) else {
            return Ok(approvals);
        };
        let entries = Self::governance_field::<Vec<String>>(raw, |_| {
            Self::enforcement_error(
                alias,
                "`gov_manifest_approvers` metadata must be an array of account identifiers",
            )
        })?;
        for entry in entries {
            let trimmed = entry.trim();
            if trimmed.is_empty() {
                return Err(Self::enforcement_error(
                    alias,
                    "`gov_manifest_approvers` metadata entries must not be blank",
                ));
            }
            let canonical = AccountId::canonicalize(trimmed).map_err(|err| {
                Self::enforcement_error(
                    alias,
                    format!("invalid account id `{trimmed}` in `gov_manifest_approvers`: {err}"),
                )
            })?;
            if !approvals.insert(canonical) {
                return Err(Self::enforcement_error(
                    alias,
                    "`gov_manifest_approvers` metadata must not duplicate approvers",
                ));
            }
        }
        Ok(approvals)
    }
    fn canonical_manifest_validators(
        alias: &str,
        rules: &GovernanceRules,
    ) -> Result<BTreeSet<String>, Error> {
        let mut validators = BTreeSet::new();
        for validator in &rules.validators {
            let i105 = validator.canonical_i105().map_err(|err| {
                Self::enforcement_error(
                    alias,
                    format!("failed to encode validator `{validator}` as i105: {err}"),
                )
            })?;
            if !validators.insert(i105) {
                return Err(Self::enforcement_error(
                    alias,
                    "lane manifest validator set contains duplicate validators",
                ));
            }
        }
        Ok(validators)
    }
    #[allow(clippy::too_many_lines)]
    fn enforce_manifest_protected_namespaces(
        alias: &str,
        rules: &GovernanceRules,
        tx: &CheckedTransaction<'_>,
    ) -> Result<bool, Error> {
        if rules.protected_namespaces.is_empty() {
            return Ok(false);
        }
        let Some(signed) = tx.as_accepted().external() else {
            return Ok(false);
        };
        let metadata = signed.metadata();
        let metadata_governance_contract_address = metadata
            .get(&*GOV_CONTRACT_ADDRESS_METADATA_KEY)
            .map(|value| {
                let raw = Self::governance_field::<String>(value, |_| {
                    Self::enforcement_error(
                        alias,
                        "`gov_contract_address` metadata must be a string value",
                    )
                })?;
                let trimmed = raw.trim();
                if trimmed.is_empty() {
                    return Err(Self::enforcement_error(
                        alias,
                        "`gov_contract_address` metadata must not be blank",
                    ));
                }
                trimmed
                    .parse::<iroha_data_model::smart_contract::ContractAddress>()
                    .map_err(|err| {
                    Self::enforcement_error(
                        alias,
                        format!(
                            "`gov_contract_address` metadata `{trimmed}` is not a valid ContractAddress: {err}"
                        ),
                    )
                })
            })
            .transpose()?;
        let metadata_contract_address_hint = metadata
            .get(&*CONTRACT_ADDRESS_METADATA_KEY)
            .map(|value| {
                let raw = Self::governance_field::<String>(value, |_| {
                    Self::enforcement_error(
                        alias,
                        "`contract_address` metadata must be a string value",
                    )
                })?;
                let trimmed = raw.trim();
                if trimmed.is_empty() {
                    return Err(Self::enforcement_error(
                        alias,
                        "`contract_address` metadata must not be blank",
                    ));
                }
                trimmed
                    .parse::<iroha_data_model::smart_contract::ContractAddress>()
                    .map_err(|err| {
                        Self::enforcement_error(
                            alias,
                            format!(
                                "`contract_address` metadata `{trimmed}` is not a valid ContractAddress: {err}"
                            ),
                        )
                    })
            })
            .transpose()?;
        let mut contract_targets = BTreeSet::new();
        let mut register_code_seen = false;
        let mut commit_deployment_count = 0_usize;
        let mut activate_seen = false;
        let mut deactivate_seen = false;
        match signed.instructions() {
            Executable::Instructions(instructions) => {
                for instruction in instructions {
                    if let Some(commit) = instruction
                        .as_any()
                        .downcast_ref::<CommitContractDeployment>()
                    {
                        commit_deployment_count += 1;
                        contract_targets.insert(commit.contract_address().clone());
                    } else if let Some(activate) = instruction
                        .as_any()
                        .downcast_ref::<ActivateContractInstance>()
                    {
                        activate_seen = true;
                        contract_targets.insert(activate.contract_address().clone());
                    } else if let Some(deactivate) = instruction
                        .as_any()
                        .downcast_ref::<DeactivateContractInstance>()
                    {
                        deactivate_seen = true;
                        contract_targets.insert(deactivate.contract_address().clone());
                    } else {
                        let modifies_contract_code = {
                            let any = instruction.as_any();
                            (any.is::<RegisterSmartContractCode>() || any.is::<iroha_data_model::ivm_c10::RegisterSmartContractCodeC10V1>())
                                || any.is::<RegisterSmartContractBytes>()
                                || any.is::<UploadSmartContractCodeChunk>()
                                || any.is::<FinalizeSmartContractCodeUpload>()
                                || any.is::<RemoveSmartContractBytes>()
                        };
                        if modifies_contract_code {
                            register_code_seen = true;
                        }
                    }
                }
            }
            Executable::ContractCall(call) => {
                contract_targets.insert(call.contract_address.clone());
            }
            Executable::Batch(items) => {
                for item in items {
                    match item {
                        ExecutableBatchItem::ContractCall(call) => {
                            contract_targets.insert(call.contract_address.clone());
                        }
                        ExecutableBatchItem::Instruction(instruction) => {
                            if let Some(commit) = instruction
                                .as_any()
                                .downcast_ref::<CommitContractDeployment>()
                            {
                                commit_deployment_count += 1;
                                contract_targets.insert(commit.contract_address().clone());
                            } else if let Some(activate) = instruction
                                .as_any()
                                .downcast_ref::<ActivateContractInstance>(
                            ) {
                                activate_seen = true;
                                contract_targets.insert(activate.contract_address().clone());
                            } else if let Some(deactivate) = instruction
                                .as_any()
                                .downcast_ref::<DeactivateContractInstance>(
                            ) {
                                deactivate_seen = true;
                                contract_targets.insert(deactivate.contract_address().clone());
                            } else {
                                let any = instruction.as_any();
                                if (any.is::<RegisterSmartContractCode>() || any.is::<iroha_data_model::ivm_c10::RegisterSmartContractCodeC10V1>())
                                    || any.is::<RegisterSmartContractBytes>()
                                    || any.is::<UploadSmartContractCodeChunk>()
                                    || any.is::<FinalizeSmartContractCodeUpload>()
                                    || any.is::<RemoveSmartContractBytes>()
                                {
                                    register_code_seen = true;
                                }
                            }
                        }
                    }
                }
            }
            Executable::Ivm(_) | Executable::IvmProved(_) => {}
        }
        if commit_deployment_count > 1
            || (commit_deployment_count == 1 && (activate_seen || deactivate_seen))
            || (activate_seen && deactivate_seen)
        {
            return Err(Self::enforcement_error(
                alias,
                "protected contract rotations must use exactly one `CommitContractDeployment` instruction and no legacy activate/deactivate pair",
            ));
        }
        if let Some(contract_address) = metadata_governance_contract_address.clone() {
            contract_targets.insert(contract_address);
        }
        let ivm_with_contract_metadata = matches!(signed.instructions(), Executable::Ivm(_))
            && (metadata_governance_contract_address.is_some()
                || metadata_contract_address_hint.is_some());
        let contract_instr_seen =
            register_code_seen || !contract_targets.is_empty() || ivm_with_contract_metadata;
        let explicit_contract_instruction_seen =
            register_code_seen || commit_deployment_count > 0 || activate_seen || deactivate_seen;
        let has_directly_addressed_call = match signed.instructions() {
            Executable::ContractCall(_) => true,
            Executable::Batch(items) => items
                .iter()
                .any(|item| matches!(item, ExecutableBatchItem::ContractCall(_))),
            Executable::Instructions(_) | Executable::Ivm(_) | Executable::IvmProved(_) => false,
        };
        if !contract_instr_seen {
            return Ok(false);
        }
        if contract_instr_seen
            && metadata_governance_contract_address.is_none()
            && (!has_directly_addressed_call || explicit_contract_instruction_seen)
        {
            return Err(Self::enforcement_error(
                alias,
                "transactions with contract operations must set `gov_contract_address` metadata when lane governance protects namespaces",
            ));
        }
        if let (Some(hint), Some(meta)) = (
            metadata_contract_address_hint.as_ref(),
            metadata_governance_contract_address.as_ref(),
        ) && hint != meta
        {
            return Err(Self::enforcement_error(
                alias,
                "`contract_address` metadata must match `gov_contract_address` for protected operations",
            ));
        }
        if let Some(meta_contract_address) = metadata_governance_contract_address.as_ref()
            && !contract_targets.is_empty()
            && contract_targets
                .iter()
                .any(|contract_address| contract_address != meta_contract_address)
        {
            return Err(Self::enforcement_error(
                alias,
                "`gov_contract_address` metadata does not match contract addresses referenced by contract instructions",
            ));
        }
        Ok(true)
    }
    fn enforce_runtime_upgrade_hook(
        alias: &str,
        rules: &GovernanceRules,
        tx: &CheckedTransaction<'_>,
    ) -> Result<bool, Error> {
        if !Self::tx_contains_runtime_upgrade_instruction(tx) {
            return Ok(false);
        }
        let Some(hook) = rules.hooks.runtime_upgrade.as_ref() else {
            return Ok(false);
        };
        if !hook.allow {
            return Err(Self::enforcement_error(
                alias,
                "runtime upgrade hook prohibits runtime upgrade instructions".to_string(),
            ));
        }
        if hook.require_metadata || hook.allowed_ids.is_some() {
            let Some(key) = hook.metadata_key.as_ref() else {
                return Err(Self::enforcement_error(
                    alias,
                    "runtime upgrade hook missing metadata_key despite requiring metadata"
                        .to_string(),
                ));
            };
            let metadata = tx.as_accepted().metadata();
            let Some(raw_value) = metadata.and_then(|metadata| metadata.get(key)) else {
                return Err(Self::enforcement_error(
                    alias,
                    format!("runtime upgrade hook requires metadata `{}`", key.as_ref()),
                ));
            };
            let value = Self::governance_field::<String>(raw_value, |_| {
                Self::enforcement_error(
                    alias,
                    format!(
                        "runtime upgrade metadata `{}` must be a string",
                        key.as_ref()
                    ),
                )
            })?;
            let trimmed = value.trim();
            if trimmed.is_empty() {
                return Err(Self::enforcement_error(
                    alias,
                    format!(
                        "runtime upgrade metadata `{}` must not be blank",
                        key.as_ref()
                    ),
                ));
            }
            if let Some(ids) = hook.allowed_ids.as_ref()
                && !ids.contains(trimmed)
            {
                return Err(Self::enforcement_error(
                    alias,
                    format!(
                        "runtime upgrade metadata `{}` value `{trimmed}` not permitted by lane manifest",
                        key.as_ref()
                    ),
                ));
            }
        }
        Ok(true)
    }
    /// Makes queue from configuration
    pub fn from_config(config: Config, events_sender: EventsSender) -> Self {
        let lane_catalog = Arc::new(LaneCatalog::default());
        let dataspace_catalog = Arc::new(DataSpaceCatalog::default());
        let router: Arc<dyn LaneRouter> = Arc::new(ConfigLaneRouter::new(
            LaneRoutingPolicy::default(),
            dataspace_catalog.as_ref().clone(),
            lane_catalog.as_ref().clone(),
        ));
        Self::from_config_with_router_limits_and_catalogs(
            config,
            events_sender,
            router,
            QueueLimits::default(),
            &lane_catalog,
            &dataspace_catalog,
            None,
        )
    }
    /// Build the queue using the provided router implementation.
    pub fn from_config_with_router(
        Config {
            capacity,
            capacity_per_user,
            max_retained_bytes,
            transaction_time_to_live,
            expired_cull_interval,
            expired_cull_batch,
            anonymous_ballots,
            sccp_proofs,
        }: Config,
        events_sender: EventsSender,
        router: Arc<dyn LaneRouter>,
    ) -> Self {
        let lane_catalog = Arc::new(LaneCatalog::default());
        let dataspace_catalog = Arc::new(DataSpaceCatalog::default());
        Self::from_config_with_router_limits_and_catalogs(
            Config {
                capacity,
                capacity_per_user,
                max_retained_bytes,
                transaction_time_to_live,
                expired_cull_interval,
                expired_cull_batch,
                anonymous_ballots,
                sccp_proofs,
            },
            events_sender,
            router,
            QueueLimits::default(),
            &lane_catalog,
            &dataspace_catalog,
            None,
        )
    }
    /// Build the queue using the provided router and explicit Nexus-derived limits.
    pub fn from_config_with_router_and_limits(
        Config {
            capacity,
            capacity_per_user,
            max_retained_bytes,
            transaction_time_to_live,
            expired_cull_interval,
            expired_cull_batch,
            anonymous_ballots,
            sccp_proofs,
        }: Config,
        events_sender: EventsSender,
        router: Arc<dyn LaneRouter>,
        limits: QueueLimits,
        lane_compliance: Option<Arc<LaneComplianceEngine>>,
    ) -> Self {
        let lane_catalog = Arc::new(LaneCatalog::default());
        let dataspace_catalog = Arc::new(DataSpaceCatalog::default());
        Self::from_config_with_router_limits_and_catalogs(
            Config {
                capacity,
                capacity_per_user,
                max_retained_bytes,
                transaction_time_to_live,
                expired_cull_interval,
                expired_cull_batch,
                anonymous_ballots,
                sccp_proofs,
            },
            events_sender,
            router,
            limits,
            &lane_catalog,
            &dataspace_catalog,
            lane_compliance,
        )
    }
    /// Build the queue using the provided router, limits, and Nexus catalogs.
    pub fn from_config_with_router_limits_and_catalogs(
        Config {
            capacity,
            capacity_per_user,
            max_retained_bytes,
            transaction_time_to_live,
            expired_cull_interval,
            expired_cull_batch,
            anonymous_ballots,
            sccp_proofs,
        }: Config,
        events_sender: EventsSender,
        router: Arc<dyn LaneRouter>,
        limits: QueueLimits,
        lane_catalog: &Arc<LaneCatalog>,
        dataspace_catalog: &Arc<DataSpaceCatalog>,
        lane_compliance: Option<Arc<LaneComplianceEngine>>,
    ) -> Self {
        let (backpressure_tx, _) = watch::channel(BackpressureState::Healthy {
            queued: 0,
            capacity,
        });
        let lane_manifests = Arc::new(
            LaneManifestRegistry::empty()
                .rebind(lane_catalog.as_ref(), &GovernanceCatalog::default()),
        );
        let lane_privacy_registry = LanePrivacyRegistry::empty();
        let queue = {
            let queue = Self {
                events_sender,
                router: RwLock::new(router),
                lane_compliance: RwLock::new(lane_compliance),
                lane_catalog: RwLock::new(Arc::clone(lane_catalog)),
                dataspace_catalog: RwLock::new(Arc::clone(dataspace_catalog)),
                routing_policy: RwLock::new(LaneRoutingPolicy::default()),
                pending_order: parking_lot::Mutex::new(PendingOrderIndex::default()),
                txs: DashMap::new(),
                pending_sccp_exempt: parking_lot::Mutex::new(SccpPendingIndexV1::default()),
                pending_ballots: parking_lot::Mutex::new(
                    anonymous_ballots::PendingBallotIndexV1::default(),
                ),
                ballot_verifiers: anonymous_ballots::BallotVerifiers::default(),
                ballot_bounds: anonymous_ballots,
                forgery_ingress: parking_lot::Mutex::new(None),
                sccp_proof_ingress: parking_lot::Mutex::default(),
                sccp_proof_bounds: sccp_proofs,
                light_client_ingress: parking_lot::Mutex::default(),
                txs_per_user: DashMap::new(),
                routing_plans: DashMap::new(),
                tx_encoded_len: DashMap::new(),
                tx_gas_cost: DashMap::new(),
                tx_enqueued_at_ms: DashMap::new(),
                fee_admission_reservations: parking_lot::Mutex::new(
                    FeeAdmissionReservationStore::default(),
                ),
                accepted_work_validation_fault: AtomicBool::new(false),
                emergency_fast_startup: AtomicBool::new(false),
                push_remove_lock: PublicationMutex::default(),
                pending_ownership_generation: AtomicU64::new(0),
                nexus_revalidation_lock: parking_lot::Mutex::new(()),
                #[cfg(test)]
                pending_hash_state_view_handoff: parking_lot::Mutex::new(None),
                #[cfg(test)]
                selection_fence_handoff: parking_lot::Mutex::new(None),
                capacity,
                capacity_per_user,
                max_retained_bytes,
                resident_accounting: OnceLock::new(),
                #[cfg(test)]
                retained_bytes_before_admission: AtomicU64::new(0),
                time_source: TimeSource::new_system(),
                tx_time_to_live: transaction_time_to_live,
                expired_cull_interval,
                expired_cull_batch,
                last_expired_cull_ms: AtomicU64::new(0),
                backpressure_tx,
                pressure_age_budget_ms: AtomicU64::new(Self::default_pressure_age_budget_ms()),
                sumeragi_wake: parking_lot::Mutex::new(None),
                fresh_gossip_wake: Arc::new(Notify::new()),
                sumeragi_start_ticket: AtomicU64::new(0),
                #[cfg(test)]
                empty_native_payloads: AtomicUsize::new(0),
                #[cfg(test)]
                empty_lane_payloads: AtomicUsize::new(0),
                nexus_limits: RwLock::new(limits),
                #[cfg(feature = "telemetry")]
                tx_teu: DashMap::new(),
                #[cfg(feature = "telemetry")]
                lane_teu_pending: DashMap::new(),
                #[cfg(feature = "telemetry")]
                dataspace_teu_pending: DashMap::new(),
                lane_manifests: parking_lot::RwLock::new(lane_manifests),
                lane_privacy_registry: parking_lot::RwLock::new(lane_privacy_registry),
                admission_privacy_registry: parking_lot::Mutex::new(None),
                #[cfg(test)]
                vacant_entry_warnings: AtomicUsize::new(0),
            };
            #[cfg(feature = "telemetry")]
            {
                for lane in lane_catalog.lanes() {
                    queue.lane_teu_pending.entry(lane.id).or_default();
                    for dataspace in dataspace_catalog.entries() {
                        queue
                            .dataspace_teu_pending
                            .entry((lane.id, dataspace.id))
                            .or_default();
                    }
                }
            }
            queue
        };
        #[cfg(not(feature = "telemetry"))]
        let _ = limits;
        #[cfg(not(feature = "telemetry"))]
        {
            let _ = lane_catalog;
            let _ = dataspace_catalog;
        }
        queue.publish_backpressure_state(None);
        queue
    }
    /// Reserve one native startup before any executor attachment or driver launch.
    /// A Queue has one successful native owner for its lifetime; ordinary restart uses a
    /// fresh Queue and the existing authenticated State/journal recovery. Retiring wake
    /// delivery never releases that exclusion while physical workers may still be joining.
    pub(crate) fn reserve_sumeragi_start(
        self: &Arc<Self>,
        budget: &iroha_allocation::AllocationBudget,
    ) -> Result<SumeragiQueueReservation, &'static str> {
        let (ticket, retired) = self.with_resident_refunds(
            || {
                // One critical section excludes every earlier native reservation/owner,
                // including terminal retirement, before touching another startup owner.
                let mut binding = self.sumeragi_wake.lock();
                #[cfg(not(all(test, sumeragi_core_mutation = "HC191")))]
                if binding.is_some() {
                    return Err("transaction queue already has an original native owner; restart with a fresh Queue");
                }
                #[cfg(not(all(test, sumeragi_core_mutation = "HC193")))]
                if self.resident_accounting.get().is_some_and(|ledger| !ledger.belongs_to(budget)) {
                    return Err("transaction queue resident custody belongs to a different original State pool");
                }
                let ticket = self.sumeragi_start_ticket
                    .try_update(Ordering::AcqRel, Ordering::Acquire, |previous| previous.checked_add(1))
                    .map_err(|_| "transaction queue startup identity is exhausted")?;
                Ok((ticket, binding.replace(SumeragiQueueWake::Reserved { ticket, budget: budget.clone() })))
            },
            |completed| completed,
        )?;
        // Only the deliberate HC191 mutant can replace an earlier owner. Even there,
        // original charged wake/input references retire after both guards have released.
        drop(retired);
        Ok(SumeragiQueueReservation {
            queue: Arc::downgrade(self),
            ticket,
        })
    }

    #[cfg(test)]
    pub(crate) fn set_sumeragi_wake(&self, wake: mpsc::SyncSender<()>) {
        let retired = self
            .sumeragi_wake
            .lock()
            .replace(SumeragiQueueWake::Probe(wake));
        drop(retired);
    }

    /// Check the original startup/active pool without retaining its driver or lane owners.
    pub(crate) fn belongs_to_sumeragi_pool(
        &self,
        original: &iroha_allocation::AllocationBudget,
    ) -> bool {
        let binding = self.sumeragi_wake.lock();
        match binding.as_ref() {
            Some(
                SumeragiQueueWake::Reserved { budget, .. } | SumeragiQueueWake::Node { budget, .. },
            ) => budget.same_pool(original),
            Some(SumeragiQueueWake::Retired { .. }) | None => false,
            #[cfg(test)]
            Some(SumeragiQueueWake::Probe(_)) => true,
        }
    }

    /// A durable certified lane frame makes new merge work available only to the root.
    /// Preserve Queue retirement and drop the original charged notification owner outside
    /// the binding lock. No lane-map walk or lane-build feedback is needed for this edge.
    pub(crate) fn wake_sumeragi_root(&self, original: &iroha_allocation::AllocationBudget) {
        let root = {
            let binding = self.sumeragi_wake.lock();
            match binding.as_ref() {
                Some(SumeragiQueueWake::Node { budget, root, .. })
                    if budget.same_pool(original) =>
                {
                    Some(root.clone())
                }
                #[cfg(test)]
                Some(SumeragiQueueWake::Probe(sender)) => {
                    let _ = sender.try_send(());
                    None
                }
                _ => None,
            }
        };
        if let Some(root) = root {
            root.notify();
        }
    }

    pub(crate) fn wake_sumeragi(&self) {
        // No queue lock survives a driver notification or a last charged-reference drop.
        let wake = self.sumeragi_wake.lock().clone();
        if let Some(wake) = wake {
            wake.notify();
        }
    }

    #[cfg(test)]
    pub(crate) fn record_empty_native_payload(&self) {
        self.empty_native_payloads.fetch_add(1, Ordering::Release);
    }

    #[cfg(test)]
    pub(crate) fn record_empty_lane_payload(&self) {
        self.empty_lane_payloads.fetch_add(1, Ordering::Release);
    }

    #[cfg(test)]
    pub(crate) fn empty_payload_answers_for_test(&self) -> (usize, usize) {
        (
            self.empty_native_payloads.load(Ordering::Acquire),
            self.empty_lane_payloads.load(Ordering::Acquire),
        )
    }
    /// Checks if the transaction is expired at a specific time.
    fn is_expired_at(&self, tx: &AcceptedTransaction<'static>, now: Duration) -> bool {
        let enqueue_timestamp_ms = if matches!(
            tx.entrypoint(),
            TransactionEntrypoint::SealedCommitment(_) | TransactionEntrypoint::AnonymousBallot(_)
        ) {
            self.tx_enqueued_at_ms
                .get(&tx.hash_as_entrypoint())
                .map(|entry| *entry.value())
        } else {
            None
        };
        self.is_expired_at_with_enqueue_timestamp(tx, now, enqueue_timestamp_ms)
    }
    /// Check expiry against an explicitly bound queue-admission timestamp.
    ///
    /// Queue-plan replay uses the authenticated journal timestamp because a sealed commitment's
    /// in-memory timestamp is deliberately not published until the complete replay applies.
    fn is_expired_at_with_enqueue_timestamp(
        &self,
        tx: &AcceptedTransaction<'_>,
        now: Duration,
        enqueue_timestamp_ms: Option<u64>,
    ) -> bool {
        self.expiry_deadline_with_enqueue_timestamp(tx, enqueue_timestamp_ms)
            .is_some_and(|deadline| now >= deadline)
    }
    /// First instant at which `tx` is expired, or `None` when it never expires by TTL.
    ///
    /// Signed inputs expire once their age since signed creation exceeds the effective TTL.
    /// Sealed commitments have no signed wall-clock creation timestamp: their local queue
    /// residence expires once the integer millisecond age since the bound admission timestamp
    /// exceeds the queue TTL. Reveal-height validation remains the consensus rule after
    /// inclusion, but cannot reclaim a commitment that never reaches a block; a commitment
    /// checked before admission has no residence yet. A signerless ballot carries no creation
    /// time or TTL either and resides by the same rule; its casting window, not this
    /// deadline, decides it. The expiry index, payload leases and [`Self::is_expired_at`] all
    /// use this one deadline.
    fn expiry_deadline_with_enqueue_timestamp(
        &self,
        tx: &AcceptedTransaction<'_>,
        enqueue_timestamp_ms: Option<u64>,
    ) -> Option<Duration> {
        if matches!(
            tx.entrypoint(),
            TransactionEntrypoint::SealedCommitment(_) | TransactionEntrypoint::AnonymousBallot(_)
        ) {
            return enqueue_timestamp_ms?
                .checked_add(Self::duration_to_millis(self.tx_time_to_live))?
                .checked_add(1)
                .map(Duration::from_millis);
        }
        tx.external()?
            .creation_time()
            .checked_add(self.effective_tx_time_to_live(tx))?
            .checked_add(Duration::from_nanos(1))
    }
    fn effective_tx_time_to_live(&self, tx: &AcceptedTransaction<'_>) -> Duration {
        tx.time_to_live().map_or_else(
            || self.tx_time_to_live,
            |tx_time_to_live| core::cmp::min(self.tx_time_to_live, tx_time_to_live),
        )
    }
    fn nexus_fee_admission_observation_time_ms(&self, tx: &AcceptedTransaction<'_>) -> u64 {
        let deadline = tx
            .creation_time()
            .saturating_add(self.effective_tx_time_to_live(tx));
        Self::duration_to_millis(deadline)
    }
    fn map_nexus_fee_admission_error(
        err: crate::execution_attempt::ExecutionAttemptError<NexusFeeAdmissionError>,
    ) -> Error {
        let err = match err {
            crate::execution_attempt::ExecutionAttemptError::Deferred(reason) => {
                return Error::Deferred(reason);
            }
            crate::execution_attempt::ExecutionAttemptError::Rejected(err) => err,
        };
        match err {
            NexusFeeAdmissionError::Rejected { code, reason } => {
                Error::NexusFeeAdmissionRejected { code, reason }
            }
            NexusFeeAdmissionError::ConfigInvalid(reason) => {
                Error::NexusFeeAdmissionConfigInvalid {
                    code: FeeRejectionCode::InvalidProgramConfiguration,
                    reason,
                }
            }
        }
    }
    #[allow(clippy::too_many_arguments)] // Original SCCP time is distinct from the fee horizon.
    fn recheck_external_nexus_fee_admission(
        &self,
        tx: &AcceptedTransaction<'static>,
        world: &impl WorldReadOnly,
        nexus: &Nexus,
        pipeline: &Pipeline,
        zk_gas: &ConfidentialGas,
        next_block_height: u64,
        route_dataspace_id: Option<DataSpaceId>,
        sccp_committed_time_ms: Option<u64>,
        fee_reads: Option<&mut IngressFeeReads>,
    ) -> Result<Option<FeeAdmissionReservation>, Error> {
        let Some(transaction) = tx.external() else {
            return Ok(None);
        };
        let observation_time_ms = self.nexus_fee_admission_observation_time_ms(tx);
        // Every policy step of one quote reads the same immutable root metadata of `world`.
        let mut single_read = IngressFeeReads::default();
        let quote = fee_reads
            .unwrap_or(&mut single_read)
            .quote(|| {
                quote_external_nexus_fee_admission(
                    world,
                    nexus,
                    pipeline,
                    zk_gas,
                    transaction,
                    observation_time_ms,
                    sccp_committed_time_ms,
                    next_block_height,
                    route_dataspace_id,
                )
            })
            .map_err(|attempt| {
                let error = Self::map_nexus_fee_admission_error(attempt);
                if matches!(
                    &error,
                    Error::NexusFeeAdmissionRejected {
                        code: FeeRejectionCode::VaultInsufficient
                            | FeeRejectionCode::ProgramTransactionLimitExceeded
                            | FeeRejectionCode::ProgramBlockBudgetExhausted
                            | FeeRejectionCode::ProgramEpochBudgetExhausted
                            | FeeRejectionCode::BeneficiaryEpochBudgetExhausted,
                        ..
                    }
                ) && crate::executor::private_sponsorship_enabled(world)
                {
                    return private_sponsor_capacity_refusal();
                }
                error
            })?;
        quote
            .map(|quote| {
                Self::fee_admission_reservation_from_quote(world, transaction.authority(), quote)
            })
            .transpose()
    }
    fn fee_admission_reservation_from_quote(
        world: &impl WorldReadOnly,
        beneficiary: &AccountId,
        quote: FeeAdmissionQuote,
    ) -> Result<FeeAdmissionReservation, Error> {
        let FeeAdmissionQuote {
            charges,
            debit_source,
            program_revision,
            relay_leases,
            capacities,
            authority_balances,
            authority_charge_assets,
            swap_input,
        } = quote;
        if let FeeDebitSource::Account(account) = &debit_source {
            if account != beneficiary {
                return Err(Error::NexusFeeAdmissionConfigInvalid {
                    code: FeeRejectionCode::InvalidProgramConfiguration,
                    reason: format!(
                        "authority fee quote selected `{account}` for beneficiary `{beneficiary}`"
                    ),
                });
            }
            if let Some(input) = swap_input {
                // There is no XOR to reserve yet. Hold the input once across both
                // charges, using the same scoped key as any other authority hold.
                if input.asset.account() != beneficiary || input.amount.is_zero() {
                    return Err(Error::NexusFeeAdmissionConfigInvalid {
                        code: FeeRejectionCode::InvalidFeeIntent,
                        reason: "invalid authority swap input reservation".to_owned(),
                    });
                }
                let source = FeeReservationAssetSource::Authority(input.asset);
                let pending = FeeReservationAssetSource::SwapOutput(beneficiary.clone());
                return Ok(FeeAdmissionReservation {
                    program_revision: None,
                    beneficiary: beneficiary.clone(),
                    asset_charges: BTreeMap::from([
                        (source.clone(), input.amount),
                        (pending.clone(), Quantity::one()),
                    ]),
                    asset_remaining: BTreeMap::from([
                        (source, input.available),
                        (pending, Quantity::one()),
                    ]),
                    window_charges: BTreeMap::new(),
                    window_remaining: BTreeMap::new(),
                    relay_lease_charges: BTreeMap::new(),
                    relay_lease_remaining: BTreeMap::new(),
                });
            }
            let mut asset_charges = BTreeMap::new();
            let mut asset_remaining = BTreeMap::new();
            for charge in charges {
                let asset_id = authority_charge_assets.get(&charge.kind).ok_or_else(|| {
                    Error::NexusFeeAdmissionConfigInvalid {
                        code: FeeRejectionCode::InvalidProgramConfiguration,
                        reason: format!(
                            "authority fee quote omitted the exact {:?} balance bucket",
                            charge.kind
                        ),
                    }
                })?;
                let source = FeeReservationAssetSource::Authority(asset_id.clone());
                let current = asset_charges
                    .get(&source)
                    .cloned()
                    .unwrap_or_else(Quantity::zero);
                asset_charges.insert(
                    source.clone(),
                    FeeAdmissionReservationStore::checked_add(
                        &current,
                        &charge.max_bound,
                        "per-authority-asset charge",
                    )?,
                );
                let available = authority_balances.get(asset_id).cloned().ok_or_else(|| {
                    Error::NexusFeeAdmissionConfigInvalid {
                        code: FeeRejectionCode::InvalidProgramConfiguration,
                        reason: format!(
                            "authority fee quote omitted observed balance for `{asset_id}`"
                        ),
                    }
                })?;
                asset_remaining.insert(source, available);
            }
            return Ok(FeeAdmissionReservation {
                program_revision: None,
                beneficiary: beneficiary.clone(),
                asset_charges,
                window_charges: BTreeMap::new(),
                relay_lease_charges: BTreeMap::new(),
                asset_remaining,
                window_remaining: BTreeMap::new(),
                relay_lease_remaining: BTreeMap::new(),
            });
        }
        let FeeDebitSource::SponsorProgram(program_id) = &debit_source else {
            unreachable!("fee debit source has only account and sponsor-program variants")
        };
        let program_revision =
            program_revision.ok_or_else(|| Error::NexusFeeAdmissionConfigInvalid {
                code: FeeRejectionCode::InvalidProgramConfiguration,
                reason: format!(
                    "sponsor program `{program_id}` quote omitted its immutable revision"
                ),
            })?;
        let sponsor_charges = sponsored_charge_totals(&charges)?;
        let scope = if crate::executor::private_sponsorship_enabled(world) {
            let Some(iroha_data_model::block::consensus::SumeragiRootScope::Dataspace {
                dataspace_id,
                ..
            }) = crate::sumeragi::lanes::routing::read_routing_root_scope(world)
                .map_err(Error::Deferred)?
            else {
                return Err(Error::NexusFeeAdmissionConfigInvalid {
                    code: FeeRejectionCode::InvalidProgramConfiguration,
                    reason: "private sponsor reservation requires a signed child root".into(),
                });
            };
            if !relay_leases.is_empty()
                || charges.len() != 1
                || charges[0].kind != iroha_data_model::transaction::FeeChargeKind::Nexus
                || !world
                    .parameters()
                    .root_fees()
                    .is_some_and(|policy| policy.fee_asset_id == charges[0].asset_definition_id)
            {
                return Err(Error::NexusFeeAdmissionConfigInvalid {
                    code: FeeRejectionCode::InvalidProgramConfiguration,
                    reason: "private sponsor reservation requires one local burn without a lease"
                        .into(),
                });
            }
            iroha_data_model::asset::AssetBalanceScope::Dataspace(dataspace_id)
        } else {
            iroha_data_model::asset::AssetBalanceScope::Global
        };
        let mut asset_charges = BTreeMap::new();
        let mut asset_remaining = BTreeMap::new();
        let mut window_charges = BTreeMap::new();
        let mut window_remaining = BTreeMap::new();
        for (asset_definition_id, amount) in &sponsor_charges {
            let capacity = capacities.get(asset_definition_id).ok_or_else(|| {
                Error::NexusFeeAdmissionConfigInvalid {
                    code: FeeRejectionCode::InvalidProgramConfiguration,
                    reason: format!(
                        "sponsor program `{program_id}` quote omitted capacity for `{asset_definition_id}`"
                    ),
                }
            })?;
            let available_vault = capacity
                .vault_balance
                .checked_sub(&capacity.reserve_floor)
                .unwrap_or_else(|_| Quantity::zero());
            let source = FeeReservationAssetSource::SponsorProgram {
                program_id: program_id.clone(),
                asset_definition_id: asset_definition_id.clone(),
                scope,
            };
            asset_charges.insert(source.clone(), amount.clone());
            asset_remaining.insert(source, available_vault);
            // A payment settles in whichever block includes it. Hold it against the next
            // window of each kind, whose number is left at zero: a hold filed under the
            // quoted height or epoch would lapse while its payment still waits.
            let windows = [
                (
                    FeeSponsorBudgetWindow::Block(FeeSponsorBlockBudgetWindow { height: 0 }),
                    capacity.block_remaining.clone(),
                ),
                (
                    FeeSponsorBudgetWindow::ProgramEpoch(FeeSponsorProgramEpochBudgetWindow {
                        epoch: 0,
                    }),
                    capacity.program_epoch_remaining.clone(),
                ),
                (
                    FeeSponsorBudgetWindow::BeneficiaryEpoch(
                        FeeSponsorBeneficiaryEpochBudgetWindow {
                            epoch: 0,
                            beneficiary: beneficiary.clone(),
                        },
                    ),
                    capacity.beneficiary_epoch_remaining.clone(),
                ),
            ];
            for (window, remaining) in windows {
                let key = FeeSponsorBudgetCounterKey {
                    program_id: program_id.clone(),
                    asset_definition_id: asset_definition_id.clone(),
                    window,
                };
                window_charges.insert(key.clone(), amount.clone());
                window_remaining.insert(key, remaining);
            }
        }
        let (relay_lease_charges, relay_lease_remaining) =
            relay_lease_reservation_maps(program_id, &sponsor_charges, relay_leases)?;
        Ok(FeeAdmissionReservation {
            program_revision: Some(program_revision),
            beneficiary: beneficiary.clone(),
            asset_charges,
            window_charges,
            relay_lease_charges,
            asset_remaining,
            window_remaining,
            relay_lease_remaining,
        })
    }
    /// Resident inputs still pending at `state_view`, as shared queue handles.
    ///
    /// Every `DashMap` shard guard is released before consulting the durability-transition
    /// index. A terminal transition keeps its per-hash marker live while removing the
    /// transaction; taking the locks in the opposite order here could otherwise make
    /// enumeration wait on that marker while the remover waits for a shard read guard.
    fn pending_handles(
        &self,
        state_view: &StateView<'_>,
        authority: Option<&AccountId>,
    ) -> Vec<QueuedTransaction> {
        // Only inspect immutable identity under a shard guard. Neither State
        // lookups nor a caller's predicate can run until the snapshot is owned.
        let mut tracked = self
            .txs
            .iter()
            .filter(|entry| {
                authority.is_none_or(|id| entry.value().as_accepted().authority_opt() == Some(id))
            })
            .map(|entry| entry.value().clone())
            .collect::<Vec<_>>();
        tracked.retain(|tx| self.pending_status(tx.as_ref(), state_view));
        tracked
    }
    /// Returns copies of all pending transactions.
    pub fn all_transactions<'state>(
        &'state self,
        state_view: &'state StateView,
    ) -> impl Iterator<Item = AcceptedTransaction<'static>> + 'state {
        self.pending_handles(state_view, None)
            .iter()
            .map(|tx| tx.as_accepted().clone())
            .collect::<Vec<_>>()
            .into_iter()
    }
    /// Count pending transactions accepted by `predicate` without copying any of them.
    pub fn count_pending_transactions(
        &self,
        state_view: &StateView<'_>,
        mut predicate: impl FnMut(&AcceptedTransaction<'static>) -> bool,
    ) -> usize {
        self.pending_handles(state_view, None)
            .iter()
            .filter(|tx| predicate(tx.as_accepted()))
            .count()
    }
    /// Count pending inputs of one authority without retaining other users'
    /// handles or consulting State for them. Signerless inputs never match.
    /// The predicate runs outside the queue's shard locks.
    pub fn count_pending_transactions_for_authority(
        &self,
        state_view: &StateView<'_>,
        authority: &AccountId,
        mut predicate: impl FnMut(&AcceptedTransaction<'static>) -> bool,
    ) -> usize {
        self.pending_handles(state_view, Some(authority))
            .iter()
            .filter(|tx| predicate(tx.as_accepted()))
            .count()
    }
    /// Share a finite FIFO window of resident inputs without transferring or reserving queue
    /// ownership. Lane commits leave these signed inputs resident until G applies them.
    ///
    /// The handles are the queue's own accepted shells: builders copy only the inputs they
    /// actually include. Successive calls advance an advisory, node-local cursor through the
    /// admission FIFO; any removal restarts it at the front. It is never proposal validity.
    #[cfg(any(test, feature = "iroha-core-tests"))]
    pub(crate) fn bounded_pending_inputs(
        self: &Arc<Self>,
        state_view: &StateView<'_>,
        max_scan: NonZeroUsize,
    ) -> Option<Vec<QueuedTransaction>> {
        self.pending_input_window(state_view, max_scan, 0)
            .map(|window| window.ready.into())
    }

    /// A continuation may outlive the build request that observed a new admission.
    /// Recheck its frozen bound only after completing the pass. A removal can also
    /// advance this counter and conservatively request one more pass.
    pub(crate) fn lane_scan_changed(&self, cursor: PendingLaneCursor) -> bool {
        cursor.through.is_some_and(|through| {
            through != self.pending_ownership_generation.load(Ordering::Acquire)
        })
    }

    /// A lane exhausts its own bounded page, without advancing the global cursor
    /// or waking unrelated lanes to service its continuation.
    pub(crate) fn bounded_lane_inputs(
        &self,
        state_view: &StateView<'_>,
        max_scan: NonZeroUsize,
        cursor: PendingLaneCursor,
    ) -> Option<(Vec<QueuedTransaction>, Option<PendingLaneCursor>)> {
        let queue_guard = self.begin_selection()?;
        let through = cursor
            .through
            .unwrap_or_else(|| self.pending_ownership_generation.load(Ordering::Acquire));
        let (window, next, _) = self
            .pending_order
            .lock()
            .window_from(cursor.from..=through, max_scan.get());
        let continuation = next.map(|from| PendingLaneCursor {
            from,
            through: Some(through),
        });
        let count = window.len();
        let pending = self.prepare_pending_inputs(queue_guard, state_view, window, count)?;
        Some((pending.ready.into(), continuation))
    }

    /// Capture the complete bounded global FIFO window and advance its retry cursor once.
    /// A short suffix still wraps in admission order. When a transfer-only window
    /// has unused lookahead, initially resolve just one identity per usable slot.
    /// Skips can still require all of the original remaining candidates.
    pub(crate) fn pending_input_window<'q, 'state>(
        &'q self,
        state_view: &'q StateView<'state>,
        max_scan: NonZeroUsize,
        fill_slots: usize,
    ) -> Option<PendingInputWindow<'q, 'state>> {
        let queue_guard = self.begin_selection()?;
        // A suffix long enough to fill the remaining slots can consist entirely
        // of lane work. Include the older prefix within the same bounded scan
        // so a prior offer cannot hide ready direct inputs behind that suffix.
        let wrap_to = if fill_slots != 0 && !state_view.world().sumeragi_lanes().lanes.is_empty() {
            max_scan.get()
        } else {
            fill_slots
        };
        let (window, more, transfers_only) = self
            .pending_order
            .lock()
            .next_window(max_scan.get(), wrap_to);
        let initial = if transfers_only
            && fill_slots != 0
            && fill_slots < window.len()
            && norito::core::unmetered_encode_root()
            && !cfg!(all(test, sumeragi_core_mutation = "HC346"))
        {
            fill_slots
        } else {
            window.len()
        };
        let pending = self.prepare_pending_inputs(queue_guard, state_view, window, initial)?;
        if more {
            self.wake_sumeragi();
        }
        Some(pending)
    }

    fn begin_selection(&self) -> Option<crate::publication_lock::PublicationGuard<'_>> {
        let _ = self.cull_expired_entries_if_due();
        if self.admission_faulted() {
            return None;
        }
        let guard = self.push_remove_lock.lock();
        (!self.admission_faulted()).then_some(guard)
    }

    fn prepare_pending_inputs<'q, 'state>(
        &'q self,
        queue_guard: crate::publication_lock::PublicationGuard<'q>,
        state_view: &'q StateView<'state>,
        window: Vec<(u64, EntrypointHash)>,
        initial: usize,
    ) -> Option<PendingInputWindow<'q, 'state>> {
        // Keep the original rounded reservation before the first eligibility
        // check. A refill starts with an empty deque and fits even when the
        // initial request was smaller than one fence chunk.
        let capacity = initial
            .div_ceil(SELECTION_FENCE_CHUNK)
            .saturating_mul(SELECTION_FENCE_CHUNK)
            .min(window.len());
        let mut pending = PendingInputWindow {
            queue: self,
            view: state_view,
            ready: VecDeque::with_capacity(capacity),
            remaining: window.into_iter(),
            committed: Default::default(),
            sccp_budget: SccpExemptBlockBudgetV1::new(state_view.world()),
            ballots: anonymous_ballots::BallotOfferV1::at(Self::duration_to_millis(
                self.time_source.get_unix_time(),
            )),
            candidates: 0,
        };
        self.collect_pending_inputs(queue_guard, &mut pending, initial)?;
        Some(pending)
    }

    fn resume_selection(&self) -> Option<crate::publication_lock::PublicationGuard<'_>> {
        #[cfg(test)]
        if let Some((released, resume)) = self.selection_fence_handoff.lock().take() {
            let _ = released.send(());
            let _ = resume.recv();
        }
        let guard = self.push_remove_lock.lock();
        (!self.admission_faulted()).then_some(guard)
    }

    /// All visits use the original State view, ballot offer and exemption budget.
    /// A mixed window is exhausted here, including any SCCP committed-time read.
    fn collect_pending_inputs<'q>(
        &'q self,
        mut queue_guard: crate::publication_lock::PublicationGuard<'q>,
        pending: &mut PendingInputWindow<'_, '_>,
        count: usize,
    ) -> Option<()> {
        let state_view = pending.view;
        let mut sccp_committed_time_ms = None;
        let count = count.min(pending.remaining.len());
        // Only the first chunk of a new window is looked up under the fence: its
        // identities are not known before.
        pending.read_ahead(count);
        for index in 0..count {
            if index != 0 && index % SELECTION_FENCE_CHUNK == 0 {
                // Removals and readmissions fail the original incarnation check.
                // Later admissions are outside the captured window.
                drop(queue_guard);
                pending.read_ahead(count - index);
                queue_guard = self.resume_selection()?;
            }
            let ((incarnation, hash), committed) = pending
                .remaining
                .next()
                .zip(pending.committed.next())
                .expect("each identity of the chunk has its answer");
            let Some(tx) = self.txs.get(&hash) else {
                continue;
            };
            if tx.incarnation() != incarnation
                || committed
                || tx.has_committed_replay_alias(state_view)
                || self.is_expired(tx.as_accepted())
            {
                continue;
            }
            // A signerless ballot is offered only while committed State keeps its casting
            // window open and the block's ballot budget has room; any other stays resident.
            if let TransactionEntrypoint::AnonymousBallot(envelope) = tx.as_accepted().entrypoint()
            {
                if self.offer_anonymous_ballot(&hash, envelope, state_view, &mut pending.ballots) {
                    pending.ready.push_back(tx.value().clone());
                }
                continue;
            }
            // Ordinary work and sealed commitments cannot claim this exemption.
            // Acquire its exact original time only when a live candidate can;
            // failure retains the whole original window for the same-source retry.
            let needs_sccp_time = Self::sccp_signed_transaction(tx.as_accepted().entrypoint())
                .is_some_and(|signed| {
                    exemption_needs_committed_time(state_view.world(), signed.payload())
                });
            let class = if cfg!(all(test, sumeragi_core_mutation = "HC346")) || needs_sccp_time {
                let committed_time_ms = if let Some(original) = sccp_committed_time_ms {
                    original
                } else {
                    let original =
                        crate::smartcontracts::isi::sccp::hold::committed_time_ms(state_view)
                            .ok()?;
                    sccp_committed_time_ms = Some(original);
                    original
                };
                crate::smartcontracts::isi::sccp::admission::exempt_class_of_entrypoint(
                    state_view.world(),
                    tx.as_accepted().entrypoint(),
                    committed_time_ms,
                    state_view_height_for_routing(state_view).saturating_add(1),
                )
            } else {
                None
            };
            // A forgery claim can become genuine/duplicate while remaining in Queue.
            // Preserve all such candidates in this bounded window: only the global
            // selector, after original-parent verification, may spend its quota.
            // They are universal/global inputs, never native-lane work.
            if matches!(
                class,
                Some(SccpExemptClassV1::ForgeryEvidence | SccpExemptClassV1::Keepalive)
            ) || pending.sccp_budget.admit(class)
            {
                pending.ready.push_back(tx.value().clone());
            }
        }
        drop(queue_guard);
        pending.candidates += pending.ready.len();
        if pending.remaining.len() == 0 {
            // Drop the FIFO identity buffer before the full-window caller routes.
            pending.remaining = Default::default();
        }
        Some(())
    }
    /// Copy a bounded FIFO window for unit tests; production builders share handles.
    #[cfg(test)]
    pub(crate) fn bounded_pending_snapshot(
        self: &Arc<Self>,
        state_view: &StateView<'_>,
        max_scan: NonZeroUsize,
    ) -> Option<Vec<AcceptedTransaction<'static>>> {
        self.bounded_pending_snapshot_for_testing(state_view, max_scan)
    }
    /// Whether this poll has candidates to inspect, including deferred resends already released.
    pub(crate) fn has_gossip_candidates(&self) -> bool {
        self.pending_order.lock().gossip_len() != 0
    }

    /// Number of admissions waiting for their first offer to peers.
    pub(crate) fn fresh_gossip_len(&self) -> usize {
        self.pending_order.lock().fresh_gossip_len()
    }

    /// The gossiper's admission wake: notified after admissions join the fresh gossip list.
    pub(crate) fn fresh_gossip_wake(&self) -> Arc<Notify> {
        Arc::clone(&self.fresh_gossip_wake)
    }

    /// Sample up to `n` transactions from one message-sized window of scheduled admissions,
    /// fresh admissions before due resends.
    pub fn gossip_batch(&self, n: u32, state_view: &StateView) -> Vec<GossipBatchEntry> {
        self.gossip_batch_from(&GossipList::ALL, n, state_view)
    }

    /// Give the due FIFO first use of the same bounded routing window on alternate ticks.
    pub(crate) fn due_first_gossip_batch(
        &self,
        n: u32,
        state_view: &StateView,
    ) -> Vec<GossipBatchEntry> {
        self.gossip_batch_from(&[GossipList::Due, GossipList::Fresh], n, state_view)
    }

    /// Sample up to `n` admissions not yet offered to any peer, leaving due resends to the
    /// periodic tick.
    pub(crate) fn fresh_gossip_batch(
        &self,
        n: u32,
        state_view: &StateView,
    ) -> Vec<GossipBatchEntry> {
        self.gossip_batch_from(&[GossipList::Fresh], n, state_view)
    }

    fn gossip_batch_from(
        &self,
        lists: &[GossipList],
        n: u32,
        state_view: &StateView,
    ) -> Vec<GossipBatchEntry> {
        if self.admission_faulted() {
            return Vec::new();
        }
        #[cfg(feature = "telemetry")]
        let backpressure_telemetry: Option<&StateTelemetry> = Some(state_view.telemetry);
        #[cfg(not(feature = "telemetry"))]
        let backpressure_telemetry: Option<&StateTelemetry> = None;
        self.gossip_batch_inner(
            lists,
            n,
            |hash, tracked| {
                if self.is_expired(tracked.as_accepted()) {
                    GossipEntryState::Other
                } else if tracked.is_in_blockchain(state_view)
                    || self.anonymous_ballot_decided(&hash, state_view)
                {
                    GossipEntryState::Committed
                } else {
                    GossipEntryState::Pending
                }
            },
            |hash, tracked| self.immutable_queued_routing_plan_with_view(hash, tracked, state_view),
            backpressure_telemetry,
        )
    }
    /// Gossip from one applied State and exact locally pending identity.
    pub fn gossip_batch_with_state(&self, n: u32, state: &State) -> Vec<GossipBatchEntry> {
        // A keyed publisher may hold the transaction index writer while
        // waiting for lane admission to retire the block's fee holds. Give
        // up the fence on a busy read before trying the view again.
        state.with_lane_admission_view(|view| self.gossip_batch(n, view))
    }
    /// Sample up to `n` gossip entries from the backlog.
    ///
    /// Entries carry the queue's canonical identity and exact frame; no transaction graph is
    /// copied. Committed inputs met by the sample are retired in one cleanup pass.
    fn gossip_batch_inner<F, R>(
        &self,
        lists: &[GossipList],
        n: u32,
        mut entry_state: F,
        mut resolve_immutable_routing: R,
        backpressure_telemetry: Option<&StateTelemetry>,
    ) -> Vec<GossipBatchEntry>
    where
        F: FnMut(EntrypointHash, &QueuedTransaction) -> GossipEntryState,
        R: FnMut(
            EntrypointHash,
            &QueuedTransaction,
        ) -> Result<Option<RoutingPlan>, RoutingResolveError>,
    {
        // The caller holds a lifecycle view. A saturated, temporarily unroutable
        // prefix must yield that view after at most one message of routing work.
        // Freeze identities, since a concurrent resend can outlive a later position.
        const WINDOW: usize =
            iroha_config::parameters::defaults::network::TRANSACTION_GOSSIP_MAX_SIZE.get() as usize;
        if n == 0 {
            return Vec::new();
        }
        let mut slots = [0; WINDOW];
        let window = self
            .pending_order
            .lock()
            .gossip_window_of(lists, &mut slots);
        let mut batch = Vec::with_capacity(window.len().min(n as usize));
        let mut committed = Vec::new();
        for &incarnation in window {
            let Some(hash) = self.pending_order.lock().pop_gossip(incarnation) else {
                continue;
            };
            // Release the index before entering the transaction map or resolving a route.
            let Some(tracked) = self
                .txs
                .get(&hash)
                .filter(|entry| entry.incarnation() == incarnation)
                .map(|entry| entry.value().clone())
            else {
                // Removed or re-admitted after the pop. Its successor owns a separate position.
                continue;
            };
            match entry_state(hash, &tracked) {
                GossipEntryState::Pending => {
                    let routing_plan = match resolve_immutable_routing(hash, &tracked) {
                        Ok(Some(routing_plan)) => routing_plan,
                        Ok(None)
                        | Err(
                            RoutingResolveError::OrdinaryRouteUnavailable { .. }
                            | RoutingResolveError::Deferred(_),
                        ) => {
                            self.pending_order.lock().schedule_gossip(incarnation);
                            continue;
                        }
                        Err(err) => {
                            iroha_logger::error!(
                                tx = %hash,
                                reason = %err,
                                reason_label = err.as_label(),
                                "queued transaction failed immutable routing validation before gossip"
                            );
                            self.pending_order.lock().schedule_gossip(incarnation);
                            self.mark_accepted_work_validation_fault(
                                hash,
                                "gossip_routing",
                                &err,
                                backpressure_telemetry,
                            );
                            break;
                        }
                    };
                    batch.push(GossipBatchEntry {
                        incarnation,
                        hash,
                        routing: routing_plan.coordinator_route(),
                        routing_plan,
                        payload: tracked.entrypoint_bytes(),
                    });
                    if batch.len() >= n as usize {
                        break;
                    }
                }
                GossipEntryState::Committed => committed.push(hash),
                GossipEntryState::Other => {}
            }
        }
        if !committed.is_empty() {
            self.remove_committed_hashes(committed, backpressure_telemetry);
        }
        batch
    }
    fn resolve_view_routing_plan(
        plan: RoutingPlan,
        state_view: &StateView<'_>,
    ) -> Result<RoutingPlan, RoutingResolveError> {
        let nexus = state_view.nexus();
        resolve_routing_plan_for_queue_admission(
            plan,
            nexus,
            state_view_height_for_routing(state_view),
        )
    }
    fn resolve_precomputed_routing_plan_with_view(
        &self,
        tx: &AcceptedTransaction<'_>,
        state_view: &StateView<'_>,
        plan: RoutingPlan,
    ) -> Result<RoutingPlan, RoutingResolveError> {
        let block_height = state_view_height_for_routing(state_view);
        let plan =
            resolve_routing_plan_for_queue_admission(plan, state_view.nexus(), block_height)?;
        let current_plan = self
            .router
            .read()
            .try_route_plan_with_view(tx, state_view)
            .and_then(|plan| {
                resolve_routing_plan_for_queue_admission(plan, state_view.nexus(), block_height)
            })?;
        if current_plan == plan {
            Ok(plan)
        } else {
            Err(RoutingResolveError::StaleRoutingPlan)
        }
    }
    fn sync_nexus_routing_with_view(
        &self,
        state_view: &StateView<'_>,
        retired: &mut QueuePrivacyRetirements,
    ) -> Result<(), crate::execution_attempt::ExecutionDeferred> {
        let nexus = state_view.nexus();
        if !self.nexus_routing_matches(nexus) {
            self.reconfigure_nexus_retaining_privacy(
                nexus,
                state_view,
                self.lane_compliance_engine(),
                retired,
            )?;
        }
        Ok(())
    }
    /// Resolve a full routing plan for an inbound gossip transaction with the current state.
    ///
    /// Gossip admission routes inside [`Self::admit_gossip_with_state`]; fixtures use this to
    /// observe the same local plan.
    #[cfg(test)]
    pub(crate) fn route_plan_for_gossip_with_state(
        &self,
        tx: &AcceptedTransaction<'_>,
        state: &State,
    ) -> Result<RoutingPlan, RoutingResolveError> {
        self.route_plan_with_state(tx, state)
    }
    /// Whether `tracked` is still the resident admission of `hash` and keeps its admission
    /// routing plan. Callers hold `push_remove_lock`.
    ///
    /// Another resident admission of the same identity is a transition, not an index
    /// inconsistency: callers skip the stale handle. A resident admission without its
    /// admission plan violates the queue indexes.
    fn queued_routing_owner_locked(
        &self,
        hash: EntrypointHash,
        tracked: &QueuedTransaction,
    ) -> Result<bool, RoutingResolveError> {
        let resident = self
            .txs
            .get(&hash)
            .is_some_and(|current| QueuedTransaction::ptr_eq(current.value(), tracked));
        if !resident {
            return Ok(false);
        }
        if !self.routing_plans.contains_key(&hash) {
            return Err(RoutingResolveError::StaleRoutingPlan);
        }
        Ok(true)
    }
    /// Derive the current Ordinary route of a resident admission from `view`.
    ///
    /// Routing is a function of the signed input, the installed router and the committed
    /// view only, so callers need not hold the queue mutation fence.
    fn fresh_queued_routing_plan(
        &self,
        tracked: &QueuedTransaction,
        view: &StateView<'_>,
        nexus: &Nexus,
        height: u64,
    ) -> Result<RoutingPlan, RoutingResolveError> {
        let fresh = self
            .router
            .read()
            .try_route_plan_with_view(tracked.as_accepted(), view)
            .and_then(|plan| resolve_routing_plan_for_queue_admission(plan, nexus, height))
            .map_err(|error| match error {
                RoutingResolveError::Deferred(_) => error,
                error => RoutingResolveError::OrdinaryRouteUnavailable {
                    reason: error.to_string(),
                },
            })?;
        validate_current_admission_route(&fresh).map_err(|error| {
            RoutingResolveError::OrdinaryRouteUnavailable {
                reason: error.to_string(),
            }
        })?;
        Ok(fresh)
    }
    /// Current gossip route of a resident admission, or `None` once it is no longer resident.
    ///
    /// Only the residence check holds `push_remove_lock`; the router runs after the fence
    /// releases, so gossip never stalls admission or removal behind routing.
    fn immutable_queued_routing_plan_with_view(
        &self,
        hash: EntrypointHash,
        tracked: &QueuedTransaction,
        view: &StateView<'_>,
    ) -> Result<Option<RoutingPlan>, RoutingResolveError> {
        {
            let _guard = self.push_remove_lock.lock();
            if !self.queued_routing_owner_locked(hash, tracked)? {
                return Ok(None);
            }
        }
        self.fresh_queued_routing_plan(
            tracked,
            view,
            view.nexus(),
            state_view_height_for_routing(view),
        )
        .map(Some)
    }
    /// Local cached routing hint; execution always derives routing from committed State.
    pub fn routing_plan_hint(&self, hash: &EntrypointHash) -> Option<RoutingPlan> {
        self.routing_plans.get(hash).map(|plan| plan.clone())
    }
    /// Resolve routing for an admitted transaction against the current state.
    ///
    /// This is used by Torii ingress proxying to compute the authoritative lane
    /// before deciding whether the request can be executed locally.
    ///
    /// # Errors
    /// Returns the full-plan error if retained queue identity is stale, no current
    /// route can execute the input, policy resolution fails, or an original routing
    /// read is locally resource-refused.
    pub fn route_with_state(
        &self,
        tx: &AcceptedTransaction<'_>,
        state: &State,
    ) -> Result<RoutingDecision, RoutingResolveError> {
        self.route_plan_with_state(tx, state)
            .map(|plan| plan.coordinator_route())
    }
    /// Resolve the full routing plan for an admitted transaction against the current state.
    ///
    /// This is used by Torii, gossip, and block proposal paths to preserve native AMX
    /// participant legs alongside the coordinator route.
    ///
    /// # Errors
    /// Returns an error if retained queue identity or its plan is stale, admission
    /// is faulted, current lane activity or catalog bindings reject the plan, or
    /// policy resolution fails. Original local routing refusals remain distinct.
    pub fn route_plan_with_state(
        &self,
        tx: &AcceptedTransaction<'_>,
        state: &State,
    ) -> Result<RoutingPlan, RoutingResolveError> {
        let mut retired = QueuePrivacyRetirements::default();
        state
            .ivm_execution_budget()
            .with_deferred_refund_notifications(|_| {
                self.with_synced_routing_view(state, &mut retired, |view| {
                    self.local_routing_plan_in_view(tx, view)
                        .map(|local| local.plan)
                })
            })
    }
    /// Align routing with the committed view used by the operation.
    /// A busy view releases the admission fence before retrying. Nothing
    /// mutates the queue until the entire view has been acquired.
    fn with_synced_routing_view<T>(
        &self,
        state: &State,
        retired: &mut QueuePrivacyRetirements,
        admit: impl FnOnce(&StateView<'_>) -> Result<T, RoutingResolveError>,
    ) -> Result<T, RoutingResolveError> {
        state.with_lane_admission_view(|view| {
            self.sync_nexus_routing_with_view(view, retired)?;
            admit(view)
        })
    }

    /// A resident input keeps its queued route. Callers hold the lane-lifecycle admission fence.
    fn local_routing_plan_in_view(
        &self,
        tx: &AcceptedTransaction<'_>,
        state_view: &StateView<'_>,
    ) -> Result<LocalRoutingPlan, RoutingResolveError> {
        let hash = tx.hash_as_entrypoint();
        if let Some(tracked) = self.txs.get(&hash).map(|entry| entry.value().clone()) {
            // The identity lookup matched the canonical hash. Byte-identical canonical frames
            // are exactly the same entrypoint, including its exact signed identity.
            if tracked.as_accepted().entrypoint_bytes() != tx.entrypoint_bytes() {
                return Err(RoutingResolveError::StaleRoutingPlan);
            }
            let resident = {
                let _guard = self.push_remove_lock.lock();
                self.queued_routing_owner_locked(hash, &tracked)
            };
            let result = match resident {
                Ok(true) => self.fresh_queued_routing_plan(
                    &tracked,
                    state_view,
                    state_view.nexus(),
                    state_view_height_for_routing(state_view),
                ),
                Ok(false) => return Err(RoutingResolveError::StaleRoutingPlan),
                Err(error) => Err(error),
            };
            if let Err(error) = result.as_ref()
                && !matches!(
                    error,
                    RoutingResolveError::OrdinaryRouteUnavailable { .. }
                        | RoutingResolveError::Deferred(_)
                )
            {
                self.mark_accepted_work_validation_fault(hash, "queued_route_lookup", error, None);
            }
            if self.admission_faulted() {
                return Err(RoutingResolveError::StaleRoutingPlan);
            }
            return result.map(|plan| LocalRoutingPlan {
                plan,
                view_router: None,
            });
        }
        let router = Arc::clone(&*self.router.read());
        let (plan, view_router) = match router.try_route_plan_without_state(tx)? {
            Some(plan) => (plan, None),
            None => (
                router.try_route_plan_with_view(tx, state_view)?,
                Some(router),
            ),
        };
        let plan = resolve_routing_plan_for_queue_admission(
            plan,
            state_view.nexus(),
            state_view_height_for_routing(state_view),
        )?;
        Ok(LocalRoutingPlan { plan, view_router })
    }
    /// Route one inbound gossip input and, when its local plan equals `advertised`, admit it.
    ///
    /// This is [`Self::route_plan_with_state`] followed by
    /// [`Self::push_with_lane_with_state_and_routing_plan`] inside one lane-lifecycle fence.
    /// The push therefore validates against the routing view itself rather than a second
    /// view, and it skips re-deriving a plan that this view's installed router derived.
    /// Every other routing and admission check runs exactly as in that sequence. The TEU
    /// backlog gauges are left to the caller's one [`Self::publish_teu_backlog_with_state`]
    /// per gossip batch. The admission counts against `producer`, the authenticated peer that
    /// produced the gossip, as in [`IngressAdmission::attribute_gossip_to`].
    pub(crate) fn admit_gossip_with_state(
        &self,
        tx: AcceptedTransaction<'static>,
        state: &State,
        advertised: &RoutingPlan,
        producer: Option<&iroha_model_base::peer::PeerId>,
    ) -> GossipAdmission {
        let mut alignment = QueuePrivacyRetirements::default();
        let mut retired = QueuePrivacyRetirements::default();
        state
            .ivm_execution_budget()
            .with_deferred_refund_notifications(|_| {
                self.with_synced_routing_view(state, &mut alignment, |view| {
                    let local = self.local_routing_plan_in_view(&tx, view)?;
                    if local.plan != *advertised {
                        return Ok(GossipAdmission::PlanMismatch(local.plan));
                    }
                    Ok(GossipAdmission::Pushed(self.push_in_fenced_view(
                        tx,
                        view,
                        Some(local),
                        AdmissionResources {
                            gossip_frame: None,
                            retired: &mut retired,
                            reads: &mut AdmissionReads::default(),
                        },
                        gossip_origin(view, producer),
                        TeuBacklogPublication::AfterBatch,
                    )))
                })
                .unwrap_or_else(GossipAdmission::Unrouted)
            })
    }
    /// Resolve the complete routing plan for an exact unsigned payload.
    ///
    /// Native AMX participant legs are retained alongside the coordinator route.
    ///
    /// # Errors
    /// Returns an error if policy resolution fails or the selected lanes are absent,
    /// inactive, or bound to another dataspace at the current height. Original local
    /// routing read refusals remain distinct from rejected routes.
    pub fn route_payload_plan_with_state(
        &self,
        payload: &TransactionPayload,
        state: &State,
    ) -> Result<RoutingPlan, RoutingResolveError> {
        let mut retired = QueuePrivacyRetirements::default();
        state
            .ivm_execution_budget()
            .with_deferred_refund_notifications(|_| {
                self.with_synced_routing_view(state, &mut retired, |view| {
                    let router = Arc::clone(&*self.router.read());
                    let plan = match router.try_route_plan_without_state(payload)? {
                        Some(plan) => plan,
                        None => router.try_route_plan_with_view(payload, view)?,
                    };
                    resolve_routing_plan_for_queue_admission(
                        plan,
                        view.nexus(),
                        state_view_height_for_routing(view),
                    )
                })
            })
    }
    /// Returns whether the queue currently tracks the entrypoint hash.
    ///
    /// This is used by gossip fast paths to skip expensive re-validation for
    /// entries that are already known locally.
    pub(crate) fn contains_entrypoint_hash(&self, hash: EntrypointHash) -> bool {
        self.txs.contains_key(&hash)
    }
    /// Whether the exact input remains locally pending at this applied State.
    pub fn contains_pending_hash(&self, hash: EntrypointHash, state: &State) -> bool {
        // A miss needs no State or mutation fence. Drop the shard before waiting
        // for State and recheck a hit under the fence in case it was removed.
        if !self.contains_entrypoint_hash(hash) {
            return false;
        }
        #[cfg(test)]
        if let Some(reached) = self.pending_hash_state_view_handoff.lock().take() {
            let _ = reached.try_send(());
        }
        if let Some(generation) = state.try_uncommitted_entrypoint_generation(&hash)
            && let Some(pending) = self.external_pending_at_generation(hash, state, generation)
        {
            return pending;
        }
        let view = state.view();
        let _guard = self.push_remove_lock.lock();
        self.txs.get(&hash).is_some_and(|tx| {
            !tx.is_in_blockchain(&view)
                && !self.is_expired(tx.as_accepted())
                && !self.anonymous_ballot_decided(&hash, &view)
        })
    }
    /// Rejoin a replay-index miss to the original resident under the mutation
    /// fence. Ordinary external carriers have just one replay identity. Sealed
    /// reveals and anonymous ballots still need the complete State checks.
    fn external_pending_at_generation(
        &self,
        hash: EntrypointHash,
        state: &State,
        generation: u64,
    ) -> Option<bool> {
        let _guard = self.push_remove_lock.lock();
        let Some(tx) = self.txs.get(&hash) else {
            return Some(false);
        };
        if !matches!(tx.entrypoint(), TransactionEntrypoint::External(_))
            || tx.hash_as_entrypoint() != hash
            || self.pending_ballots.lock().identity(&hash).is_some()
        {
            return None;
        }
        let pending = !self.is_expired(tx.as_accepted());
        crate::state::is_stable_state_view_generation(generation, state.state_view_generation())
            .then_some(pending)
    }
    /// Whether the byte-identical input still has healthy local pending custody.
    ///
    /// Ingress authenticates the caller and current route before using this observation to
    /// acknowledge a retry. It promises no persistence across restart or global execution.
    pub fn contains_exact_pending_input(
        &self,
        transaction: &AcceptedTransaction<'_>,
        state: &State,
    ) -> bool {
        let hash = transaction.hash_as_entrypoint();
        // A missing resident cannot acknowledge a retry. Release the shard
        // before acquiring State, then recheck any hit under the queue fence.
        if !self.contains_entrypoint_hash(hash) {
            return false;
        }
        let view = state.view();
        let _guard = self.push_remove_lock.lock();
        !self.admission_faulted()
            && self.txs.get(&hash).is_some_and(|tracked| {
                tracked.as_accepted().entrypoint_bytes() == transaction.entrypoint_bytes()
                    && !tracked.is_in_blockchain(&view)
                    && !self.is_expired(tracked.as_accepted())
                    && !self.anonymous_ballot_decided(&hash, &view)
            })
    }
    /// Authorize a prepared frame at one instant under the Queue mutation fence.
    /// Route, visibility and committee decisions must all belong to the publication
    /// sampled before selection. Release the fence before entering the transport.
    pub(crate) fn gossip_dispatch_current(
        &self,
        state: &State,
        generation: u64,
        admissions: &[(EntrypointHash, u64)],
    ) -> bool {
        let Some(_guard) = self.begin_selection() else {
            return false;
        };
        let now = self.time_source.get_unix_time();
        !admissions.is_empty()
            && admissions.iter().all(|(hash, incarnation)| {
                self.txs.get(hash).is_some_and(|tx| {
                    (cfg!(all(test, sumeragi_core_mutation = "HC1017"))
                        || tx.incarnation() == *incarnation)
                        && !self.is_expired_at(tx.as_accepted(), now)
                })
            })
            && (cfg!(all(test, sumeragi_core_mutation = "HC1016"))
                || crate::state::is_stable_state_view_generation(
                    generation,
                    state.state_view_generation(),
                ))
    }

    /// Release delayed sends only to their original, non-reusable FIFO positions.
    pub(crate) fn requeue_gossip_admissions(&self, admissions: Vec<u64>) {
        let mut pending = self.pending_order.lock();
        for incarnation in admissions {
            pending.schedule_gossip(incarnation);
        }
    }

    /// Return admissions a forward pass could not fit in its frame to the fresh list, so
    /// they still leave before the next tick. Retired admissions are ignored.
    pub(crate) fn requeue_fresh_gossip_admissions(&self, admissions: Vec<u64>) {
        let mut pending = self.pending_order.lock();
        for incarnation in admissions {
            pending.schedule_fresh_gossip(incarnation);
        }
    }

    /// Return transactions back to the gossip backlog by their hashes.
    pub fn requeue_gossip_hashes(&self, hashes: impl IntoIterator<Item = EntrypointHash>) {
        for hash in hashes {
            let Some(incarnation) = self.txs.get(&hash).map(|entry| entry.incarnation()) else {
                continue;
            };
            self.pending_order.lock().schedule_gossip(incarnation);
        }
    }
    fn check_startup_admission(&self) -> Result<(), Error> {
        if self.admission_faulted() {
            return Err(Error::AdmissionInvariant {
                reason: "queue admission requires restart recovery".to_owned(),
            });
        }
        #[cfg(not(all(test, sumeragi_core_mutation = "HC194")))]
        if matches!(
            self.sumeragi_wake.lock().as_ref(),
            Some(SumeragiQueueWake::Retired { .. })
        ) {
            return Err(Error::AdmissionInvariant {
                reason: "transaction queue native owner has retired; restart with a fresh Queue"
                    .to_owned(),
            });
        }
        Ok(())
    }
    fn push_with_lane_internal(
        &self,
        tx: AcceptedTransaction<'static>,
        state_view: &StateView<'_>,
    ) -> Result<RoutingDecision, Failure> {
        let mut retired = QueuePrivacyRetirements::default();
        if let Err(err) = self.check_startup_admission() {
            return Err(Failure {
                tx: Box::new(tx),
                err,
            });
        }
        if let Err(original) = self.sync_nexus_routing_with_view(state_view, &mut retired) {
            return Err(Failure {
                tx: Box::new(tx),
                err: Error::Deferred(original),
            });
        }
        let plan = match self
            .router
            .read()
            .try_route_plan_with_view(&tx, state_view)
            .and_then(|plan| Self::resolve_view_routing_plan(plan, state_view))
        {
            Ok(plan) => plan,
            Err(error) => {
                return Err(Failure {
                    tx: Box::new(tx),
                    err: error.into(),
                });
            }
        };
        self.admit_in_view(
            tx,
            plan,
            state_view,
            AdmissionResources {
                gossip_frame: None,
                retired: &mut retired,
                reads: &mut AdmissionReads::default(),
            },
            SubmissionOrigin::Remote,
            TeuBacklogPublication::AfterAdmission,
        )
    }
    fn push_with_lane_internal_with_state_and_routing(
        &self,
        tx: AcceptedTransaction<'static>,
        state: &State,
        routing_plan: Option<RoutingPlan>,
        origin: SubmissionOrigin,
    ) -> Result<RoutingDecision, Failure> {
        let mut retired = QueuePrivacyRetirements::default();
        state
            .ivm_execution_budget()
            .with_deferred_refund_notifications(|_| {
                state.with_lane_admission_view(|view| {
                    let routing_plan = routing_plan.map(|plan| LocalRoutingPlan {
                        plan,
                        view_router: None,
                    });
                    self.push_in_fenced_view(
                        tx,
                        view,
                        routing_plan,
                        AdmissionResources {
                            gossip_frame: None,
                            retired: &mut retired,
                            reads: &mut AdmissionReads::default(),
                        },
                        origin,
                        TeuBacklogPublication::AfterAdmission,
                    )
                })
            })
    }
    /// Admit `tx` against `view`, validating any supplied plan against the current router.
    ///
    /// A plan that the installed router derived from this same view is that validation's
    /// own result, so only such a plan is not derived again. Callers hold the lane-lifecycle
    /// admission fence and acquired `view` under it.
    fn push_in_fenced_view(
        &self,
        tx: AcceptedTransaction<'static>,
        view: &StateView<'_>,
        routing_plan: Option<LocalRoutingPlan>,
        resources: AdmissionResources<'_>,
        origin: SubmissionOrigin,
        teu_backlog: TeuBacklogPublication,
    ) -> Result<RoutingDecision, Failure> {
        if let Err(err) = self.check_startup_admission() {
            return Err(Failure {
                tx: Box::new(tx),
                err,
            });
        }
        if let Err(original) = self.sync_nexus_routing_with_view(view, resources.retired) {
            return Err(Failure {
                tx: Box::new(tx),
                err: Error::Deferred(original),
            });
        }
        let plan = match routing_plan {
            Some(LocalRoutingPlan {
                plan,
                view_router: Some(router),
            }) if Arc::ptr_eq(&router, &*self.router.read()) => Ok(plan),
            Some(LocalRoutingPlan { plan, .. }) => {
                self.resolve_precomputed_routing_plan_with_view(&tx, view, plan)
            }
            None => self
                .router
                .read()
                .try_route_plan_with_view(&tx, view)
                .and_then(|plan| Self::resolve_view_routing_plan(plan, view)),
        };
        let plan = match plan {
            Ok(plan) => plan,
            Err(error) => {
                return Err(Failure {
                    tx: Box::new(tx),
                    err: error.into(),
                });
            }
        };
        self.admit_in_view(tx, plan, view, resources, origin, teu_backlog)
    }
    fn admit_in_view(
        &self,
        tx: AcceptedTransaction<'static>,
        routing_plan: RoutingPlan,
        view: &StateView<'_>,
        resources: AdmissionResources<'_>,
        origin: SubmissionOrigin,
        teu_backlog: TeuBacklogPublication,
    ) -> Result<RoutingDecision, Failure> {
        // Preacceptance belongs to the original signed security domain. It cannot
        // authorize another State's queue, fee reservations, indexes or gossip.
        let actual = match tx.entrypoint() {
            // A signerless ballot has no signed domain, authority, fee or manifest step:
            // its own partition admits it by its proof, against its scope's board.
            TransactionEntrypoint::AnonymousBallot(_) => {
                return self.admit_anonymous_ballot_in_view(tx, routing_plan, view, teu_backlog);
            }
            TransactionEntrypoint::External(signed) => *signed.domain(),
            TransactionEntrypoint::SealedCommitment(commitment) => {
                TransactionDomain::Network(commitment.payload().network_id)
            }
            TransactionEntrypoint::SealedReveal(reveal) => *reveal.signed_transaction().domain(),
        };
        let expected = TransactionDomain::Network(*view.network_id());
        if actual != expected && !cfg!(all(test, sumeragi_core_mutation = "HC22")) {
            return Err(Failure {
                tx: Box::new(tx),
                err: Error::TransactionDomainMismatch(Mismatch { expected, actual }),
            });
        }
        let checked = tx.into_checked(view).map_err(|(tx, _)| Failure {
            tx: tx.into(),
            err: Error::InBlockchain,
        })?;
        if self.is_expired(checked.as_accepted()) {
            return Err(Failure {
                tx: checked.into_accepted().into(),
                err: Error::Expired,
            });
        }
        let route = routing_plan.coordinator_route();
        let Some(height) = state_view_height_for_routing(view).checked_add(1) else {
            return Err(Self::refused(
                Error::UnresolvedRoute {
                    reason: "admission height overflows".to_owned(),
                },
                checked,
            ));
        };
        let mut access = EagerAdmissionStateAccess::new(view, height, view.query_ledger_time_ms())
            .with_origin(origin);
        access.gossip_frame = resources.gossip_frame;
        access.reads = Some(resources.reads);
        let prepared = self.prepare_checked_for_enqueue(
            checked,
            routing_plan,
            &mut access,
            resources.retired,
            #[cfg(feature = "telemetry")]
            view.telemetry,
        )?;
        #[cfg(feature = "telemetry")]
        let telemetry = Some(view.telemetry);
        #[cfg(not(feature = "telemetry"))]
        let telemetry = None;
        let self_claim = prepared
            .sccp_exempt
            .as_ref()
            .is_some_and(|keys| keys.class == SccpExemptClassV1::SelfClaim);
        let notification =
            self.enqueue_prepared_admission(prepared, telemetry, &view.execution_budget())?;
        // A peer passes on the claims of everyone who submits to it. Each queued self-claim
        // proves a different paid transfer, so refund its per-source allowance. The shared
        // verification budget still accounts for work actually done. Anyone can
        // sign another copy of one valid keeper advance, so an advance always counts.
        if self_claim && matches!(origin, SubmissionOrigin::Peer(_)) {
            self.refund_sccp_proof(&access.proof_charge, Instant::now());
        }
        self.publish_admission_notification(notification, telemetry, teu_backlog);
        Ok(route)
    }
    /// Return a refused admission to its caller, moving rather than copying the input.
    fn refused(err: Error, checked: CheckedTransaction<'static>) -> Failure {
        Failure {
            tx: Box::new(checked.into_accepted()),
            err,
        }
    }
    fn prepare_checked_for_enqueue<C: QueueAdmissionStateAccess>(
        &self,
        checked: CheckedTransaction<'static>,
        routing_plan: RoutingPlan,
        state_access: &mut C,
        retired: &mut QueuePrivacyRetirements,
        #[cfg(feature = "telemetry")] telemetry_handle: &StateTelemetry,
    ) -> Result<PreparedQueueAdmission, Failure> {
        // Honest proposers never carry an envelope no profile of this release can execute: it
        // would only commit the fixed `IvmProved` rejection after the binding checks. The
        // signed executable alone decides, before any State read, so every node and every
        // overlay content gets the same verdict.
        // TODO(M.2): removed with `Executable::IvmProved` when the canonical proved-invocation
        // instruction replaces it.
        if matches!(
            checked.as_accepted().executable(),
            Some(Executable::IvmProved(_))
        ) {
            return Err(Self::refused(Error::ProvedExecutionUnavailable, checked));
        }
        if let Err(error) = state_access.check_runtime_payload(checked.as_accepted()) {
            return Err(Self::refused(error, checked));
        }
        if let Err(err) = validate_current_admission_route(&routing_plan) {
            return Err(Self::refused(err, checked));
        }
        // Consensus gives raw IVM no route on a private root (`RoutingInputs::route`), so no
        // proposer ever takes it. Its immutable genesis scope decides, so every node agrees.
        match state_access.requires_address_bound_execution(checked.as_accepted()) {
            Ok(false) => {}
            Ok(true) => {
                return Err(Self::refused(Error::AddressBoundExecutionRequired, checked));
            }
            Err(unread) => return Err(Self::refused(Error::Deferred(unread), checked)),
        }
        // A transaction larger than the selection budget of every proposer on its route would
        // only wait for its expiry. The bound comes from committed parameters and the committed
        // route, so every node decides alike; an unfinished local read defers the assessment.
        if let Err(refusal) = state_access.check_includable_transaction(checked.as_accepted()) {
            use crate::execution_attempt::ExecutionAttemptError;
            return Err(Self::refused(
                match refusal {
                    ExecutionAttemptError::Rejected(never_includable) => {
                        Error::UnsupportedTransactionAdmission {
                            reason: never_includable.to_string(),
                        }
                    }
                    ExecutionAttemptError::Deferred(reason) => Error::Deferred(reason),
                },
                checked,
            ));
        }
        // Honest proposers never carry an envelope the committed selection does not admit; it
        // would only commit `definition_inactive` or `malformed_payload`
        // (`specs/live_runtime_upgrades.md` §5.2).
        match state_access.first_inactive_envelope(checked.as_accepted()) {
            Ok(Some(rejection)) => {
                return Err(Self::refused(Error::RuntimeRejected(rejection), checked));
            }
            Err(original) => return Err(Self::refused(original, checked)),
            Ok(None) => {}
        }
        // Reclaim bounded stale work and reject cheap saturation/duplication cases before fee,
        // manifest, privacy-proof, compliance, and gas analysis.
        let _ = self.cull_expired_entries_if_due();
        let hash = checked.hash_as_entrypoint();
        let encoded_len = Self::compute_tx_encoded_len(checked.as_accepted());
        let retained_cost = Self::retained_byte_cost(encoded_len);
        let cheap_error = if self.admission_faulted() {
            Some(Error::AdmissionInvariant {
                reason: "queue admission is unavailable".to_owned(),
            })
        } else if self.txs.contains_key(&hash) {
            Some(Error::IsInQueue)
        } else if self.ordinary_active_len() >= self.capacity.get()
            || self.ordinary_retained_bytes().saturating_add(retained_cost)
                > self.max_retained_bytes.get()
        {
            Some(Error::Full)
        } else {
            checked.as_ref().authority_opt().and_then(|authority| {
                self.txs_per_user
                    .get(authority)
                    .is_some_and(|count| *count >= self.capacity_per_user.get())
                    .then_some(Error::MaximumTransactionsPerUser)
            })
        };
        if let Some(err) = cheap_error {
            return Err(Self::refused(err, checked));
        }
        let routing_decision = routing_plan.coordinator_route();
        if let Some(transaction) = checked.as_accepted().external() {
            if !state_access.authority_exists(transaction.authority()) {
                let refusal =
                    Self::absent_authority_refusal(transaction, state_access.runtime_selection());
                if let Some(refusal) = refusal {
                    return Err(Self::refused(refusal, checked));
                }
            }
            if let Err(error) = state_access.check_private_settlement_carrier(transaction) {
                return Err(Self::refused(error, checked));
            }
        }
        // SCCP exemption checks use this exact committed view; there is no inherited queue authority.
        // A transaction that is not eligible for an SCCP exemption classifies as `None` and
        // pays the ordinary fee below; only an eligible transaction that fails pre-verification
        // is rejected here (`specs/sccp.md` §4.19).
        let sccp_exempt = match Self::sccp_signed_transaction(checked.as_accepted().entrypoint())
            .map(|transaction| state_access.sccp_exempt_admission(self, transaction))
            .transpose()
        {
            Ok(keys) => keys.flatten(),
            Err(err) => return Err(Self::refused(err, checked)),
        };
        let lane_id = routing_decision.lane_id;
        let dataspace_id = routing_decision.dataspace_id;
        let fee_reservation = if checked.as_accepted().external().is_some() {
            match state_access.recheck_external_nexus_fee_admission(
                self,
                checked.as_accepted(),
                Some(dataspace_id),
            ) {
                Ok(reservation) => reservation,
                Err(err) => {
                    return Err(Self::refused(err, checked));
                }
            }
        } else {
            None
        };
        #[cfg(feature = "telemetry")]
        let mut manifest_allowed = false;
        let manifest_authority_eligible_lanes =
            state_access.manifest_authority_eligible_lanes(lane_id, dataspace_id);
        if !manifest_authority_eligible_lanes.contains(&lane_id) {
            let alias = self
                .lane_catalog
                .read()
                .lanes()
                .iter()
                .find(|lane| lane.id == lane_id)
                .map_or_else(
                    || format!("lane-{}", lane_id.as_u32()),
                    |lane| lane.alias.clone(),
                );
            return Err(Self::refused(
                Self::enforcement_error(
                    &alias,
                    "lane is not active in the routed dataspace at the next block height",
                ),
                checked,
            ));
        }
        let (manifest_snapshot, manifest_status, manifest_authority_rules) = match self
            .lane_manifest_admission_snapshot(
                lane_id,
                dataspace_id,
                &manifest_authority_eligible_lanes,
            ) {
            Ok(snapshot) => snapshot,
            Err(err) => {
                let reason = err.message();
                iroha_logger::warn!(
                    lane = %lane_id.as_u32(),
                    reason,
                    "rejecting transaction while governance manifest authority is unavailable"
                );
                #[cfg(feature = "telemetry")]
                telemetry_handle.record_manifest_admission("missing_manifest");
                return Err(Self::refused(Error::Governance(err), checked));
            }
        };
        let lane_alias = manifest_status.as_ref().map_or_else(
            || format!("lane-{}", lane_id.as_u32()),
            |status| status.alias.clone(),
        );
        if let Some(status) = manifest_status
            && status.governance.is_some()
            && let Some(policy_rules) = status.rules()
        {
            let authority_rules = manifest_authority_rules.as_ref().unwrap_or(policy_rules);
            let alias = status.alias.clone();
            let governance_sensitive =
                Self::tx_requires_manifest_validator_gating(policy_rules, &checked);
            if governance_sensitive {
                // A multisig envelope's authority comes from multisig membership, so it is exempt
                // from validator gating and the lane quorum. Every governance-sensitive shape has
                // a typed top-level instruction, so no all-envelope transaction gets here today
                // (`an_all_envelope_transaction_is_never_governance_sensitive`); the recognizer is
                // asked only where its answer is used.
                let allows_multisig_envelope_authority = match checked.as_accepted().executable() {
                    Some(Executable::Instructions(instructions)) => {
                        instructions_allow_multisig_envelope_authority_with_selection(
                            instructions,
                            state_access.runtime_selection(),
                        )
                    }
                    Some(
                        Executable::ContractCall(_)
                        | Executable::IvmProved(_)
                        | Executable::Ivm(_)
                        | Executable::Batch(_),
                    )
                    | None => Ok(false),
                };
                let allows_multisig_envelope_authority = match allows_multisig_envelope_authority {
                    Ok(allows) => allows,
                    Err(reason) => return Err(Self::refused(Error::Deferred(reason), checked)),
                };
                let manifest_validators = if authority_rules.validators.is_empty() {
                    None
                } else {
                    match Self::canonical_manifest_validators(&alias, authority_rules) {
                        Ok(validators) => Some(validators),
                        Err(err) => {
                            #[cfg(feature = "telemetry")]
                            telemetry_handle.record_manifest_admission("malformed_validators");
                            return Err(Self::refused(err, checked));
                        }
                    }
                };
                if manifest_validators.is_some() && checked.as_ref().authority_opt().is_none() {
                    #[cfg(feature = "telemetry")]
                    telemetry_handle.record_manifest_admission("missing_authority");
                    return Err(Self::refused(
                        Error::GovernanceNotPermitted {
                            alias: alias.clone(),
                            reason:
                                "authority-free transactions cannot satisfy lane validator gating"
                                    .to_string(),
                        },
                        checked,
                    ));
                }
                if let Some(authority) = checked.as_ref().authority_opt()
                    && let Some(validators) = manifest_validators.as_ref()
                    && !allows_multisig_envelope_authority
                {
                    let authority_i105 = match authority.canonical_i105() {
                        Ok(value) => value,
                        Err(err) => {
                            return Err(Self::refused(
                                Self::enforcement_error(
                                    &alias,
                                    format!(
                                        "failed to encode authority `{authority}` as i105: {err}"
                                    ),
                                ),
                                checked,
                            ));
                        }
                    };
                    if !validators.contains(&authority_i105) {
                        iroha_logger::warn!(
                            lane = %alias,
                            authority = %authority,
                            "rejecting transaction not signed by governance validator"
                        );
                        #[cfg(feature = "telemetry")]
                        telemetry_handle.record_manifest_admission("non_validator_authority");
                        return Err(Self::refused(
                            Error::GovernanceNotPermitted {
                                alias: alias.clone(),
                                reason: "authority not part of lane validator set".to_string(),
                            },
                            checked,
                        ));
                    }
                }
                let quorum_required = !allows_multisig_envelope_authority
                    && authority_rules.quorum.unwrap_or(0).saturating_sub(1) > 0
                    && !authority_rules.validators.is_empty();
                // The envelope exemption replaces the recognizer `enforce_manifest_quorum` used to
                // repeat: an exempt transaction needs no approvals.
                let quorum_result = if allows_multisig_envelope_authority {
                    Ok(())
                } else {
                    Self::enforce_manifest_quorum(&alias, authority_rules, &checked)
                };
                if quorum_required {
                    match quorum_result {
                        Ok(()) => {
                            #[cfg(feature = "telemetry")]
                            telemetry_handle.record_manifest_quorum_enforcement("satisfied");
                        }
                        Err(err) => {
                            #[cfg(feature = "telemetry")]
                            telemetry_handle.record_manifest_quorum_enforcement("rejected");
                            #[cfg(feature = "telemetry")]
                            telemetry_handle.record_manifest_admission("quorum_rejected");
                            return Err(Self::refused(err, checked));
                        }
                    }
                } else if let Err(err) = quorum_result {
                    #[cfg(feature = "telemetry")]
                    telemetry_handle.record_manifest_admission("quorum_rejected");
                    return Err(Self::refused(err, checked));
                }
            }
            let protected_namespace_result =
                Self::enforce_manifest_protected_namespaces(&alias, policy_rules, &checked);
            let protected_namespace_applied = match protected_namespace_result {
                Ok(applied) => applied,
                Err(err) => {
                    #[cfg(feature = "telemetry")]
                    if !policy_rules.protected_namespaces.is_empty() {
                        telemetry_handle.record_protected_namespace_enforcement("rejected");
                    }
                    #[cfg(feature = "telemetry")]
                    telemetry_handle.record_manifest_admission("protected_namespace_rejected");
                    return Err(Self::refused(err, checked));
                }
            };
            #[cfg(feature = "telemetry")]
            if protected_namespace_applied {
                telemetry_handle.record_protected_namespace_enforcement("allowed");
            }
            #[cfg(not(feature = "telemetry"))]
            let _ = protected_namespace_applied;
            let runtime_hook_result =
                Self::enforce_runtime_upgrade_hook(&alias, policy_rules, &checked);
            let runtime_hook_applied = match runtime_hook_result {
                Ok(applied) => applied,
                Err(err) => {
                    #[cfg(feature = "telemetry")]
                    telemetry_handle
                        .record_manifest_hook_enforcement("runtime_upgrade", "rejected");
                    #[cfg(feature = "telemetry")]
                    telemetry_handle.record_manifest_admission("runtime_hook_rejected");
                    return Err(Self::refused(err, checked));
                }
            };
            #[cfg(feature = "telemetry")]
            if runtime_hook_applied {
                telemetry_handle.record_manifest_hook_enforcement("runtime_upgrade", "allowed");
            }
            #[cfg(not(feature = "telemetry"))]
            let _ = runtime_hook_applied;
            #[cfg(feature = "telemetry")]
            {
                manifest_allowed = true;
            }
        }
        // Keep proof verification on the same manifest cut used by this
        // admission. The separately published privacy handle is a cache.
        let lane_privacy_registry_handle = match self.admission_privacy_registry_for(
            &manifest_snapshot,
            &state_access.execution_budget(),
            retired,
        ) {
            Ok(registry) => registry,
            Err(original) => return Err(Self::refused(Error::Deferred(original), checked)),
        };
        let privacy_proofs = Self::collect_lane_privacy_proofs(&checked);
        let verified_privacy_commitments = if privacy_proofs.is_empty() {
            BTreeSet::new()
        } else {
            match verify_lane_privacy_proofs(
                &lane_privacy_registry_handle,
                lane_id,
                &privacy_proofs,
            ) {
                Ok(verified) => verified,
                Err(err) => {
                    return Err(Self::refused(
                        Error::LanePrivacyProofRejected {
                            alias: lane_alias.clone(),
                            reason: err.to_string(),
                        },
                        checked,
                    ));
                }
            }
        };
        let lane_privacy_registry = if lane_privacy_registry_handle.is_empty() {
            None
        } else {
            Some(lane_privacy_registry_handle)
        };
        let publishes_space_directory_manifest =
            Self::publishes_only_space_directory_manifests(&checked);
        let lane_identity = if publishes_space_directory_manifest {
            (None, Vec::new())
        } else {
            match checked
                .as_ref()
                .authority_opt()
                .map(|authority| {
                    state_access.extract_lane_identity_metadata(
                        authority,
                        dataspace_id,
                        &lane_alias,
                    )
                })
                .transpose()
            {
                Ok(identity) => identity.unwrap_or((None, Vec::new())),
                Err(err) => return Err(Self::refused(err, checked)),
            }
        };
        let lane_compliance = self.lane_compliance.read().clone();
        if !publishes_space_directory_manifest
            && let (Some(engine), Some(authority)) =
                (lane_compliance.as_ref(), checked.as_ref().authority_opt())
        {
            let (uaid_value, capability_tags) = lane_identity;
            let authority_domains =
                match state_access.extract_lane_authority_domains(authority, &lane_alias) {
                    Ok(domains) => domains,
                    Err(err) => return Err(Self::refused(err, checked)),
                };
            let ctx = LaneComplianceContext {
                lane_id,
                dataspace_id,
                authority,
                authority_domains: authority_domains.as_slice(),
                uaid: uaid_value.as_ref(),
                capability_tags: capability_tags.as_slice(),
                lane_privacy_registry,
                verified_privacy_commitments: &verified_privacy_commitments,
            };
            let evaluation = engine.evaluate(&ctx);
            match evaluation {
                LaneComplianceEvaluation::NotConfigured => {
                    if !engine.audit_only() {
                        return Err(Self::refused(
                            Error::LaneComplianceDenied {
                                alias: lane_alias.clone(),
                                reason: "no exact lane compliance policy is configured".to_string(),
                            },
                            checked,
                        ));
                    }
                }
                LaneComplianceEvaluation::Allowed(record) => {
                    record.log(engine.audit_only());
                }
                LaneComplianceEvaluation::Denied(record) => {
                    record.log(engine.audit_only());
                    if !engine.audit_only() {
                        let reason = record
                            .reason
                            .clone()
                            .unwrap_or_else(|| "lane compliance policy denied".to_string());
                        return Err(Self::refused(
                            Error::LaneComplianceDenied {
                                alias: lane_alias.clone(),
                                reason,
                            },
                            checked,
                        ));
                    }
                }
            }
        }
        #[cfg(feature = "telemetry")]
        if manifest_allowed {
            telemetry_handle.record_manifest_admission("allowed");
        }
        let zk_gas = state_access.verification_gas();
        let proposal_gas_cost =
            match Self::compute_proposal_gas_cost(checked.as_accepted(), &zk_gas) {
                Ok(cost) => cost,
                Err(crate::execution_attempt::ExecutionAttemptError::Deferred(original)) => {
                    return Err(Self::refused(Error::Deferred(original), checked));
                }
                Err(crate::execution_attempt::ExecutionAttemptError::Rejected(error)) => {
                    return Err(Self::refused(
                        Error::NexusFeeAdmissionRejected {
                            code: FeeRejectionCode::InvalidGasLimit,
                            reason: error.to_string(),
                        },
                        checked,
                    ));
                }
            };
        // Metered gas is exact, so native work above the block limit fails in every block. A
        // signed limit above it is only a bound, which execution cuts down.
        let block_gas_limit = state_access.block_gas_limit();
        let bounded_by_its_signer = checked
            .as_accepted()
            .external()
            .is_some_and(|signed| signed.instructions().requires_transaction_gas_limit());
        if proposal_gas_cost > block_gas_limit && !bounded_by_its_signer {
            return Err(Self::refused(
                Error::NexusFeeAdmissionRejected {
                    code: FeeRejectionCode::InvalidGasLimit,
                    reason: format!(
                        "the transaction needs {proposal_gas_cost} gas and a block holds \
                         {block_gas_limit}"
                    ),
                },
                checked,
            ));
        }
        let enqueued_at_ms = self.validation_timestamp_ms(checked.as_accepted());
        let expires_at = self
            .expiry_deadline_with_enqueue_timestamp(checked.as_accepted(), Some(enqueued_at_ms));
        // Both paths measure the same canonical bytes. No digest is consulted for
        // validation, replay, routing, fees or the identity of this checked input.
        let frame_digest = state_access
            .gossip_frame()
            .and_then(|original| original.digest_for(&checked.as_accepted().entrypoint_bytes()))
            .unwrap_or_else(|| Self::entrypoint_frame_digest(checked.as_accepted()));
        #[cfg(feature = "telemetry")]
        let pending_teu = proposal_gas_cost;
        Ok(PreparedQueueAdmission {
            checked,
            hash,
            sccp_exempt,
            routing_decision,
            routing_plan,
            encoded_len,
            proposal_gas_cost,
            enqueued_at_ms,
            expires_at,
            frame_digest,
            fee_reservation,
            #[cfg(feature = "telemetry")]
            pending_teu,
        })
    }
    /// Publish one prepared input to the resident indexes. Even a batch admits
    /// in order, with one independent outcome and wakeup per successful input.
    fn enqueue_prepared_admission(
        &self,
        admission: PreparedQueueAdmission,
        telemetry: Option<&StateTelemetry>,
        budget: &iroha_allocation::AllocationBudget,
    ) -> Result<QueueAdmissionNotification, Failure> {
        budget.with_deferred_refund_notifications(|_| {
            let notification = {
                let PreparedQueueAdmission {
                    checked,
                    hash,
                    sccp_exempt,
                    routing_decision,
                    routing_plan,
                    encoded_len,
                    proposal_gas_cost,
                    enqueued_at_ms,
                    expires_at,
                    frame_digest,
                    fee_reservation,
                    #[cfg(feature = "telemetry")]
                    pending_teu,
                } = admission;
                let plain_transfer = plain_transfer(checked.as_accepted().entrypoint());
                // Initialization and admission use the same writer. Declare the moved
                // guard after the mutation so even on unwind it unlocks before the
                // last resident change republishes the watch.
                let writer = self.push_remove_lock.lock();
                if let Err(err) = self.check_startup_admission() {
                    return Err(Self::refused(err, checked));
                }
                let ledger = match self.resident_ledger(budget) {
                    Ok(ledger) => ledger,
                    Err(err) => return Err(Self::refused(err, checked)),
                };
                let _resident_mutation = ledger.mutation();
                let _guard = writer;
                if let Err(err) = self.check_startup_admission() {
                    return Err(Self::refused(err, checked));
                }
                if self.txs.contains_key(&hash) {
                    return Err(Self::refused(Error::IsInQueue, checked));
                }
                if self.is_expired(checked.as_accepted()) {
                    return Err(Self::refused(Error::Expired, checked));
                }
                // A signerless ballot was admitted against its partition's own budget.
                let partition = ResidentPartition::of(checked.as_accepted());
                if partition == ResidentPartition::Ordinary
                    && (self.ordinary_active_len() >= self.capacity.get()
                        || self
                            .ordinary_retained_bytes()
                            .saturating_add(Self::retained_byte_cost(encoded_len))
                            > self.max_retained_bytes.get())
                {
                    return Err(Self::refused(Error::Full, checked));
                }
                let authority = checked.as_ref().authority_opt().cloned();
                if authority.as_ref().is_some_and(|id| {
                    self.queued_tx_count_for_user(id) >= self.capacity_per_user.get()
                }) {
                    return Err(Self::refused(Error::MaximumTransactionsPerUser, checked));
                }
                if let Some(keys) = sccp_exempt.as_ref()
                    && let Err(error) = self.pending_sccp_exempt.lock().validate_claim(&hash, keys)
                {
                    return Err(Self::refused(
                        Self::sccp_pending_claim_error(error),
                        checked,
                    ));
                }
                let original_shell =
                    match QueuedTransaction::reserve(ledger, encoded_len, partition) {
                        Ok(shell) => shell,
                        Err(err) => return Err(Self::refused(err, checked)),
                    };
                let Some(incarnation) = self.advance_pending_ownership_generation(hash) else {
                    return Err(Self::refused(
                        Error::AdmissionInvariant {
                            reason: "original Queue admission identity exhausted".to_owned(),
                        },
                        checked,
                    ));
                };
                if let Some(hold) = fee_reservation
                    && let Err(err) = self.fee_admission_reservations.lock().reserve(hash, hold)
                {
                    return Err(Self::refused(err, checked));
                }
                // Every fallible policy/capacity decision precedes the original index publication.
                let application = partition == ResidentPartition::Ballot
                    && self.pending_ballots.lock().is_application(&hash);
                if !self.insert_pending_order_locked(
                    incarnation,
                    PendingOrderEntry {
                        application,
                        hash,
                        enqueued_at_ms,
                        expires_at,
                        frame: frame_digest,
                        partition,
                        plain_transfer,
                        gossip: Default::default(),
                    },
                ) {
                    self.fee_admission_reservations.lock().release(&hash);
                    return Err(Self::refused(
                        Error::AdmissionInvariant {
                            reason: "admission FIFO already indexes this incarnation or frame"
                                .to_owned(),
                        },
                        checked,
                    ));
                }
                if let Some(keys) = sccp_exempt {
                    self.pending_sccp_exempt
                        .lock()
                        .claim(hash, keys)
                        .expect("exact SCCP claim validated under original mutation lock");
                }
                let signed_transaction_hash =
                    crate::tx::exact_signed_transaction_hash(checked.as_accepted().entrypoint());
                self.txs.insert(
                    hash,
                    QueuedTransaction::initialize(original_shell, checked, incarnation),
                );
                self.track_active_transaction(partition);
                self.routing_plans.insert(hash, routing_plan);
                self.tx_enqueued_at_ms.insert(hash, enqueued_at_ms);
                self.insert_tx_encoded_len(hash, encoded_len);
                self.tx_gas_cost.insert(hash, proposal_gas_cost);
                if let Some(authority) = authority {
                    self.increment_per_user_tx_count(authority);
                }
                #[cfg(feature = "telemetry")]
                self.record_teu_enqueue_locked(
                    hash,
                    TxTeuInfo {
                        lane_id: routing_decision.lane_id,
                        dataspace_id: routing_decision.dataspace_id,
                        teu: pending_teu,
                    },
                );
                QueueAdmissionNotification {
                    hash,
                    incarnation,
                    lane_id: routing_decision.lane_id,
                    dataspace_id: routing_decision.dataspace_id,
                    signed_transaction_hash,
                }
            };
            // Release both mutation guards before notifying observers.
            self.publish_backpressure_state(telemetry);
            Ok(notification)
        })
    }
    fn publish_admission_notification(
        &self,
        notification: QueueAdmissionNotification,
        telemetry: Option<&StateTelemetry>,
        teu_backlog: TeuBacklogPublication,
    ) {
        #[cfg(feature = "telemetry")]
        if teu_backlog == TeuBacklogPublication::AfterAdmission {
            self.publish_teu_backlog_metrics(telemetry);
        }
        #[cfg(not(feature = "telemetry"))]
        let _ = (telemetry, teu_backlog);
        {
            let mut pending = self.pending_order.lock();
            if cfg!(all(test, sumeragi_core_mutation = "HC1023")) {
                pending.schedule_gossip(notification.incarnation);
            } else {
                pending.schedule_fresh_gossip(notification.incarnation);
            }
        }
        if let Some(hash) = notification.signed_transaction_hash {
            let _ = self.events_sender.send(
                TransactionEvent {
                    hash,
                    block_height: None,
                    lane_id: notification.lane_id,
                    dataspace_id: notification.dataspace_id,
                    status: TransactionStatus::Queued,
                }
                .into(),
            );
        }
        iroha_logger::debug!(
            tx = %notification.hash,
            lane_id = %notification.lane_id,
            dataspace_id = %notification.dataspace_id,
            queued = self.queued_len(),
            "transaction enqueued"
        );
        trace!(
            len = self.queued_len(),
            "Transaction queue length after admission"
        );
        // Fresh admissions leave at once instead of waiting for the next gossip tick.
        if !cfg!(all(test, sumeragi_core_mutation = "HC1025")) {
            self.fresh_gossip_wake.notify_one();
        }
        self.wake_sumeragi();
    }
    /// Push transaction into queue.
    ///
    /// # Errors
    /// See [`enum@Error`]
    pub fn push_with_lane(
        &self,
        tx: AcceptedTransaction<'static>,
        state_view: StateView,
    ) -> Result<RoutingDecision, Failure> {
        let result = self.push_with_lane_in_view(tx, &state_view);
        // This owned admission API releases the snapshot guards before returning.
        drop(state_view);
        result
    }
    /// Push transaction into queue with a shared [`StateView`] snapshot.
    ///
    /// # Errors
    /// See [`enum@Error`]
    pub fn push_with_lane_in_view(
        &self,
        tx: AcceptedTransaction<'static>,
        state_view: &StateView<'_>,
    ) -> Result<RoutingDecision, Failure> {
        self.push_with_lane_internal(tx, state_view)
    }
    /// Push transaction into queue using narrow state access when possible.
    ///
    /// # Errors
    /// See [`enum@Error`]
    pub fn push_with_lane_with_state(
        &self,
        tx: AcceptedTransaction<'static>,
        state: &State,
    ) -> Result<RoutingDecision, Failure> {
        self.push_with_lane_internal_with_state_and_routing(
            tx,
            state,
            None,
            SubmissionOrigin::Remote,
        )
    }
    /// Push a transaction that this node's own SCCP keeper built and signed.
    ///
    /// Admission is identical to [`Self::push_with_lane_with_state`] with one exception
    /// (`specs/sccp.md` §4.9 and §4.19 ingress): forgery evidence, advances and self-claims
    /// skip the repeat cache and proof work limits that remote floods use up, but still
    /// run every other check and the full verification. Only the in-node keeper calls this;
    /// Torii, P2P gossip and every other remote source use the throttled entrypoints.
    ///
    /// # Errors
    /// See [`enum@Error`]
    pub fn push_local_keeper_with_state(
        &self,
        tx: AcceptedTransaction<'static>,
        state: &State,
    ) -> Result<RoutingDecision, Failure> {
        self.push_with_lane_internal_with_state_and_routing(
            tx,
            state,
            None,
            SubmissionOrigin::LocalKeeper,
        )
    }
    /// Push transaction into queue using a caller-provided full routing plan.
    ///
    /// # Errors
    /// See [`enum@Error`]
    pub fn push_with_lane_with_state_and_routing_plan(
        &self,
        tx: AcceptedTransaction<'static>,
        state: &State,
        routing_plan: RoutingPlan,
    ) -> Result<RoutingDecision, Failure> {
        self.push_with_lane_internal_with_state_and_routing(
            tx,
            state,
            Some(routing_plan),
            SubmissionOrigin::Remote,
        )
    }
    /// Push a transaction that `source` sent to Torii, with its routing plan if one is resolved.
    ///
    /// Admission is identical to [`Self::push_with_lane_with_state`], except that the light-client
    /// work of a fee-exempt submission uses the allowance of `source`.
    ///
    /// # Errors
    /// See [`enum@Error`]
    pub fn push_submission_with_state(
        &self,
        tx: AcceptedTransaction<'static>,
        state: &State,
        routing_plan: Option<RoutingPlan>,
        source: SubmissionSource,
    ) -> Result<RoutingDecision, Failure> {
        self.push_with_lane_internal_with_state_and_routing(tx, state, routing_plan, source.0)
    }
    /// Pushes an accepted transaction into the queue, routing it to the lane resolved from the
    /// supplied [`StateView`].
    ///
    /// # Errors
    /// Propagates [`Failure`] when the queue rejects the transaction (for example, when it is full
    /// or violates lane limits).
    pub fn push(
        &self,
        tx: AcceptedTransaction<'static>,
        state_view: StateView,
    ) -> Result<(), Failure> {
        let result = self.push_in_view(tx, &state_view);
        // This owned admission API releases the snapshot guards before returning.
        drop(state_view);
        result
    }
    /// Pushes an accepted transaction into the queue with a shared [`StateView`] snapshot.
    ///
    /// # Errors
    /// Propagates [`Failure`] when the queue rejects the transaction (for example, when it is full
    /// or violates lane limits).
    pub fn push_in_view(
        &self,
        tx: AcceptedTransaction<'static>,
        state_view: &StateView<'_>,
    ) -> Result<(), Failure> {
        self.push_with_lane_in_view(tx, state_view).map(|_| ())
    }
    /// Return the number of transactions still awaiting selection from the queue.
    pub fn queued_len(&self) -> usize {
        self.pending_order.lock().len()
    }
    /// Estimated residence of original accepted owners, including detached last readers, of
    /// the ordinary queue and the anonymous-ballot partition together.
    /// Nested decoded graph allocations remain a separate physical-funding boundary.
    pub fn retained_bytes(&self) -> u64 {
        if let Some(ledger) = self.resident_accounting.get() {
            return ledger.retained_bytes();
        }
        #[cfg(test)]
        return self.retained_bytes_before_admission.load(Ordering::Relaxed);
        #[cfg(not(test))]
        0
    }
    /// The residents that count against the ordinary capacity: every one but a ballot.
    fn ordinary_active_len(&self) -> usize {
        self.resident_accounting.get().map_or(0, |ledger| {
            ledger.ordinary.active_count.load(Ordering::Relaxed)
        })
    }
    /// The admission-FIFO entries of ordinary residents.
    fn ordinary_queued_len(&self) -> usize {
        self.resident_accounting.get().map_or(0, |ledger| {
            ledger.ordinary.queued_count.load(Ordering::Relaxed)
        })
    }
    /// The retained bytes that count against the ordinary byte budget: every resident's but
    /// a ballot's, including detached last readers.
    fn ordinary_retained_bytes(&self) -> u64 {
        if let Some(ledger) = self.resident_accounting.get() {
            return ledger.ordinary.retained_bytes.load(Ordering::Relaxed);
        }
        #[cfg(test)]
        return self.retained_bytes_before_admission.load(Ordering::Relaxed);
        #[cfg(not(test))]
        0
    }
    /// Override the ordinary retained-byte accounting in tests and return the resulting
    /// pressure snapshot.
    #[cfg(test)]
    pub fn set_retained_bytes_for_tests(&self, retained_bytes: u64) -> QueuePressureSnapshot {
        if let Some(ledger) = self.resident_accounting.get() {
            ledger
                .ordinary
                .retained_bytes
                .store(retained_bytes, Ordering::Relaxed);
        } else {
            self.retained_bytes_before_admission
                .store(retained_bytes, Ordering::Relaxed);
        }
        self.pressure_snapshot()
    }
    /// The resident counters of `partition`, once admission initialized the ledger.
    fn resident_counters(&self, partition: ResidentPartition) -> &ResidentCounters {
        self.resident_accounting
            .get()
            .expect("admitted original resident ledger")
            .counters(partition)
    }
    fn track_active_transaction(&self, partition: ResidentPartition) {
        self.resident_counters(partition)
            .active_count
            .fetch_add(1, Ordering::Relaxed);
    }
    fn untrack_active_transaction(&self, partition: ResidentPartition) {
        Self::decrement_atomic_count(
            &self.resident_counters(partition).active_count,
            "active transaction",
        );
    }
    fn track_queued_hash(&self, partition: ResidentPartition) {
        self.resident_counters(partition)
            .queued_count
            .fetch_add(1, Ordering::Relaxed);
    }
    fn untrack_queued_hash(&self, partition: ResidentPartition) {
        Self::decrement_atomic_count(
            &self.resident_counters(partition).queued_count,
            "queued transaction",
        );
    }
    #[cfg(test)]
    fn assert_pressure_counters_consistent_for_tests(&self) {
        assert_eq!(
            self.active_len(),
            self.txs.len(),
            "active transaction counter must match tracked transactions"
        );
        let counts = |partition| {
            self.resident_accounting.get().map_or((0, 0), |ledger| {
                let counters: &ResidentCounters = ledger.counters(partition);
                (
                    counters.active_count.load(Ordering::Relaxed),
                    counters.queued_count.load(Ordering::Relaxed),
                )
            })
        };
        let (ballots, ballots_queued) = counts(ResidentPartition::Ballot);
        let (_, ordinary_queued) = counts(ResidentPartition::Ordinary);
        assert_eq!(
            ballots,
            self.txs
                .iter()
                .filter(|entry| {
                    ResidentPartition::of(entry.value().as_accepted()) == ResidentPartition::Ballot
                })
                .count(),
            "the ballot partition's counter must match its tracked residents"
        );
        assert_eq!(
            ballots,
            self.pending_ballots.lock().len(),
            "every resident ballot holds its identity in the partition index"
        );
        let index = self.pending_order.lock();
        assert_eq!(
            ordinary_queued + ballots_queued,
            index.len(),
            "queued transaction counters must match the admission FIFO"
        );
        assert_eq!(
            ballots_queued,
            index
                .entries()
                .iter()
                .filter(|(_, entry)| entry.partition == ResidentPartition::Ballot)
                .count(),
            "the ballot partition's queued counter must match its FIFO entries"
        );
        assert_eq!(
            index.len(),
            self.txs.len(),
            "every tracked transaction owns exactly one admission FIFO entry"
        );
        assert_eq!(index.frame_len(), index.len(), "one frame digest per entry");
        assert!(
            index.expiry_len() <= index.len(),
            "the expiry index never outgrows the resident inputs"
        );
        for (incarnation, entry) in index.entries() {
            let tracked = self
                .txs
                .get(&entry.hash)
                .expect("admission FIFO entry belongs to a tracked transaction");
            assert_eq!(tracked.incarnation(), incarnation);
            assert_eq!(
                entry.partition,
                ResidentPartition::of(tracked.as_accepted()),
                "the FIFO entry records its resident's partition"
            );
            assert_eq!(
                entry.frame,
                Self::entrypoint_frame_digest(tracked.as_accepted()),
                "the FIFO entry retains the exact canonical frame digest"
            );
        }
    }
    fn decrement_atomic_count(counter: &AtomicUsize, name: &str) {
        let mut current = counter.load(Ordering::Relaxed);
        loop {
            debug_assert!(current > 0, "{name} counter underflow");
            if current == 0 {
                return;
            }
            match counter.compare_exchange_weak(
                current,
                current - 1,
                Ordering::Relaxed,
                Ordering::Relaxed,
            ) {
                Ok(_) => return,
                Err(next) => current = next,
            }
        }
    }
    /// Remove expired transactions if the configured sweep interval has elapsed.
    ///
    /// A zero interval disables throttling, not reclamation: every caller runs a
    /// bounded sweep. This keeps the queue live for an explicit zero-duration
    /// configuration instead of turning the TTL mechanism off.
    pub(crate) fn cull_expired_entries_if_due(&self) -> usize {
        let interval_ms = Self::duration_to_millis(self.expired_cull_interval);
        let now = self.time_source.get_unix_time();
        if interval_ms != 0 {
            let now_ms = Self::duration_to_millis(now);
            let last_ms = self.last_expired_cull_ms.load(Ordering::Relaxed);
            if now_ms.saturating_sub(last_ms) < interval_ms {
                return 0;
            }
            self.last_expired_cull_ms.store(now_ms, Ordering::Relaxed);
        }
        self.cull_expired_entries(now)
    }
    fn duration_to_millis(duration: Duration) -> u64 {
        u64::try_from(duration.as_millis()).unwrap_or(u64::MAX)
    }
    fn validation_timestamp_ms(&self, tx: &AcceptedTransaction<'_>) -> u64 {
        Self::duration_to_millis(
            tx.validation_time()
                .unwrap_or_else(|| self.time_source.get_unix_time()),
        )
    }
    fn pressure_age_budget_ms_from_block_time(block_time: Duration) -> u64 {
        Self::duration_to_millis(block_time)
            .saturating_mul(3)
            .clamp(
                QUEUE_PRESSURE_MIN_AGE_BUDGET_MS,
                QUEUE_PRESSURE_MAX_AGE_BUDGET_MS,
            )
    }
    fn default_pressure_age_budget_ms() -> u64 {
        Self::pressure_age_budget_ms_from_block_time(
            iroha_data_model::parameter::system::SumeragiParameters::default().block_cadence(),
        )
    }
    fn oldest_queued_tx_age_ms(&self) -> u64 {
        // Ballots wait for their own window and block budget. Only ordinary residents
        // contribute to ordinary age pressure.
        let Some(enqueued_at_ms) = self
            .pending_order
            .lock()
            .ordinary_front()
            .map(|entry| entry.enqueued_at_ms)
        else {
            return 0;
        };
        Self::duration_to_millis(self.time_source.get_unix_time()).saturating_sub(enqueued_at_ms)
    }
    /// Count and minimum byte pressure for a nonempty ordinary submission.
    /// One more input tests the same limits as the coarse watch.
    fn ordinary_capacity_saturation(
        &self,
        tracked: usize,
        retained_bytes: u64,
        incoming: NonZeroUsize,
    ) -> (bool, bool) {
        let count = self.admission_faulted()
            || incoming.get() > self.capacity.get().saturating_sub(tracked);
        let byte_floor = Self::retained_byte_cost_floor_for_transactions(incoming.get());
        let bytes = retained_bytes.saturating_add(byte_floor) > self.max_retained_bytes.get();
        (count, bytes)
    }
    /// The ordinary queue's pressure, from the resident ledger's ordinary counters. The
    /// ballot partition has its own count and byte budget: no ballot is in these counts.
    fn ordinary_pressure_snapshot(&self) -> QueuePressureSnapshot {
        let tracked_tx_count = self.ordinary_active_len();
        let queued_tx_count = self.ordinary_queued_len();
        let retained_bytes = self.ordinary_retained_bytes();
        let max_retained_bytes = self.max_retained_bytes;
        // An empty ordinary queue has no age, even if ballots still occupy the FIFO.
        // Avoid waiting on a writer and reporting the age of a later enqueue.
        let oldest_queued_tx_age_ms = if queued_tx_count == 0 {
            0
        } else {
            self.oldest_queued_tx_age_ms()
        };
        let (saturated_by_count, saturated_by_bytes) =
            self.ordinary_capacity_saturation(tracked_tx_count, retained_bytes, NonZeroUsize::MIN);
        let age_budget_ms = self.pressure_age_budget_ms.load(Ordering::Relaxed);
        let saturated_by_age =
            queued_tx_count > 0 && oldest_queued_tx_age_ms >= age_budget_ms && age_budget_ms > 0;
        QueuePressureSnapshot {
            tracked_tx_count,
            queued_tx_count,
            capacity: self.capacity,
            retained_bytes,
            max_retained_bytes,
            oldest_queued_tx_age_ms,
            saturated_by_count,
            saturated_by_bytes,
            saturated_by_age,
        }
    }
    fn refresh_backpressure_state(&self, telemetry: Option<&StateTelemetry>) -> BackpressureState {
        // An installed ledger samples its own atomic counters under the watch
        // fence. Only telemetry or a cold queue needs the richer snapshot.
        // Retain the second ledger observation after a concurrent first push.
        let snapshot = (telemetry.is_some() || self.resident_accounting.get().is_none())
            .then(|| self.ordinary_pressure_snapshot());
        let state = self.resident_accounting.get().map_or_else(
            || {
                let state = snapshot
                    .expect("an installed resident ledger is never removed")
                    .into_backpressure();
                let _ = self.backpressure_tx.send_if_modified(|current| {
                    if *current == state {
                        false
                    } else {
                        *current = state;
                        true
                    }
                });
                state
            },
            |ledger| {
                ledger
                    .faulted
                    .store(self.admission_faulted(), Ordering::Release);
                ledger.publish_backpressure()
            },
        );
        #[cfg(feature = "telemetry")]
        if let (Some(tel), Some(snapshot)) = (telemetry, snapshot) {
            crate::telemetry::record_state_tx_queue_backpressure(
                tel,
                (snapshot.queued_tx_count as u64, self.capacity.get() as u64),
                (snapshot.retained_bytes, snapshot.max_retained_bytes.get()),
                (
                    snapshot.saturated_by_count,
                    snapshot.saturated_by_bytes,
                    snapshot.saturated_by_age,
                ),
                snapshot.oldest_queued_tx_age_ms,
            );
        }
        state
    }
    /// Remove up to `expired_cull_batch` expired inputs, earliest deadline first.
    ///
    /// The deadline index visits only inputs that are already due, so a sweep costs
    /// `O(k log n)` for `k` reclaimed inputs and never rescans live work.
    fn cull_expired_entries(&self, now: Duration) -> usize {
        self.with_resident_refunds(
            || {
                let due = self
                    .pending_order
                    .lock()
                    .expired(now, self.expired_cull_batch.get());
                let mut notifications = Vec::new();
                let mut removed = 0;
                for (incarnation, hash) in due {
                    let resident = self.txs.get(&hash).map(|tx| tx.incarnation());
                    debug_assert_eq!(
                        resident,
                        Some(incarnation),
                        "every expiry entry belongs to its resident admission"
                    );
                    if resident != Some(incarnation) {
                        // Never reclaim a different admission of the same identity.
                        self.remove_pending_order_locked(incarnation);
                        continue;
                    }
                    debug_assert!(
                        self.txs
                            .get(&hash)
                            .is_some_and(|tx| self.is_expired_at(tx.as_accepted(), now)),
                        "the expiry index and the expiry predicate share one deadline"
                    );
                    let route = self
                        .routing_plans
                        .get(&hash)
                        .map(|plan| plan.coordinator_route());
                    if let Some(tx) = self.remove_pending_hash_locked(hash, None) {
                        removed += 1;
                        if let (Some(route), Some(hash)) = (
                            route,
                            crate::tx::exact_signed_transaction_hash(tx.as_accepted().entrypoint()),
                        ) {
                            notifications.push(TransactionEvent {
                                hash,
                                block_height: None,
                                lane_id: route.lane_id,
                                dataspace_id: route.dataspace_id,
                                status: TransactionStatus::Expired,
                            });
                        }
                    }
                }
                (removed, notifications)
            },
            |(removed, notifications)| {
                for event in notifications {
                    let _ = self.events_sender.send(event.into());
                }
                if removed > 0 {
                    self.publish_backpressure_state(None);
                }
                removed
            },
        )
    }
    fn decrease_per_user_tx_count(&self, account_id: &AccountId) {
        let Entry::Occupied(mut occupied) = self.txs_per_user.entry(account_id.clone()) else {
            warn!(
                %account_id,
                "per-user transaction count was already absent during queue removal"
            );
            return;
        };
        let count = occupied.get_mut();
        if *count > 1 {
            *count -= 1;
        } else {
            occupied.remove_entry();
        }
    }
    fn queued_tx_count_for_user(&self, account_id: &AccountId) -> usize {
        self.txs_per_user
            .get(account_id)
            .map_or(0, |count| *count.value())
    }
    fn increment_per_user_tx_count(&self, account_id: AccountId) {
        self.txs_per_user
            .entry(account_id)
            .and_modify(|count| *count = count.saturating_add(1))
            .or_insert(1);
    }
    #[cfg_attr(not(feature = "telemetry"), allow(unused_variables))]
    fn publish_backpressure_state(&self, telemetry: Option<&StateTelemetry>) {
        let _ = self.refresh_backpressure_state(telemetry);
    }
    /// Preserve the admitted quote across route refresh. Missing metadata is an accepted-work
    /// invariant, never a zero-cost input or permission to decode/reprice for telemetry.
    fn admitted_proposal_gas_cost(
        &self,
        hash: &EntrypointHash,
    ) -> Result<u64, crate::execution_attempt::ExecutionDeferred> {
        self.admitted_gas(hash)
            .ok_or_else(|| ivm::error::ExecutionDeferral::LocalInvariantViolation.into())
    }
    /// The gas at which the queue admitted a transaction ([`Self::compute_proposal_gas_cost`]),
    /// or `None` once the transaction has left the queue.
    pub(crate) fn admitted_gas(&self, hash: &EntrypointHash) -> Option<u64> {
        self.tx_gas_cost.get(hash).map(|cost| *cost)
    }
    #[cfg(feature = "telemetry")]
    fn record_teu_enqueue_locked(&self, hash: EntrypointHash, info: TxTeuInfo) {
        self.tx_teu.insert(hash, info);
        self.lane_teu_pending
            .entry(info.lane_id)
            .and_modify(|agg| {
                agg.teu = agg.teu.saturating_add(info.teu);
                agg.tx_count += 1;
            })
            .or_insert(PendingTeu {
                teu: info.teu,
                tx_count: 1,
            });
        self.dataspace_teu_pending
            .entry((info.lane_id, info.dataspace_id))
            .and_modify(|agg| {
                agg.teu = agg.teu.saturating_add(info.teu);
                agg.tx_count += 1;
            })
            .or_insert(PendingTeu {
                teu: info.teu,
                tx_count: 1,
            });
    }
    #[cfg(feature = "telemetry")]
    fn record_teu_dequeue(
        &self,
        hash: &EntrypointHash,
        telemetry: Option<&mut DequeueTelemetry<'_>>,
    ) {
        let Some((_, info)) = self.tx_teu.remove(hash) else {
            return;
        };
        if let Entry::Occupied(mut occ) = self.lane_teu_pending.entry(info.lane_id) {
            let agg = occ.get_mut();
            agg.teu = agg.teu.saturating_sub(info.teu);
            agg.tx_count = agg.tx_count.saturating_sub(1);
        }
        if let Entry::Occupied(mut occ) = self
            .dataspace_teu_pending
            .entry((info.lane_id, info.dataspace_id))
        {
            let agg = occ.get_mut();
            agg.teu = agg.teu.saturating_sub(info.teu);
            agg.tx_count = agg.tx_count.saturating_sub(1);
        }
        self.publish_teu_backlog_metric_keys(
            telemetry,
            [info.lane_id],
            [(info.lane_id, info.dataspace_id)],
        );
    }
    /// Republish the TEU backlog gauges once after a batch of admissions that deferred them
    /// ([`TeuBacklogPublication::AfterBatch`]). Admission decisions never read these gauges.
    pub(crate) fn publish_teu_backlog_with_state(&self, state: &State) {
        #[cfg(feature = "telemetry")]
        self.publish_teu_backlog_metrics(Some(&state.telemetry));
        #[cfg(not(feature = "telemetry"))]
        let _ = state;
    }
    #[cfg(feature = "telemetry")]
    fn publish_teu_backlog_metrics(&self, telemetry: Option<&crate::telemetry::StateTelemetry>) {
        let Some(telemetry) = telemetry else {
            return;
        };
        let lane_snapshot: Vec<(LaneId, PendingTeu)> = self
            .lane_teu_pending
            .iter()
            .map(|entry| (*entry.key(), *entry.value()))
            .collect();
        for (lane_id, aggregate) in lane_snapshot {
            let limits = self.nexus_limits.read().for_lane(lane_id);
            let committed = aggregate.teu.min(limits.teu_capacity);
            let headroom = limits.teu_capacity.saturating_sub(committed);
            telemetry.record_nexus_scheduler_lane_teu(
                lane_id,
                LaneTeuGaugeUpdate {
                    capacity: limits.teu_capacity,
                    committed,
                    buckets: NexusLaneTeuBuckets {
                        floor: 0,
                        headroom,
                        must_serve: 0,
                        circuit_breaker: 0,
                    },
                    trigger_level: 0,
                    starvation_bound_slots: limits.starvation_bound_slots,
                },
            );
        }
        let dataspace_snapshot: Vec<((LaneId, DataSpaceId), PendingTeu)> = self
            .dataspace_teu_pending
            .iter()
            .map(|entry| (*entry.key(), *entry.value()))
            .collect();
        for ((lane_id, dataspace_id), aggregate) in dataspace_snapshot {
            telemetry.record_nexus_scheduler_dataspace_teu(
                lane_id,
                dataspace_id,
                DataspaceTeuGaugeUpdate {
                    backlog: aggregate.teu,
                    age_slots: 0,
                    virtual_finish: 0,
                },
            );
        }
    }
    #[cfg(feature = "telemetry")]
    fn publish_teu_backlog_metric_keys(
        &self,
        batch: Option<&mut DequeueTelemetry<'_>>,
        lanes: impl IntoIterator<Item = LaneId>,
        dataspaces: impl IntoIterator<Item = (LaneId, DataSpaceId)>,
    ) {
        let Some(batch) = batch else {
            return;
        };
        let telemetry = batch.telemetry;
        for lane_id in lanes {
            let aggregate = self
                .lane_teu_pending
                .get(&lane_id)
                .map(|entry| *entry.value())
                .unwrap_or_default();
            let limits = self.nexus_limits.read().for_lane(lane_id);
            let committed = aggregate.teu.min(limits.teu_capacity);
            let headroom = limits.teu_capacity.saturating_sub(committed);
            telemetry.record_nexus_scheduler_lane_teu_cached(
                lane_id,
                LaneTeuGaugeUpdate {
                    capacity: limits.teu_capacity,
                    committed,
                    buckets: NexusLaneTeuBuckets {
                        floor: 0,
                        headroom,
                        must_serve: 0,
                        circuit_breaker: 0,
                    },
                    trigger_level: 0,
                    starvation_bound_slots: limits.starvation_bound_slots,
                },
                &mut batch.headroom,
            );
        }
        for (lane_id, dataspace_id) in dataspaces {
            let aggregate = self
                .dataspace_teu_pending
                .get(&(lane_id, dataspace_id))
                .map(|entry| *entry.value())
                .unwrap_or_default();
            telemetry.record_nexus_scheduler_dataspace_teu(
                lane_id,
                dataspace_id,
                DataspaceTeuGaugeUpdate {
                    backlog: aggregate.teu,
                    age_slots: 0,
                    virtual_finish: 0,
                },
            );
        }
    }
    #[cfg(not(feature = "telemetry"))]
    #[allow(dead_code)]
    fn publish_teu_backlog_metrics(&self, _telemetry: Option<&()>) {
        let _ = self;
    }
    fn revalidate_pending_transactions(
        &self,
        _router: &Arc<dyn LaneRouter>,
        view: &StateView<'_>,
        lane_catalog: &LaneCatalog,
        dataspace_catalog: &DataSpaceCatalog,
        _routing_generation_unchanged: bool,
    ) {
        // Preserve Nexus-before-Queue acquisition, then retain that same Nexus
        // guard through the after-unlock actions inside the original refund scope.
        let revalidation = self.nexus_revalidation_lock.lock();
        self.with_resident_refunds(
            || {
                let revalidation = revalidation;
                let nexus =
                    nexus_with_route_catalogs(view.nexus(), lane_catalog, dataspace_catalog);
                let height = state_view_height_for_routing(view);
                let tracked = self
                    .txs
                    .iter()
                    .map(|entry| *entry.key())
                    .collect::<Vec<_>>();
                let mut fault = None;
                for hash in tracked {
                    let Some(tx) = self.txs.get(&hash).map(|entry| entry.value().clone()) else {
                        continue;
                    };
                    if tx.is_in_blockchain(view) || self.is_expired(tx.as_accepted()) {
                        self.remove_pending_hash_locked(hash, None);
                        continue;
                    }
                    // This pass holds the mutation fence, so `tx` is the resident admission.
                    match self
                        .queued_routing_owner_locked(hash, &tx)
                        .and_then(|resident| {
                            if resident {
                                self.fresh_queued_routing_plan(&tx, view, &nexus, height)
                            } else {
                                Err(RoutingResolveError::StaleRoutingPlan)
                            }
                        }) {
                        Ok(plan) => {
                            let admitted_gas = match self.admitted_proposal_gas_cost(&hash) {
                                Ok(cost) => cost,
                                Err(original) => {
                                    fault.get_or_insert((
                                        hash,
                                        RoutingResolveError::Deferred(original),
                                    ));
                                    continue;
                                }
                            };
                            #[cfg(not(feature = "telemetry"))]
                            let _ = admitted_gas;
                            #[cfg(feature = "telemetry")]
                            {
                                let route = plan.coordinator_route();
                                self.record_teu_dequeue(&hash, None);
                                self.record_teu_enqueue_locked(
                                    hash,
                                    TxTeuInfo {
                                        lane_id: route.lane_id,
                                        dataspace_id: route.dataspace_id,
                                        teu: admitted_gas,
                                    },
                                );
                            }
                            self.routing_plans.insert(hash, plan);
                        }
                        Err(
                            RoutingResolveError::OrdinaryRouteUnavailable { .. }
                            | RoutingResolveError::Deferred(_),
                        ) => {}
                        Err(error) => {
                            fault.get_or_insert((hash, error));
                        }
                    }
                }
                (fault, revalidation)
            },
            |(fault, _revalidation)| {
                if let Some((hash, reason)) = fault {
                    self.mark_accepted_work_validation_fault(
                        hash,
                        "nexus_reconfiguration",
                        &reason,
                        None,
                    );
                    return;
                }
                #[cfg(feature = "telemetry")]
                self.publish_teu_backlog_metrics(Some(view.telemetry));
            },
        )
    }
    #[cfg_attr(not(feature = "telemetry"), allow(unused_variables))]
    fn revalidate_pending_transactions_with_state(
        &self,
        router: &Arc<dyn LaneRouter>,
        state: &State,
        lane_catalog: &LaneCatalog,
        dataspace_catalog: &DataSpaceCatalog,
        routing_generation_unchanged: bool,
    ) {
        let state_view = state.view();
        self.revalidate_pending_transactions(
            router,
            &state_view,
            lane_catalog,
            dataspace_catalog,
            routing_generation_unchanged,
        );
    }
    /// Expose a handle for observing queue load.
    #[must_use]
    pub fn backpressure_handle(&self) -> BackpressureHandle {
        BackpressureHandle {
            rx: self.backpressure_tx.subscribe(),
        }
    }
    /// Snapshot current load without subscribing to updates.
    #[must_use]
    pub fn current_backpressure(&self) -> BackpressureState {
        self.refresh_backpressure_state(None)
    }
    /// Compute the richer queue pressure snapshot of the ordinary queue without subscribing
    /// to the watch channel.
    #[must_use]
    pub fn pressure_snapshot(&self) -> QueuePressureSnapshot {
        self.ordinary_pressure_snapshot()
    }
    /// Refresh the age threshold and the count/byte watch without requesting
    /// an age measurement. A subsequent rich snapshot uses this threshold.
    pub fn refresh_pressure_budget(&self, block_time: Duration) {
        let budget_ms = Self::pressure_age_budget_ms_from_block_time(block_time);
        self.pressure_age_budget_ms
            .store(budget_ms, Ordering::Relaxed);
        self.refresh_backpressure_state(None);
    }
    /// Refresh the queue age budget from the effective block time and return
    /// the latest pressure snapshot.
    #[must_use]
    pub fn refresh_pressure_budget_from_block_time(
        &self,
        block_time: Duration,
    ) -> QueuePressureSnapshot {
        self.refresh_pressure_budget(block_time);
        self.pressure_snapshot()
    }
    /// Refresh the same age budget and watch as a full pressure observation, then
    /// check ordinary admission using only count and byte counters. Age is a
    /// diagnostic and does not require locking or scanning the FIFO here.
    /// Actual admission still charges the complete input under the queue writer.
    ///
    /// # Errors
    /// Returns the saturated state when the incoming floor exceeds capacity
    /// or the admission index is faulted.
    pub fn check_ingress_capacity(
        &self,
        block_time: Duration,
        incoming: NonZeroUsize,
    ) -> Result<(), BackpressureState> {
        self.refresh_pressure_budget(block_time);
        let tracked = self.ordinary_active_len();
        let queued = self.ordinary_queued_len();
        let retained_bytes = self.ordinary_retained_bytes();
        let (saturated_by_count, saturated_by_bytes) =
            self.ordinary_capacity_saturation(tracked, retained_bytes, incoming);
        if !saturated_by_count && !saturated_by_bytes {
            return Ok(());
        }
        iroha_logger::debug!(
            incoming_tx_count = incoming.get(),
            queued,
            tracked,
            capacity = self.capacity.get(),
            retained_bytes,
            max_retained_bytes = self.max_retained_bytes.get(),
            saturated_by_count,
            saturated_by_bytes,
            "rejecting transaction ingress before admission because queue capacity is saturated"
        );
        Err(BackpressureState::Saturated {
            queued,
            capacity: self.capacity,
        })
    }
    /// Set the age budget used by queue pressure snapshots in tests.
    #[cfg(any(test, feature = "iroha-core-tests"))]
    pub fn set_pressure_age_budget_for_tests(&self, budget: Duration) -> QueuePressureSnapshot {
        self.pressure_age_budget_ms
            .store(Self::duration_to_millis(budget), Ordering::Relaxed);
        self.refresh_backpressure_state(None);
        self.pressure_snapshot()
    }
    /// Backdate queued transaction residence timestamps in tests.
    ///
    /// FIFO order is kept; sealed-commitment expiry deadlines follow the rebased admission
    /// timestamp exactly as admission derives them.
    #[cfg(any(test, feature = "iroha-core-tests"))]
    pub fn backdate_queued_transactions_for_tests(&self, age: Duration) -> QueuePressureSnapshot {
        let now_ms = Self::duration_to_millis(self.time_source.get_unix_time());
        let enqueued_at_ms = now_ms.saturating_sub(Self::duration_to_millis(age));
        {
            let _guard = self.push_remove_lock.lock();
            self.pending_order.lock().rebase(|entry| {
                self.tx_enqueued_at_ms.insert(entry.hash, enqueued_at_ms);
                let expires_at = self.txs.get(&entry.hash).map_or(entry.expires_at, |tx| {
                    self.expiry_deadline_with_enqueue_timestamp(
                        tx.as_accepted(),
                        Some(enqueued_at_ms),
                    )
                });
                (enqueued_at_ms, expires_at)
            });
        }
        self.refresh_backpressure_state(None);
        self.pressure_snapshot()
    }
    fn router_for_nexus(
        nexus: &Nexus,
        lane_catalog: &LaneCatalog,
        dataspace_catalog: &DataSpaceCatalog,
    ) -> Arc<dyn LaneRouter> {
        Arc::new(ConfigLaneRouter::new(
            nexus.routing_policy.clone(),
            dataspace_catalog.clone(),
            lane_catalog.clone(),
        ))
    }
    fn nexus_routing_matches(&self, nexus: &Nexus) -> bool {
        *self.routing_policy.read() == nexus.routing_policy
            && self.lane_catalog.read().as_ref() == &nexus.lane_catalog
            && self.dataspace_catalog.read().as_ref() == &nexus.dataspace_catalog
            && self.nexus_limits.read().matches_policy(
                QueueLimits::fallback_from_nexus(nexus),
                nexus.lane_catalog.lanes(),
            )
    }
    /// Align cached Nexus metadata around an explicitly supplied test router.
    #[cfg(test)]
    pub(crate) fn install_test_router_metadata_for_nexus(&self, nexus: &Nexus) {
        let mut retired = QueuePrivacyRetirements::default();
        let lane_catalog = Arc::new(nexus.lane_catalog.clone());
        let dataspace_catalog = Arc::new(nexus.dataspace_catalog.clone());
        let limits = QueueLimits::from_nexus(nexus);
        let routing_policy = nexus.routing_policy.clone();
        let guard = self.lane_manifests.write();
        let registry = Arc::new(guard.rebind(&lane_catalog, &nexus.governance));
        assert!(
            registry
                .iter_statuses()
                .all(|status| status.privacy_commitments.is_empty()),
            "constructor metadata helper requires an empty privacy graph; install a funded fixture explicitly"
        );
        let prepared = PreparedQueueManifestDiagnostics::new(&guard, &registry);
        self.publish_lane_manifest_projection(
            guard,
            prepared,
            LanePrivacyRegistry::empty(),
            &mut retired,
        );
        *self.nexus_limits.write() = limits;
        *self.lane_catalog.write() = lane_catalog;
        *self.dataspace_catalog.write() = dataspace_catalog;
        *self.routing_policy.write() = routing_policy;
    }
    /// Ensure the queue router and cached catalogs match the committed Nexus state.
    ///
    /// Proposal leaders use cached queue routing to build block execution contexts, while
    /// validators recompute those contexts from committed state. This guard keeps those two
    /// surfaces aligned even after startup replay or runtime Nexus updates.
    ///
    /// # Errors
    /// Returns the original State pool refusal before changing accepted routing,
    /// manifest, privacy, or admission-cache owners.
    pub fn reconfigure_nexus_with_state_if_needed(
        &self,
        nexus: &Nexus,
        state: &State,
        lane_compliance: Option<Arc<LaneComplianceEngine>>,
    ) -> Result<bool, crate::execution_attempt::ExecutionDeferred> {
        if self.nexus_routing_matches(nexus) {
            return Ok(false);
        }
        self.reconfigure_nexus_with_state(nexus, state, lane_compliance)?;
        Ok(true)
    }
    /// Returns the queue capacity limits enforced when admitting transactions.
    #[must_use]
    pub fn queue_limits(&self) -> QueueLimits {
        self.nexus_limits.read().clone()
    }
    /// Return the currently configured lane compliance engine, if any.
    #[must_use]
    pub fn lane_compliance_engine(&self) -> Option<Arc<LaneComplianceEngine>> {
        self.lane_compliance.read().clone()
    }
    /// Refresh router configuration, limits, manifests, and telemetry after a Nexus catalog
    /// update. Certified plans retain their exact route; Ordinary input is rerouted from State.
    ///
    /// # Errors
    /// Returns the original State pool refusal before changing accepted routing,
    /// manifest, privacy, or admission-cache owners.
    pub fn reconfigure_nexus(
        &self,
        nexus: &Nexus,
        state_view: &StateView<'_>,
        lane_compliance: Option<Arc<LaneComplianceEngine>>,
    ) -> Result<(), crate::execution_attempt::ExecutionDeferred> {
        let mut retired = QueuePrivacyRetirements::default();
        self.reconfigure_nexus_retaining_privacy(nexus, state_view, lane_compliance, &mut retired)
    }
    fn reconfigure_nexus_retaining_privacy(
        &self,
        nexus: &Nexus,
        state_view: &StateView<'_>,
        lane_compliance: Option<Arc<LaneComplianceEngine>>,
        retired: &mut QueuePrivacyRetirements,
    ) -> Result<(), crate::execution_attempt::ExecutionDeferred> {
        let budget = state_view.execution_budget();
        budget.with_deferred_refund_notifications(|_| {
        let routing_generation_unchanged = self.nexus_routing_matches(nexus);
        let lane_catalog = Arc::new(nexus.lane_catalog.clone());
        let dataspace_catalog = Arc::new(nexus.dataspace_catalog.clone());
        let router = Self::router_for_nexus(nexus, &lane_catalog, &dataspace_catalog);
        // State owns the installed consensus policy. A Queue cache may lag
        // startup replay or committed lifecycle publication and cannot supply
        // authority for this refresh.
        let registry = Arc::new(
            state_view
                .lane_manifests
                .rebind(&lane_catalog, &nexus.governance),
        );
        if let Err(err) = registry.validate_active_coverage_for_catalog(&lane_catalog) {
            iroha_logger::warn!(
                reason = %err,
                "rebound lane-manifest snapshot is incomplete; affected ingress remains fail-closed"
            );
        }
        // Publish fail-closed manifest semantics before exposing new routes.
        let limits = QueueLimits::from_nexus(nexus);
        let routing_policy = nexus.routing_policy.clone();
        let guard = self.lane_manifests.write();
        let prepared = PreparedQueueManifestDiagnostics::new(&guard, &registry);
        let privacy = LanePrivacyRegistry::try_from_manifest_registry(&registry, &budget)?;
        self.publish_lane_manifest_projection(guard, prepared, privacy, retired);
        *self.router.write() = Arc::clone(&router);
        *self.nexus_limits.write() = limits;
        *self.lane_catalog.write() = Arc::clone(&lane_catalog);
        *self.dataspace_catalog.write() = Arc::clone(&dataspace_catalog);
        *self.routing_policy.write() = routing_policy;
        *self.lane_compliance.write() = lane_compliance;
        #[cfg(feature = "telemetry")]
        {
            state_view
                .telemetry
                .set_nexus_catalogs(&lane_catalog, &dataspace_catalog);
        }
        self.revalidate_pending_transactions(
            &router,
            state_view,
            &lane_catalog,
            &dataspace_catalog,
            routing_generation_unchanged,
        );
        Ok(())
        })
    }
    /// Refresh router configuration, limits, manifests, and telemetry after a Nexus catalog
    /// update. Certified plans retain their exact route; Ordinary input is rerouted from State.
    ///
    /// # Errors
    /// Returns the original State pool refusal before changing accepted routing,
    /// manifest, privacy, or admission-cache owners.
    pub fn reconfigure_nexus_with_state(
        &self,
        nexus: &Nexus,
        state: &State,
        lane_compliance: Option<Arc<LaneComplianceEngine>>,
    ) -> Result<(), crate::execution_attempt::ExecutionDeferred> {
        let mut retired = QueuePrivacyRetirements::default();
        self.reconfigure_nexus_with_state_retaining_privacy(
            nexus,
            state,
            lane_compliance,
            &mut retired,
        )
    }
    fn reconfigure_nexus_with_state_retaining_privacy(
        &self,
        nexus: &Nexus,
        state: &State,
        lane_compliance: Option<Arc<LaneComplianceEngine>>,
        retired: &mut QueuePrivacyRetirements,
    ) -> Result<(), crate::execution_attempt::ExecutionDeferred> {
        let budget = state.ivm_execution_budget();
        budget.with_deferred_refund_notifications(|_| {
        let routing_generation_unchanged = self.nexus_routing_matches(nexus);
        let lane_catalog = Arc::new(nexus.lane_catalog.clone());
        let dataspace_catalog = Arc::new(nexus.dataspace_catalog.clone());
        let router = Self::router_for_nexus(nexus, &lane_catalog, &dataspace_catalog);
        // State owns the installed consensus policy. Rebinding a stale Queue
        // cache here could erase or resurrect validator authority after Apply.
        let registry = Arc::new(
            state
                .lane_manifests
                .read()
                .rebind(&lane_catalog, &nexus.governance),
        );
        if let Err(err) = registry.validate_active_coverage_for_catalog(&lane_catalog) {
            iroha_logger::warn!(
                reason = %err,
                "rebound lane-manifest snapshot is incomplete; affected ingress remains fail-closed"
            );
        }
        // Refresh the Queue projection before routing. Only explicit manifest
        // installation or an authenticated lifecycle may publish State policy.
        let limits = QueueLimits::from_nexus(nexus);
        let routing_policy = nexus.routing_policy.clone();
        let guard = self.lane_manifests.write();
        let prepared = PreparedQueueManifestDiagnostics::new(&guard, &registry);
        let privacy = LanePrivacyRegistry::try_from_manifest_registry(&registry, &budget)?;
        self.publish_lane_manifest_projection(guard, prepared, privacy, retired);
        *self.router.write() = Arc::clone(&router);
        *self.nexus_limits.write() = limits;
        *self.lane_catalog.write() = Arc::clone(&lane_catalog);
        *self.dataspace_catalog.write() = Arc::clone(&dataspace_catalog);
        *self.routing_policy.write() = routing_policy;
        *self.lane_compliance.write() = lane_compliance;
        #[cfg(feature = "telemetry")]
        {
            state
                .metrics()
                .set_nexus_catalogs(&lane_catalog, &dataspace_catalog);
        }
        self.revalidate_pending_transactions_with_state(
            &router,
            state,
            &lane_catalog,
            &dataspace_catalog,
            routing_generation_unchanged,
        );
        Ok(())
        })
    }
    /// Apply a lane lifecycle plan to the WSV and refresh queue routing/limits.
    ///
    /// This helper keeps queue routing, manifests, and telemetry aligned with
    /// the latest Nexus catalogs after lanes are added or retired at runtime.
    ///
    /// # Errors
    /// Returns an error if updating the lane lifecycle or reconfiguring Nexus metadata fails.
    #[cfg(test)]
    pub(crate) fn apply_lane_lifecycle(
        &self,
        state: &mut State,
        plan: &LaneLifecyclePlan,
    ) -> Result<(), LaneLifecycleError> {
        let lane_compliance = self.lane_compliance.read().clone();
        state.apply_lane_lifecycle(plan)?;
        let nexus = state.nexus_snapshot();
        self.reconfigure_nexus_with_state(&nexus, state, lane_compliance)
            .map_err(LaneLifecycleError::ParameterDeferred)?;
        Ok(())
    }
}
#[cfg(test)]
/// Test helpers and cases for `Queue` and related logic.
pub mod tests {
    #[allow(unused_imports)]
    use super::*;
    use crate::state::StateReadOnlyWithTransactions as _;
    use crate::{
        block::ValidBlock,
        compliance::LaneComplianceEngine,
        governance::manifest::{
            GovernanceHooks, GovernanceRules, LaneManifestRegistry, LaneManifestStatus,
            RuntimeUpgradeHook,
        },
        kura::Kura,
        nexus::space_directory::{
            SpaceDirectoryManifestRecord, SpaceDirectoryManifestSet, UaidDataspaceBindings,
        },
        query::store::LiveQueryStore,
        state::{State, World},
    };
    use iroha_config::{
        base::WithOrigin,
        parameters::{
            actual::{Kura as KuraConfig, LaneRoutingMatcher, LaneRoutingRule},
            defaults::kura as kura_defaults,
        },
    };
    use iroha_crypto::{
        Algorithm, Hash, KeyPair, MerkleProof,
        privacy::{LaneCommitmentId, LanePrivacyCommitment, MerkleCommitment, MerkleWitness},
    };
    use iroha_data_model::{
        account::{AccountDetails, AccountValue},
        block::SignedBlock,
        events::pipeline::PipelineEventBox,
        nexus::{
            AUTOSCALE_META_CREATED_HEIGHT, AUTOSCALE_META_MANAGED, AssetPermissionManifest,
            AuditControls, DataSpaceCatalog, DataSpaceMetadata, JurisdictionSet, LaneCatalog,
            LaneCompliancePolicy, LaneCompliancePolicyId, LaneComplianceRule, LaneConfig,
            LaneLifecyclePlan, LanePrivacyMerkleWitness, LanePrivacyProof, LanePrivacyWitness,
            LaneSchedulerPolicy, ManifestVersion, ParticipantSelector,
        },
        parameter::TransactionParameters,
        prelude::*,
        proof::{ProofAttachment, ProofBox},
        transaction::signed::{
            SealedTransactionCommitmentPayload, SealedTransactionReveal,
            SignedSealedTransactionCommitment, compute_sealed_transaction_commitment,
        },
    };
    use iroha_executor_data_model::isi::multisig::MultisigPropose;
    use iroha_logger::Level;
    use iroha_model_base::domain::DomainId;
    use iroha_model_base::metadata::Metadata;
    use iroha_model_base::name::Name;
    use iroha_model_base::{topology::DataSpaceId, topology::LaneId};
    use iroha_primitives::json::Json;
    use iroha_primitives::nonzero;
    use iroha_schema::Ident;
    #[cfg(feature = "telemetry")]
    use iroha_telemetry::metrics::Metrics;
    use iroha_test_samples::{ALICE_KEYPAIR, gen_account_in};
    use mv::storage::StorageReadOnly;
    use std::{
        borrow::Cow,
        collections::{BTreeMap, BTreeSet},
        fs,
        num::{NonZeroU32, NonZeroU64, NonZeroUsize},
        path::PathBuf,
        sync::{
            Arc,
            atomic::{AtomicU64, Ordering},
        },
        thread,
        time::Duration,
    };
    use tempfile::tempdir;
    static NEXT_TEST_DOMAIN_SUFFIX: AtomicU64 = AtomicU64::new(1);
    #[test]
    fn execution_context_routing_plan_reconstruction_is_exact_and_canonical() {
        let coordinator = RoutingDecision::new(LaneId::new(5), DataSpaceId::new(7));
        let plan = RoutingPlan::native_amx(
            coordinator,
            vec![
                RouteLeg::new(coordinator, RouteLegRole::Participant),
                RouteLeg::new(
                    RoutingDecision::new(LaneId::new(8), DataSpaceId::new(9)),
                    RouteLegRole::Participant,
                ),
            ],
        );
        let entrypoint_hash = HashOf::<TransactionEntrypoint>::from_untyped_unchecked(Hash::new(
            b"canonical execution-context routing plan",
        ));
        let context = execution_context_for_routing_plan(entrypoint_hash, &plan);
        assert_eq!(
            routing_plan_from_execution_context(&context).expect("canonical context plan"),
            plan
        );

        let mut reordered = context.clone();
        reordered.routing_plan_legs.swap(1, 2);
        assert!(routing_plan_from_execution_context(&reordered).is_err());

        let mut repeated_coordinator = context;
        repeated_coordinator.routing_plan_legs[1].role = ExternalExecutionRouteRole::Coordinator;
        assert!(routing_plan_from_execution_context(&repeated_coordinator).is_err());
    }
    #[test]
    fn routing_topology_comparison_ignores_only_lane_selection() {
        let coordinator_dataspace = DataSpaceId::new(7);
        let participant_dataspace = DataSpaceId::new(9);
        let previous = RoutingPlan::native_amx(
            RoutingDecision::new(LaneId::new(5), coordinator_dataspace),
            vec![
                RouteLeg::new(
                    RoutingDecision::new(LaneId::new(5), coordinator_dataspace),
                    RouteLegRole::Participant,
                ),
                RouteLeg::new(
                    RoutingDecision::new(LaneId::new(8), participant_dataspace),
                    RouteLegRole::Participant,
                ),
            ],
        );
        let reconfigured = RoutingPlan::native_amx(
            RoutingDecision::new(LaneId::new(2), coordinator_dataspace),
            vec![
                RouteLeg::new(
                    RoutingDecision::new(LaneId::new(2), coordinator_dataspace),
                    RouteLegRole::Participant,
                ),
                RouteLeg::new(
                    RoutingDecision::new(LaneId::new(3), participant_dataspace),
                    RouteLegRole::Participant,
                ),
            ],
        );
        assert!(routing_plans_have_same_dataspace_role_topology(
            &previous,
            &reconfigured
        ));

        let changed_membership = RoutingPlan::native_amx(
            reconfigured.coordinator_route(),
            vec![
                RouteLeg::new(reconfigured.coordinator_route(), RouteLegRole::Participant),
                RouteLeg::new(
                    RoutingDecision::new(LaneId::new(3), DataSpaceId::new(10)),
                    RouteLegRole::Participant,
                ),
            ],
        );
        assert!(!routing_plans_have_same_dataspace_role_topology(
            &previous,
            &changed_membership
        ));
        assert!(!routing_plans_have_same_dataspace_role_topology(
            &previous,
            &RoutingPlan::single(previous.coordinator_route())
        ));
    }
    fn lane_authority_for_queue_test(
        state: &mut State,
        validator_keys: &[iroha_crypto::KeyPair],
    ) -> Arc<LaneManifestRegistry> {
        let validator_peers = validator_keys
            .iter()
            .map(|key| PeerId::new(key.public_key().clone()))
            .collect::<Vec<_>>();
        let validator_accounts = validator_keys
            .iter()
            .map(|key| AccountId::new(key.public_key().clone()))
            .collect::<Vec<_>>();
        {
            let mut world_block = state.world.block();
            {
                let mut peers = world_block.peers_mut_for_testing().transaction();
                for validator_peer in &validator_peers {
                    if !peers.iter().any(|peer| peer == validator_peer) {
                        peers.push(validator_peer.clone());
                    }
                }
                peers.apply();
            }
            world_block.commit();
        }
        for validator_key in validator_keys {
            let validator_pop = iroha_crypto::bls_normal_pop_prove(validator_key.private_key())
                .expect("deterministic queue manifest validator PoP");
            state.world.register_validator_pop_for_testing(
                validator_key.public_key().clone(),
                validator_pop.clone(),
            );
            let id = crate::state::derive_committee_key_id(validator_key.public_key());
            let record = iroha_data_model::consensus::ConsensusKeyRecord {
                id: id.clone(),
                public_key: validator_key.public_key().clone(),
                pop: Some(validator_pop),
                activation_height: 0,
                expiry_height: None,
                replaces: None,
                status: iroha_data_model::consensus::ConsensusKeyStatus::Active,
            };
            let mut world = state.world.block();
            world.consensus_keys.insert(id.clone(), record.clone());
            let pk = record.public_key.to_string();
            let mut by_pk = world
                .consensus_keys_by_pk
                .get(&pk)
                .cloned()
                .unwrap_or_default();
            if !by_pk.contains(&id) {
                by_pk.push(id);
                world.consensus_keys_by_pk.insert(pk, by_pk);
            }
            world.commit();
        }
        {
            let mut topology = state.commit_topology.block();
            topology.clear();
            topology.extend(validator_peers);
            topology.commit();
        }
        let nexus = state.nexus_snapshot();
        // Queue persistence rebinds the source authority. Keep actual canonical
        // source bytes in the frozen registry instead of telemetry-only statuses.
        let directory = tempfile::tempdir().expect("queue manifest source directory");
        for lane in nexus.lane_catalog.lanes() {
            let manifest = iroha_data_model::nexus::NativeLaneManifestV1 {
                lane: Some(lane.alias.clone()),
                governance: lane.governance.clone(),
                version: Some(iroha_data_model::nexus::NativeLaneManifestV1::VERSION),
                validators: Some(
                    validator_accounts
                        .iter()
                        .zip(validator_keys)
                        .map(|(account, key)| {
                            iroha_data_model::nexus::NativeLaneValidatorBindingV1 {
                                validator: Some(account.to_string()),
                                peer_id: Some(PeerId::new(key.public_key().clone()).to_string()),
                                torii_url: None,
                            }
                        })
                        .collect(),
                ),
                ..iroha_data_model::nexus::NativeLaneManifestV1::default()
            };
            std::fs::write(
                directory
                    .path()
                    .join(format!("{}.manifest.json", lane.alias)),
                norito::json::to_vec(&manifest).expect("encode canonical queue manifest"),
            )
            .expect("write canonical queue manifest source");
        }
        let mut registry_config = nexus.registry.clone();
        registry_config.manifest_directory = Some(directory.path().to_path_buf());
        Arc::new(LaneManifestRegistry::from_config(
            &nexus.lane_catalog,
            &nexus.governance,
            &registry_config,
        ))
    }
    #[test]
    fn queue_lane_authority_retains_frozen_source_and_exact_committee() {
        let mut state = State::new(
            world_with_test_domains(),
            Kura::blank_kura_for_testing(),
            LiveQueryStore::start_test(),
        );
        let manifests = exact_f1_lane_authority_for_queue_test(&mut state, 0x71);
        let nexus = state.nexus_snapshot();
        let rebound = manifests.rebind(&nexus.lane_catalog, &nexus.governance);
        assert_eq!(
            rebound.consensus_policy_digest(),
            manifests.consensus_policy_digest()
        );
        let rules = rebound
            .lane_rules(LaneId::SINGLE)
            .expect("frozen lane rules");
        assert_eq!(rules.validators.len(), 4);
        assert_eq!(rules.validator_bindings.len(), 4);
        assert_eq!(rules.version, 1);
        let status = rebound.status(LaneId::SINGLE).expect("lane source status");
        assert!(
            !status
                .manifest_path
                .as_ref()
                .expect("original source path")
                .exists(),
            "rebinding retains the frozen original after temporary files are removed"
        );
        state.install_lane_manifests_for_testing(&Arc::new(rebound));
        assert_eq!(state.view().commit_topology().len(), 4);
    }

    fn exact_lane_authority_for_queue_test(
        state: &mut State,
        validator_keys: &[iroha_crypto::KeyPair],
    ) -> Arc<LaneManifestRegistry> {
        assert_eq!(
            validator_keys.len(),
            4,
            "the default queue dataspace has f=1 and therefore requires exactly four validators"
        );
        lane_authority_for_queue_test(state, validator_keys)
    }
    fn exact_f1_lane_authority_for_queue_test(
        state: &mut State,
        seed: u8,
    ) -> Arc<LaneManifestRegistry> {
        let validator_keys = (0_u8..4)
            .map(|offset| {
                iroha_crypto::KeyPair::from_seed(
                    vec![seed.wrapping_add(offset); 32],
                    iroha_crypto::Algorithm::BlsNormal,
                )
            })
            .collect::<Vec<_>>();
        exact_lane_authority_for_queue_test(state, &validator_keys)
    }
    fn install_single_validator_topology_for_queue_test(state: &mut State, seed: u8) {
        let manifests = exact_f1_lane_authority_for_queue_test(state, seed);
        state.install_lane_manifests_for_testing(&manifests);
    }
    fn seed_committed_height_for_queue_test(state: &State, height: u64) {
        let mut block_hashes = state.block_hashes.block();
        while u64::try_from(block_hashes.len()).unwrap_or(u64::MAX) < height {
            let next = u8::try_from(block_hashes.len() % usize::from(u8::MAX))
                .expect("modulo u8::MAX fits u8")
                .saturating_add(1);
            block_hashes.push_for_tests(
                HashOf::<iroha_data_model::block::BlockHeader>::from_untyped_unchecked(
                    Hash::prehashed([next; Hash::LENGTH]),
                ),
            );
        }
        block_hashes.commit_for_tests();
    }
    fn state_with_future_created_autoscale_lane(
        created_height: u64,
        committed_height: u64,
    ) -> State {
        let mut future_elastic = LaneConfig {
            id: LaneId::new(1),
            alias: "elastic-lane-1".to_owned(),
            dataspace_id: DataSpaceId::UNIVERSAL,
            visibility: LaneVisibility::Public,
            ..LaneConfig::default()
        };
        future_elastic
            .metadata
            .insert(AUTOSCALE_META_MANAGED.to_owned(), "true".to_owned());
        future_elastic.metadata.insert(
            AUTOSCALE_META_CREATED_HEIGHT.to_owned(),
            created_height.to_string(),
        );
        crate::state::attach_synthetic_autoscale_committee_for_test(&mut future_elastic);
        let lane_catalog =
            LaneCatalog::new(nonzero!(2_u32), vec![LaneConfig::default(), future_elastic])
                .expect("future-created autoscale lane catalog");
        let lane_config = iroha_config::parameters::actual::LaneConfig::from_catalog(&lane_catalog);
        let kura_config = KuraConfig {
            init_mode: iroha_config::kura::InitMode::Strict,
            // The authenticated temporary constructor replaces this placeholder.
            store_dir: WithOrigin::inline(PathBuf::new()),
            max_disk_usage_bytes: kura_defaults::MAX_DISK_USAGE_BYTES,
            blocks_in_memory: kura_defaults::BLOCKS_IN_MEMORY,
            debug_output_new_blocks: false,
            fsync_mode: iroha_config::kura::FsyncMode::Batched,
            fsync_interval: kura_defaults::FSYNC_INTERVAL,
            native_context_archive_max_bytes:
                iroha_config::parameters::defaults::kura::NATIVE_CONTEXT_ARCHIVE_MAX_BYTES,
            history_checkpoint_cache_capacity:
                iroha_config::parameters::defaults::kura::HISTORY_CHECKPOINT_CACHE_CAPACITY,
            block_hash_history_bytes:
                iroha_config::parameters::defaults::kura::BLOCK_HASH_HISTORY_BYTES,
            transaction_history_bytes:
                iroha_config::parameters::defaults::kura::TRANSACTION_HISTORY_BYTES,
            resident_block_bytes: iroha_config::parameters::defaults::kura::RESIDENT_BLOCK_BYTES,
            membership_storage: iroha_config::parameters::defaults::kura::MEMBERSHIP_STORAGE_POLICY,
            fastpq_artifacts: iroha_config::parameters::defaults::kura::FASTPQ_ARTIFACT_POLICY,
        };
        let kura = Kura::new_temporary_with_configured_lane_catalog(
            &kura_config,
            &lane_config,
            &lane_catalog,
        )
        .expect("initialize authenticated future-created autoscale Kura");
        let constructor_world =
            world_with_explicit_queue_fees(world_with_test_domains(), zero_rate_routing_fees());
        let mut state = State::try_new(
            constructor_world
                .sccp_committee_generations
                .allocation_budget()
                .clone(),
            constructor_world,
            kura,
            LiveQueryStore::start_test(),
            #[cfg(feature = "telemetry")]
            <_>::default(),
        )
        .expect("initialize authenticated future-created autoscale State");
        let mut nexus = state.nexus_snapshot();
        nexus.autoscale.enabled = true;
        nexus.autoscale.min_lane_id = nonzero!(1_u32);
        nexus.autoscale.max_lane_id_exclusive = nonzero!(8_u32);
        nexus.lane_catalog = lane_catalog;
        nexus.lane_config = lane_config;
        *state.nexus.get_mut() = nexus;
        state.reseed_static_lane_incarnations_for_tests();
        state.install_active_lane_markers_for_tests();
        assert_eq!(
            crate::state::nexus_active_lane_dataspace_at_height(
                LaneId::new(1),
                &state.nexus_snapshot(),
                created_height,
            ),
            Some(DataSpaceId::UNIVERSAL),
            "future-created autoscale fixture must be valid once its creation height is reached"
        );
        if committed_height < created_height {
            assert_eq!(
                crate::state::nexus_active_lane_dataspace_at_height(
                    LaneId::new(1),
                    &state.nexus_snapshot(),
                    committed_height,
                ),
                None,
                "future-created autoscale fixture must be inactive before its creation height"
            );
        }
        seed_committed_height_for_queue_test(&state, committed_height);
        state
    }
    fn unique_test_domain_name(prefix: &str) -> String {
        let suffix = NEXT_TEST_DOMAIN_SUFFIX.fetch_add(1, Ordering::Relaxed);
        format!("{prefix}{suffix}")
    }
    /// A random Ed25519 key pair. The queue test admission policy admits Ed25519 and Secp256k1
    /// but not the default ML-DSA, which would refuse every transaction these keys sign.
    fn checked_random_queue_keypair() -> KeyPair {
        KeyPair::try_random_with_algorithm(Algorithm::Ed25519)
            .expect("queue fixture key generation should succeed")
    }
    #[test]
    fn queue_fixture_key_generation_uses_an_admitted_algorithm() {
        assert_eq!(
            checked_random_queue_keypair().public_key().algorithm(),
            Algorithm::Ed25519
        );
    }
    #[test]
    fn default_queue_uses_strict_transaction_aware_router() {
        let (_time_handle, time_source) = TimeSource::new_mock(Duration::default());
        let queue = Queue::test(config_factory(), &time_source);
        let (authority_id, authority_keypair) = gen_account_in("wonderland");
        let unknown_dataspace = DataSpaceId::new(9_999);
        let tx = accepted_tx_with(
            authority_id.clone(),
            &authority_keypair,
            &time_source,
            vec![InstructionBox::from(Grant::account_permission(
                iroha_executor_data_model::permission::nexus::CanPublishSpaceDirectoryManifest {
                    dataspace: unknown_dataspace,
                },
                authority_id,
            ))],
            Metadata::default(),
        );
        crate::queue::router::assert_completed_routing_error_eq(
            (queue.router.read().try_route(&tx))
                .as_ref()
                .expect_err("expected completed routing rejection"),
            &(RoutingResolveError::UnknownDataspace {
                dataspace_id: unknown_dataspace,
            }),
            format_args!("completed routing rejection"),
        );
    }
    impl Queue {
        /// Construct a `Queue` instance suitable for unit tests.
        ///
        /// Initializes bounded queues and counters using the provided configuration
        /// and a controllable `time_source`.
        pub fn test(cfg: Config, time_source: &TimeSource) -> Self {
            let nexus = Nexus::default();
            let router =
                Queue::router_for_nexus(&nexus, &nexus.lane_catalog, &nexus.dataspace_catalog);
            Self::test_with_router(cfg, time_source, router)
        }
        /// Construct a `Queue` instance for unit tests with a custom router.
        pub fn test_with_router(
            cfg: Config,
            time_source: &TimeSource,
            router: Arc<dyn LaneRouter>,
        ) -> Self {
            let queue = Self::test_with_router_for_routes(cfg, time_source, router, &[]);
            queue.install_test_router_metadata_for_nexus(&Nexus::default());
            queue
        }
        /// Construct a `Queue` with synthetic Nexus catalogs matching static test routes.
        pub fn test_with_router_for_routes(
            cfg: Config,
            time_source: &TimeSource,
            router: Arc<dyn LaneRouter>,
            route_bindings: &[(LaneId, DataSpaceId)],
        ) -> Self {
            let (lane_catalog, dataspace_catalog) = Self::test_catalogs_for_routes(route_bindings);
            let mut queue = Self::from_config_with_router_limits_and_catalogs(
                cfg,
                tokio::sync::broadcast::Sender::new(1),
                router,
                QueueLimits::default(),
                &lane_catalog,
                &dataspace_catalog,
                None,
            );
            let mut nexus = Nexus::default();
            nexus.lane_catalog = (*lane_catalog).clone();
            nexus.lane_config = LaneGeometry::from_catalog(&nexus.lane_catalog);
            nexus.dataspace_catalog = (*dataspace_catalog).clone();
            queue.install_test_router_metadata_for_nexus(&nexus);
            queue.time_source = time_source.clone();
            queue
        }
        fn test_catalogs_for_routes(
            routes: &[(LaneId, DataSpaceId)],
        ) -> (Arc<LaneCatalog>, Arc<DataSpaceCatalog>) {
            let mut lanes_by_id = BTreeMap::new();
            let mut dataspaces = BTreeSet::new();
            for (lane, dataspace) in routes {
                match lanes_by_id.insert(*lane, *dataspace) {
                    Some(existing) if existing != *dataspace => {
                        panic!("test route catalog cannot bind lane {lane:?} to two dataspaces")
                    }
                    _ => {}
                }
                dataspaces.insert(*dataspace);
            }
            lanes_by_id
                .entry(LaneId::SINGLE)
                .or_insert(DataSpaceId::UNIVERSAL);
            dataspaces.insert(DataSpaceId::UNIVERSAL);
            let max_lane_id = lanes_by_id
                .keys()
                .map(|id| id.as_u32())
                .max()
                .expect("at least one lane");
            let lane_count = NonZeroU32::new(max_lane_id.saturating_add(1))
                .expect("lane count should be non-zero");
            let lanes = lanes_by_id
                .into_iter()
                .map(|(id, dataspace_id)| LaneConfig {
                    id,
                    dataspace_id,
                    alias: if id == LaneId::SINGLE {
                        "default".to_string()
                    } else {
                        format!("test-lane-{}", id.as_u32())
                    },
                    ..LaneConfig::default()
                })
                .collect();
            let lane_catalog =
                Arc::new(LaneCatalog::new(lane_count, lanes).expect("valid test lane catalog"));
            let entries = dataspaces
                .into_iter()
                .map(|id| DataSpaceMetadata {
                    id,
                    alias: if id == DataSpaceId::UNIVERSAL {
                        "universal".to_string()
                    } else {
                        format!("test-dataspace-{}", id.as_u64())
                    },
                    description: None,
                    fault_tolerance: 1,
                })
                .collect();
            let dataspace_catalog =
                Arc::new(DataSpaceCatalog::new(entries).expect("valid test dataspace catalog"));
            (lane_catalog, dataspace_catalog)
        }
    }
    struct StaticRouter {
        lane: LaneId,
        dataspace: DataSpaceId,
    }
    #[test]
    fn queue_limits_default_matches_nexus_defaults() {
        let defaults = QueueLimits::default();
        let expected = QueueLimits::from_nexus(&Nexus::default());
        assert_eq!(
            defaults.fallback.teu_capacity,
            expected.fallback.teu_capacity
        );
        assert_eq!(
            defaults.fallback.starvation_bound_slots,
            expected.fallback.starvation_bound_slots
        );
        assert_eq!(defaults.per_lane, expected.per_lane);
        assert!(
            defaults.fallback.teu_capacity > 0,
            "fallback TEU capacity should remain non-zero without telemetry"
        );
    }
    #[test]
    fn apply_lane_lifecycle_reconfigures_router_and_limits() {
        let NexusRoutingFixture {
            mut state,
            authority_id,
            authority_keypair,
            ..
        } = nexus_routing_fixture_with_nexus(Nexus::default(), zero_rate_routing_fees());
        let lane_catalog =
            LaneCatalog::new(nonzero!(1_u32), vec![LaneConfig::default()]).expect("lane catalog");
        let mut nexus = state.nexus_snapshot();
        nexus.lane_catalog = lane_catalog.clone();
        state
            .set_nexus(nexus.clone())
            .expect("apply initial Nexus config");
        let (_time_handle, time_source) = TimeSource::new_mock(Duration::default());
        let router: Arc<dyn LaneRouter> = Arc::new(ConfigLaneRouter::new(
            nexus.routing_policy.clone(),
            nexus.dataspace_catalog.clone(),
            nexus.lane_catalog.clone(),
        ));
        let lane_catalog = Arc::new(nexus.lane_catalog.clone());
        let dataspace_catalog = Arc::new(nexus.dataspace_catalog.clone());
        let mut queue = Queue::from_config_with_router_limits_and_catalogs(
            Config {
                transaction_time_to_live: Duration::from_secs(60),
                capacity: nonzero!(8_usize),
                capacity_per_user: nonzero!(4_usize),
                ..Config::default()
            },
            tokio::sync::broadcast::Sender::new(1),
            router,
            QueueLimits::from_nexus(&nexus),
            &lane_catalog,
            &dataspace_catalog,
            None,
        );
        queue.time_source = time_source.clone();
        let tx = accepted_tx_with(
            authority_id.clone(),
            &authority_keypair,
            &time_source,
            vec![InstructionBox::from(Log::new(
                Level::INFO,
                "lane lifecycle revalidation".into(),
            ))],
            Metadata::default(),
        );
        let tx_hash = tx.hash_as_entrypoint();
        queue.push(tx, state.view()).expect("push");
        let lane_b = LaneConfig {
            id: LaneId::new(1),
            alias: "beta".to_string(),
            scheduler: Some(LaneSchedulerPolicy::new(
                Some(NonZeroU64::new(123).expect("positive TEU capacity")),
                None,
            )),
            ..LaneConfig::default()
        };
        let plan = LaneLifecyclePlan {
            additions: vec![lane_b.clone()],
            retire: Vec::new(),
        };
        queue
            .apply_lane_lifecycle(&mut state, &plan)
            .expect("plan applied");
        let mut published_nexus = state.nexus_snapshot();
        published_nexus.routing_policy.default_lane = lane_b.id;
        state
            .set_nexus(published_nexus)
            .expect("publish default-lane policy");
        {
            let routing = queue.routing_plans.get(&tx_hash).expect("routing plan");
            assert_eq!(
                routing.coordinator_route().lane_id,
                LaneId::SINGLE,
                "accepted work must retain its immutable routing plan across reconfiguration"
            );
        }
        // Release the DashMap shard read guard before admitting the successor,
        // which may need to write the same shard even for a different hash.
        assert_eq!(queue.queue_limits().for_lane(lane_b.id).teu_capacity, 123);
        assert_eq!(queue.lane_catalog.read().lanes().len(), 2);
        let successor = accepted_tx_with(
            authority_id,
            &authority_keypair,
            &time_source,
            vec![InstructionBox::from(Log::new(
                Level::INFO,
                "lane lifecycle successor routing".into(),
            ))],
            Metadata::default(),
        );
        let successor_hash = successor.hash_as_entrypoint();
        queue
            .push(successor, state.view())
            .expect("push after reconfiguration");
        assert_eq!(
            queue
                .routing_plans
                .get(&successor_hash)
                .expect("successor routing plan")
                .coordinator_route()
                .lane_id,
            lane_b.id,
            "newly accepted work must use the reconfigured default lane"
        );
    }
    #[test]
    fn apply_lane_lifecycle_error_preserves_router_and_limits() {
        let NexusRoutingFixture { mut state, .. } = nexus_routing_fixture();
        let lane_catalog =
            LaneCatalog::new(nonzero!(1_u32), vec![LaneConfig::default()]).expect("lane catalog");
        let mut nexus = state.nexus_snapshot();
        nexus.lane_catalog = lane_catalog;
        state
            .set_nexus(nexus.clone())
            .expect("apply initial Nexus config");
        let (_time_handle, time_source) = TimeSource::new_mock(Duration::default());
        let router: Arc<dyn LaneRouter> = Arc::new(ConfigLaneRouter::new(
            nexus.routing_policy.clone(),
            nexus.dataspace_catalog.clone(),
            nexus.lane_catalog.clone(),
        ));
        let lane_catalog = Arc::new(nexus.lane_catalog.clone());
        let dataspace_catalog = Arc::new(nexus.dataspace_catalog.clone());
        let mut queue = Queue::from_config_with_router_limits_and_catalogs(
            Config {
                transaction_time_to_live: Duration::from_secs(60),
                capacity: nonzero!(8_usize),
                capacity_per_user: nonzero!(4_usize),
                ..Config::default()
            },
            tokio::sync::broadcast::Sender::new(1),
            router,
            QueueLimits::from_nexus(&nexus),
            &lane_catalog,
            &dataspace_catalog,
            None,
        );
        queue.time_source = time_source;
        let before_state_catalog = state.nexus_snapshot().lane_catalog;
        let before_queue_catalog = queue.lane_catalog.read().as_ref().clone();
        let before_limits = queue.queue_limits();
        let mut forged_metadata = BTreeMap::new();
        forged_metadata.insert(AUTOSCALE_META_MANAGED.to_owned(), "true".to_owned());
        forged_metadata.insert(AUTOSCALE_META_CREATED_HEIGHT.to_owned(), "2".to_owned());
        let plan = LaneLifecyclePlan {
            additions: vec![LaneConfig {
                id: LaneId::new(1),
                alias: "forged-elastic".to_string(),
                scheduler: Some(LaneSchedulerPolicy::new(Some(NonZeroU64::MIN), None)),
                metadata: forged_metadata,
                ..LaneConfig::default()
            }],
            retire: Vec::new(),
        };
        let err = queue
            .apply_lane_lifecycle(&mut state, &plan)
            .expect_err("reserved autoscale metadata must reject before queue reconfiguration");
        assert!(matches!(
            err,
            LaneLifecycleError::ReservedAutoscaleManagedLane(id) if id == LaneId::new(1)
        ));
        assert_eq!(
            state.nexus_snapshot().lane_catalog,
            before_state_catalog,
            "rejected lifecycle plan must not mutate the committed catalog"
        );
        assert_eq!(
            queue.lane_catalog.read().as_ref(),
            &before_queue_catalog,
            "rejected lifecycle plan must not refresh queue catalogs"
        );
        assert_eq!(
            queue.queue_limits(),
            before_limits,
            "forged scheduler metadata from a rejected plan must not enter queue limits"
        );
        assert_eq!(
            queue.queue_limits().for_lane(LaneId::new(1)),
            before_limits.fallback,
            "rejected lane-specific TEU capacity must keep falling back"
        );
    }
    #[test]
    fn apply_lane_lifecycle_physical_retirement_refusal_preserves_queue_limits() {
        let target_lane = LaneId::new(1);
        let teu_capacity = 321;
        let mut state = state_with_future_created_autoscale_lane(7, 0);
        assert!(
            state.lane_incarnation(target_lane).is_some(),
            "repair fixture must keep exact incarnation coverage for every catalog lane"
        );
        let mut nexus = state.nexus_snapshot();
        {
            let mut lanes = nexus.lane_catalog.lanes().to_vec();
            lanes
                .iter_mut()
                .find(|lane| lane.id == target_lane)
                .expect("future-created autoscale lane exists")
                .scheduler = Some(LaneSchedulerPolicy::new(
                Some(NonZeroU64::new(teu_capacity).expect("positive TEU capacity")),
                None,
            ));
            nexus.lane_catalog =
                LaneCatalog::new(nexus.lane_catalog.lane_count(), lanes).expect("lane catalog");
            nexus.lane_config = LaneGeometry::from_catalog(&nexus.lane_catalog);
        }
        let (_time_handle, time_source) = TimeSource::new_mock(Duration::default());
        let router: Arc<dyn LaneRouter> = Arc::new(ConfigLaneRouter::new(
            nexus.routing_policy.clone(),
            nexus.dataspace_catalog.clone(),
            nexus.lane_catalog.clone(),
        ));
        let lane_catalog = Arc::new(nexus.lane_catalog.clone());
        let dataspace_catalog = Arc::new(nexus.dataspace_catalog.clone());
        let mut queue = Queue::from_config_with_router_limits_and_catalogs(
            Config {
                transaction_time_to_live: Duration::from_secs(60),
                capacity: nonzero!(8_usize),
                capacity_per_user: nonzero!(4_usize),
                ..Config::default()
            },
            tokio::sync::broadcast::Sender::new(1),
            router,
            QueueLimits::from_nexus(&nexus),
            &lane_catalog,
            &dataspace_catalog,
            None,
        );
        queue.time_source = time_source;
        assert_eq!(
            queue.queue_limits().for_lane(target_lane).teu_capacity,
            teu_capacity,
            "test setup must expose the lane-specific TEU override"
        );
        assert!(
            queue.queue_limits().per_lane.contains_key(&target_lane),
            "test setup must cache its lane-specific queue limit"
        );
        let plan = LaneLifecyclePlan {
            additions: Vec::new(),
            retire: vec![target_lane],
        };
        let state_catalog_before = state.nexus_snapshot().lane_catalog;
        let queue_catalog_before = queue.lane_catalog.read().as_ref().clone();
        let limits_before = queue.queue_limits();
        let incarnation_before = state.lane_incarnation(target_lane);
        let error = queue
            .apply_lane_lifecycle(&mut state, &plan)
            .expect_err("physical retirement must retain catalog data and limits");
        assert!(
            matches!(error, LaneLifecycleError::UnsafeRetirement { lane, reason }
            if lane == target_lane && reason ==
                "physical catalog retirement is unsupported; native lane closure retains its data")
        );
        assert_eq!(state.nexus_snapshot().lane_catalog, state_catalog_before);
        assert_eq!(queue.lane_catalog.read().as_ref(), &queue_catalog_before);
        assert_eq!(state.lane_incarnation(target_lane), incarnation_before);
        assert_eq!(queue.queue_limits(), limits_before);
        assert_eq!(
            queue.queue_limits().for_lane(target_lane).teu_capacity,
            teu_capacity
        );
        assert!(queue.queue_limits().per_lane.contains_key(&target_lane));
    }
    #[test]
    fn reconfiguration_retains_ordinary_input_when_its_admission_lane_is_removed() {
        let retired_lane = LaneId::new(1);
        let lane_catalog = LaneCatalog::new(
            nonzero!(2_u32),
            vec![
                LaneConfig::default(),
                LaneConfig {
                    id: retired_lane,
                    alias: "retire-me".to_string(),
                    ..LaneConfig::default()
                },
            ],
        )
        .expect("lane catalog");
        let mut nexus = Nexus {
            lane_catalog: lane_catalog.clone(),
            ..Default::default()
        };
        nexus.routing_policy.default_lane = retired_lane;
        nexus.routing_policy.default_dataspace = DataSpaceId::UNIVERSAL;
        let NexusRoutingFixture {
            state,
            authority_id,
            authority_keypair,
        } = nexus_routing_fixture_with_nexus(nexus.clone(), zero_rate_routing_fees());
        let (_time_handle, time_source) = TimeSource::new_mock(Duration::default());
        let router: Arc<dyn LaneRouter> = Arc::new(StaticRouter {
            lane: retired_lane,
            dataspace: DataSpaceId::UNIVERSAL,
        });
        let lane_catalog = Arc::new(nexus.lane_catalog.clone());
        let dataspace_catalog = Arc::new(nexus.dataspace_catalog.clone());
        let mut queue = Queue::from_config_with_router_limits_and_catalogs(
            Config {
                transaction_time_to_live: Duration::from_secs(60),
                capacity: nonzero!(8_usize),
                capacity_per_user: nonzero!(4_usize),
                ..Config::default()
            },
            tokio::sync::broadcast::Sender::new(1),
            Arc::clone(&router),
            QueueLimits::from_nexus(&nexus),
            &lane_catalog,
            &dataspace_catalog,
            None,
        );
        queue.time_source = time_source.clone();
        let tx = accepted_tx_with(
            authority_id.clone(),
            &authority_keypair,
            &time_source,
            vec![InstructionBox::from(Log::new(
                Level::INFO,
                "retired lane pending route".into(),
            ))],
            Metadata::default(),
        );
        let tx_hash = tx.hash_as_entrypoint();
        queue.push(tx, state.view()).expect("push");
        assert_eq!(
            queue
                .routing_plans
                .get(&tx_hash)
                .map(|entry| entry.value().coordinator_route().lane_id),
            Some(retired_lane)
        );
        #[cfg(feature = "telemetry")]
        {
            let info = queue.tx_teu.get(&tx_hash).expect("queued TEU metadata");
            assert_eq!(info.lane_id, retired_lane);
            assert!(info.teu > 0);
            let retired_pending = queue
                .lane_teu_pending
                .get(&retired_lane)
                .expect("retired lane TEU aggregate");
            assert_eq!(retired_pending.tx_count, 1);
            assert_eq!(retired_pending.teu, info.teu);
        }
        assert!(
            queue.routing_plan_hint(&tx_hash).is_some(),
            "queued transaction should retain its initial routing plan"
        );
        let active_catalog =
            LaneCatalog::new(nonzero!(1_u32), vec![LaneConfig::default()]).expect("lane catalog");
        *queue.lane_catalog.write() = Arc::new(active_catalog.clone());
        queue.revalidate_pending_transactions_with_state(
            &router,
            &state,
            &active_catalog,
            dataspace_catalog.as_ref(),
            false,
        );
        assert_eq!(queue.active_len(), 1);
        assert_eq!(queue.queued_len(), 1);
        assert_eq!(queue.queued_tx_count_for_user(&authority_id), 1);
        assert!(queue.txs.get(&tx_hash).is_some());
        assert_eq!(
            queue.routing_plan_hint(&tx_hash),
            Some(RoutingPlan::single(RoutingDecision::new(
                retired_lane,
                DataSpaceId::UNIVERSAL,
            )))
        );
        assert!(!queue.accepted_work_validation_faulted());
        assert!(!queue.admission_faulted());
        assert!(
            active_catalog
                .lanes()
                .iter()
                .all(|lane| lane.id != retired_lane)
        );
        queue.assert_pressure_counters_consistent_for_tests();
    }
    #[test]
    fn proposal_queue_routes_ordinary_input_from_committed_policy() {
        let lane_id = LaneId::new(3);
        let dataspace_id = DataSpaceId::new(10);
        let mut nexus = test_nexus_for_routes(&[
            (LaneId::SINGLE, DataSpaceId::UNIVERSAL),
            (lane_id, dataspace_id),
        ]);
        let NexusRoutingFixture {
            mut state,
            authority_id,
            authority_keypair,
        } = nexus_routing_fixture_with_nexus(nexus.clone(), zero_rate_routing_fees());
        nexus.routing_policy.default_lane = lane_id;
        nexus.routing_policy.default_dataspace = dataspace_id;
        let (_time_handle, time_source) = TimeSource::new_mock(Duration::default());
        let queue = Arc::new(Queue::test(
            Config {
                transaction_time_to_live: Duration::from_secs(60),
                capacity: nonzero!(8_usize),
                capacity_per_user: nonzero!(4_usize),
                ..Config::default()
            },
            &time_source,
        ));
        let tx = accepted_tx_with(
            authority_id,
            &authority_keypair,
            &time_source,
            vec![InstructionBox::from(Log::new(
                Level::INFO,
                "stale router sync".into(),
            ))],
            Metadata::default(),
        );
        let tx_hash = tx.hash_as_entrypoint();
        let original_input = tx.entrypoint_bytes().to_vec();
        queue.push(tx, state.view()).expect("push");
        assert_eq!(
            queue
                .routing_plans
                .get(&tx_hash)
                .expect("initial routing plan")
                .coordinator_route(),
            RoutingDecision::default()
        );
        let original_hint = queue.routing_plan_hint(&tx_hash).unwrap();
        let expected_current = evaluate_policy_plan_with_nexus_and_world_at_block_height(
            &nexus,
            queue.txs.get(&tx_hash).unwrap().as_accepted(),
            &state.world_view(),
            0,
            state_height_for_routing(&state),
        )
        .expect("independent committed routing policy");
        assert_eq!(
            expected_current.coordinator_route(),
            RoutingDecision::new(lane_id, dataspace_id)
        );
        state
            .set_nexus(nexus.clone())
            .expect("change routing policy within the original configured catalog");
        assert!(
            queue
                .reconfigure_nexus_with_state_if_needed(&nexus, &state, None)
                .expect("original State pool admits Queue privacy projection")
        );
        assert_eq!(
            queue
                .routing_plans
                .get(&tx_hash)
                .expect("refreshed routing hint")
                .coordinator_route(),
            expected_current.coordinator_route()
        );
        assert_eq!(
            original_hint,
            RoutingPlan::single(RoutingDecision::default())
        );
        assert_eq!(
            queue
                .txs
                .get(&tx_hash)
                .unwrap()
                .as_accepted()
                .entrypoint_bytes()
                .as_slice(),
            original_input.as_slice()
        );
        let admitted = queue
            .txs
            .get(&tx_hash)
            .expect("tracked transaction")
            .as_accepted()
            .clone();
        assert_eq!(
            queue
                .route_plan_with_state(&admitted, &state)
                .expect("queued Ordinary input follows committed policy")
                .coordinator_route(),
            RoutingDecision::new(lane_id, dataspace_id)
        );
        assert!(
            !queue
                .reconfigure_nexus_with_state_if_needed(&nexus, &state, None)
                .expect("original State pool admits Queue privacy projection")
        );
        assert!(!queue.accepted_work_validation_faulted());
        let popped = queue
            .bounded_pending_snapshot(&state.view(), nonzero!(1_usize))
            .unwrap();
        assert_eq!(popped.len(), 1);
        assert_eq!(
            queue
                .route_plan_with_state(&popped[0], &state)
                .unwrap()
                .coordinator_route(),
            RoutingDecision::new(lane_id, dataspace_id)
        );
    }
    #[test]
    fn autoscale_scale_out_refreshes_pending_ordinary_application_route() {
        let NexusRoutingFixture {
            mut state,
            authority_id,
            authority_keypair,
            ..
        } = nexus_routing_fixture_with_nexus(Nexus::default(), zero_rate_routing_fees());
        let nexus = state.nexus_snapshot();
        state
            .set_nexus(nexus.clone())
            .expect("apply initial single-lane Nexus config");
        let (_time_handle, time_source) = TimeSource::new_mock(Duration::default());
        let queue = Queue::test(
            Config {
                transaction_time_to_live: Duration::from_secs(60),
                capacity: nonzero!(16_usize),
                capacity_per_user: nonzero!(16_usize),
                ..Config::default()
            },
            &time_source,
        );
        let tx = (0_u32..128)
            .map(|idx| {
                accepted_tx_with(
                    authority_id.clone(),
                    &authority_keypair,
                    &time_source,
                    vec![InstructionBox::from(Log::new(
                        Level::INFO,
                        format!("autoscale shard candidate {idx}"),
                    ))],
                    Metadata::default(),
                )
            })
            .find(|tx| {
                let hash = tx.routing_hash();
                let mut bytes = [0_u8; core::mem::size_of::<u64>()];
                bytes.copy_from_slice(&hash.as_ref()[..core::mem::size_of::<u64>()]);
                u64::from_le_bytes(bytes) % 2 == 1
            })
            .expect("fixture should find a transaction hashing to the elastic shard");
        let tx_hash = tx.hash_as_entrypoint();
        let original_input = tx.entrypoint_bytes().to_vec();
        let routed_input = tx.clone();
        queue.push(tx, state.view()).expect("push pending tx");
        assert_eq!(
            queue
                .routing_plans
                .get(&tx_hash)
                .expect("initial routing plan")
                .coordinator_route(),
            RoutingDecision::default()
        );
        let original_hint = queue.routing_plan_hint(&tx_hash).unwrap();
        let mut elastic = LaneConfig {
            id: LaneId::new(1),
            alias: "elastic-lane-1".to_string(),
            ..LaneConfig::default()
        };
        elastic
            .metadata
            .insert(AUTOSCALE_META_MANAGED.to_string(), "true".to_string());
        elastic
            .metadata
            .insert(AUTOSCALE_META_CREATED_HEIGHT.to_string(), "2".to_string());
        crate::state::attach_synthetic_autoscale_committee_for_test(&mut elastic);
        let lane_catalog = LaneCatalog::new(nonzero!(2_u32), vec![LaneConfig::default(), elastic])
            .expect("autoscale lane catalog");
        {
            let nexus = state.nexus.get_mut();
            nexus.lane_catalog = lane_catalog;
            nexus.lane_config =
                iroha_config::parameters::actual::LaneConfig::from_catalog(&nexus.lane_catalog);
            nexus.autoscale.enabled = true;
            nexus.autoscale.last_transition_height = 2;
        }
        // This synthetic future-lane fixture has an explicit canonical runtime owner.
        state.reseed_static_lane_incarnations_for_tests();
        seed_committed_height_for_queue_test(&state, 2);
        let expected = RoutingDecision::new(LaneId::new(1), DataSpaceId::UNIVERSAL);
        let original = queue
            .txs
            .get(&tx_hash)
            .unwrap()
            .as_accepted()
            .entrypoint_bytes()
            .to_vec();
        assert_eq!(
            original, original_input,
            "scale-out retains the original signed input"
        );
        let original_owner = queue.txs.get(&tx_hash).unwrap().value().clone();
        let committed_nexus = state.nexus_snapshot();
        let expected_current = evaluate_policy_plan_with_nexus_and_world_at_block_height(
            &committed_nexus,
            &routed_input,
            &state.world_view(),
            0,
            state_height_for_routing(&state),
        )
        .expect("independent current elastic routing plan");
        assert_eq!(expected_current.coordinator_route(), expected);
        let authoritative_manifests = Arc::clone(&state.lane_manifests.read());
        let manifest_policy_digest_before = state.lane_manifests.read().consensus_policy_digest();
        assert!(
            queue
                .reconfigure_nexus_with_state_if_needed(&committed_nexus, &state, None)
                .expect("original State pool admits Queue privacy projection")
        );
        assert_eq!(
            queue
                .routing_plans
                .get(&tx_hash)
                .expect("refreshed current plan")
                .coordinator_route(),
            expected_current.coordinator_route()
        );
        let admitted_plan = queue
            .routing_plans
            .get(&tx_hash)
            .expect("admitted plan")
            .clone();
        assert_eq!(
            admitted_plan.coordinator_route(),
            expected_current.coordinator_route(),
            "autoscale scale-out refreshes the current routing hint"
        );
        assert_eq!(
            queue
                .routing_plan_hint(&tx_hash)
                .map(|plan| plan.coordinator_route()),
            Some(expected_current.coordinator_route()),
            "the queue-owned plan store follows independently resolved current policy"
        );
        assert_eq!(
            original_hint,
            RoutingPlan::single(RoutingDecision::default())
        );
        let retained = queue.txs.get(&tx_hash).unwrap();
        assert!(QueuedTransaction::ptr_eq(retained.value(), &original_owner));
        assert_eq!(
            retained.as_accepted().entrypoint_bytes().as_slice(),
            original.as_slice()
        );
        assert_eq!((queue.active_len(), queue.queued_len()), (1, 1));
        drop(retained);
        assert!(!queue.accepted_work_validation_faulted());
        assert_eq!(queue.lane_catalog.read().lanes().len(), 2);
        assert!(
            queue.lane_manifests.read().status(LaneId::new(1)).is_some(),
            "queue reconfiguration must refresh its manifest projection for the current catalog"
        );
        assert!(
            Arc::ptr_eq(&state.lane_manifests.read(), &authoritative_manifests),
            "refreshing a queue projection must preserve State's authoritative manifest registry"
        );
        assert_eq!(
            state.lane_manifests.read().consensus_policy_digest(),
            manifest_policy_digest_before,
            "a manifest-free autoscale catalog transition must not change the static handshake policy digest"
        );
    }
    #[test]
    fn proposal_queue_keeps_pending_default_route_off_future_created_autoscale_lane() {
        let NexusRoutingFixture {
            mut state,
            authority_id,
            authority_keypair,
            ..
        } = nexus_routing_fixture_with_nexus(Nexus::default(), zero_rate_routing_fees());
        let nexus = state.nexus_snapshot();
        state
            .set_nexus(nexus.clone())
            .expect("apply initial single-lane Nexus config");
        let (_time_handle, time_source) = TimeSource::new_mock(Duration::default());
        let queue = Queue::test(
            Config {
                transaction_time_to_live: Duration::from_secs(60),
                capacity: nonzero!(16_usize),
                capacity_per_user: nonzero!(16_usize),
                ..Config::default()
            },
            &time_source,
        );
        let tx = (0_u32..128)
            .map(|idx| {
                accepted_tx_with(
                    authority_id.clone(),
                    &authority_keypair,
                    &time_source,
                    vec![InstructionBox::from(Log::new(
                        Level::INFO,
                        format!("future autoscale shard candidate {idx}"),
                    ))],
                    Metadata::default(),
                )
            })
            .find(|tx| {
                let hash = tx.hash_as_entrypoint();
                let mut bytes = [0_u8; core::mem::size_of::<u64>()];
                bytes.copy_from_slice(&hash.as_ref()[..core::mem::size_of::<u64>()]);
                u64::from_le_bytes(bytes) % 2 == 1
            })
            .expect("fixture should find a transaction hashing to the future elastic shard");
        let tx_hash = tx.hash_as_entrypoint();
        queue.push(tx, state.view()).expect("push pending tx");
        assert_eq!(
            queue
                .routing_plans
                .get(&tx_hash)
                .expect("initial routing plan")
                .coordinator_route(),
            RoutingDecision::default()
        );
        let mut future_elastic = LaneConfig {
            id: LaneId::new(1),
            alias: "elastic-lane-1".to_string(),
            dataspace_id: DataSpaceId::UNIVERSAL,
            visibility: LaneVisibility::Public,
            ..LaneConfig::default()
        };
        future_elastic
            .metadata
            .insert(AUTOSCALE_META_MANAGED.to_string(), "true".to_string());
        future_elastic
            .metadata
            .insert(AUTOSCALE_META_CREATED_HEIGHT.to_string(), "7".to_string());
        crate::state::attach_synthetic_autoscale_committee_for_test(&mut future_elastic);
        let lane_catalog =
            LaneCatalog::new(nonzero!(2_u32), vec![LaneConfig::default(), future_elastic])
                .expect("future autoscale lane catalog");
        {
            let nexus = state.nexus.get_mut();
            nexus.lane_catalog = lane_catalog;
            nexus.lane_config =
                iroha_config::parameters::actual::LaneConfig::from_catalog(&nexus.lane_catalog);
            nexus.autoscale.enabled = true;
            nexus.autoscale.last_transition_height = 7;
        }
        // This synthetic future-lane fixture has an explicit canonical runtime owner.
        state.reseed_static_lane_incarnations_for_tests();
        seed_committed_height_for_queue_test(&state, 6);
        let committed_nexus = state.nexus_snapshot();
        assert!(
            queue
                .reconfigure_nexus_with_state_if_needed(&committed_nexus, &state, None)
                .expect("original State pool admits Queue privacy projection")
        );
        assert_eq!(
            queue
                .routing_plans
                .get(&tx_hash)
                .expect("immutable plan")
                .coordinator_route(),
            RoutingDecision::default(),
            "future-created autoscale lanes must not receive pending default-route traffic before activation"
        );
        assert_eq!(
            queue
                .routing_plans
                .get(&tx_hash)
                .expect("immutable plan")
                .coordinator_route(),
            RoutingDecision::default(),
            "reconfiguration must preserve the admitted active default route"
        );
        assert_eq!(
            queue
                .routing_plan_hint(&tx_hash)
                .map(|plan| plan.coordinator_route()),
            Some(RoutingDecision::default()),
            "queue-owned plan store must not advertise the future-created elastic lane"
        );
    }
    #[test]
    fn physical_scale_in_refusal_retains_ordinary_input_without_global_fault() {
        let NexusRoutingFixture {
            mut state,
            authority_id,
            authority_keypair,
            ..
        } = nexus_routing_fixture_with_nexus(Nexus::default(), zero_rate_routing_fees());
        let mut initial_lane_1 = LaneConfig {
            id: LaneId::new(1),
            alias: "elastic-lane-1".to_string(),
            ..LaneConfig::default()
        };
        initial_lane_1
            .metadata
            .insert(AUTOSCALE_META_MANAGED.to_string(), "true".to_string());
        initial_lane_1
            .metadata
            .insert(AUTOSCALE_META_CREATED_HEIGHT.to_string(), "2".to_string());
        crate::state::attach_synthetic_autoscale_committee_for_test(&mut initial_lane_1);
        let mut initial_lane_2 = LaneConfig {
            id: LaneId::new(2),
            alias: "elastic-lane-2".to_string(),
            ..LaneConfig::default()
        };
        initial_lane_2
            .metadata
            .insert(AUTOSCALE_META_MANAGED.to_string(), "true".to_string());
        initial_lane_2
            .metadata
            .insert(AUTOSCALE_META_CREATED_HEIGHT.to_string(), "3".to_string());
        crate::state::attach_synthetic_autoscale_committee_for_test(&mut initial_lane_2);
        let initial_catalog = LaneCatalog::new(
            nonzero!(3_u32),
            vec![
                LaneConfig::default(),
                initial_lane_1.clone(),
                initial_lane_2.clone(),
            ],
        )
        .expect("initial autoscale lane catalog");
        {
            let nexus = state.nexus.get_mut();
            nexus.lane_catalog = initial_catalog;
            nexus.lane_config =
                iroha_config::parameters::actual::LaneConfig::from_catalog(&nexus.lane_catalog);
            nexus.autoscale.enabled = true;
            nexus.autoscale.min_lane_id = nonzero!(1_u32);
            nexus.autoscale.max_lane_id_exclusive = nonzero!(8_u32);
            nexus.autoscale.last_transition_height = 3;
        }
        state.reseed_static_lane_incarnations_for_tests();
        seed_committed_height_for_queue_test(&state, 3);
        let initial_nexus = state.nexus_snapshot();
        let (_time_handle, time_source) = TimeSource::new_mock(Duration::default());
        let queue = Queue::test(
            Config {
                transaction_time_to_live: Duration::from_secs(60),
                capacity: nonzero!(16_usize),
                capacity_per_user: nonzero!(16_usize),
                ..Config::default()
            },
            &time_source,
        );
        assert!(
            queue
                .reconfigure_nexus_with_state_if_needed(&initial_nexus, &state, None)
                .expect("original State pool admits Queue privacy projection")
        );
        let tx = (0_u32..512)
            .map(|idx| {
                accepted_tx_with(
                    authority_id.clone(),
                    &authority_keypair,
                    &time_source,
                    vec![InstructionBox::from(Log::new(
                        Level::INFO,
                        format!("physical scale-in candidate {idx}"),
                    ))],
                    Metadata::default(),
                )
            })
            .find(|tx| {
                queue
                    .route_with_state(tx, &state)
                    .is_ok_and(|routing| routing.lane_id == LaneId::new(1))
            })
            .expect("fixture finds input hashing to the requested physical scale-in lane");
        let tx_hash = tx.hash_as_entrypoint();
        queue
            .push(tx.clone(), state.view())
            .expect("push pending tx");
        assert_eq!(
            queue
                .routing_plans
                .get(&tx_hash)
                .expect("initial routing plan")
                .coordinator_route(),
            RoutingDecision::new(LaneId::new(1), DataSpaceId::UNIVERSAL)
        );
        let original_incarnation = state.lane_incarnation(LaneId::new(1));
        let error = state
            .apply_autoscale_lane_lifecycle_for_tests(&LaneLifecyclePlan {
                additions: Vec::new(),
                retire: vec![LaneId::new(1)],
            })
            .expect_err("physical scale-in must refuse instead of deleting retained data");
        assert!(
            matches!(error, LaneLifecycleError::UnsafeRetirement { lane, reason }
            if lane == LaneId::new(1) && reason ==
                "physical catalog retirement is unsupported; native lane closure retains its data")
        );
        let committed_nexus = state.nexus_snapshot();
        assert_eq!(committed_nexus.lane_catalog, initial_nexus.lane_catalog);
        assert_eq!(state.lane_incarnation(LaneId::new(1)), original_incarnation);
        assert_eq!(queue.active_len(), 1);
        assert_eq!(queue.queued_len(), 1);
        assert_eq!(
            queue
                .routing_plan_hint(&tx_hash)
                .map(|plan| plan.coordinator_route()),
            Some(RoutingDecision::new(LaneId::new(1), DataSpaceId::UNIVERSAL)),
            "the durable admission hint still authenticates the original signed input"
        );
        let current_route = queue
            .route_plan_with_state(&tx, &state)
            .expect("ordinary input retains its route after rejected physical scale-in")
            .coordinator_route();
        assert_eq!(current_route.lane_id, LaneId::new(1));
        assert!(
            committed_nexus
                .lane_catalog
                .lanes()
                .iter()
                .any(|lane| lane.id == current_route.lane_id)
        );
        assert!(!queue.accepted_work_validation_faulted());
        assert!(!queue.admission_faulted());
        assert_eq!(
            queue.lane_catalog.read().as_ref(),
            &initial_nexus.lane_catalog
        );
        assert!(queue.contains_entrypoint_hash(tx_hash));
    }
    impl LaneRouter for StaticRouter {
        fn try_route(
            &self,
            _tx: &dyn TransactionRoutingView,
        ) -> Result<RoutingDecision, RoutingResolveError> {
            Ok(RoutingDecision::new(self.lane, self.dataspace))
        }
    }
    struct MutableRouter {
        decision: Arc<parking_lot::RwLock<Result<RoutingDecision, DataSpaceId>>>,
    }
    impl MutableRouter {
        fn new(decision: RoutingDecision) -> Self {
            Self {
                decision: Arc::new(parking_lot::RwLock::new(Ok(decision))),
            }
        }
        fn set(&self, decision: RoutingDecision) {
            *self.decision.write() = Ok(decision);
        }
        fn set_unknown_dataspace(&self, dataspace_id: DataSpaceId) {
            *self.decision.write() = Err(dataspace_id);
        }
        fn current(&self) -> Result<RoutingDecision, RoutingResolveError> {
            (*self.decision.read())
                .map_err(|dataspace_id| RoutingResolveError::UnknownDataspace { dataspace_id })
        }
    }
    impl LaneRouter for MutableRouter {
        fn try_route(
            &self,
            _tx: &dyn TransactionRoutingView,
        ) -> Result<RoutingDecision, RoutingResolveError> {
            self.current()
        }
        fn try_route_with_view(
            &self,
            _tx: &dyn TransactionRoutingView,
            _state_view: &StateView<'_>,
        ) -> Result<RoutingDecision, RoutingResolveError> {
            self.current()
        }
        fn try_route_without_state(
            &self,
            _tx: &dyn TransactionRoutingView,
        ) -> Result<Option<RoutingDecision>, RoutingResolveError> {
            self.current().map(Some)
        }
        fn try_route_plan(
            &self,
            _tx: &dyn TransactionRoutingView,
        ) -> Result<RoutingPlan, RoutingResolveError> {
            self.current().map(RoutingPlan::single)
        }
        fn try_route_plan_with_view(
            &self,
            _tx: &dyn TransactionRoutingView,
            _state_view: &StateView<'_>,
        ) -> Result<RoutingPlan, RoutingResolveError> {
            self.current().map(RoutingPlan::single)
        }
        fn try_route_plan_with_state(
            &self,
            _tx: &dyn TransactionRoutingView,
            _state: &State,
        ) -> Result<RoutingPlan, RoutingResolveError> {
            self.current().map(RoutingPlan::single)
        }
        fn try_route_plan_without_state(
            &self,
            _tx: &dyn TransactionRoutingView,
        ) -> Result<Option<RoutingPlan>, RoutingResolveError> {
            self.current().map(|route| Some(RoutingPlan::single(route)))
        }
    }
    struct PolicyOnlyDataspaceQueueFixture {
        queue: Queue,
        state: State,
        primary: AccountId,
        primary_keypair: KeyPair,
        secondary: AccountId,
        outsider: AccountId,
        outsider_keypair: KeyPair,
        policy_metadata_key: Name,
    }

    fn policy_only_dataspace_queue_fixture(
        time_source: &TimeSource,
        conflicting_lane_is_active: bool,
        autoscale_lane: Option<(LaneId, u64)>,
    ) -> PolicyOnlyDataspaceQueueFixture {
        let authority_lane = LaneId::SINGLE;
        let policy_lane = LaneId::new(1);
        let conflicting_lane = LaneId::new(2);
        let dataspace = DataSpaceId::UNIVERSAL;
        let router = Arc::new(MutableRouter::new(RoutingDecision::new(
            policy_lane,
            dataspace,
        )));
        let mut route_bindings = vec![(policy_lane, dataspace)];
        if conflicting_lane_is_active {
            route_bindings.push((conflicting_lane, dataspace));
        }
        let queue = Queue::test_with_router_for_routes(
            config_factory(),
            time_source,
            router,
            &route_bindings,
        );

        let (primary, primary_keypair) = gen_account_in("wonderland");
        let (secondary, _) = gen_account_in("wonderland");
        let (outsider, outsider_keypair) = gen_account_in("wonderland");
        let (conflicting_validator, _) = gen_account_in("wonderland");

        let mut lane_catalog = queue.lane_catalog.read().as_ref().clone();
        if let Some((autoscale_lane, created_height)) = autoscale_lane {
            let mut lanes = lane_catalog.lanes().to_vec();
            let lane = lanes
                .iter_mut()
                .find(|lane| lane.id == autoscale_lane)
                .expect("autoscale fixture lane is present");
            lane.alias = format!("elastic-lane-{}", autoscale_lane.as_u32());
            lane.metadata.insert(
                iroha_data_model::nexus::AUTOSCALE_META_MANAGED.to_owned(),
                "true".to_owned(),
            );
            lane.metadata.insert(
                iroha_data_model::nexus::AUTOSCALE_META_CREATED_HEIGHT.to_owned(),
                created_height.to_string(),
            );
            crate::state::attach_synthetic_autoscale_committee_for_test(lane);
            lane_catalog = LaneCatalog::new(lane_catalog.lane_count(), lanes)
                .expect("autoscale queue fixture lane catalog");
        }
        let dataspace_catalog = queue.dataspace_catalog.read().as_ref().clone();
        let mut nexus = Nexus::default();
        if let Some((autoscale_lane, _)) = autoscale_lane {
            nexus.autoscale.enabled = true;
            nexus.autoscale.min_lane_id =
                NonZeroU32::new(autoscale_lane.as_u32()).expect("nonzero autoscale lane id");
            nexus.autoscale.max_lane_id_exclusive =
                NonZeroU32::new(autoscale_lane.as_u32().saturating_add(1))
                    .expect("nonzero autoscale upper bound");
        } else {
            nexus.autoscale.enabled = false;
        }
        nexus.lane_catalog = lane_catalog.clone();
        nexus.configured_lane_catalog = lane_catalog;
        nexus.lane_config = LaneGeometry::from_catalog(&nexus.lane_catalog);
        nexus.dataspace_catalog = dataspace_catalog;
        nexus.routing_policy.default_lane = policy_lane;
        nexus.routing_policy.default_dataspace = dataspace;
        queue.install_test_router_metadata_for_nexus(&nexus);
        let world =
            world_with_explicit_queue_fees(world_with_test_domains(), zero_rate_routing_fees());
        let state = if autoscale_lane.is_some() {
            // Deliberately model a future lane that production startup refuses.
            let state = State::new(
                world,
                Kura::blank_kura_for_testing(),
                LiveQueryStore::start_test(),
            );
            nexus.configured_dataspace_catalog = nexus.dataspace_catalog.clone();
            *state.nexus.write() = nexus;
            state.reseed_static_lane_incarnations_for_tests();
            state
        } else {
            State::new_with_nexus_for_testing(world, nexus, LiveQueryStore::start_test())
        };
        for authority in [&primary, &secondary, &outsider, &conflicting_validator] {
            register_test_authority(&state, authority);
        }

        let policy_metadata_key =
            Name::from_str("target_upgrade_id").expect("static target policy metadata key");
        let target_rules = GovernanceRules {
            hooks: GovernanceHooks {
                runtime_upgrade: Some(RuntimeUpgradeHook {
                    allow: true,
                    require_metadata: true,
                    metadata_key: Some(policy_metadata_key.clone()),
                    allowed_ids: Some(BTreeSet::from([RUNTIME_UPGRADE_ALLOWED_ID.to_owned()])),
                }),
            },
            ..GovernanceRules::default()
        };
        let authority_rules = GovernanceRules {
            validators: vec![primary.clone(), secondary.clone()],
            quorum: Some(2),
            ..GovernanceRules::default()
        };
        let conflicting_rules = GovernanceRules {
            validators: vec![conflicting_validator],
            quorum: Some(1),
            ..GovernanceRules::default()
        };
        let status = |lane, alias: &str, rules| LaneManifestStatus {
            lane,
            alias: alias.to_owned(),
            dataspace,
            visibility: LaneVisibility::Public,
            storage: LaneStorageProfile::FullReplica,
            governance: Some("parliament".to_owned()),
            manifest_path: Some(PathBuf::from(format!("/tmp/{alias}.manifest.json"))),
            governance_rules: Some(rules),
            privacy_commitments: Vec::new(),
        };
        let manifests = Arc::new(LaneManifestRegistry::from_statuses(BTreeMap::from([
            (
                authority_lane,
                status(authority_lane, "authority", authority_rules),
            ),
            (policy_lane, status(policy_lane, "policy", target_rules)),
            (
                conflicting_lane,
                status(conflicting_lane, "stale-conflict", conflicting_rules),
            ),
        ])));
        queue
            .install_lane_manifests_for_testing(&manifests, &state.ivm_execution_budget())
            .expect("original fixture pool admits privacy projection");

        PolicyOnlyDataspaceQueueFixture {
            queue,
            state,
            primary,
            primary_keypair,
            secondary,
            outsider,
            outsider_keypair,
            policy_metadata_key,
        }
    }

    fn policy_only_runtime_upgrade_metadata(
        policy_metadata_key: &Name,
        approver: Option<&AccountId>,
    ) -> Metadata {
        let mut metadata = Metadata::default();
        metadata.insert(
            policy_metadata_key.clone(),
            Json::new(RUNTIME_UPGRADE_ALLOWED_ID),
        );
        if let Some(approver) = approver {
            metadata.insert(
                (*super::GOV_APPROVERS_METADATA_KEY).clone(),
                Json::new(vec![approver.to_string()]),
            );
        }
        metadata
    }

    #[test]
    fn policy_only_lane_inherits_active_dataspace_authority_and_ignores_stale_status() {
        let (_time_handle, time_source) = TimeSource::new_mock(Duration::default());
        let PolicyOnlyDataspaceQueueFixture {
            queue,
            state,
            primary,
            primary_keypair,
            secondary,
            outsider,
            outsider_keypair,
            policy_metadata_key,
        } = policy_only_dataspace_queue_fixture(&time_source, false, None);

        let outsider_tx = accepted_tx_with(
            outsider,
            &outsider_keypair,
            &time_source,
            vec![runtime_upgrade_instruction()],
            policy_only_runtime_upgrade_metadata(&policy_metadata_key, Some(&secondary)),
        );
        let err = queue
            .push(outsider_tx, state.view())
            .expect_err("target policy-only lane must inherit validator membership");
        match err.err {
            Error::GovernanceNotPermitted { alias, reason } => {
                assert_eq!(alias, "policy");
                assert!(
                    reason.contains("validator set"),
                    "unexpected reason: {reason}"
                );
            }
            other => panic!("expected inherited validator rejection, got {other:?}"),
        }

        let no_quorum_tx = accepted_tx_with(
            primary.clone(),
            &primary_keypair,
            &time_source,
            vec![runtime_upgrade_instruction()],
            policy_only_runtime_upgrade_metadata(&policy_metadata_key, None),
        );
        let err = queue
            .push(no_quorum_tx, state.view())
            .expect_err("target policy-only lane must inherit dataspace quorum");
        match err.err {
            Error::GovernanceNotPermitted { alias, reason } => {
                assert_eq!(alias, "policy");
                assert!(
                    reason.contains("quorum requires 2"),
                    "unexpected reason: {reason}"
                );
            }
            other => panic!("expected inherited quorum rejection, got {other:?}"),
        }

        let mut missing_policy_metadata = Metadata::default();
        missing_policy_metadata.insert(
            (*super::GOV_APPROVERS_METADATA_KEY).clone(),
            Json::new(vec![secondary.to_string()]),
        );
        let missing_policy_tx = accepted_tx_with(
            primary.clone(),
            &primary_keypair,
            &time_source,
            vec![runtime_upgrade_instruction()],
            missing_policy_metadata,
        );
        let err = queue
            .push(missing_policy_tx, state.view())
            .expect_err("authority inheritance must preserve the target-local hook");
        match err.err {
            Error::GovernanceNotPermitted { alias, reason } => {
                assert_eq!(alias, "policy");
                assert!(
                    reason.contains("target_upgrade_id"),
                    "unexpected reason: {reason}"
                );
            }
            other => panic!("expected target-local policy rejection, got {other:?}"),
        }

        let admitted_tx = accepted_tx_with(
            primary,
            &primary_keypair,
            &time_source,
            vec![runtime_upgrade_instruction()],
            policy_only_runtime_upgrade_metadata(&policy_metadata_key, Some(&secondary)),
        );
        queue.push(admitted_tx, state.view()).expect(
            "active dataspace authority and target-local hook should both be satisfied; stale status must be ignored",
        );
    }

    #[test]
    fn policy_only_lane_fails_closed_on_active_dataspace_authority_conflict() {
        let (_time_handle, time_source) = TimeSource::new_mock(Duration::default());
        let PolicyOnlyDataspaceQueueFixture {
            queue,
            state,
            primary,
            primary_keypair,
            secondary,
            policy_metadata_key,
            ..
        } = policy_only_dataspace_queue_fixture(&time_source, true, None);
        let tx = accepted_tx_with(
            primary,
            &primary_keypair,
            &time_source,
            vec![runtime_upgrade_instruction()],
            policy_only_runtime_upgrade_metadata(&policy_metadata_key, Some(&secondary)),
        );

        let err = queue
            .push(tx, state.view())
            .expect_err("conflicting active dataspace authority must fail closed");
        match err.err {
            Error::Governance(err) => assert_eq!(
                err.reason(),
                crate::governance::manifest::GovernanceGuardReason::DataspaceAuthorityConflict
            ),
            other => panic!("expected dataspace authority conflict, got {other:?}"),
        }
    }

    #[test]
    fn policy_only_lane_fails_closed_when_active_authority_source_manifest_is_missing() {
        let (_time_handle, time_source) = TimeSource::new_mock(Duration::default());
        let PolicyOnlyDataspaceQueueFixture {
            queue,
            state,
            primary,
            primary_keypair,
            secondary,
            policy_metadata_key,
            ..
        } = policy_only_dataspace_queue_fixture(&time_source, true, None);
        let missing_lane = LaneId::new(2);
        let mut statuses = queue
            .lane_manifests
            .read()
            .statuses()
            .into_iter()
            .map(|status| (status.lane, status))
            .collect::<BTreeMap<_, _>>();
        let missing_status = statuses
            .get_mut(&missing_lane)
            .expect("active authority source status");
        missing_status.manifest_path = None;
        missing_status.governance_rules = None;
        queue
            .install_lane_manifests_for_testing(
                &Arc::new(LaneManifestRegistry::from_statuses(statuses)),
                &state.ivm_execution_budget(),
            )
            .expect("original fixture pool admits privacy projection");

        let tx = accepted_tx_with(
            primary,
            &primary_keypair,
            &time_source,
            vec![runtime_upgrade_instruction()],
            policy_only_runtime_upgrade_metadata(&policy_metadata_key, Some(&secondary)),
        );
        let err = queue
            .push(tx, state.view())
            .expect_err("a missing active authority source must not disable inherited gating");
        match err.err {
            Error::Governance(err) => assert_eq!(
                err.reason(),
                crate::governance::manifest::GovernanceGuardReason::MissingManifest
            ),
            other => panic!("expected missing sibling manifest rejection, got {other:?}"),
        }
    }

    #[test]
    fn policy_only_static_lane_ignores_conflicting_active_autoscale_manifest() {
        let (_time_handle, time_source) = TimeSource::new_mock(Duration::default());
        let PolicyOnlyDataspaceQueueFixture {
            queue,
            state,
            primary,
            primary_keypair,
            secondary,
            policy_metadata_key,
            ..
        } = policy_only_dataspace_queue_fixture(&time_source, true, Some((LaneId::new(2), 1)));
        let tx = accepted_tx_with(
            primary,
            &primary_keypair,
            &time_source,
            vec![runtime_upgrade_instruction()],
            policy_only_runtime_upgrade_metadata(&policy_metadata_key, Some(&secondary)),
        );

        queue.push(tx, state.view()).expect(
            "a conflicting autoscale manifest must not contaminate static dataspace authority",
        );
    }

    #[test]
    fn policy_only_autoscale_lane_keeps_exact_manifest_authority() {
        let (_time_handle, time_source) = TimeSource::new_mock(Duration::default());
        let PolicyOnlyDataspaceQueueFixture {
            queue,
            state,
            outsider,
            outsider_keypair,
            policy_metadata_key,
            ..
        } = policy_only_dataspace_queue_fixture(&time_source, false, Some((LaneId::new(1), 1)));
        seed_committed_height_for_queue_test(&state, 1);
        let tx = accepted_tx_with(
            outsider,
            &outsider_keypair,
            &time_source,
            vec![runtime_upgrade_instruction()],
            policy_only_runtime_upgrade_metadata(&policy_metadata_key, None),
        );

        queue
            .push(tx, state.view())
            .expect("a policy-only autoscale target must not inherit a static sibling's authority");
    }

    #[test]
    fn policy_only_future_autoscale_lane_is_rejected_before_manifest_resolution() {
        let (_time_handle, time_source) = TimeSource::new_mock(Duration::default());
        let PolicyOnlyDataspaceQueueFixture {
            queue,
            state,
            primary,
            primary_keypair,
            ..
        } = policy_only_dataspace_queue_fixture(&time_source, false, Some((LaneId::new(1), 2)));
        let tx = accepted_tx_with(
            primary,
            &primary_keypair,
            &time_source,
            vec![InstructionBox::from(Log::new(
                Level::INFO,
                "future autoscale admission".into(),
            ))],
            Metadata::default(),
        );

        let state_view = state.view();
        #[cfg(feature = "telemetry")]
        let telemetry_handle = state_view.telemetry;
        let mut state_access = EagerAdmissionStateAccess::new(&state_view, 1, 0);
        let err = match queue.prepare_checked_for_enqueue(
            CheckedTransaction::new_unchecked(tx),
            RoutingPlan::single(RoutingDecision::new(LaneId::new(1), DataSpaceId::UNIVERSAL)),
            &mut state_access,
            &mut QueuePrivacyRetirements::default(),
            #[cfg(feature = "telemetry")]
            telemetry_handle,
        ) {
            Err(err) => err,
            Ok(_) => panic!("a future autoscale target cannot be admitted early"),
        };
        match err.err {
            Error::GovernanceNotPermitted { reason, .. } => assert!(
                reason.contains("not active in the routed dataspace at the next block height"),
                "unexpected inactive-route rejection: {reason}"
            ),
            other => panic!("expected inactive manifest-authority rejection, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn governance_manifest_allows_ordinary_transactions_from_non_validator_authorities() {
        let kura = Kura::blank_kura_for_testing();
        let query_handle = LiveQueryStore::start_test();
        #[cfg(feature = "telemetry")]
        let metrics = Arc::new(Metrics::default());
        #[cfg(feature = "telemetry")]
        let state = Arc::new(State::with_telemetry(
            world_with_test_domains(),
            kura.clone(),
            query_handle.clone(),
            StateTelemetry::new(metrics.clone(), true),
        ));
        #[cfg(not(feature = "telemetry"))]
        let state = Arc::new(State::new(world_with_test_domains(), kura, query_handle));
        let time_source = TimeSource::new_system();
        let queue = Arc::new(Queue::test(config_factory(), &time_source));
        let (validator_id, validator_keypair) = gen_account_in("wonderland");
        register_test_authority(&state, &validator_id);
        let (other_id, other_keypair) = gen_account_in("wonderland");
        register_test_authority(&state, &other_id);
        let mut statuses = BTreeMap::new();
        let rules = GovernanceRules {
            validators: vec![validator_id.clone()],
            ..GovernanceRules::default()
        };
        let status = LaneManifestStatus {
            lane: LaneId::SINGLE,
            alias: "default".to_string(),
            dataspace: DataSpaceId::UNIVERSAL,
            visibility: LaneVisibility::Public,
            storage: LaneStorageProfile::FullReplica,
            governance: Some("parliament".to_string()),
            manifest_path: Some(PathBuf::from("/tmp/manifest.json")),
            governance_rules: Some(rules),
            privacy_commitments: Vec::new(),
        };
        statuses.insert(LaneId::SINGLE, status);
        let manifests = Arc::new(LaneManifestRegistry::from_statuses(statuses));
        queue
            .install_lane_manifests_for_testing(&manifests, &state.ivm_execution_budget())
            .expect("original fixture pool admits privacy projection");
        let validator_tx = accepted_tx_by(validator_id.clone(), &validator_keypair, &time_source);
        queue
            .push(validator_tx, state.view())
            .expect("validator should be admitted");
        let other_tx = accepted_tx_by(other_id.clone(), &other_keypair, &time_source);
        queue.push(other_tx, state.view()).expect(
            "ordinary governed-lane transactions must not require end users to be validators",
        );
        #[cfg(feature = "telemetry")]
        assert_eq!(
            metrics
                .governance_manifest_admission_total
                .with_label_values(&["allowed"])
                .get(),
            2
        );
    }
    #[tokio::test]
    async fn non_governed_manifest_validators_do_not_gate_admission() {
        let kura = Kura::blank_kura_for_testing();
        let query_handle = LiveQueryStore::start_test();
        #[cfg(feature = "telemetry")]
        let state = Arc::new(State::with_telemetry(
            world_with_test_domains(),
            kura.clone(),
            query_handle.clone(),
            StateTelemetry::new(Arc::new(Metrics::default()), true),
        ));
        #[cfg(not(feature = "telemetry"))]
        let state = Arc::new(State::new(world_with_test_domains(), kura, query_handle));
        let time_source = TimeSource::new_system();
        let queue = Arc::new(Queue::test(config_factory(), &time_source));
        let (validator_id, _validator_keypair) = gen_account_in("wonderland");
        register_test_authority(&state, &validator_id);
        let (other_id, other_keypair) = gen_account_in("wonderland");
        register_test_authority(&state, &other_id);
        let mut statuses = BTreeMap::new();
        let rules = GovernanceRules {
            validators: vec![validator_id],
            ..GovernanceRules::default()
        };
        let status = LaneManifestStatus {
            lane: LaneId::SINGLE,
            alias: "default".to_string(),
            dataspace: DataSpaceId::UNIVERSAL,
            visibility: LaneVisibility::Public,
            storage: LaneStorageProfile::FullReplica,
            governance: None,
            manifest_path: Some(PathBuf::from("/tmp/manifest.json")),
            governance_rules: Some(rules),
            privacy_commitments: Vec::new(),
        };
        statuses.insert(LaneId::SINGLE, status);
        let manifests = Arc::new(LaneManifestRegistry::from_statuses(statuses));
        queue
            .install_lane_manifests_for_testing(&manifests, &state.ivm_execution_budget())
            .expect("original fixture pool admits privacy projection");
        let other_tx = accepted_tx_by(other_id.clone(), &other_keypair, &time_source);
        queue
            .push(other_tx, state.view())
            .expect("non-governed manifest should not gate transaction authority");
    }
    #[test]
    fn manifest_hot_reload_rejects_semantic_drift_atomically() {
        fn registry(path: &str, validator: AccountId, quorum: u32) -> LaneManifestRegistryHandle {
            let rules = GovernanceRules {
                validators: vec![validator],
                quorum: Some(quorum),
                ..GovernanceRules::default()
            };
            let status = LaneManifestStatus {
                lane: LaneId::SINGLE,
                alias: "default".to_owned(),
                dataspace: DataSpaceId::UNIVERSAL,
                visibility: LaneVisibility::Public,
                storage: LaneStorageProfile::FullReplica,
                governance: Some("parliament".to_owned()),
                manifest_path: Some(PathBuf::from(path)),
                governance_rules: Some(rules),
                privacy_commitments: Vec::new(),
            };
            Arc::new(LaneManifestRegistry::from_statuses(BTreeMap::from([(
                LaneId::SINGLE,
                status,
            )])))
        }
        let fixture_budget = iroha_allocation::AllocationBudget::new(1024 * 1024);
        let (_time_handle, time_source) = TimeSource::new_mock(Duration::default());
        let queue = Arc::new(Queue::test(config_factory(), &time_source));
        let (alice, _) = gen_account_in("wonderland");
        let (bob, _) = gen_account_in("wonderland");
        let baseline = registry("/srv/default.manifest.json", alice.clone(), 1);
        queue
            .install_lane_manifests_for_testing(&baseline, &fixture_budget)
            .expect("original fixture pool admits privacy projection");
        let baseline_digest = baseline.consensus_policy_digest();
        let drift = registry("/srv/default.manifest.json", bob, 2);
        assert!(!queue.install_lane_manifests_if_consensus_compatible(&drift, &fixture_budget));
        let retained = queue.lane_manifests.read().clone();
        assert!(Arc::ptr_eq(&retained, &baseline));
        assert_eq!(retained.consensus_policy_digest(), baseline_digest);
        let relocated = registry("/relocated/default.manifest.json", alice, 1);
        assert!(queue.install_lane_manifests_if_consensus_compatible(&relocated, &fixture_budget));
        let installed = queue.lane_manifests.read().clone();
        assert!(Arc::ptr_eq(&installed, &relocated));
        assert_eq!(installed.consensus_policy_digest(), baseline_digest);
    }
    #[test]
    fn materialized_manifest_refresh_updates_local_diagnostics_without_state_publication() {
        use iroha_config::parameters::actual::LaneRegistry;

        // Keep unrelated fixture retirements from reopening the measured pool.
        let _fixture_retirement = crossbeam_epoch::pin();
        let state = State::new(
            world_with_test_domains(),
            Kura::blank_kura_for_testing(),
            LiveQueryStore::start_test(),
        );
        let nexus = state.nexus_snapshot();
        let (_time_handle, time_source) = TimeSource::new_mock(Duration::default());
        let queue = Queue::test(config_factory(), &time_source);
        let original_directory = tempfile::tempdir().unwrap();
        let relocated_directory = tempfile::tempdir().unwrap();
        let alias = &nexus.lane_catalog.lanes()[0].alias;
        let manifest = norito::json::to_vec(&norito::json!({
            "lane": alias,
            "privacy_commitments": [{
                "id": 7, "scheme": "merkle",
                "merkle": {
                    "root": "1111111111111111111111111111111111111111111111111111111111111111",
                    "max_depth": 4,
                },
            }],
        }))
        .unwrap();
        let load = |directory: &std::path::Path| {
            std::fs::write(directory.join(format!("{alias}.manifest.json")), &manifest).unwrap();
            Arc::new(LaneManifestRegistry::from_config(
                &nexus.lane_catalog,
                &nexus.governance,
                &LaneRegistry {
                    manifest_directory: Some(directory.to_path_buf()),
                    ..LaneRegistry::default()
                },
            ))
        };
        let original = load(original_directory.path());
        let relocated = load(relocated_directory.path());
        queue
            .install_materialized_lane_manifests_with_state(
                &original,
                &state,
                &nexus.lane_catalog,
                &nexus.governance,
            )
            .unwrap();
        let generation = state.state_view_generation();
        let original_privacy = state.lane_privacy_registry.read().clone();
        let budget = state.ivm_execution_budget();
        assert!(!original_privacy.is_empty());
        assert!(original_privacy.belongs_to(&budget));
        assert!(LanePrivacyRegistry::ptr_eq(
            &queue.lane_privacy_registry(),
            &original_privacy
        ));
        let before_reload = budget.reserved_bytes();
        let occupied = budget
            .try_reserve_bytes(budget.limit_bytes() - before_reload)
            .unwrap();
        assert!(
            queue.install_lane_manifests_with_state_if_consensus_compatible(&relocated, &state,)
        );
        assert_eq!(state.state_view_generation(), generation);
        assert!(LanePrivacyRegistry::ptr_eq(
            &queue.lane_privacy_registry(),
            &original_privacy
        ));
        let cached = queue
            .admission_privacy_registry_for(
                &relocated,
                &budget,
                &mut QueuePrivacyRetirements::default(),
            )
            .expect("State handoff seeds admission with the exact retained owner");
        assert!(LanePrivacyRegistry::ptr_eq(&cached, &original_privacy));
        assert_eq!(budget.reserved_bytes(), budget.limit_bytes());
        drop(occupied);
        assert_eq!(budget.reserved_bytes(), before_reload);
        assert!(Arc::ptr_eq(&state.lane_manifests.read(), &original));
        assert!(LanePrivacyRegistry::ptr_eq(
            &state.lane_privacy_registry.read(),
            &original_privacy
        ));
        assert!(Arc::ptr_eq(&queue.lane_manifests.read(), &relocated));
        let refreshed = queue.lane_manifests.read();
        assert_eq!(
            refreshed.statuses()[0].manifest_path,
            Some(
                relocated_directory
                    .path()
                    .join(format!("{alias}.manifest.json"))
            )
        );
        assert_eq!(
            refreshed
                .canonical_materialized_authority_preimage(&nexus.lane_catalog, &nexus.governance,)
                .unwrap(),
            original
                .canonical_materialized_authority_preimage(&nexus.lane_catalog, &nexus.governance,)
                .unwrap(),
        );
    }

    #[test]
    fn materialized_queue_manifest_handoff_rejects_status_only_without_mutation() {
        let state = State::new(
            world_with_test_domains(),
            Kura::blank_kura_for_testing(),
            LiveQueryStore::start_test(),
        );
        let nexus = state.nexus_snapshot();
        let (_time_handle, time_source) = TimeSource::new_mock(Duration::default());
        let queue = Queue::test(config_factory(), &time_source);
        let state_generation_before = state.state_view_generation();
        let state_before = state.lane_manifests.read().clone();
        let state_privacy_before = state.lane_privacy_registry.read().clone();
        let queue_before = queue.lane_manifests.read().clone();
        let queue_privacy_before = queue.lane_privacy_registry.read().clone();
        let status_only = Arc::new(LaneManifestRegistry::from_statuses(BTreeMap::new()));
        let error = queue
            .install_materialized_lane_manifests_with_state(
                &status_only,
                &state,
                &nexus.lane_catalog,
                &nexus.governance,
            )
            .expect_err("status-only authority must not reach State or Queue");
        assert!(error.to_string().contains("materialized frozen source"));
        assert_eq!(state.state_view_generation(), state_generation_before);
        assert!(Arc::ptr_eq(&*state.lane_manifests.read(), &state_before));
        assert!(LanePrivacyRegistry::ptr_eq(
            &state.lane_privacy_registry.read(),
            &state_privacy_before
        ));
        assert!(Arc::ptr_eq(&*queue.lane_manifests.read(), &queue_before));
        assert!(LanePrivacyRegistry::ptr_eq(
            &queue.lane_privacy_registry.read(),
            &queue_privacy_before
        ));

        let source_backed = Arc::new(LaneManifestRegistry::from_config(
            &nexus.lane_catalog,
            &nexus.governance,
            &nexus.registry,
        ));
        assert_eq!(
            state_before
                .canonical_materialized_authority_preimage(&nexus.lane_catalog, &nexus.governance)
                .unwrap(),
            source_backed
                .canonical_materialized_authority_preimage(&nexus.lane_catalog, &nexus.governance)
                .unwrap(),
        );
        queue
            .install_materialized_lane_manifests_with_state(
                &source_backed,
                &state,
                &nexus.lane_catalog,
                &nexus.governance,
            )
            .expect("equal source authority refreshes Queue without State publication");
        assert_eq!(state.state_view_generation(), state_generation_before);
        assert!(Arc::ptr_eq(&*state.lane_manifests.read(), &state_before));
        assert!(LanePrivacyRegistry::ptr_eq(
            &state.lane_privacy_registry.read(),
            &state_privacy_before
        ));
        assert!(Arc::ptr_eq(&*queue.lane_manifests.read(), &source_backed));
    }
    #[test]
    fn nexus_reconfiguration_revalidates_pending_transaction_without_relocking_transition_index() {
        let state = State::new(
            world_with_test_domains(),
            Kura::blank_kura_for_testing(),
            LiveQueryStore::start_test(),
        );
        let nexus = state.nexus_snapshot();
        let (_time_handle, time_source) = TimeSource::new_mock(Duration::default());
        let queue = Queue::test(config_factory(), &time_source);
        let tx = accepted_tx_by_someone(&time_source);
        let hash = tx.hash_as_entrypoint();
        queue
            .push(tx, state.view())
            .expect("enqueue transaction before Nexus reconfiguration");
        queue
            .reconfigure_nexus_with_state(&nexus, &state, None)
            .expect("original State pool admits Queue privacy projection");
        assert!(
            queue.txs.contains_key(&hash),
            "still-pending transaction must survive an unchanged Nexus reconfiguration"
        );
        assert_eq!(queue.active_len(), 1);
    }
    include!("queue/nexus_reconfigure_manifest_reload_tests.rs");
    include!("queue/privacy_governance_compliance_tests.rs");
    include!("queue/signed_governance_entrypoint_tests.rs");
    #[tokio::test]
    async fn governance_manifest_enforces_quorum_metadata() {
        let kura = Kura::blank_kura_for_testing();
        let query_handle = LiveQueryStore::start_test();
        #[cfg(feature = "telemetry")]
        let metrics = Arc::new(Metrics::default());
        #[cfg(feature = "telemetry")]
        let state = Arc::new(State::with_telemetry(
            world_with_test_domains(),
            kura.clone(),
            query_handle.clone(),
            StateTelemetry::new(metrics.clone(), true),
        ));
        #[cfg(not(feature = "telemetry"))]
        let state = Arc::new(State::new(world_with_test_domains(), kura, query_handle));
        let (_time_handle, time_source) = TimeSource::new_mock(Duration::default());
        let queue = Arc::new(Queue::test(config_factory(), &time_source));
        let (validator_primary, primary_keypair) = gen_account_in("wonderland");
        register_test_authority(&state, &validator_primary);
        let (validator_secondary, _secondary_keypair) = gen_account_in("wonderland");
        register_test_authority(&state, &validator_secondary);
        let mut protected = BTreeSet::new();
        protected.insert(Name::from_str("apps").expect("static namespace"));
        let mut statuses = BTreeMap::new();
        let rules = GovernanceRules {
            validators: vec![validator_primary.clone(), validator_secondary.clone()],
            quorum: Some(2),
            protected_namespaces: protected,
            ..GovernanceRules::default()
        };
        let status = LaneManifestStatus {
            lane: LaneId::SINGLE,
            alias: "gov".to_string(),
            dataspace: DataSpaceId::UNIVERSAL,
            visibility: LaneVisibility::Public,
            storage: LaneStorageProfile::FullReplica,
            governance: Some("parliament".to_string()),
            manifest_path: Some(PathBuf::from("/tmp/manifest.json")),
            governance_rules: Some(rules),
            privacy_commitments: Vec::new(),
        };
        statuses.insert(LaneId::SINGLE, status);
        let manifests = Arc::new(LaneManifestRegistry::from_statuses(statuses));
        queue
            .install_lane_manifests_for_testing(&manifests, &state.ivm_execution_budget())
            .expect("original fixture pool admits privacy projection");
        let contract_address = iroha_data_model::smart_contract::ContractAddress::derive(
            &"hash:0000000000000000000000000000000000000000000000000000000000000001#C50E"
                .parse()
                .expect("canonical test network id"),
            &validator_primary,
            0,
            DataSpaceId::UNIVERSAL,
        )
        .expect("contract address");
        let code_hash = iroha_crypto::Hash::new(b"demo");
        let activate = InstructionBox::from(ActivateContractInstance {
            contract_address: contract_address.clone(),
            expected_revision: 1,
            code_hash,
        });
        // Without additional approvals the quorum rule must reject the transaction.
        let mut metadata = Metadata::default();
        metadata.insert(
            (*super::GOV_CONTRACT_ADDRESS_METADATA_KEY).clone(),
            Json::new(contract_address.to_string()),
        );
        let tx = accepted_tx_with(
            validator_primary.clone(),
            &primary_keypair,
            &time_source,
            vec![activate.clone()],
            metadata,
        );
        let err = queue
            .push(tx, state.view())
            .expect_err("quorum without approvals should reject");
        assert!(matches!(err.err, Error::GovernanceNotPermitted { .. }));
        #[cfg(feature = "telemetry")]
        assert_eq!(
            metrics
                .governance_manifest_quorum_total
                .with_label_values(&["rejected"])
                .get(),
            1
        );
        #[cfg(feature = "telemetry")]
        assert_eq!(
            metrics
                .governance_manifest_admission_total
                .with_label_values(&["quorum_rejected"])
                .get(),
            1
        );
        // Duplicate metadata approvals are malformed even when the unique approver set
        // would satisfy quorum.
        let mut metadata = Metadata::default();
        metadata.insert(
            (*super::GOV_CONTRACT_ADDRESS_METADATA_KEY).clone(),
            Json::new(contract_address.to_string()),
        );
        metadata.insert(
            (*super::GOV_APPROVERS_METADATA_KEY).clone(),
            Json::new(vec![
                validator_secondary.to_string(),
                validator_secondary.to_string(),
            ]),
        );
        let tx = accepted_tx_with(
            validator_primary.clone(),
            &primary_keypair,
            &time_source,
            vec![activate.clone()],
            metadata,
        );
        let checked = CheckedTransaction::new_unchecked(tx.clone());
        let budget = norito::DecodeLimits::new(usize::MAX, usize::MAX, usize::MAX, 0, usize::MAX);
        let read = norito::with_decode_limits_scope(budget, || {
            Queue::collect_manifest_approvals("gov", &checked)
        });
        assert!(
            matches!(&read, Err(Error::Deferred(original))
            if original.decode_refusal().is_some()),
            "{read:?}"
        );
        let err = queue
            .push(tx, state.view())
            .expect_err("duplicate manifest approvers should reject");
        match err.err {
            Error::GovernanceNotPermitted { reason, .. } => {
                assert!(
                    reason.contains("duplicate approvers"),
                    "expected duplicate approver rejection, got {reason}"
                );
            }
            other => panic!("expected governance rejection, got {other:?}"),
        }
        // Attach metadata listing the secondary validator so the quorum threshold is satisfied.
        let mut metadata = Metadata::default();
        metadata.insert(
            (*super::GOV_CONTRACT_ADDRESS_METADATA_KEY).clone(),
            Json::new(contract_address.to_string()),
        );
        metadata.insert(
            (*super::GOV_APPROVERS_METADATA_KEY).clone(),
            Json::new(vec![validator_secondary.to_string()]),
        );
        let tx = accepted_tx_with(
            validator_primary.clone(),
            &primary_keypair,
            &time_source,
            vec![activate],
            metadata,
        );
        queue
            .push(tx, state.view())
            .expect("quorum satisfied via metadata approvals");
        #[cfg(feature = "telemetry")]
        assert_eq!(
            metrics
                .governance_manifest_quorum_total
                .with_label_values(&["satisfied"])
                .get(),
            1
        );
        #[cfg(feature = "telemetry")]
        assert_eq!(
            metrics
                .governance_manifest_admission_total
                .with_label_values(&["allowed"])
                .get(),
            1
        );
    }
    #[tokio::test]
    async fn governance_manifest_rejects_non_validator_authority_for_protected_contract_ops() {
        let kura = Kura::blank_kura_for_testing();
        let query_handle = LiveQueryStore::start_test();
        #[cfg(feature = "telemetry")]
        let metrics = Arc::new(Metrics::default());
        #[cfg(feature = "telemetry")]
        let state = Arc::new(State::with_telemetry(
            world_with_test_domains(),
            kura.clone(),
            query_handle.clone(),
            StateTelemetry::new(metrics.clone(), true),
        ));
        #[cfg(not(feature = "telemetry"))]
        let state = Arc::new(State::new(world_with_test_domains(), kura, query_handle));
        let (_time_handle, time_source) = TimeSource::new_mock(Duration::default());
        let queue = Arc::new(Queue::test(config_factory(), &time_source));
        let (validator_id, _validator_keypair) = gen_account_in("wonderland");
        register_test_authority(&state, &validator_id);
        let (other_id, other_keypair) = gen_account_in("wonderland");
        register_test_authority(&state, &other_id);
        let mut protected = BTreeSet::new();
        protected.insert(Name::from_str("apps").expect("static namespace"));
        let mut statuses = BTreeMap::new();
        let rules = GovernanceRules {
            validators: vec![validator_id.clone()],
            protected_namespaces: protected,
            ..GovernanceRules::default()
        };
        let status = LaneManifestStatus {
            lane: LaneId::SINGLE,
            alias: "gov".to_string(),
            dataspace: DataSpaceId::UNIVERSAL,
            visibility: LaneVisibility::Public,
            storage: LaneStorageProfile::FullReplica,
            governance: Some("parliament".to_string()),
            manifest_path: Some(PathBuf::from("/tmp/manifest.json")),
            governance_rules: Some(rules),
            privacy_commitments: Vec::new(),
        };
        statuses.insert(LaneId::SINGLE, status);
        let manifests = Arc::new(LaneManifestRegistry::from_statuses(statuses));
        queue
            .install_lane_manifests_for_testing(&manifests, &state.ivm_execution_budget())
            .expect("original fixture pool admits privacy projection");
        let contract_address = iroha_data_model::smart_contract::ContractAddress::derive(
            &"hash:0000000000000000000000000000000000000000000000000000000000000001#C50E"
                .parse()
                .expect("canonical test network id"),
            &validator_id,
            0,
            DataSpaceId::UNIVERSAL,
        )
        .expect("contract address");
        let code_hash = iroha_crypto::Hash::new(b"demo");
        let activate = InstructionBox::from(ActivateContractInstance {
            contract_address: contract_address.clone(),
            expected_revision: 1,
            code_hash,
        });
        let mut metadata = Metadata::default();
        metadata.insert(
            (*super::GOV_CONTRACT_ADDRESS_METADATA_KEY).clone(),
            Json::new(contract_address.to_string()),
        );
        let tx = accepted_tx_with(
            other_id.clone(),
            &other_keypair,
            &time_source,
            vec![activate],
            metadata,
        );
        let err = queue
            .push(tx, state.view())
            .expect_err("protected contract operations must still require validator authority");
        assert!(matches!(err.err, Error::GovernanceNotPermitted { .. }));
        #[cfg(feature = "telemetry")]
        assert_eq!(
            metrics
                .governance_manifest_admission_total
                .with_label_values(&["non_validator_authority"])
                .get(),
            1
        );
    }
    #[tokio::test]
    async fn governance_manifest_rejects_duplicate_validator_set_for_protected_contract_ops() {
        let kura = Kura::blank_kura_for_testing();
        let query_handle = LiveQueryStore::start_test();
        #[cfg(feature = "telemetry")]
        let metrics = Arc::new(Metrics::default());
        #[cfg(feature = "telemetry")]
        let state = Arc::new(State::with_telemetry(
            world_with_test_domains(),
            kura.clone(),
            query_handle.clone(),
            StateTelemetry::new(metrics.clone(), true),
        ));
        #[cfg(not(feature = "telemetry"))]
        let state = Arc::new(State::new(world_with_test_domains(), kura, query_handle));
        let (_time_handle, time_source) = TimeSource::new_mock(Duration::default());
        let queue = Arc::new(Queue::test(config_factory(), &time_source));
        let (validator_id, validator_keypair) = gen_account_in("wonderland");
        register_test_authority(&state, &validator_id);
        let mut protected = BTreeSet::new();
        protected.insert(Name::from_str("apps").expect("static namespace"));
        let mut statuses = BTreeMap::new();
        let rules = GovernanceRules {
            validators: vec![validator_id.clone(), validator_id.clone()],
            protected_namespaces: protected,
            ..GovernanceRules::default()
        };
        let status = LaneManifestStatus {
            lane: LaneId::SINGLE,
            alias: "gov".to_string(),
            dataspace: DataSpaceId::UNIVERSAL,
            visibility: LaneVisibility::Public,
            storage: LaneStorageProfile::FullReplica,
            governance: Some("parliament".to_string()),
            manifest_path: Some(PathBuf::from("/tmp/manifest.json")),
            governance_rules: Some(rules),
            privacy_commitments: Vec::new(),
        };
        statuses.insert(LaneId::SINGLE, status);
        let manifests = Arc::new(LaneManifestRegistry::from_statuses(statuses));
        queue
            .install_lane_manifests_for_testing(&manifests, &state.ivm_execution_budget())
            .expect("original fixture pool admits privacy projection");
        let contract_address = iroha_data_model::smart_contract::ContractAddress::derive(
            &"hash:0000000000000000000000000000000000000000000000000000000000000001#C50E"
                .parse()
                .expect("canonical test network id"),
            &validator_id,
            0,
            DataSpaceId::UNIVERSAL,
        )
        .expect("contract address");
        let code_hash = iroha_crypto::Hash::new(b"demo");
        let activate = InstructionBox::from(ActivateContractInstance {
            contract_address: contract_address.clone(),
            expected_revision: 1,
            code_hash,
        });
        let mut metadata = Metadata::default();
        metadata.insert(
            (*super::GOV_CONTRACT_ADDRESS_METADATA_KEY).clone(),
            Json::new(contract_address.to_string()),
        );
        let tx = accepted_tx_with(
            validator_id,
            &validator_keypair,
            &time_source,
            vec![activate],
            metadata,
        );
        let err = queue
            .push(tx, state.view())
            .expect_err("duplicate manifest validators must fail closed");
        match err.err {
            Error::GovernanceNotPermitted { reason, .. } => {
                assert!(
                    reason.contains("duplicate validators"),
                    "expected duplicate validator rejection, got {reason}"
                );
            }
            other => panic!("expected governance rejection, got {other:?}"),
        }
        #[cfg(feature = "telemetry")]
        assert_eq!(
            metrics
                .governance_manifest_admission_total
                .with_label_values(&["malformed_validators"])
                .get(),
            1
        );
    }
    #[tokio::test]
    #[allow(clippy::too_many_lines)]
    async fn governance_manifest_enforces_protected_namespace_metadata() {
        let kura = Kura::blank_kura_for_testing();
        let query_handle = LiveQueryStore::start_test();
        #[cfg(feature = "telemetry")]
        let metrics = Arc::new(Metrics::default());
        #[cfg(feature = "telemetry")]
        let state = Arc::new(State::with_telemetry(
            world_with_test_domains(),
            kura.clone(),
            query_handle.clone(),
            StateTelemetry::new(metrics.clone(), true),
        ));
        #[cfg(not(feature = "telemetry"))]
        let state = Arc::new(State::new(world_with_test_domains(), kura, query_handle));
        let (_time_handle, time_source) = TimeSource::new_mock(Duration::default());
        let queue = Arc::new(Queue::test(config_factory(), &time_source));
        let (validator, keypair) = gen_account_in("wonderland");
        register_test_authority(&state, &validator);
        let mut protected = BTreeSet::new();
        protected.insert(Name::from_str("apps").expect("static namespace"));
        let mut statuses = BTreeMap::new();
        let rules = GovernanceRules {
            validators: vec![validator.clone()],
            protected_namespaces: protected,
            ..GovernanceRules::default()
        };
        let status = LaneManifestStatus {
            lane: LaneId::SINGLE,
            alias: "gov".to_string(),
            dataspace: DataSpaceId::UNIVERSAL,
            visibility: LaneVisibility::Public,
            storage: LaneStorageProfile::FullReplica,
            governance: Some("parliament".to_string()),
            manifest_path: Some(PathBuf::from("/tmp/manifest.json")),
            governance_rules: Some(rules),
            privacy_commitments: Vec::new(),
        };
        statuses.insert(LaneId::SINGLE, status);
        let manifests = Arc::new(LaneManifestRegistry::from_statuses(statuses));
        queue
            .install_lane_manifests_for_testing(&manifests, &state.ivm_execution_budget())
            .expect("original fixture pool admits privacy projection");
        let contract_address = iroha_data_model::smart_contract::ContractAddress::derive(
            &"hash:0000000000000000000000000000000000000000000000000000000000000001#C50E"
                .parse()
                .expect("canonical test network id"),
            &validator,
            0,
            DataSpaceId::UNIVERSAL,
        )
        .expect("contract address");
        let other_contract_address = iroha_data_model::smart_contract::ContractAddress::derive(
            &"hash:0000000000000000000000000000000000000000000000000000000000000001#C50E"
                .parse()
                .expect("canonical test network id"),
            &validator,
            1,
            DataSpaceId::UNIVERSAL,
        )
        .expect("contract address");
        let code_hash = iroha_crypto::Hash::new(b"demo");
        let activate = InstructionBox::from(ActivateContractInstance {
            contract_address: contract_address.clone(),
            expected_revision: 1,
            code_hash,
        });
        // Metadata with a governed contract address is accepted for protected contract ops.
        let mut metadata = Metadata::default();
        metadata.insert(
            (*super::GOV_CONTRACT_ADDRESS_METADATA_KEY).clone(),
            Json::new(contract_address.to_string()),
        );
        let tx = accepted_tx_with(
            validator.clone(),
            &keypair,
            &time_source,
            vec![activate.clone()],
            metadata,
        );
        queue
            .push(tx, state.view())
            .expect("governed contract metadata should be accepted");
        #[cfg(feature = "telemetry")]
        assert_eq!(
            metrics
                .governance_protected_namespace_total
                .with_label_values(&["allowed"])
                .get(),
            1
        );
        #[cfg(feature = "telemetry")]
        assert_eq!(
            metrics
                .governance_manifest_admission_total
                .with_label_values(&["protected_namespace_rejected"])
                .get(),
            0
        );
        // Missing governance contract address metadata must be rejected.
        let metadata_missing_cid = Metadata::default();
        let tx = accepted_tx_with(
            validator.clone(),
            &keypair,
            &time_source,
            vec![activate.clone()],
            metadata_missing_cid,
        );
        let err = queue
            .push(tx, state.view())
            .expect_err("missing contract id metadata must reject");
        assert!(matches!(err.err, Error::GovernanceNotPermitted { .. }));
        #[cfg(feature = "telemetry")]
        assert_eq!(
            metrics
                .governance_protected_namespace_total
                .with_label_values(&["rejected"])
                .get(),
            1
        );
        #[cfg(feature = "telemetry")]
        assert_eq!(
            metrics
                .governance_manifest_admission_total
                .with_label_values(&["protected_namespace_rejected"])
                .get(),
            1
        );
        // Mismatched contract-address hints must be rejected.
        let mut valid_metadata = Metadata::default();
        valid_metadata.insert(
            (*super::GOV_CONTRACT_ADDRESS_METADATA_KEY).clone(),
            Json::new(contract_address.to_string()),
        );
        valid_metadata.insert(
            (*super::CONTRACT_ADDRESS_METADATA_KEY).clone(),
            Json::new(other_contract_address.to_string()),
        );
        let tx = accepted_tx_with(
            validator.clone(),
            &keypair,
            &time_source,
            vec![activate],
            valid_metadata,
        );
        let err = queue
            .push(tx, state.view())
            .expect_err("mismatched contract-address metadata must reject");
        assert!(matches!(err.err, Error::GovernanceNotPermitted { .. }));
        #[cfg(feature = "telemetry")]
        assert_eq!(
            metrics
                .governance_protected_namespace_total
                .with_label_values(&["allowed"])
                .get(),
            1
        );
        #[cfg(feature = "telemetry")]
        assert_eq!(
            metrics
                .governance_manifest_admission_total
                .with_label_values(&["allowed"])
                .get(),
            1
        );
    }
    #[tokio::test]
    #[allow(clippy::too_many_lines)]
    async fn governance_manifest_requires_metadata_for_contract_namespace_ops() {
        let kura = Kura::blank_kura_for_testing();
        let query_handle = LiveQueryStore::start_test();
        #[cfg(feature = "telemetry")]
        let metrics = Arc::new(Metrics::default());
        #[cfg(feature = "telemetry")]
        let state = Arc::new(State::with_telemetry(
            world_with_test_domains(),
            kura.clone(),
            query_handle.clone(),
            StateTelemetry::new(metrics.clone(), true),
        ));
        #[cfg(not(feature = "telemetry"))]
        let state = Arc::new(State::new(world_with_test_domains(), kura, query_handle));
        let (_time_handle, time_source) = TimeSource::new_mock(Duration::default());
        let queue = Arc::new(Queue::test(config_factory(), &time_source));
        let (validator, keypair) = gen_account_in("wonderland");
        register_test_authority(&state, &validator);
        let mut protected = BTreeSet::new();
        protected.insert(Name::from_str("apps").expect("static namespace"));
        let mut statuses = BTreeMap::new();
        let rules = GovernanceRules {
            validators: vec![validator.clone()],
            protected_namespaces: protected,
            ..GovernanceRules::default()
        };
        let status = LaneManifestStatus {
            lane: LaneId::SINGLE,
            alias: "gov".to_string(),
            dataspace: DataSpaceId::UNIVERSAL,
            visibility: LaneVisibility::Public,
            storage: LaneStorageProfile::FullReplica,
            governance: Some("parliament".to_string()),
            manifest_path: Some(PathBuf::from("/tmp/manifest.json")),
            governance_rules: Some(rules),
            privacy_commitments: Vec::new(),
        };
        statuses.insert(LaneId::SINGLE, status);
        let manifests = Arc::new(LaneManifestRegistry::from_statuses(statuses));
        queue
            .install_lane_manifests_for_testing(&manifests, &state.ivm_execution_budget())
            .expect("original fixture pool admits privacy projection");
        let contract_address = iroha_data_model::smart_contract::ContractAddress::derive(
            &"hash:0000000000000000000000000000000000000000000000000000000000000001#C50E"
                .parse()
                .expect("canonical test network id"),
            &validator,
            0,
            DataSpaceId::UNIVERSAL,
        )
        .expect("contract address");
        let other_contract_address = iroha_data_model::smart_contract::ContractAddress::derive(
            &"hash:0000000000000000000000000000000000000000000000000000000000000001#C50E"
                .parse()
                .expect("canonical test network id"),
            &validator,
            1,
            DataSpaceId::UNIVERSAL,
        )
        .expect("contract address");
        let code_hash = iroha_crypto::Hash::new(b"demo");
        let activate = InstructionBox::from(ActivateContractInstance {
            contract_address: contract_address.clone(),
            expected_revision: 1,
            code_hash,
        });
        // Missing metadata must reject when touching a protected namespace.
        let tx = accepted_tx_with(
            validator.clone(),
            &keypair,
            &time_source,
            vec![activate.clone()],
            Metadata::default(),
        );
        let err = queue
            .push(tx, state.view())
            .expect_err("protected namespace operations require governance metadata");
        assert!(matches!(err.err, Error::GovernanceNotPermitted { .. }));
        #[cfg(feature = "telemetry")]
        assert_eq!(
            metrics
                .governance_protected_namespace_total
                .with_label_values(&["rejected"])
                .get(),
            1
        );
        // Metadata contract address present but mismatched should reject.
        let mut metadata_mismatch = Metadata::default();
        metadata_mismatch.insert(
            (*super::GOV_CONTRACT_ADDRESS_METADATA_KEY).clone(),
            Json::new(other_contract_address.to_string()),
        );
        let tx = accepted_tx_with(
            validator.clone(),
            &keypair,
            &time_source,
            vec![activate.clone()],
            metadata_mismatch,
        );
        let err = queue
            .push(tx, state.view())
            .expect_err("contract_id mismatch must reject");
        assert!(matches!(err.err, Error::GovernanceNotPermitted { .. }));
        #[cfg(feature = "telemetry")]
        assert_eq!(
            metrics
                .governance_protected_namespace_total
                .with_label_values(&["rejected"])
                .get(),
            2
        );
        // Matching metadata should allow the transaction.
        let mut metadata_ok = Metadata::default();
        metadata_ok.insert(
            (*super::GOV_CONTRACT_ADDRESS_METADATA_KEY).clone(),
            Json::new(contract_address.to_string()),
        );
        let tx = accepted_tx_with(
            validator.clone(),
            &keypair,
            &time_source,
            vec![activate],
            metadata_ok,
        );
        queue
            .push(tx, state.view())
            .expect("matching metadata must allow");
        #[cfg(feature = "telemetry")]
        assert_eq!(
            metrics
                .governance_protected_namespace_total
                .with_label_values(&["allowed"])
                .get(),
            1
        );
        // Contract artifact instructions must also carry governance metadata.
        let (code_hash, code) = minimal_contract_bytes();
        let total_size = u64::try_from(code.len()).expect("contract fixture size fits u64");
        let artifact_operations = [
            (
                "register bytes",
                InstructionBox::from(RegisterSmartContractBytes {
                    artifact_id: iroha_data_model::smart_contract::ContractArtifactId::new(
                        iroha_model_base::topology::DataSpaceId::UNIVERSAL,
                        code_hash,
                    ),
                    code: code.clone(),
                }),
            ),
            (
                "upload chunk",
                InstructionBox::from(UploadSmartContractCodeChunk {
                    artifact_id: iroha_data_model::smart_contract::ContractArtifactId::new(
                        iroha_model_base::topology::DataSpaceId::UNIVERSAL,
                        code_hash,
                    ),
                    total_size,
                    chunk_index: 0,
                    chunk_count: 1,
                    chunk: code,
                }),
            ),
            (
                "finalize upload",
                InstructionBox::from(FinalizeSmartContractCodeUpload {
                    artifact_id: iroha_data_model::smart_contract::ContractArtifactId::new(
                        iroha_model_base::topology::DataSpaceId::UNIVERSAL,
                        code_hash,
                    ),
                    total_size,
                    chunk_count: 1,
                }),
            ),
        ];
        for (label, operation) in artifact_operations {
            let tx = accepted_tx_with(
                validator.clone(),
                &keypair,
                &time_source,
                vec![operation.clone()],
                Metadata::default(),
            );
            let err = queue
                .push(tx, state.view())
                .expect_err("contract artifact operation requires governance metadata");
            assert!(
                matches!(err.err, Error::GovernanceNotPermitted { .. }),
                "unexpected {label} admission result: {err:?}"
            );
            let mut metadata = Metadata::default();
            metadata.insert(
                (*super::GOV_CONTRACT_ADDRESS_METADATA_KEY).clone(),
                Json::new(contract_address.to_string()),
            );
            let tx = accepted_tx_with(
                validator.clone(),
                &keypair,
                &time_source,
                vec![operation],
                metadata,
            );
            queue
                .push(tx, state.view())
                .unwrap_or_else(|error| panic!("{label} metadata should be satisfied: {error:?}"));
        }
        let cancel = InstructionBox::from(
            iroha_data_model::isi::smart_contract_code::CancelSmartContractCodeUpload {
                artifact_id: iroha_data_model::smart_contract::ContractArtifactId::new(
                    iroha_model_base::topology::DataSpaceId::UNIVERSAL,
                    code_hash,
                ),
            },
        );
        let tx = accepted_tx_with(
            validator,
            &keypair,
            &time_source,
            vec![cancel],
            Metadata::default(),
        );
        queue
            .push(tx, state.view())
            .expect("owner cleanup must not require deployment governance metadata");
    }
    #[tokio::test]
    async fn governance_manifest_rejects_cross_namespace_rebind() {
        let kura = Kura::blank_kura_for_testing();
        let query_handle = LiveQueryStore::start_test();
        let world = world_with_test_domains();
        let (validator, keypair) = gen_account_in("wonderland");
        let existing_contract_address = iroha_data_model::smart_contract::ContractAddress::derive(
            &"hash:0000000000000000000000000000000000000000000000000000000000000001#C50E"
                .parse()
                .expect("canonical test network id"),
            &validator,
            7,
            DataSpaceId::UNIVERSAL,
        )
        .expect("contract address");
        let state = Arc::new(State::new(world, kura.clone(), query_handle.clone()));
        register_test_authority(&state, &validator);
        let (_time_handle, time_source) = TimeSource::new_mock(Duration::default());
        let queue = Arc::new(Queue::test(config_factory(), &time_source));
        let mut protected = BTreeSet::new();
        protected.insert(Name::from_str("apps").expect("static namespace"));
        protected.insert(Name::from_str("ops").expect("static namespace"));
        let mut statuses = BTreeMap::new();
        let rules = GovernanceRules {
            validators: vec![validator.clone()],
            protected_namespaces: protected,
            ..GovernanceRules::default()
        };
        let status = LaneManifestStatus {
            lane: LaneId::SINGLE,
            alias: "gov".to_string(),
            dataspace: DataSpaceId::UNIVERSAL,
            visibility: LaneVisibility::Public,
            storage: LaneStorageProfile::FullReplica,
            governance: Some("parliament".to_string()),
            manifest_path: Some(PathBuf::from("/tmp/manifest.json")),
            governance_rules: Some(rules),
            privacy_commitments: Vec::new(),
        };
        statuses.insert(LaneId::SINGLE, status);
        let manifests = Arc::new(LaneManifestRegistry::from_statuses(statuses));
        queue
            .install_lane_manifests_for_testing(&manifests, &state.ivm_execution_budget())
            .expect("original fixture pool admits privacy projection");
        let code_hash = iroha_crypto::Hash::new(b"demo");
        let instruction_contract_address =
            iroha_data_model::smart_contract::ContractAddress::derive(
                &"hash:0000000000000000000000000000000000000000000000000000000000000001#C50E"
                    .parse()
                    .expect("canonical test network id"),
                &validator,
                8,
                DataSpaceId::UNIVERSAL,
            )
            .expect("contract address");
        let activate = InstructionBox::from(ActivateContractInstance {
            contract_address: instruction_contract_address,
            expected_revision: 1,
            code_hash,
        });
        let mut metadata = Metadata::default();
        metadata.insert(
            (*super::GOV_CONTRACT_ADDRESS_METADATA_KEY).clone(),
            Json::new(existing_contract_address.to_string()),
        );
        let tx = accepted_tx_with(
            validator.clone(),
            &keypair,
            &time_source,
            vec![activate],
            metadata,
        );
        let err = queue
            .push(tx, state.view())
            .expect_err("cross-namespace rebinding must be rejected");
        assert!(matches!(err.err, Error::GovernanceNotPermitted { .. }));
    }
    #[tokio::test]
    async fn governance_manifest_runtime_upgrade_hook_blocks_when_disabled() {
        let kura = Kura::blank_kura_for_testing();
        let query_handle = LiveQueryStore::start_test();
        #[cfg(feature = "telemetry")]
        let metrics = Arc::new(Metrics::default());
        #[cfg(feature = "telemetry")]
        let state = Arc::new(State::with_telemetry(
            world_with_test_domains(),
            kura.clone(),
            query_handle.clone(),
            StateTelemetry::new(metrics.clone(), true),
        ));
        #[cfg(not(feature = "telemetry"))]
        let state = Arc::new(State::new(world_with_test_domains(), kura, query_handle));
        let (_time_handle, time_source) = TimeSource::new_mock(Duration::default());
        let queue = Arc::new(Queue::test(config_factory(), &time_source));
        let (validator, keypair) = gen_account_in("wonderland");
        register_test_authority(&state, &validator);
        let mut statuses = BTreeMap::new();
        let rules = GovernanceRules {
            hooks: GovernanceHooks {
                runtime_upgrade: Some(RuntimeUpgradeHook {
                    allow: false,
                    require_metadata: false,
                    metadata_key: None,
                    allowed_ids: None,
                }),
            },
            ..GovernanceRules::default()
        };
        let status = LaneManifestStatus {
            lane: LaneId::SINGLE,
            alias: "upgrade".to_string(),
            dataspace: DataSpaceId::UNIVERSAL,
            visibility: LaneVisibility::Public,
            storage: LaneStorageProfile::FullReplica,
            governance: Some("parliament".to_string()),
            manifest_path: Some(PathBuf::from("/tmp/manifest.json")),
            governance_rules: Some(rules),
            privacy_commitments: Vec::new(),
        };
        statuses.insert(LaneId::SINGLE, status);
        let manifests = Arc::new(LaneManifestRegistry::from_statuses(statuses));
        queue
            .install_lane_manifests_for_testing(&manifests, &state.ivm_execution_budget())
            .expect("original fixture pool admits privacy projection");
        let tx = accepted_tx_with(
            validator.clone(),
            &keypair,
            &time_source,
            vec![runtime_upgrade_instruction()],
            Metadata::default(),
        );
        let err = queue
            .push(tx, state.view())
            .expect_err("runtime upgrade instructions must be rejected when hook is disabled");
        assert!(matches!(err.err, Error::GovernanceNotPermitted { .. }));
        #[cfg(feature = "telemetry")]
        assert_eq!(
            metrics
                .governance_manifest_hook_total
                .with_label_values(&["runtime_upgrade", "rejected"])
                .get(),
            1
        );
        #[cfg(feature = "telemetry")]
        assert_eq!(
            metrics
                .governance_manifest_admission_total
                .with_label_values(&["runtime_hook_rejected"])
                .get(),
            1
        );
    }
    #[tokio::test]
    #[allow(clippy::too_many_lines)]
    async fn governance_manifest_runtime_upgrade_hook_requires_metadata() {
        let kura = Kura::blank_kura_for_testing();
        let query_handle = LiveQueryStore::start_test();
        #[cfg(feature = "telemetry")]
        let metrics = Arc::new(Metrics::default());
        #[cfg(feature = "telemetry")]
        let state = Arc::new(State::with_telemetry(
            world_with_test_domains(),
            kura.clone(),
            query_handle.clone(),
            StateTelemetry::new(metrics.clone(), true),
        ));
        #[cfg(not(feature = "telemetry"))]
        let state = Arc::new(State::new(world_with_test_domains(), kura, query_handle));
        let (_time_handle, time_source) = TimeSource::new_mock(Duration::default());
        let queue = Arc::new(Queue::test(config_factory(), &time_source));
        let (validator, keypair) = gen_account_in("wonderland");
        register_test_authority(&state, &validator);
        let mut statuses = BTreeMap::new();
        let metadata_key = Name::from_str("gov_upgrade_id").expect("static metadata key");
        let mut allowed_ids = BTreeSet::new();
        allowed_ids.insert(RUNTIME_UPGRADE_ALLOWED_ID.to_string());
        let rules = GovernanceRules {
            hooks: GovernanceHooks {
                runtime_upgrade: Some(RuntimeUpgradeHook {
                    allow: true,
                    require_metadata: true,
                    metadata_key: Some(metadata_key.clone()),
                    allowed_ids: Some(allowed_ids),
                }),
            },
            ..GovernanceRules::default()
        };
        let status = LaneManifestStatus {
            lane: LaneId::SINGLE,
            alias: "upgrade".to_string(),
            dataspace: DataSpaceId::UNIVERSAL,
            visibility: LaneVisibility::Public,
            storage: LaneStorageProfile::FullReplica,
            governance: Some("parliament".to_string()),
            manifest_path: Some(PathBuf::from("/tmp/manifest.json")),
            governance_rules: Some(rules),
            privacy_commitments: Vec::new(),
        };
        statuses.insert(LaneId::SINGLE, status);
        let manifests = Arc::new(LaneManifestRegistry::from_statuses(statuses));
        queue
            .install_lane_manifests_for_testing(&manifests, &state.ivm_execution_budget())
            .expect("original fixture pool admits privacy projection");
        let tx_missing_metadata = accepted_tx_with(
            validator.clone(),
            &keypair,
            &time_source,
            vec![runtime_upgrade_instruction()],
            Metadata::default(),
        );
        let err = queue
            .push(tx_missing_metadata, state.view())
            .expect_err("hook requires metadata and should reject when absent");
        assert!(matches!(err.err, Error::GovernanceNotPermitted { .. }));
        #[cfg(feature = "telemetry")]
        assert_eq!(
            metrics
                .governance_manifest_hook_total
                .with_label_values(&["runtime_upgrade", "rejected"])
                .get(),
            1
        );
        #[cfg(feature = "telemetry")]
        assert_eq!(
            metrics
                .governance_manifest_admission_total
                .with_label_values(&["runtime_hook_rejected"])
                .get(),
            1
        );
        let mut wrong_metadata = Metadata::default();
        wrong_metadata.insert(metadata_key.clone(), Json::new("not-allowed"));
        let tx_wrong = accepted_tx_with(
            validator.clone(),
            &keypair,
            &time_source,
            vec![runtime_upgrade_instruction()],
            wrong_metadata,
        );
        let err = queue
            .push(tx_wrong, state.view())
            .expect_err("hook must reject metadata values outside allowlist");
        assert!(matches!(err.err, Error::GovernanceNotPermitted { .. }));
        #[cfg(feature = "telemetry")]
        assert_eq!(
            metrics
                .governance_manifest_hook_total
                .with_label_values(&["runtime_upgrade", "rejected"])
                .get(),
            2
        );
        #[cfg(feature = "telemetry")]
        assert_eq!(
            metrics
                .governance_manifest_admission_total
                .with_label_values(&["runtime_hook_rejected"])
                .get(),
            2
        );
        let mut valid_metadata = Metadata::default();
        valid_metadata.insert(metadata_key.clone(), Json::new(RUNTIME_UPGRADE_ALLOWED_ID));
        let tx_valid = accepted_tx_with(
            validator.clone(),
            &keypair,
            &time_source,
            vec![runtime_upgrade_instruction()],
            valid_metadata,
        );
        queue
            .push(tx_valid, state.view())
            .expect("hook should allow runtime upgrade with approved metadata");
        #[cfg(feature = "telemetry")]
        assert_eq!(
            metrics
                .governance_manifest_hook_total
                .with_label_values(&["runtime_upgrade", "allowed"])
                .get(),
            1
        );
        #[cfg(feature = "telemetry")]
        assert_eq!(
            metrics
                .governance_manifest_admission_total
                .with_label_values(&["allowed"])
                .get(),
            1
        );
    }
    fn accepted_tx_by_someone(time_source: &TimeSource) -> AcceptedTransaction<'static> {
        accepted_tx_by(
            AccountId::new(ALICE_KEYPAIR.public_key().clone()),
            &ALICE_KEYPAIR,
            time_source,
        )
    }
    #[test]
    fn ironwood_payloads_are_refused_before_queue_custody() {
        let mut state = State::new(
            world_with_test_domains(),
            Kura::blank_kura_for_testing(),
            LiveQueryStore::start_test(),
        );
        let (_, time_source) = TimeSource::new_mock(Duration::default());
        let queue = Queue::test(config_factory(), &time_source);
        let (_, proof, bootstrap) =
            crate::runtime::catalog::tests::privacy_resolution_instructions();
        for instruction in [proof, bootstrap] {
            let accepted = accepted_tx_with(
                AccountId::new(ALICE_KEYPAIR.public_key().clone()),
                &ALICE_KEYPAIR,
                &time_source,
                vec![instruction],
                Metadata::default(),
            );
            register_accepted_tx_authority_for_queue_test(&mut state, &accepted);
            let original = norito::encode_canonical(accepted.external().unwrap()).unwrap();
            let failure = queue.push(accepted, state.view()).unwrap_err();
            assert!(
                matches!(failure.err, Error::UnsupportedTransactionAdmission { ref reason } if reason.contains("inactive Ironwood payload grammar")),
                "{:?}",
                failure.err
            );
            assert_eq!(
                norito::encode_canonical(failure.tx.external().unwrap()).unwrap(),
                original
            );
            assert_eq!(queue.active_len(), 0);
            assert!(queue.txs_per_user.is_empty());
        }
    }
    #[test]
    fn ironwood_multisig_admission_reaches_committed_state_before_and_after_activation() {
        use iroha_executor_data_model::isi::multisig::{MultisigProposalNonce, MultisigPropose};
        for active in [false, true] {
            for bootstrap in [false, true] {
                let mut world = world_with_test_domains();
                if active {
                    crate::runtime::ironwood::install_for_test(&mut world);
                }
                let mut state = State::new(
                    world,
                    Kura::blank_kura_for_testing(),
                    LiveQueryStore::start_test(),
                );
                let (_, time_source) = TimeSource::new_mock(Duration::default());
                let queue = Queue::test(config_factory(), &time_source);
                let (_, proof, pool) =
                    crate::runtime::catalog::tests::privacy_resolution_instructions();
                let authority = AccountId::new(ALICE_KEYPAIR.public_key().clone());
                let proposal: InstructionBox = MultisigPropose::new(
                    authority.clone(),
                    MultisigProposalNonce::new([0x91; 32]).unwrap(),
                    vec![if bootstrap { pool } else { proof }],
                    None,
                )
                .into();
                let accepted = accepted_tx_with(
                    authority,
                    &ALICE_KEYPAIR,
                    &time_source,
                    vec![proposal],
                    Metadata::default(),
                );
                register_accepted_tx_authority_for_queue_test(&mut state, &accepted);
                // Torii/gossip resolve the plan before queue custody. Test that full path,
                // including ConfigLaneRouter's state-free probe and the selected fallback.
                queue
                    .route_plan_with_state(&accepted, &state)
                    .expect("opaque proposal routes under committed grammar");
                queue.push(accepted, state.view()).expect("admission preserves the predecessor opaque carrier and permits active Ironwood proposals");
                assert_eq!(queue.active_len(), 1);
            }
        }
    }
    #[test]
    fn an_anonymous_ballot_is_refused_where_the_root_carries_none() {
        let state = State::new(
            world_with_test_domains(),
            Kura::blank_kura_for_testing(),
            LiveQueryStore::start_test(),
        );
        let (_, time_source) = TimeSource::new_mock(Duration::default());
        let queue = Queue::test(config_factory(), &time_source);
        let entry = crate::tx::anonymous_ballot_tests::entrypoint();
        let accepted =
            AcceptedTransaction::new_unchecked_entrypoint(std::borrow::Cow::Owned(entry.clone()));
        assert!(
            queue
                .expiry_deadline_with_enqueue_timestamp(&accepted, None)
                .is_none()
        );
        // This World commits no global root scope and installs no ballot entrypoint: the
        // submission is refused with a verdict before any ballot work, and nothing is kept.
        let failure = queue
            .push(accepted, state.view())
            .expect_err("this root carries no anonymous ballots");
        assert!(
            matches!(&failure.err, Error::UnsupportedTransactionAdmission { reason }
                if reason.starts_with("anonymous_ballot_not_admitted")),
            "{:?}",
            failure.err
        );
        assert_eq!(failure.tx.entrypoint(), &entry);
        assert_eq!(queue.active_len(), 0);
        assert!(queue.txs_per_user.is_empty());
        assert_eq!(queue.pending_ballots.lock().len(), 0);
    }

    fn register_accepted_tx_authority_for_queue_test(
        state: &mut State,
        transaction: &AcceptedTransaction<'_>,
    ) {
        register_test_authority(
            state,
            transaction.authority_opt().expect("signed queue fixture"),
        );
    }
    fn accepted_unique_entrypoint_tx_by_someone(
        time_source: &TimeSource,
    ) -> AcceptedTransaction<'static> {
        let domain_name = unique_test_domain_name("reservation");
        let instructions = vec![InstructionBox::from(Unregister::domain(
            DomainId::try_new(&domain_name, "universal").expect("unique reservation domain"),
        ))];
        accepted_tx_with(
            AccountId::new(ALICE_KEYPAIR.public_key().clone()),
            &ALICE_KEYPAIR,
            time_source,
            instructions,
            Metadata::default(),
        )
    }
    #[cfg(feature = "telemetry")]
    fn accepted_tx_in_dataspace_by_someone(
        dataspace_alias: &str,
        time_source: &TimeSource,
    ) -> AcceptedTransaction<'static> {
        let domain_name = unique_test_domain_name("dummy");
        let instructions = vec![InstructionBox::from(Unregister::domain(
            DomainId::try_new(&domain_name, dataspace_alias).unwrap(),
        ))];
        accepted_tx_with(
            AccountId::new(ALICE_KEYPAIR.public_key().clone()),
            &ALICE_KEYPAIR,
            time_source,
            instructions,
            Metadata::default(),
        )
    }
    #[test]
    fn shared_queue_transactions_have_registered_authority_and_unique_entrypoints() {
        let state = State::new(
            world_with_test_domains(),
            Kura::blank_kura_for_testing(),
            LiveQueryStore::start_test(),
        );
        let (_time_handle, time_source) = TimeSource::new_mock(Duration::default());
        let transactions = [
            accepted_tx_by_someone(&time_source),
            accepted_tx_by_someone(&time_source),
            accepted_tx_by_someone(&time_source),
            accepted_unique_entrypoint_tx_by_someone(&time_source),
            accepted_unique_entrypoint_tx_by_someone(&time_source),
        ];
        let view = state.view();
        let mut hashes = BTreeSet::new();
        for transaction in transactions {
            assert!(
                view.world()
                    .accounts()
                    .get(transaction.authority_opt().expect("signed queue fixture"))
                    .is_some()
            );
            assert!(hashes.insert(transaction.hash_as_entrypoint()));
        }
    }
    #[test]
    fn compute_tx_encoded_len_matches_payload() {
        let (_time_handle, time_source) = TimeSource::new_mock(Duration::default());
        let tx = accepted_tx_by_someone(&time_source);
        let expected = tx.entrypoint_bytes().len();
        assert_eq!(Queue::compute_tx_encoded_len(&tx), expected);
    }
    #[test]
    fn retained_byte_cost_floor_scales_with_incoming_count() {
        let one = Queue::retained_byte_cost_floor_for_transactions(1);
        assert!(one > 0, "each incoming tx must carry a non-zero floor");
        assert_eq!(Queue::retained_byte_cost_floor_for_transactions(0), 0);
        assert_eq!(Queue::retained_byte_cost_floor_for_transactions(3), one * 3);
    }
    #[test]
    fn provisional_queue_manifests_require_fast_quarantine() {
        let (_time_handle, time_source) = TimeSource::new_mock(Duration::default());
        let queue = Queue::test(config_factory(), &time_source);
        let original = queue.lane_manifests.read().clone();
        let error = queue
            .install_provisional_empty_lane_manifests_for_emergency_fast_startup()
            .expect_err("an ordinary Queue cannot install provisional manifests");
        assert_eq!(error.kind(), std::io::ErrorKind::PermissionDenied);
        assert!(Arc::ptr_eq(&*queue.lane_manifests.read(), &original));

        queue
            .enter_emergency_fast_startup()
            .expect("a fresh Queue can enter Fast quarantine");
        queue
            .install_provisional_empty_lane_manifests_for_emergency_fast_startup()
            .expect("a quarantined Queue admits only an empty provisional registry");
        assert!(queue.lane_manifests.read().statuses().is_empty());
        assert!(
            queue
                .lane_manifests
                .read()
                .validate_materialized_source_projection()
                .is_err()
        );
        assert!(queue.emergency_fast_startup.load(Ordering::Acquire));
    }
    #[test]
    fn emergency_fast_queue_quarantine_rejects_local_admission() {
        let mut state = State::new(
            world_with_test_domains(),
            Kura::blank_kura_for_testing(),
            LiveQueryStore::start_test(),
        );
        let (_, time_source) = TimeSource::new_mock(Duration::default());
        let queue = Queue::test(config_factory(), &time_source);
        queue.enter_emergency_fast_startup().unwrap();
        queue.enter_emergency_fast_startup().unwrap();
        assert!(queue.admission_faulted());
        let tx = accepted_tx_by_someone(&time_source);
        register_accepted_tx_authority_for_queue_test(&mut state, &tx);
        let failure = queue
            .push(tx, state.view())
            .expect_err("Fast quarantine rejects admission");
        assert!(matches!(failure.err, Error::AdmissionInvariant { .. }));
        assert_eq!(queue.active_len(), 0);
    }
    #[test]
    fn queue_rejects_unregistered_authority_before_expensive_admission() {
        let state = State::new(
            world_with_test_domains(),
            Kura::blank_kura_for_testing(),
            LiveQueryStore::start_test(),
        );
        let (_time_handle, time_source) = TimeSource::new_mock(Duration::default());
        let queue = Queue::test(config_factory(), &time_source);
        let key_pair = checked_random_queue_keypair();
        let authority = AccountId::new(key_pair.public_key().clone());
        assert!(state.view().world().accounts().get(&authority).is_none());
        let tx = accepted_tx_with(
            authority.clone(),
            &key_pair,
            &time_source,
            vec![InstructionBox::from(Log::new(
                Level::INFO,
                "unregistered authority".into(),
            ))],
            Metadata::default(),
        );
        let failure = queue
            .push(tx, state.view())
            .expect_err("ordinary unregistered authority must fail at queue admission");
        assert!(matches!(
            failure.err,
            Error::UnregisteredAuthority {
                authority: rejected
            } if rejected == authority
        ));
        assert_eq!(queue.active_len(), 0);
    }
    #[test]
    fn queue_preserves_self_registration_bootstrap() {
        let state = State::new(
            world_with_test_domains(),
            Kura::blank_kura_for_testing(),
            LiveQueryStore::start_test(),
        );
        let (_time_handle, time_source) = TimeSource::new_mock(Duration::default());
        let queue = Queue::test(config_factory(), &time_source);
        let key_pair = checked_random_queue_keypair();
        let authority = AccountId::new(key_pair.public_key().clone());
        let tx = accepted_tx_with(
            authority.clone(),
            &key_pair,
            &time_source,
            vec![InstructionBox::from(Register::account(Account::new(
                authority,
            )))],
            Metadata::default(),
        );
        queue
            .push(tx, state.view())
            .expect("exact self-registration remains the intentional bootstrap exception");
        assert_eq!(queue.active_len(), 1);
    }
    #[test]
    fn committed_sealed_signed_alias_releases_ordinary_sibling_carriers() {
        let mut state = State::new(
            world_with_test_domains(),
            Kura::blank_kura_for_testing(),
            LiveQueryStore::start_test(),
        );
        let (_time_handle, time_source) = TimeSource::new_mock(Duration::default());
        let queue = Queue::test(config_factory(), &time_source);
        let (authority, keypair) = gen_account_in("sealed-queue-cleanup");
        let signed = TransactionBuilder::new(
            state.network_id,
            authority,
            iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
        )
        .with_instructions([Log::new(Level::INFO, "sealed queue cleanup".into())])
        .sign(keypair.private_key());
        let deadline = 9;
        let carriers = [[0x51; 32], [0x52; 32]].map(|salt| {
            AcceptedTransaction::new_unchecked_entrypoint(Cow::Owned(
                TransactionEntrypoint::SealedReveal(SealedTransactionReveal::new(
                    compute_sealed_transaction_commitment(
                        &state.network_id,
                        &signed,
                        salt,
                        deadline,
                    ),
                    signed.clone(),
                    salt,
                )),
            ))
        });
        register_accepted_tx_authority_for_queue_test(&mut state, &carriers[0]);
        for carrier in carriers {
            queue
                .push(carrier, state.view())
                .expect("distinct reveal carriers may be pending before either alias commits");
        }
        assert_eq!(queue.active_len(), 2);
        {
            let mut transactions = state.transactions.block();
            transactions
                .insert_block_with_single_tx(signed.hash_as_entrypoint(), nonzero!(1_usize));
            transactions
                .commit()
                .expect("commit authenticated signed reveal alias");
        }

        assert!(
            queue.gossip_batch_with_state(2, &state).is_empty(),
            "committed signed aliases cannot be gossiped again"
        );
        assert_eq!(queue.active_len(), 0);
        assert_eq!(queue.retained_bytes(), 0);
    }
    #[test]
    fn retained_byte_budget_rejects_before_count_capacity_and_releases_on_remove() {
        let kura = Kura::blank_kura_for_testing();
        let query_handle = LiveQueryStore::start_test();
        let state = Arc::new(State::new(world_with_test_domains(), kura, query_handle));
        let (_time_handle, time_source) = TimeSource::new_mock(Duration::default());
        let first = accepted_tx_by_someone(&time_source);
        let first_hash = first.hash_as_entrypoint();
        let first_cost = Queue::retained_byte_cost(Queue::compute_tx_encoded_len(&first));
        let mut cfg = config_factory();
        cfg.capacity = nonzero!(16_usize);
        cfg.capacity_per_user = nonzero!(16_usize);
        cfg.max_retained_bytes = NonZeroU64::new(first_cost).expect("non-zero retained cost");
        let queue = Queue::test(cfg, &time_source);
        queue
            .push(first, state.view())
            .expect("first tx fits budget");
        assert_eq!(queue.retained_bytes(), first_cost);
        let pressure = queue.pressure_snapshot();
        assert!(pressure.saturated_by_bytes);
        assert!(!pressure.saturated_by_count);
        assert!(queue.current_backpressure().is_saturated());
        let second = accepted_tx_by_someone(&time_source);
        let err = queue
            .push(second, state.view())
            .expect_err("byte budget should reject second tx before count capacity");
        assert!(matches!(err.err, Error::Full));
        assert_eq!(queue.active_len(), 1);
        assert_eq!(queue.retained_bytes(), first_cost);
        assert_eq!(
            queue.remove_committed_hashes(std::iter::once(first_hash), None),
            1
        );
        assert_eq!(queue.retained_bytes(), 0);
        assert!(!queue.pressure_snapshot().saturated_by_bytes);
    }
    mod resident_owner_tests {
        use super::*;
        include!("queue/resident_owner_tests.rs");
    }
    mod anonymous_ballot_pressure_tests {
        use super::*;
        include!("queue/anonymous_ballot_pressure_tests.rs");
    }
    include!("queue/current_admission_tests.rs");
    include!("queue/runtime_envelope_admission_tests.rs");
    include!("queue/proved_execution_admission_tests.rs");
    include!("queue/raw_execution_admission_tests.rs");
    include!("queue/keepalive_tests.rs");
    include!("queue/domain_admission_tests.rs");

    #[test]
    fn swap_output_reserves_the_sold_input_once_and_releases_it() {
        use crate::executor::SwapInputReservation;
        use iroha_data_model::transaction::FeeChargeKind;

        let world = world_with_test_domains();
        let trader = iroha_test_samples::ALICE_ID.clone();
        let asset = |name: &str| {
            AssetId::of(
                AssetDefinitionId::derive_from_components(
                    iroha_model_base::domain::DomainId::try_new("fees", "universal").unwrap(),
                    name.parse().unwrap(),
                ),
                trader.clone(),
            )
        };
        let xor = asset("xor");
        let quote = asset("quote");
        let kinds = [FeeChargeKind::Nexus, FeeChargeKind::PipelineGas];
        let reservation = Queue::fee_admission_reservation_from_quote(
            &world.view(),
            &trader,
            FeeAdmissionQuote {
                charges: kinds
                    .map(|kind| FeeChargeBound {
                        kind,
                        asset_definition_id: xor.definition.clone(),
                        max_bound: Quantity::one(),
                    })
                    .to_vec(),
                debit_source: FeeDebitSource::Account(trader.clone()),
                program_revision: None,
                relay_leases: BTreeMap::new(),
                capacities: BTreeMap::new(),
                authority_balances: BTreeMap::from([(xor.clone(), Quantity::zero())]),
                authority_charge_assets: kinds.map(|kind| (kind, xor.clone())).into(),
                swap_input: Some(SwapInputReservation {
                    asset: quote.clone(),
                    amount: Quantity::from(5_u32),
                    available: Quantity::from(9_u32),
                }),
            },
        )
        .unwrap();
        let source = FeeReservationAssetSource::Authority(quote);
        let pending = FeeReservationAssetSource::SwapOutput(trader);
        assert_eq!(
            reservation.asset_charges,
            BTreeMap::from([
                (source.clone(), Quantity::from(5_u32)),
                (pending.clone(), Quantity::one()),
            ])
        );
        let mut store = FeeAdmissionReservationStore::default();
        let first = HashOf::from_untyped_unchecked(Hash::prehashed([7; 32]));
        store.reserve(first, reservation.clone()).unwrap();
        let mut concurrent = reservation.clone();
        concurrent
            .asset_remaining
            .insert(source, Quantity::from(10_u32));
        assert!(store.ensure_capacity(&concurrent).is_err());
        let mut competing_input = reservation.clone();
        competing_input.asset_charges.remove(&pending);
        assert!(store.ensure_capacity(&competing_input).is_err());
        store.release(&first);
        store.ensure_capacity(&reservation).unwrap();
    }

    /// Reserve one unit of the same authority asset using an externally observed State balance.
    pub(crate) fn reserve_unit_fee_for_visibility_test(
        queue: &Queue,
        hash: EntrypointHash,
        available: u32,
    ) -> Result<(), Error> {
        let payer = iroha_test_samples::ALICE_ID.clone();
        let definition = AssetDefinitionId::derive_from_components(
            iroha_model_base::domain::DomainId::try_new("fees", "universal").unwrap(),
            "unit".parse().unwrap(),
        );
        let asset = FeeReservationAssetSource::Authority(AssetId::of(definition, payer.clone()));
        queue.fee_admission_reservations.lock().reserve(
            hash,
            FeeAdmissionReservation {
                program_revision: None,
                beneficiary: payer,
                asset_charges: BTreeMap::from([(asset.clone(), Quantity::one())]),
                asset_remaining: BTreeMap::from([(asset, available.into())]),
                window_charges: BTreeMap::new(),
                window_remaining: BTreeMap::new(),
                relay_lease_charges: BTreeMap::new(),
                relay_lease_remaining: BTreeMap::new(),
            },
        )
    }
    include!("queue/resource_contract_tests.rs");
    #[test]
    fn push_wakes_sumeragi_when_configured() {
        let kura = Kura::blank_kura_for_testing();
        let query_handle = LiveQueryStore::start_test();
        let mut state = State::new(world_with_test_domains(), kura, query_handle);
        let (_time_handle, time_source) = TimeSource::new_mock(Duration::default());
        let queue = Queue::test(config_factory(), &time_source);
        let (wake_tx, wake_rx) = std::sync::mpsc::sync_channel(1);
        queue.set_sumeragi_wake(wake_tx);
        let transaction = accepted_tx_by_someone(&time_source);
        register_accepted_tx_authority_for_queue_test(&mut state, &transaction);
        queue
            .push(transaction, state.view())
            .expect("push should succeed");
        assert!(matches!(wake_rx.try_recv(), Ok(())));
    }
    #[test]
    fn bounded_pending_snapshot_caps_fee_exempt_sccp_transactions() {
        use crate::smartcontracts::isi::sccp::{
            admission::{self, SccpExemptClassV1},
            inbound::{SccpProvenInboundV1, record_proven},
            recipients, store,
            test_support::{ONE_XOR, funded_xor_state, header, install_value_route},
        };
        use iroha_data_model::{
            account::AccountAddress,
            bridge::SccpNetworkV1,
            isi::sccp::SettleSccpV1,
            sccp::{
                inbound::SccpSourceLocatorV1,
                registry::{SCCP_SOURCE_CHAINS_V1, SccpRouteActivationV1},
            },
        };
        use iroha_sccp::v1::payload::SccpTransferPayloadV1;

        let network = SccpNetworkV1::EthereumMainnet;
        let recipients = [0x51_u8, 0x52].map(|seed| {
            KeyPair::try_from_seed(vec![seed; 32], Algorithm::Ed25519)
                .expect("deterministic recipient")
        });
        let alice = AccountId::new(ALICE_KEYPAIR.public_key().clone());
        let mut state = funded_xor_state(&alice, 1_000 * ONE_XOR);
        let mut messages = Vec::new();
        {
            let mut block = state.block(header(1));
            {
                let mut stx = block.transaction();
                stx.world
                    .set_parameter_for_testing(
                        crate::sumeragi::lanes::routing::test_support::metadata(
                            iroha_data_model::block::consensus::SumeragiRootScope::Global,
                        ),
                    )
                    .expect("original signed global routing metadata");
                install_value_route(
                    &mut stx,
                    network,
                    1,
                    SccpRouteActivationV1::Bidirectional,
                    1_000 * ONE_XOR,
                );
                // These already-proven fixture messages exercise admission and selection,
                // not source-chain proof verification or actual token settlement.
                let mut route = store::routes::get(&*stx.world, &network)
                    .cloned()
                    .expect("installed route");
                route.revisions.get_mut(&1).expect("revision").liability = 100 * ONE_XOR;
                store::routes::insert(&mut stx, network, route).expect("backing liability");
                let mut parameters = (*store::parameters::get(&*stx.world)).expect("SCCP");
                // The fixture serves every source chain. Beside the keepalive, the evidence and
                // one advance per chain, the cap leaves room for one self-claim.
                parameters.max_exempt_transactions_per_block =
                    2 + u32::try_from(SCCP_SOURCE_CHAINS_V1.len()).expect("few chains") + 1;
                parameters.enabled = false;
                store::parameters::set(&mut stx, Some(parameters));
                for (nonce, signer) in recipients.iter().enumerate() {
                    let recipient = AccountId::new(signer.public_key().clone());
                    recipients::ensure_registered(&mut stx, &recipient).expect("recipient");
                    let recipient_bytes = AccountAddress::from_account_id(&recipient)
                        .and_then(|address| address.canonical_bytes())
                        .expect("recipient address");
                    let nonce = u64::try_from(nonce).expect("two recipients");
                    let payload = SccpTransferPayloadV1::inbound(
                        network,
                        nonce,
                        1,
                        10 * ONE_XOR,
                        vec![0x44; 20],
                        recipient_bytes,
                    )
                    .expect("inbound payload");
                    let message_id = payload
                        .message_id(stx.network_id().as_bytes())
                        .expect("message id");
                    record_proven(
                        &mut stx,
                        SccpProvenInboundV1 {
                            network,
                            revision: 1,
                            payload: payload.encode().expect("payload bytes"),
                            amount: 10 * ONE_XOR,
                            message_id,
                            source_locator: SccpSourceLocatorV1 {
                                source_height: nonce + 100,
                                block_hash: [7; 32],
                                index_in_block: 0,
                            },
                            fee_due: 0,
                        },
                    )
                    .expect("pending proven message");
                    messages.push(message_id);
                }
                parameters.enabled = true;
                store::parameters::set(&mut stx, Some(parameters));
                stx.apply();
            }
            block
                .commit_world_overlay_for_testing()
                .expect("committed parent World");
        }
        install_single_validator_topology_for_queue_test(&mut state, 0x68);
        let (_time_handle, time_source) = TimeSource::new_mock(Duration::from_millis(2_000));
        let queue = Arc::new(Queue::test(config_factory(), &time_source));
        let accepted = |keypair: &KeyPair, instructions: Vec<InstructionBox>| {
            let transaction = TransactionBuilder::new_with_time_source(
                state.network_id,
                AccountId::new(keypair.public_key().clone()),
                &time_source,
                iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
            )
            .with_instructions(instructions)
            .sign(keypair.private_key());
            let view = state.view();
            AcceptedTransaction::accept_with_time_source(
                transaction,
                state.network_id_ref(),
                view.world().parameters().sumeragi().max_clock_drift(),
                view.world().parameters().transaction(),
                state
                    .transaction_admission_parameters()
                    .require_crypto_policy()
                    .expect("original fixture policy"),
                &time_source,
            )
            .expect("signed queue input accepted")
        };
        // Concurrent self-claims have distinct authenticated recipients and message ids.
        // Both pass the real committed-state classifier; no admission override is used.
        let transactions = vec![
            accepted(
                &recipients[0],
                vec![SettleSccpV1::inbound(messages[0]).into()],
            ),
            accepted(
                &recipients[1],
                vec![SettleSccpV1::inbound(messages[1]).into()],
            ),
            accepted(
                &ALICE_KEYPAIR,
                vec![Log::new(Level::INFO, "ordinary".into()).into()],
            ),
        ];
        let hashes = transactions
            .iter()
            .map(AcceptedTransaction::hash_as_entrypoint)
            .collect::<Vec<_>>();
        for transaction in transactions {
            queue.push(transaction, state.view()).expect("push");
        }
        assert_eq!(
            queue.pending_sccp_exempt.lock().len(),
            2,
            "both authenticated admission claims remain resident before bounded selection"
        );
        let snapshot = queue
            .bounded_pending_snapshot(&state.view(), nonzero!(16_usize))
            .expect("queue selection must remain healthy");
        let selected = snapshot
            .iter()
            .map(AcceptedTransaction::hash_as_entrypoint)
            .collect::<Vec<_>>();
        assert_eq!(
            selected,
            vec![hashes[0], hashes[2]],
            "one eligible SCCP transaction fits the cap; ordinary work is unaffected"
        );
        assert!(
            queue.contains_entrypoint_hash(hashes[1]),
            "the capped one stays queued"
        );
        let view = state.view();
        let classes = snapshot
            .iter()
            .filter_map(|transaction| {
                admission::exempt_class_of_entrypoint(
                    view.world(),
                    transaction.entrypoint(),
                    crate::smartcontracts::isi::sccp::hold::committed_time_ms(&view)
                        .expect("original fixture time"),
                    u64::try_from(view.height())
                        .unwrap_or(u64::MAX)
                        .saturating_add(1),
                )
            })
            .collect::<Vec<_>>();
        assert_eq!(classes, vec![SccpExemptClassV1::SelfClaim]);
        assert_eq!(queue.pending_sccp_exempt.lock().len(), 2);
        assert_eq!(
            queue.pending_sccp_exempt.lock().class_of(&hashes[1]),
            Some(SccpExemptClassV1::SelfClaim),
            "selection preserves the capped input's original admission ownership"
        );
        assert!(
            admission::block_exempt_cap_ok(view.world(), &classes),
            "block validation accepts exactly what the proposer selected"
        );
        assert!(!admission::block_exempt_cap_ok(
            view.world(),
            &[SccpExemptClassV1::SelfClaim; 2]
        ));
    }
    #[test]
    fn sccp_claim_refusals_map_onto_existing_admission_errors() {
        assert!(matches!(
            Queue::sccp_pending_claim_error(SccpPendingClaimErrorV1::NothingNew),
            Error::IsInQueue
        ));
        assert!(matches!(
            Queue::sccp_pending_claim_error(SccpPendingClaimErrorV1::EntrypointClaimed),
            Error::IsInQueue
        ));
        let holder = HashOf::from_untyped_unchecked(Hash::prehashed([7; 32]));
        assert!(matches!(
            Queue::sccp_pending_claim_error(SccpPendingClaimErrorV1::ExclusiveHeld { holder }),
            Error::MaximumTransactionsPerUser
        ));
    }
    #[test]
    fn bounded_pending_snapshot_is_fifo_bounded_and_non_destructive() {
        let kura = Kura::blank_kura_for_testing();
        let query_handle = LiveQueryStore::start_test();
        let state = State::new(world_with_test_domains(), kura, query_handle);
        let (_time_handle, time_source) = TimeSource::new_mock(Duration::default());
        let queue = Arc::new(Queue::test(config_factory(), &time_source));
        let first = accepted_tx_by_someone(&time_source);
        let first_hash = first.hash_as_entrypoint();
        let second = accepted_tx_by_someone(&time_source);
        let second_hash = second.hash_as_entrypoint();
        queue.push(first, state.view()).expect("push first");
        queue.push(second, state.view()).expect("push second");
        let snapshot = queue
            .bounded_pending_snapshot(&state.view(), NonZeroUsize::new(1).expect("non-zero bound"))
            .expect("queue selection must remain healthy");
        assert_eq!(snapshot.len(), 1);
        assert_eq!(snapshot[0].hash_as_entrypoint(), first_hash);
        assert!(queue.contains_entrypoint_hash(first_hash));
        assert!(queue.contains_entrypoint_hash(second_hash));
        assert_eq!(queue.active_len(), 2);
    }
    #[test]
    fn bounded_pending_snapshot_accepts_maximal_scan_limit_without_oversized_allocation() {
        let kura = Kura::blank_kura_for_testing();
        let query_handle = LiveQueryStore::start_test();
        let mut state = State::new(world_with_test_domains(), kura, query_handle);
        let (_time_handle, time_source) = TimeSource::new_mock(Duration::default());
        let queue = Arc::new(Queue::test(config_factory(), &time_source));
        let max_scan = NonZeroUsize::new(usize::MAX).expect("non-zero bound");
        let empty = queue
            .bounded_pending_snapshot(&state.view(), max_scan)
            .expect("an empty queue must not allocate for the configured scan limit");
        assert!(empty.is_empty());

        let first = accepted_tx_by_someone(&time_source);
        register_accepted_tx_authority_for_queue_test(&mut state, &first);
        let first_hash = first.hash_as_entrypoint();
        let second = accepted_tx_by_someone(&time_source);
        register_accepted_tx_authority_for_queue_test(&mut state, &second);
        let second_hash = second.hash_as_entrypoint();
        queue.push(first, state.view()).expect("push first");
        queue.push(second, state.view()).expect("push second");
        let first_snapshot = queue
            .bounded_pending_snapshot(&state.view(), nonzero!(1_usize))
            .expect("select the first transaction");
        assert_eq!(first_snapshot.len(), 1);
        assert_eq!(first_snapshot[0].hash_as_entrypoint(), first_hash);

        let second_snapshot = queue
            .bounded_pending_snapshot(&state.view(), max_scan)
            .expect("allocation must follow the remaining queue suffix");
        assert_eq!(second_snapshot.len(), 1);
        assert_eq!(second_snapshot[0].hash_as_entrypoint(), second_hash);
        assert_eq!(queue.active_len(), 2);
        assert_eq!(queue.queued_len(), 2);
        assert!(queue.contains_entrypoint_hash(first_hash));
        assert!(queue.contains_entrypoint_hash(second_hash));
    }
    #[test]
    fn bounded_pending_snapshot_excludes_committed_front() {
        let state = State::new(
            world_with_test_domains(),
            Kura::blank_kura_for_testing(),
            LiveQueryStore::start_test(),
        );
        let (_, time_source) = TimeSource::new_mock(Duration::default());
        let queue = Arc::new(Queue::test(config_factory(), &time_source));
        let first = accepted_tx_by_someone(&time_source);
        let first_hash = first.hash_as_entrypoint();
        let second = accepted_tx_by_someone(&time_source);
        let second_hash = second.hash_as_entrypoint();
        queue.push(first, state.view()).unwrap();
        queue.push(second, state.view()).unwrap();
        assert_eq!(queue.remove_committed_hashes([first_hash], None), 1);
        let snapshot = queue
            .bounded_pending_snapshot(&state.view(), nonzero!(2_usize))
            .unwrap();
        assert_eq!(snapshot.len(), 1);
        assert_eq!(snapshot[0].hash_as_entrypoint(), second_hash);
        assert_eq!(queue.active_len(), 1);
    }
    #[test]
    fn bounded_pending_windows_skip_committed_inputs_by_key_and_restart_at_the_front() {
        let state = State::new(
            world_with_test_domains(),
            Kura::blank_kura_for_testing(),
            LiveQueryStore::start_test(),
        );
        let (_time_handle, time_source) = TimeSource::new_mock(Duration::default());
        let queue = Arc::new(Queue::test(config_factory(), &time_source));
        let hashes = (0..4)
            .map(|_| {
                let tx = accepted_tx_by_someone(&time_source);
                let hash = tx.hash_as_entrypoint();
                queue.push(tx, state.view()).expect("push input");
                hash
            })
            .collect::<Vec<_>>();
        let sample = |limit: usize| {
            queue
                .bounded_pending_inputs(&state.view(), NonZeroUsize::new(limit).unwrap())
                .expect("queue selection must remain healthy")
                .iter()
                .map(|tx| tx.hash_as_entrypoint())
                .collect::<Vec<_>>()
        };
        assert_eq!(sample(2), hashes[..2]);
        assert_eq!(
            sample(2),
            hashes[2..],
            "the advisory cursor advances through the FIFO"
        );
        // Committed inputs leave by key: no stale entry spends the next window's budget,
        // and sampling restarts at the oldest resident input.
        assert_eq!(
            queue.remove_committed_hashes([hashes[0], hashes[2]], None),
            2
        );
        assert_eq!(sample(2), vec![hashes[1], hashes[3]]);
        assert_eq!(queue.queued_len(), 2);
        queue.assert_pressure_counters_consistent_for_tests();
    }
    #[test]
    fn bounded_pending_inputs_share_resident_shells_without_copying() {
        let state = State::new(
            world_with_test_domains(),
            Kura::blank_kura_for_testing(),
            LiveQueryStore::start_test(),
        );
        let (_time_handle, time_source) = TimeSource::new_mock(Duration::default());
        let queue = Arc::new(Queue::test(config_factory(), &time_source));
        let tx = accepted_tx_by_someone(&time_source);
        let hash = tx.hash_as_entrypoint();
        queue.push(tx, state.view()).expect("push input");
        let retained_bytes = queue.retained_bytes();
        let pending = queue
            .bounded_pending_inputs(&state.view(), nonzero!(4_usize))
            .expect("queue selection must remain healthy");
        assert_eq!(pending.len(), 1);
        assert!(QueuedTransaction::ptr_eq(
            &pending[0],
            queue.txs.get(&hash).unwrap().value()
        ));
        assert_eq!(queue.retained_bytes(), retained_bytes);
        // A sampled handle keeps the resident charge only until its last reader drops.
        assert_eq!(queue.remove_committed_hashes([hash], None), 1);
        assert_eq!(queue.retained_bytes(), retained_bytes);
        drop(pending);
        assert_eq!(queue.retained_bytes(), 0);
    }
    #[test]
    fn holds_entrypoint_frame_tracks_exact_resident_frames() {
        let state = State::new(
            world_with_test_domains(),
            Kura::blank_kura_for_testing(),
            LiveQueryStore::start_test(),
        );
        let (_time_handle, time_source) = TimeSource::new_mock(Duration::default());
        let queue = Queue::test(config_factory(), &time_source);
        let tx = accepted_tx_by_someone(&time_source);
        let hash = tx.hash_as_entrypoint();
        let frame = Hash::new(tx.entrypoint_bytes().as_slice());
        assert!(!queue.holds_entrypoint_frame(&frame));
        assert_eq!(queue.resident_hash_for_frame(&frame), None);
        queue.push(tx, state.view()).expect("push input");
        assert!(queue.holds_entrypoint_frame(&frame));
        assert_eq!(queue.resident_hash_for_frame(&frame), Some(hash));
        assert!(!queue.holds_entrypoint_frame(&Hash::new(b"another canonical frame")));
        assert_eq!(queue.remove_committed_hashes([hash], None), 1);
        assert_eq!(queue.resident_hash_for_frame(&frame), None);
        assert!(
            !queue.holds_entrypoint_frame(&frame),
            "removal retires the frame digest with its admission"
        );
    }
    #[test]
    fn count_pending_transactions_matches_copied_enumeration_without_copying() {
        let state = State::new(
            world_with_test_domains(),
            Kura::blank_kura_for_testing(),
            LiveQueryStore::start_test(),
        );
        let (_time_handle, time_source) = TimeSource::new_mock(Duration::default());
        let queue = Queue::test(config_factory(), &time_source);
        let hashes = (0..3)
            .map(|_| {
                let tx = accepted_tx_by_someone(&time_source);
                let hash = tx.hash_as_entrypoint();
                queue.push(tx, state.view()).expect("push input");
                hash
            })
            .collect::<Vec<_>>();
        let view = state.view();
        assert_eq!(queue.count_pending_transactions(&view, |_| true), 3);
        let selected = |tx: &AcceptedTransaction<'static>| tx.hash_as_entrypoint() != hashes[1];
        assert_eq!(
            queue.count_pending_transactions(&view, selected),
            queue
                .all_transactions(&view)
                .filter(|tx| selected(tx))
                .count()
        );
        assert_eq!(queue.count_pending_transactions(&view, selected), 2);
        assert_eq!(queue.active_len(), 3, "counting never transfers ownership");
    }
    #[test]
    fn count_pending_transactions_for_authority_filters_before_the_predicate() {
        let state = State::new(
            world_with_test_domains(),
            Kura::blank_kura_for_testing(),
            LiveQueryStore::start_test(),
        );
        let (other, key_pair) = gen_account_in("wonderland");
        register_test_authority(&state, &other);
        let (clock, time) = TimeSource::new_mock(Duration::default());
        let queue = Queue::test(config_factory(), &time);
        queue
            .push(accepted_tx_by_someone(&time), state.view())
            .unwrap();
        let tx = accepted_tx_by(other.clone(), &key_pair, &time);
        let hash = tx.hash_as_entrypoint();
        queue.push(tx, state.view()).unwrap();
        let view = state.view();
        assert_eq!(queue.count_pending_transactions(&view, |_| true), 2);
        let mut visited = Vec::new();
        let matches = queue.count_pending_transactions_for_authority(&view, &other, |tx| {
            visited.push(tx.hash_as_entrypoint());
            false
        });
        assert_eq!(matches, 0);
        assert_eq!(visited, [hash]);
        assert_eq!(
            queue.count_pending_transactions_for_authority(&view, &other, |_| true),
            1
        );
        clock.advance(Duration::from_secs(101));
        assert_eq!(
            queue.count_pending_transactions_for_authority(&view, &other, |_| {
                panic!("expired input reached predicate")
            }),
            0
        );
        assert_eq!(
            queue.active_len(),
            2,
            "enumeration does not remove residents"
        );
    }
    #[test]
    fn admission_privacy_registry_is_rebuilt_only_for_a_new_manifest_snapshot() {
        let (_time_handle, time_source) = TimeSource::new_mock(Duration::default());
        let queue = Queue::test(config_factory(), &time_source);
        let budget = iroha_allocation::AllocationBudget::new(1024 * 1024);
        let mut status = queue
            .lane_manifests
            .read()
            .status(LaneId::SINGLE)
            .unwrap()
            .clone();
        status.privacy_commitments = vec![LanePrivacyCommitment::merkle(
            LaneCommitmentId::new(7),
            MerkleCommitment::from_root_bytes([0x11; 32], 4),
        )];
        let manifests = Arc::new(LaneManifestRegistry::from_statuses(BTreeMap::from([(
            LaneId::SINGLE,
            status,
        )])));
        let first = queue
            .admission_privacy_registry_for(
                &manifests,
                &budget,
                &mut QueuePrivacyRetirements::default(),
            )
            .expect("original fixture pool");
        let second = queue
            .admission_privacy_registry_for(
                &manifests,
                &budget,
                &mut QueuePrivacyRetirements::default(),
            )
            .expect("original fixture pool");
        assert!(LanePrivacyRegistry::ptr_eq(&first, &second));
        let replacement = Arc::new(LaneManifestRegistry::from_statuses(BTreeMap::from([(
            LaneId::SINGLE,
            manifests.status(LaneId::SINGLE).unwrap().clone(),
        )])));
        let third = queue
            .admission_privacy_registry_for(
                &replacement,
                &budget,
                &mut QueuePrivacyRetirements::default(),
            )
            .expect("original fixture pool");
        assert!(!LanePrivacyRegistry::ptr_eq(&first, &third));
        assert_eq!(
            third.is_empty(),
            LanePrivacyRegistry::try_from_manifest_registry(&replacement, &budget)
                .unwrap()
                .is_empty()
        );
        assert!(LanePrivacyRegistry::ptr_eq(
            &third,
            &queue
                .admission_privacy_registry_for(
                    &replacement,
                    &budget,
                    &mut QueuePrivacyRetirements::default()
                )
                .expect("original fixture pool")
        ));
    }
    #[test]
    fn native_snapshot_retains_encoded_length_and_gas_until_commit_cleanup() {
        let state = State::new(
            world_with_test_domains(),
            Kura::blank_kura_for_testing(),
            LiveQueryStore::start_test(),
        );
        let (_, time_source) = TimeSource::new_mock(Duration::default());
        let queue = Arc::new(Queue::test(config_factory(), &time_source));
        let tx = accepted_tx_by_someone(&time_source);
        let hash = tx.hash_as_entrypoint();
        let signed_len = tx.encoded_len();
        let original_frame = tx.entrypoint_bytes();
        let encoded_len = original_frame.len();
        let expected_gas = Queue::compute_proposal_gas_cost(&tx, &gas::DEFAULT_ZK_GAS).unwrap();
        queue.push(tx, state.view()).unwrap();
        let snapshot = queue
            .bounded_pending_snapshot(&state.view(), nonzero!(1_usize))
            .unwrap();
        assert_eq!(snapshot[0].entrypoint_bytes().len(), encoded_len);
        assert_eq!(snapshot[0].encoded_len(), signed_len);
        assert_eq!(
            snapshot[0].entrypoint_bytes().as_slice(),
            original_frame.as_slice()
        );
        assert_eq!(
            Queue::compute_proposal_gas_cost(&snapshot[0], &gas::DEFAULT_ZK_GAS)
                .expect("completed proposal gas quote"),
            expected_gas
        );
        drop(snapshot);
        assert_eq!(*queue.tx_encoded_len.get(&hash).unwrap(), encoded_len);
        assert_eq!(*queue.tx_gas_cost.get(&hash).unwrap(), expected_gas);
        assert_eq!(queue.remove_committed_hashes([hash], None), 1);
        assert!(queue.tx_encoded_len.is_empty());
        assert!(queue.tx_gas_cost.is_empty());
    }
    #[test]
    fn sealed_network_sources_preserve_routing_identity_and_queue_costs() {
        let (_time_handle, time_source) = TimeSource::new_mock(Duration::from_secs(1));
        let (authority, keypair) = gen_account_in("sealed-network-queue");
        let signed = TransactionBuilder::new_with_time_source(
            queue_test_network_id(),
            authority.clone(),
            &time_source,
            FeePaymentIntent::authority(Vec::new(), None),
        )
        .with_instructions([Log::new(Level::INFO, "sealed queue accounting".into())])
        .sign(keypair.private_key());
        let salt = [0x53; 32];
        let deadline = 9;
        let commitment_hash = compute_sealed_transaction_commitment(
            &queue_test_network_id(),
            &signed,
            salt,
            deadline,
        );
        let commitment = SignedSealedTransactionCommitment::sign(
            SealedTransactionCommitmentPayload::new(
                queue_test_network_id(),
                authority.clone(),
                commitment_hash,
                2,
                deadline,
                None,
            ),
            keypair.private_key(),
        );
        let reveal = SealedTransactionReveal::new(commitment_hash, signed.clone(), salt);
        let accept = |entrypoint| {
            AcceptedTransaction::accept_entrypoint_at_time(
                entrypoint,
                &queue_test_network_id(),
                Duration::ZERO,
                TransactionParameters::default(),
                &iroha_data_model::crypto_admission_policy::CryptoAdmissionPolicyV1::new(vec![
                    iroha_crypto::Algorithm::Ed25519,
                    iroha_crypto::Algorithm::Secp256k1,
                ])
                .expect("this stateless fixture explicitly selects Ed25519 and Secp256k1"),
                signed.creation_time(),
            )
            .expect("signed Network source passes stateless admission")
        };
        let external = accept(TransactionEntrypoint::External(signed.clone()));
        let revealed = accept(TransactionEntrypoint::SealedReveal(reveal));
        let committed = accept(TransactionEntrypoint::SealedCommitment(commitment));
        assert_ne!(revealed.hash_as_entrypoint(), external.hash_as_entrypoint());
        assert_eq!(revealed.external(), Some(&signed));
        assert_eq!(committed.external(), None);
        assert_eq!(
            crate::tx::exact_signed_transaction_hash(revealed.entrypoint()),
            Some(signed.hash()),
        );
        assert_eq!(
            crate::tx::exact_signed_transaction_hash(committed.entrypoint()),
            None
        );
        let TransactionEntrypoint::SealedReveal(original_reveal) = revealed.entrypoint() else {
            panic!("the accepted original remains a sealed reveal");
        };
        assert_eq!(original_reveal.signed_transaction, signed);
        assert_eq!(revealed.creation_time(), external.creation_time());
        assert_eq!(revealed.time_to_live(), external.time_to_live());
        assert_eq!(committed.creation_time(), Duration::ZERO);
        assert_eq!(committed.time_to_live(), None);
        assert_eq!(
            TransactionRoutingView::authority_opt(&revealed),
            Some(&authority)
        );
        assert_eq!(
            TransactionRoutingView::authority_opt(&committed),
            Some(&authority)
        );
        assert_eq!(
            TransactionRoutingView::executable(&revealed),
            TransactionRoutingView::executable(&external),
        );
        assert!(TransactionRoutingView::executable(&committed).is_none());
        assert_eq!(
            TransactionRoutingView::routing_hash(&revealed),
            TransactionRoutingView::routing_hash(&external),
        );
        assert_eq!(
            TransactionRoutingView::routing_hash(&committed),
            Hash::from(committed.hash_as_entrypoint()),
        );
        assert!(TransactionRoutingView::any_matching_instruction(
            &revealed,
            &mut |_| true
        ));
        assert!(!TransactionRoutingView::any_matching_instruction(
            &committed,
            &mut |_| true
        ));
        assert_eq!(
            Queue::compute_proposal_gas_cost(&revealed, &gas::DEFAULT_ZK_GAS)
                .expect("completed proposal gas quote"),
            Queue::compute_proposal_gas_cost(&external, &gas::DEFAULT_ZK_GAS)
                .expect("completed proposal gas quote")
        );
        let commitment_cost = gas::meter_sealed_transaction_commitment(committed.encoded_len());
        assert_eq!(
            Queue::compute_proposal_gas_cost(&committed, &gas::DEFAULT_ZK_GAS)
                .expect("completed proposal gas quote"),
            commitment_cost
        );
    }
    #[test]
    fn proposal_gas_cost_fails_closed_and_charges_signed_runtime_limit() {
        let (_time_handle, time_source) = TimeSource::new_mock(Duration::default());
        let network_id = queue_test_network_id();
        let (authority, keypair) = gen_account_in("wonderland");
        let build_unchecked = |executable: Executable,
                               gas_limit: Option<NonZeroU64>|
         -> AcceptedTransaction<'static> {
            let signed = TransactionBuilder::new_with_time_source(
                network_id,
                authority.clone(),
                &time_source,
                iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), gas_limit),
            )
            .with_executable(executable)
            .sign(keypair.private_key());
            AcceptedTransaction::new_unchecked(Cow::Owned(signed))
        };
        let missing_limit =
            build_unchecked(Executable::Ivm(IvmBytecode::from_compiled(vec![0])), None);
        assert!(
            matches!(
                Queue::compute_proposal_gas_cost(&missing_limit, &gas::DEFAULT_ZK_GAS),
                Err(crate::execution_attempt::ExecutionAttemptError::Rejected(
                    ProposalGasCostError::MissingSignedGasLimit
                ))
            ),
            "an invariant violation must not become zero-cost proposal work"
        );
        let missing_signed = missing_limit.external().expect("external fixture").clone();
        let missing_salt = [0x54; 32];
        let missing_reveal = AcceptedTransaction::new_unchecked_entrypoint(Cow::Owned(
            TransactionEntrypoint::SealedReveal(SealedTransactionReveal::new(
                compute_sealed_transaction_commitment(
                    &network_id,
                    &missing_signed,
                    missing_salt,
                    9,
                ),
                missing_signed,
                missing_salt,
            )),
        ));
        assert!(
            matches!(
                Queue::compute_proposal_gas_cost(&missing_reveal, &gas::DEFAULT_ZK_GAS),
                Err(crate::execution_attempt::ExecutionAttemptError::Rejected(
                    ProposalGasCostError::MissingSignedGasLimit
                ))
            ),
            "wrapping an invalid runtime gas owner in a sealed reveal must not make it free"
        );
        let invocation = iroha_data_model::transaction::executable::ContractInvocation {
            contract_address: "irohac1qyqqqqqqqqqqqqputuv64zhf0a0a4hhlqdj2lhnwuzq4xjq3qexfh"
                .parse()
                .expect("contract address"),
            expected_code_hash: Hash::new(b"proposal-gas-contract-code"),
            entrypoint: "run".to_owned(),
            arguments: None,
        };
        let signed_limit = NonZeroU64::new(77).expect("non-zero gas fixture");
        let runtime_executables = [
            Executable::ContractCall(invocation.clone()),
            Executable::Ivm(IvmBytecode::from_compiled(vec![0])),
            Executable::IvmProved(iroha_data_model::transaction::IvmProved {
                bytecode: IvmBytecode::from_compiled(vec![0]),
                overlay: vec![sample_unregister_instruction()].into(),
                events_commitment: Hash::new(b"proposal-gas-events"),
                gas_policy_commitment: Hash::new(b"proposal-gas-policy"),
            }),
            Executable::Batch(
                vec![
                    ExecutableBatchItem::Instruction(sample_unregister_instruction()),
                    ExecutableBatchItem::ContractCall(invocation),
                ]
                .into(),
            ),
        ];
        for executable in runtime_executables {
            let missing = build_unchecked(executable.clone(), None);
            assert!(matches!(
                Queue::compute_proposal_gas_cost(&missing, &gas::DEFAULT_ZK_GAS),
                Err(crate::execution_attempt::ExecutionAttemptError::Rejected(
                    ProposalGasCostError::MissingSignedGasLimit
                ))
            ));
            let accepted = build_unchecked(executable, Some(signed_limit));
            assert_eq!(
                Queue::compute_proposal_gas_cost(&accepted, &gas::DEFAULT_ZK_GAS)
                    .expect("completed proposal gas quote"),
                signed_limit.get(),
                "every runtime-dependent executable must consume its signed upper bound"
            );
        }
        let native_instruction = sample_unregister_instruction();
        let native_expected = gas::meter_instruction(&native_instruction, &gas::DEFAULT_ZK_GAS)
            .expect("native gas quote");
        let batch = build_unchecked(
            Executable::Batch(
                vec![
                    ExecutableBatchItem::Instruction(native_instruction.clone()),
                    ExecutableBatchItem::Instruction(native_instruction.clone()),
                ]
                .into(),
            ),
            None,
        );
        assert_eq!(
            Queue::compute_proposal_gas_cost(&batch, &gas::DEFAULT_ZK_GAS)
                .expect("instruction-only batch needs no signed limit"),
            native_expected.saturating_mul(2),
        );
        let native = build_unchecked(
            Executable::Instructions(vec![native_instruction].into()),
            Some(NonZeroU64::new(999).expect("non-zero ignored native limit")),
        );
        assert_eq!(
            Queue::compute_proposal_gas_cost(&native, &gas::DEFAULT_ZK_GAS)
                .expect("completed proposal gas quote"),
            native_expected,
            "deterministic native work remains charged by the instruction meter"
        );
    }
    #[test]
    fn queued_tx_metadata_cleared_on_committed_batch_cleanup() {
        let state = State::new(
            world_with_test_domains(),
            Kura::blank_kura_for_testing(),
            LiveQueryStore::start_test(),
        );
        let (_, time_source) = TimeSource::new_mock(Duration::default());
        let queue = Arc::new(Queue::test(config_factory(), &time_source));
        let first = accepted_tx_by_someone(&time_source);
        let second = accepted_tx_by_someone(&time_source);
        let hashes = [first.hash_as_entrypoint(), second.hash_as_entrypoint()];
        queue.push(first, state.view()).unwrap();
        queue.push(second, state.view()).unwrap();
        assert_eq!(
            queue
                .bounded_pending_snapshot(&state.view(), nonzero!(2_usize))
                .unwrap()
                .len(),
            2
        );
        assert_eq!(queue.remove_committed_hashes(hashes, None), 2);
        assert_eq!(queue.remove_committed_hashes(hashes, None), 0);
        assert!(queue.txs.is_empty());
        assert!(queue.tx_encoded_len.is_empty());
        assert!(queue.tx_gas_cost.is_empty());
    }
    #[test]
    #[allow(clippy::too_many_lines)]
    fn native_snapshots_preserve_order_accounting_and_pending_metadata() {
        let mut state = State::new(
            world_with_test_domains(),
            Kura::blank_kura_for_testing(),
            LiveQueryStore::start_test(),
        );
        install_single_validator_topology_for_queue_test(&mut state, 0xC2);
        let (_time_handle, time_source) = TimeSource::new_mock(Duration::default());
        let mut cfg = config_factory();
        cfg.capacity = nonzero!(8_usize);
        cfg.capacity_per_user = nonzero!(8_usize);
        let mut queue = Queue::test(cfg, &time_source);
        let (event_sender, mut event_receiver) = tokio::sync::broadcast::channel(16);
        queue.events_sender = event_sender;
        let queue = Arc::new(queue);
        let transactions = (0..4)
            .map(|_| accepted_tx_by_someone(&time_source))
            .collect::<Vec<_>>();
        let hashes = transactions
            .iter()
            .map(super::super::tx::AcceptedTransaction::hash_as_entrypoint)
            .collect::<Vec<_>>();
        for tx in transactions {
            queue.push(tx, state.view()).expect("push transaction");
        }
        while event_receiver.try_recv().is_ok() {}
        let retained_bytes_before = queue.retained_bytes();
        let per_user_before = queue
            .txs_per_user
            .iter()
            .map(|entry| (entry.key().clone(), *entry.value()))
            .collect::<BTreeMap<_, _>>();
        let routing_before = hashes
            .iter()
            .map(|hash| {
                (
                    *hash,
                    queue
                        .routing_plans
                        .get(hash)
                        .map(|entry| entry.value().clone())
                        .expect("routing plan"),
                )
            })
            .collect::<BTreeMap<_, _>>();
        let enqueue_times_before = hashes
            .iter()
            .map(|hash| {
                (
                    *hash,
                    queue
                        .tx_enqueued_at_ms
                        .get(hash)
                        .map(|entry| *entry.value())
                        .expect("enqueue timestamp"),
                )
            })
            .collect::<BTreeMap<_, _>>();
        let expiry_before = queue.pending_order.lock().entries();
        let gossip_len_before = queue.pending_order.lock().gossip_len();
        #[cfg(feature = "telemetry")]
        let teu_before = queue
            .tx_teu
            .iter()
            .map(|entry| {
                (
                    *entry.key(),
                    (
                        entry.value().lane_id,
                        entry.value().dataspace_id,
                        entry.value().teu,
                    ),
                )
            })
            .collect::<BTreeMap<_, _>>();
        let state_view = state.view();
        for _ in 0..2 {
            let snapshot = queue
                .bounded_pending_snapshot(&state_view, nonzero!(4_usize))
                .unwrap();
            assert_eq!(
                snapshot
                    .iter()
                    .map(AcceptedTransaction::hash_as_entrypoint)
                    .collect::<Vec<_>>(),
                hashes
            );
            drop(snapshot);
        }
        assert_eq!(queue.active_len(), 4);
        assert_eq!(queue.queued_len(), 4);
        assert_eq!(queue.retained_bytes(), retained_bytes_before);
        assert_eq!(
            queue
                .txs_per_user
                .iter()
                .map(|entry| (entry.key().clone(), *entry.value()))
                .collect::<BTreeMap<_, _>>(),
            per_user_before
        );
        assert_eq!(
            hashes
                .iter()
                .map(|hash| {
                    (
                        *hash,
                        queue
                            .routing_plans
                            .get(hash)
                            .map(|entry| entry.value().clone())
                            .expect("routing plan after return"),
                    )
                })
                .collect::<BTreeMap<_, _>>(),
            routing_before
        );
        assert_eq!(
            hashes
                .iter()
                .map(|hash| {
                    (
                        *hash,
                        queue
                            .tx_enqueued_at_ms
                            .get(hash)
                            .map(|entry| *entry.value())
                            .expect("enqueue timestamp after return"),
                    )
                })
                .collect::<BTreeMap<_, _>>(),
            enqueue_times_before
        );
        assert_eq!(queue.pending_order.lock().entries(), expiry_before);
        assert_eq!(queue.pending_order.lock().gossip_len(), gossip_len_before);
        assert!(
            matches!(
                event_receiver.try_recv(),
                Err(tokio::sync::broadcast::error::TryRecvError::Empty)
            ),
            "guard return must not emit a duplicate Queued event"
        );
        #[cfg(feature = "telemetry")]
        assert_eq!(
            queue
                .tx_teu
                .iter()
                .map(|entry| {
                    (
                        *entry.key(),
                        (
                            entry.value().lane_id,
                            entry.value().dataspace_id,
                            entry.value().teu,
                        ),
                    )
                })
                .collect::<BTreeMap<_, _>>(),
            teu_before
        );
        assert_eq!(queue.remove_committed_hashes(hashes, None), 4);
        assert!(queue.txs.is_empty());
    }
    include!("queue/queue_metadata_and_admission_tests.rs");
    include!("queue/instruction_and_state_routing_tests.rs");
    include!("queue/routing_batch_admission_tests.rs");
    include!("queue/gossip_admission_tests.rs");
    include!("queue/ingress_admission_tests.rs");
    include!("queue/config_factory_test_support.rs");
    /// Author the exact four zero rates selected by routing-only component fixtures.
    fn zero_rate_routing_fees() -> iroha_data_model::block::consensus::RootFeePolicy {
        let mut fees = iroha_config::parameters::defaults::nexus::fees::genesis_policy();
        fees.base_fee = Quantity::zero();
        fees.per_byte_fee = Quantity::zero();
        fees.per_instruction_fee = Quantity::zero();
        fees.per_gas_unit_fee = Quantity::zero();
        fees
    }

    /// Put the caller's complete fee policy in this explicit pre-chain component World.
    fn world_with_explicit_queue_fees(
        mut world: World,
        fees: iroha_data_model::block::consensus::RootFeePolicy,
    ) -> World {
        world
            .set_parameter_for_testing(iroha_data_model::parameter::Parameter::Custom(
                fees.into_custom_parameter()
                    .expect("valid complete queue fixture fee policy"),
            ))
            .expect("explicit complete queue fixture fee policy");
        world
    }

    #[test]
    fn routing_fee_authoring_preserves_full_policy_and_unrelated_defaults() {
        let defaults = iroha_config::parameters::defaults::nexus::fees::genesis_policy();
        let fees = zero_rate_routing_fees();
        assert_eq!(fees.base_fee, Quantity::zero());
        assert_eq!(fees.per_byte_fee, Quantity::zero());
        assert_eq!(fees.per_instruction_fee, Quantity::zero());
        assert_eq!(fees.per_gas_unit_fee, Quantity::zero());
        assert_eq!(fees.fee_asset_id, defaults.fee_asset_id);
        assert_eq!(fees.fee_sink_account_id, defaults.fee_sink_account_id);
        assert_eq!(
            fees.sponsor_vault_custody_account_id,
            defaults.sponsor_vault_custody_account_id
        );
        assert_eq!(
            fees.successful_claim_fee_exempt_authorities,
            defaults.successful_claim_fee_exempt_authorities
        );
        let zero_world = world_with_explicit_queue_fees(world_with_test_domains(), fees.clone());
        assert_eq!(zero_world.parameters.view().get().root_fees(), Some(&fees));
        let default_world =
            world_with_explicit_queue_fees(world_with_test_domains(), defaults.clone());
        assert_eq!(
            default_world.parameters.view().get().root_fees(),
            Some(&defaults)
        );
        // The public schedule charges payload bytes and metered gas. Native
        // instructions contribute gas without a separate instruction charge.
        assert_eq!(defaults.base_fee, Quantity::zero());
        assert_ne!(defaults.per_byte_fee, Quantity::zero());
        assert_eq!(defaults.per_instruction_fee, Quantity::zero());
        assert_ne!(defaults.per_gas_unit_fee, Quantity::zero());
        // A separately authored instruction charge must also survive routing.
        let mut instruction_fees = fees.clone();
        instruction_fees.per_instruction_fee = Quantity::one();
        let priced = nexus_routing_fixture_with_nexus(Nexus::default(), instruction_fees.clone());
        assert_eq!(
            priced.state.world.parameters.view().get().root_fees(),
            Some(&instruction_fees)
        );
        let fixture = nexus_routing_fixture_with_nexus(Nexus::default(), fees.clone());
        assert_eq!(
            fixture.state.world.parameters.view().get().root_fees(),
            Some(&fees)
        );
        let default_fixture = nexus_routing_fixture();
        assert_eq!(
            default_fixture
                .state
                .world
                .parameters
                .view()
                .get()
                .root_fees(),
            Some(&defaults)
        );
    }

    /// Choose the complete initial catalog before constructing State and Kura.
    fn test_nexus_for_routes(routes: &[(LaneId, DataSpaceId)]) -> Nexus {
        let (lane_catalog, dataspace_catalog) = Queue::test_catalogs_for_routes(routes);
        let mut nexus = Nexus::default();
        nexus.lane_catalog = (*lane_catalog).clone();
        nexus.configured_lane_catalog = nexus.lane_catalog.clone();
        nexus.lane_config = LaneGeometry::from_catalog(&nexus.lane_catalog);
        nexus.dataspace_catalog = (*dataspace_catalog).clone();
        nexus.configured_dataspace_catalog = nexus.dataspace_catalog.clone();
        let primary = nexus
            .lane_catalog
            .lanes()
            .iter()
            .find(|lane| lane.id == nexus.routing_policy.default_lane)
            .expect("fixture catalog contains the primary route");
        nexus.routing_policy.default_dataspace = primary.dataspace_id;
        nexus
    }
    fn world_with_uaid_account(
        uaid: UniversalAccountId,
        dataspace: DataSpaceId,
        bind_manifest: bool,
    ) -> (World, AccountId, KeyPair) {
        let (account_id, key_pair) = gen_account_in("wonderland");
        let domain_id: DomainId = DomainId::try_new("wonderland", "universal").expect("Valid");
        let domain = Domain::new(domain_id.clone()).build(&account_id);
        let account = Account::new(account_id.clone())
            .with_uaid(Some(uaid))
            .build(&account_id);
        let mut world = World::with([domain], [account], []);
        // This queue component has explicit Global routing metadata; its UAID
        // fixtures do not authenticate a native genesis or publication source.
        let mut parameters = crate::state::parameter_cell_block_for_testing(&world)
            .expect("funded original parameter-only fixture block");
        crate::state::set_parameter_cell_for_testing(
            &mut parameters,
            crate::sumeragi::lanes::routing::test_support::metadata(
                iroha_data_model::block::consensus::SumeragiRootScope::Global,
            ),
            world.sccp_committee_generations.allocation_budget(),
        )
        .expect("valid fixture parameters");
        parameters.commit();
        if bind_manifest {
            let manifest = AssetPermissionManifest {
                version: ManifestVersion::default(),
                uaid,
                dataspace,
                issued_ms: 1,
                activation_epoch: 1,
                expiry_epoch: None,
                entries: Vec::new(),
            };
            let mut record = SpaceDirectoryManifestRecord::new(manifest);
            record.lifecycle.mark_activated(1);
            let mut set = SpaceDirectoryManifestSet::default();
            set.upsert(record);
            world.space_directory_manifests.insert(uaid, set);
            let mut bindings = UaidDataspaceBindings::default();
            bindings.bind_account(dataspace, account_id.clone());
            world.uaid_dataspaces.insert(uaid, bindings);
        }
        (world, account_id, key_pair)
    }
    include!("queue/teu_limit_and_backlog_tests.rs");
    include!("queue/routing_projection_resilience_tests.rs");
    include!("queue/capacity_and_concurrency_tests.rs");
    include!("queue/pressure_resync_tests.rs");
    include!("queue/expiry_tracking_tests.rs");
    include!("queue/pending_sampling_tests.rs");
    #[test]
    fn native_snapshot_drop_keeps_metadata_until_global_application_cleanup() {
        let state = State::new(
            world_with_test_domains(),
            Kura::blank_kura_for_testing(),
            LiveQueryStore::start_test(),
        );
        let (_clock, time) = TimeSource::new_mock(Duration::default());
        let queue = Arc::new(Queue::test(config_factory(), &time));
        let tx = accepted_tx_by_someone(&time);
        let hash = tx.hash_as_entrypoint();
        let encoded_len = tx.entrypoint_bytes().len();
        let gas = Queue::compute_proposal_gas_cost(&tx, &gas::DEFAULT_ZK_GAS)
            .expect("signature-bound gas");
        queue
            .push(tx, state.view())
            .expect("admit original signed input");
        let snapshot = queue
            .bounded_pending_snapshot(&state.view(), nonzero!(1_usize))
            .expect("snapshot");
        assert_eq!(snapshot[0].hash_as_entrypoint(), hash);
        drop(snapshot);
        assert_eq!(queue.active_len(), 1);
        assert_eq!(queue.queued_len(), 1);
        assert_eq!(
            *queue.tx_encoded_len.get(&hash).expect("retained bytes"),
            encoded_len
        );
        assert_eq!(*queue.tx_gas_cost.get(&hash).expect("retained gas"), gas);
        assert_eq!(queue.remove_committed_hashes([hash], None), 1);
        assert_eq!(queue.remove_committed_hashes([hash], None), 0);
        assert_eq!(queue.active_len(), 0);
        assert_eq!(queue.queued_len(), 0);
        assert_eq!(queue.retained_bytes(), 0);
        assert!(queue.tx_encoded_len.is_empty());
        assert!(queue.tx_gas_cost.is_empty());
        assert!(queue.routing_plans.is_empty());
        assert!(
            queue
                .fee_admission_reservations
                .lock()
                .live_by_entrypoint
                .is_empty()
        );
    }

    #[test]
    fn native_snapshot_does_not_reserve_input_against_later_lane_sampling() {
        let state = State::new(
            world_with_test_domains(),
            Kura::blank_kura_for_testing(),
            LiveQueryStore::start_test(),
        );
        let (_clock, time) = TimeSource::new_mock(Duration::default());
        let queue = Arc::new(Queue::test(config_factory(), &time));
        let tx = accepted_tx_by_someone(&time);
        let hash = tx.hash_as_entrypoint();
        queue
            .push(tx, state.view())
            .expect("admit original signed input");
        let first = queue
            .bounded_pending_snapshot(&state.view(), nonzero!(1_usize))
            .expect("first sample");
        let second = queue
            .bounded_pending_snapshot(&state.view(), nonzero!(1_usize))
            .expect("second sample");
        assert_eq!(first[0].hash_as_entrypoint(), hash);
        assert_eq!(second[0].hash_as_entrypoint(), hash);
        assert_eq!(queue.active_len(), 1);
        assert_eq!(queue.queued_len(), 1);
    }
}

#[cfg(test)]
#[test]
fn original_fee_admission_refusal_preserves_queue_retry_owner() {
    let budget = iroha_allocation::AllocationBudget::new(8);
    let occupied = budget.try_reserve_bytes(8).unwrap();
    let original = budget.try_reserve_bytes(1).unwrap_err();
    let error = Queue::map_nexus_fee_admission_error(
        crate::execution_attempt::ExecutionAttemptError::Deferred(original.clone().into()),
    );
    let Error::Deferred(owner) = error else {
        panic!("local fee refusal became a completed queue rejection");
    };
    assert_eq!(owner.allocation_refusal(), Some(&original));
    let deterministic = Queue::map_nexus_fee_admission_error(
        NexusFeeAdmissionError::Rejected {
            code: FeeRejectionCode::AuthorityPayerInsufficient,
            reason: "actual insufficient balance".into(),
        }
        .into(),
    );
    assert!(matches!(
        deterministic,
        Error::NexusFeeAdmissionRejected {
            code: FeeRejectionCode::AuthorityPayerInsufficient,
            ..
        }
    ));
    drop(occupied);
}

#[cfg(test)]
#[test]
fn original_routing_refusal_preserves_queue_retry_owner_and_completed_errors() {
    let budget = iroha_allocation::AllocationBudget::new(8);
    let occupied = budget.try_reserve_bytes(8).unwrap();
    let original = budget.try_reserve_bytes(1).unwrap_err();
    let error = Error::from(RoutingResolveError::Deferred(original.clone().into()));
    let Error::Deferred(owner) = error else {
        panic!("unfinished routing became a completed queue rejection");
    };
    assert_eq!(owner.allocation_refusal(), Some(&original));
    assert!(matches!(
        Error::from(RoutingResolveError::StaleRoutingPlan),
        Error::UnresolvedRoute { .. }
    ));
    drop(occupied);
    assert!(budget.try_reserve_bytes(1).is_ok());
}
