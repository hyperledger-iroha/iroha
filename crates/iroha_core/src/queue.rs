//! Module with queue actor
//!
//! Handles transaction admission, TEU accounting, and per-lane telemetry
//! updates. Lane/dataspace routing is delegated to a pluggable router so the
//! queue can expose the actual Nexus assignments instead of single-lane
//! placeholders.

mod journal;
mod reservation_journal;
mod router;
pub(crate) mod routing_ledger;

use core::time::Duration;
#[cfg(test)]
use std::sync::Barrier;
use std::{
    collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque},
    fmt,
    num::{NonZeroU64, NonZeroUsize},
    ops::Deref,
    path::Path,
    str::FromStr,
    sync::{
        Arc, LazyLock, OnceLock, Weak,
        atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering},
        mpsc,
    },
};

use crossbeam_queue::ArrayQueue;
use dashmap::{DashMap, mapref::entry::Entry};
use eyre::Result;
use indexmap::IndexSet;
#[cfg(test)]
use iroha_config::parameters::actual::LaneConfig as LaneGeometry;
use iroha_config::parameters::actual::{
    GovernanceCatalog, LaneRegistry, LaneRoutingPolicy, Nexus, Pipeline, Queue as Config,
};
use iroha_crypto::{Hash, HashOf};
#[allow(unused_imports)]
use iroha_data_model::nexus::{
    AUTOSCALE_META_COMMITTEE, AUTOSCALE_META_CREATED_HEIGHT, AUTOSCALE_META_DRAIN_STATE,
    AUTOSCALE_META_MANAGED, DataSpaceCatalog, DataSpaceId, FeeDebitSource, FeeRejectionCode,
    FeeSponsorBeneficiaryEpochBudgetWindow, FeeSponsorBlockBudgetWindow,
    FeeSponsorBudgetCounterKey, FeeSponsorBudgetWindow, FeeSponsorProgramEpochBudgetWindow,
    FeeSponsorProgramId, FeeSponsorProgramRevisionKey, LaneCatalog, LaneId, LaneLifecyclePlan,
    LanePrivacyProof, LaneStorageProfile, LaneVisibility, UniversalAccountId,
};
use iroha_data_model::{
    account::AccountId,
    asset::{AssetDefinitionId, AssetId},
    block::{
        BlockHeader, ExternalExecutionContext, ExternalExecutionRouteLeg,
        ExternalExecutionRouteRole,
    },
    consensus::MAX_LANE_CONSENSUS_VALIDATORS,
    events::pipeline::{TransactionEvent, TransactionStatus},
    isi::{
        InstructionBox,
        runtime_upgrade::{ActivateRuntimeUpgrade, CancelRuntimeUpgrade, ProposeRuntimeUpgrade},
        smart_contract_code::{
            ActivateContractInstance, CommitContractDeployment, DeactivateContractInstance,
            FinalizeSmartContractCodeUpload, RegisterSmartContractBytes, RegisterSmartContractCode,
            RemoveSmartContractBytes, UploadSmartContractCodeChunk,
        },
    },
    name::Name,
    peer::PeerId,
    transaction::{
        Executable, ExecutableBatchItem, TransactionEntrypoint, error::TransactionRejectionReason,
        signed::TransactionPayload,
    },
};
use iroha_logger::{trace, warn};
use iroha_primitives::{numeric::Quantity, time::TimeSource};
#[cfg(feature = "telemetry")]
use iroha_telemetry::metrics::NexusLaneTeuBuckets;
#[cfg(any(test, feature = "telemetry"))]
use ivm::ProgramMetadata;
pub use journal::QUEUE_PLAN_JOURNAL_VERSION;
#[cfg(test)]
use journal::QueuePlanJournalTestFault;
use journal::{
    QueuePlanJournal, QueuePlanJournalExactRemoveResult, QueuePlanJournalFlush,
    QueuePlanJournalLimits, QueuePlanJournalRecordV4,
};
use mv::storage::StorageReadOnly;
use norito::codec::{Decode, Encode};
#[cfg(test)]
use norito::core as ncore;
use parking_lot::RwLock;
use reservation_journal::{
    LANE_QUEUE_RESERVATION_JOURNAL_VERSION, LaneQueueReservationJournal,
    LaneQueueReservationJournalLimits,
};
#[cfg(test)]
use reservation_journal::{ReservationJournalAppendFault, ReservationJournalCompactionFault};
pub(crate) use router::routable_lane_ids_for_nexus_at_height;
pub use router::{
    ConfigLaneRouter, LaneRouter, NativeAmxRoutingPlan, RouteLeg, RouteLegRole, RoutingDecision,
    RoutingPlan, RoutingResolveError, SingleLaneRouter, TransactionRoutingView, evaluate_policy,
    evaluate_policy_plan_with_catalog, evaluate_policy_plan_with_catalog_and_world,
    evaluate_policy_plan_with_catalog_and_world_at, evaluate_policy_plan_with_nexus_and_world_at,
    evaluate_policy_plan_with_nexus_and_world_at_block_height, evaluate_policy_with_catalog,
    evaluate_policy_with_catalog_and_world, evaluate_policy_with_catalog_and_world_at,
    resolve_query_routing_decision, resolve_routing_decision,
};
use thiserror::Error;
use tokio::{
    sync::watch,
    time::{MissedTickBehavior, interval},
};

#[cfg(test)]
use crate::state::LaneLifecycleError;
#[cfg(feature = "telemetry")]
use crate::telemetry::{DataspaceTeuGaugeUpdate, LaneTeuGaugeUpdate};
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
        LaneManifestSourceSnapshot,
    },
    interlane::{LanePrivacyRegistry, LanePrivacyRegistryHandle, verify_lane_privacy_proofs},
    nexus::space_directory::{
        LaneIdentityMetadataError,
        extract_authority_domains as extract_directory_authority_domains,
        extract_lane_identity_metadata as extract_directory_lane_identity_metadata,
    },
    prelude::*,
    state::{
        QueuePlanAdmissionRegistryMatch, State, StateReadOnly, TransactionsReadOnly, WorldReadOnly,
        queue_plan_admission_registry_match,
    },
    sumeragi::{
        lane_planner::AutonomousLaneReservationSelectionAuthorization,
        status,
        v2_core::{
            CanonicalIdentityProjection, IDENTITY_DOMAIN_PAYLOAD, IDENTITY_KIND_CANONICAL_PAYLOAD,
            IN_FLIGHT_FIRST_RELEASE_ACTION_FORGET_RESERVATION_COMMIT,
            IN_FLIGHT_FIRST_RELEASE_ACTION_FSYNC_RESERVATION_V5,
            IN_FLIGHT_FIRST_RELEASE_ACTION_PERSIST_PLAN_TOMBSTONE,
            IN_FLIGHT_FIRST_RELEASE_ACTION_PERSIST_RESERVATION_COMMITTED,
            IN_FLIGHT_FIRST_RELEASE_ACTION_RELEASE_RESERVATION_DIRECT,
            IN_FLIGHT_FIRST_RELEASE_ACTION_SELECT_QUEUE_PLAN_V4,
            IN_FLIGHT_FIRST_RELEASE_QUEUE_PLAN_ABSENT, IN_FLIGHT_FIRST_RELEASE_QUEUE_PLAN_SELECTED,
            IN_FLIGHT_FIRST_RELEASE_QUEUE_PLAN_TOMBSTONED,
            IN_FLIGHT_FIRST_RELEASE_RESERVATION_ABSENT,
            IN_FLIGHT_FIRST_RELEASE_RESERVATION_COMMIT_FORGOTTEN,
            IN_FLIGHT_FIRST_RELEASE_RESERVATION_COMMITTED,
            IN_FLIGHT_FIRST_RELEASE_RESERVATION_DIRECT_RELEASED,
            IN_FLIGHT_FIRST_RELEASE_RESERVATION_LIVE,
            ProductionInFlightFirstReleaseCarrierProjection,
            ProductionInFlightFirstReleaseDecisionProjection,
            ProductionInFlightFirstReleaseHistoryProjection,
            ProductionInFlightFirstReleaseQueueProjection,
            ProductionInFlightFirstReleaseReleaseProjection,
            ProductionInFlightFirstReleaseSessionProjection,
            ProductionInFlightFirstReleaseStateProjection,
            ProductionInFlightFirstReleaseTransitionProjection,
            check_production_in_flight_first_release_transition,
            production_in_flight_first_release_terminal_owner,
        },
        v2_lane_work::PreKuraDirectReleaseContext,
    },
    telemetry::StateTelemetry,
    tx::{
        CheckedTransaction, allows_unregistered_authority,
        instructions_allow_multisig_envelope_authority,
    },
};

type SignedTxHash = HashOf<iroha_data_model::transaction::SignedTransaction>;
type QueuePlanJournalRemoval = (HashOf<TransactionEntrypoint>, Hash, Hash);

fn compatibility_queue_hash(entrypoint_hash: HashOf<TransactionEntrypoint>) -> SignedTxHash {
    HashOf::from_untyped_unchecked(Hash::from(entrypoint_hash))
}

fn exact_signed_transaction_hash(
    entrypoint: &TransactionEntrypoint,
) -> Option<HashOf<iroha_data_model::transaction::SignedTransaction>> {
    match entrypoint {
        TransactionEntrypoint::External(signed) => Some(signed.hash()),
        TransactionEntrypoint::SealedReveal(reveal) => Some(reveal.signed_transaction().hash()),
        TransactionEntrypoint::SealedCommitment(_)
        | TransactionEntrypoint::PrivateKaigi(_)
        | TransactionEntrypoint::Time(_) => None,
    }
}

/// Return the latest queued full routing plan recorded for a transaction hash.
#[must_use]
pub fn routing_plan_hint(
    hash: &HashOf<iroha_data_model::transaction::SignedTransaction>,
) -> Option<RoutingPlan> {
    routing_ledger::get_plan(hash)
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

/// Convert a queue routing plan into one durable external block execution context.
#[must_use]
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

/// Version of the queue-plan lifecycle context embedded in durable admission claims.
pub const QUEUE_PLAN_ADMISSION_CONTEXT_VERSION_V2: u16 = 2;
/// Version of a queue-plan durable admission claim returned after a strict journal sync.
pub const QUEUE_PLAN_DURABLE_ADMISSION_VERSION_V2: u16 = 2;
/// Version of the global admission identity embedded in a strict queue-plan journal record.
pub const QUEUE_PLAN_GLOBAL_ADMISSION_IDENTITY_VERSION_V2: u16 = 2;

/// Chain/request identity chosen once by ingress before any authority acquires queue ownership.
///
/// This identity is persisted inside the exact journal record. Together with the record's
/// canonical enqueue timestamp and claim digest it lets restart recovery reconstruct the same
/// global admission binding that every authority attested.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Encode, Decode)]
pub struct QueuePlanGlobalAdmissionIdentityV2 {
    /// Identity layout version.
    pub version: u16,
    /// Domain-separated digest of the chain identifier.
    pub chain_id_digest: Hash,
    /// Deterministic QueuePlanSynced proxy request identity.
    pub request_id: Hash,
}

/// One routing leg paired with the exact active lane incarnation that admitted it.
#[derive(Clone, Debug, PartialEq, Eq, Encode, Decode)]
pub struct QueuePlanRouteIncarnationV2 {
    /// Coordinator or participant route in canonical routing-plan order.
    pub leg: RouteLeg,
    /// Non-zero lane incarnation active for this route at `proposal_height`.
    pub lane_incarnation: Hash,
    /// Version of the canonical ordered validator-set hash.
    pub validator_set_hash_version: u16,
    /// Typed digest of the ordered authoritative roster at `proposal_height`.
    pub validator_set_hash: HashOf<Vec<PeerId>>,
    /// Exact ordered authoritative roster at `proposal_height`.
    pub validator_set: Vec<PeerId>,
    /// Number of distinct identities in the authoritative roster.
    pub validator_count: u16,
    /// Minimum distinct durable attestations needed to include at least one honest copy.
    pub durability_threshold: u16,
}

/// Generation-stable lifecycle context for one queue-plan admission attempt.
#[derive(Clone, Debug, PartialEq, Eq, Encode, Decode)]
pub struct QueuePlanAdmissionContextV2 {
    /// Context layout version.
    pub version: u16,
    /// Canonical committed height used to resolve the routing plan.
    pub authority_height: u64,
    /// Contiguous next proposal height at which all route incarnations are active.
    pub proposal_height: u64,
    /// Exact committed tip that is the predecessor of `proposal_height`.
    pub predecessor_block_hash: Option<HashOf<BlockHeader>>,
    /// Digest of the complete coordinator/participant routing plan.
    pub routing_plan_digest: Hash,
    /// Coordinator-first route/incarnation pairs for the complete plan.
    pub route_incarnations: Vec<QueuePlanRouteIncarnationV2>,
}

impl QueuePlanAdmissionContextV2 {
    /// Reconstruct the complete canonical routing plan carried by this context.
    ///
    /// # Errors
    /// Returns an error when the leg vector is empty or its roles/order cannot encode one
    /// canonical single-route or Native AMX plan.
    pub fn routing_plan(&self) -> Result<RoutingPlan, String> {
        let Some(coordinator) = self.route_incarnations.first() else {
            return Err("queue-plan admission context has no coordinator leg".to_owned());
        };
        if coordinator.leg.role != RouteLegRole::Coordinator {
            return Err("queue-plan admission context first leg is not the coordinator".to_owned());
        }
        if self.route_incarnations.len() == 1 {
            return Ok(RoutingPlan::single(coordinator.leg.route));
        }
        let participants = self
            .route_incarnations
            .iter()
            .skip(1)
            .map(|bound| {
                if bound.leg.role != RouteLegRole::Participant {
                    return Err(
                        "queue-plan admission context contains a non-participant trailing leg"
                            .to_owned(),
                    );
                }
                Ok(bound.leg)
            })
            .collect::<Result<Vec<_>, _>>()?;
        Ok(RoutingPlan::native_amx(coordinator.leg.route, participants))
    }

    /// Validate this context against an exact canonical routing plan.
    ///
    /// # Errors
    /// Returns the first structural, lifecycle, roster, or redundant-field mismatch.
    pub fn validate_for_routing_plan(&self, routing_plan: &RoutingPlan) -> Result<(), String> {
        let canonical_plan = match routing_plan {
            RoutingPlan::Single(leg) => RoutingPlan::single(leg.route),
            RoutingPlan::NativeAmx(plan) => {
                if plan.participants.is_empty()
                    || plan.participants.len() > crate::native_amx::MAX_NATIVE_AMX_PARTICIPANT_LEGS
                {
                    return Err(format!(
                        "queue-plan Native AMX participant count {} is outside 1..={}",
                        plan.participants.len(),
                        crate::native_amx::MAX_NATIVE_AMX_PARTICIPANT_LEGS
                    ));
                }
                RoutingPlan::native_amx(plan.coordinator.route, plan.participants.clone())
            }
        };
        if &canonical_plan != routing_plan {
            return Err(
                "queue-plan admission context is paired with a noncanonical routing plan"
                    .to_owned(),
            );
        }
        if self.version != QUEUE_PLAN_ADMISSION_CONTEXT_VERSION_V2 {
            return Err(format!(
                "unsupported queue-plan admission context version {}; expected {}",
                self.version, QUEUE_PLAN_ADMISSION_CONTEXT_VERSION_V2
            ));
        }
        let Some(expected_proposal_height) = self.authority_height.checked_add(1) else {
            return Err(
                "queue-plan admission authority height overflows proposal height".to_owned(),
            );
        };
        if self.proposal_height != expected_proposal_height {
            return Err(
                "queue-plan admission proposal height is not contiguous with authority height"
                    .to_owned(),
            );
        }
        if (self.authority_height == 0) != self.predecessor_block_hash.is_none() {
            return Err(
                "queue-plan admission predecessor hash presence does not match authority height"
                    .to_owned(),
            );
        }
        if self
            .predecessor_block_hash
            .is_some_and(|hash| hash_is_zero(Hash::from(hash)))
        {
            return Err(
                "queue-plan admission context contains a zero predecessor block hash".to_owned(),
            );
        }
        if self.routing_plan_digest != routing_plan.digest() {
            return Err(
                "queue-plan admission context digest does not match the exact routing plan"
                    .to_owned(),
            );
        }
        let legs = routing_plan.legs();
        if self.route_incarnations.len() != legs.len() {
            return Err(
                "queue-plan admission context does not bind every routing leg exactly once"
                    .to_owned(),
            );
        }
        for (bound, expected_leg) in self.route_incarnations.iter().zip(legs) {
            if bound.leg != expected_leg {
                return Err(
                    "queue-plan admission context legs are missing, reordered, or role-mismatched"
                        .to_owned(),
                );
            }
            if hash_is_zero(bound.lane_incarnation) {
                return Err(
                    "queue-plan admission context contains a zero lane incarnation".to_owned(),
                );
            }
            if bound.validator_set_hash_version
                != iroha_data_model::consensus::VALIDATOR_SET_HASH_VERSION_V1
            {
                return Err(format!(
                    "queue-plan admission validator-set hash version {} is unsupported",
                    bound.validator_set_hash_version
                ));
            }
            if hash_is_zero(Hash::from(bound.validator_set_hash)) {
                return Err(
                    "queue-plan admission context contains a zero validator-set hash".to_owned(),
                );
            }
            let validator_count = bound.validator_set.len();
            if validator_count == 0 || validator_count > MAX_LANE_CONSENSUS_VALIDATORS {
                return Err(format!(
                    "queue-plan admission validator count {} is outside 1..={MAX_LANE_CONSENSUS_VALIDATORS}",
                    validator_count
                ));
            }
            if usize::from(bound.validator_count) != validator_count {
                return Err(format!(
                    "queue-plan admission validator count {} does not equal exact roster length {validator_count}",
                    bound.validator_count
                ));
            }
            if bound.validator_set.iter().collect::<BTreeSet<_>>().len() != validator_count {
                return Err(
                    "queue-plan admission validator roster contains duplicate identities"
                        .to_owned(),
                );
            }
            if bound.validator_set_hash != HashOf::new(&bound.validator_set) {
                return Err(
                    "queue-plan admission validator-set hash does not match the exact ordered roster"
                        .to_owned(),
                );
            }
            let expected_threshold = validator_count.div_ceil(3);
            if usize::from(bound.durability_threshold) != expected_threshold {
                return Err(format!(
                    "queue-plan admission durability threshold {} does not equal ceil({validator_count}/3)",
                    bound.durability_threshold
                ));
            }
        }
        Ok(())
    }
}

/// Exact evidence returned only after the pending-plan journal Put is durably synchronized.
#[derive(Clone, Debug, PartialEq, Eq, Encode, Decode)]
pub struct QueuePlanDurableAdmissionV2 {
    /// Claim layout version.
    pub version: u16,
    /// Lifecycle context held stable across routing validation and journal synchronization.
    pub context: QueuePlanAdmissionContextV2,
    /// Global chain/request identity persisted in the record, when this admission is eligible
    /// for a globally ordered QueuePlan certificate.
    pub global_admission_identity: Option<QueuePlanGlobalAdmissionIdentityV2>,
    /// Complete routing plan persisted in the journal record.
    pub routing_plan: RoutingPlan,
    /// Typed hash of the exact transaction entrypoint persisted in the journal record.
    pub entrypoint_hash: HashOf<TransactionEntrypoint>,
    /// Real signed-transaction hash when the entrypoint contains one.
    pub signed_transaction_hash: Option<HashOf<iroha_data_model::transaction::SignedTransaction>>,
    /// Exact queue timestamp persisted in the journal record.
    pub enqueue_timestamp_ms: u64,
    /// Domain-separated digest of the canonical `QueuePlanJournalRecordV4` bytes that crossed the
    /// sync boundary.
    pub journal_record_digest: Hash,
}

/// Recompute the canonical durable journal-record digest attested by a queue admission claim.
///
/// # Errors
/// Returns a Norito encoding error when the exact record cannot be encoded.
pub fn queue_plan_journal_record_claim_digest(
    entrypoint: TransactionEntrypoint,
    routing_plan: RoutingPlan,
    admission_context: QueuePlanAdmissionContextV2,
    enqueue_timestamp_ms: u64,
    global_admission_identity: Option<QueuePlanGlobalAdmissionIdentityV2>,
) -> Result<Hash, norito::Error> {
    QueuePlanJournalRecordV4::new(
        entrypoint,
        routing_plan,
        admission_context,
        enqueue_timestamp_ms,
        global_admission_identity,
    )
    .claim_digest()
}

/// Failure to capture a bounded, authoritative queue-plan admission context.
#[derive(Clone, Debug, PartialEq, Eq, Error)]
pub enum QueuePlanAdmissionContextError {
    /// Routing plan is no longer valid for the contiguous next proposal height.
    #[error(transparent)]
    Routing(#[from] RoutingResolveError),
    /// The requested committed generation has no exact predecessor hash in the coherent view.
    #[error(
        "queue-plan admission authority height {authority_height} has no exact committed predecessor hash"
    )]
    MissingPredecessor {
        /// Committed height whose exact block hash is unavailable.
        authority_height: u64,
    },
    /// A route has no authoritative validator binding at the admission height.
    #[error(
        "lane {lane_id} dataspace {dataspace_id} has no authoritative validators at proposal height {proposal_height}"
    )]
    MissingAuthority {
        /// Lane without an authoritative roster.
        lane_id: LaneId,
        /// Dataspace bound to the lane.
        dataspace_id: DataSpaceId,
        /// Height at which authority was resolved.
        proposal_height: u64,
    },
    /// An authority source returned duplicate validator identities.
    #[error(
        "lane {lane_id} dataspace {dataspace_id} has duplicate authoritative validators at proposal height {proposal_height}"
    )]
    DuplicateAuthority {
        /// Lane with the malformed roster.
        lane_id: LaneId,
        /// Dataspace bound to the lane.
        dataspace_id: DataSpaceId,
        /// Height at which authority was resolved.
        proposal_height: u64,
    },
    /// The resolved validator roster exceeds the protocol-wide committee bound.
    #[error(
        "lane {lane_id} dataspace {dataspace_id} authority count {validator_count} exceeds the maximum {max_validator_count}"
    )]
    AuthorityBoundExceeded {
        /// Lane with the oversized roster.
        lane_id: LaneId,
        /// Dataspace bound to the lane.
        dataspace_id: DataSpaceId,
        /// Resolved roster length.
        validator_count: usize,
        /// Protocol-wide roster limit.
        max_validator_count: usize,
    },
    /// A captured or supplied context violates the canonical V2 layout.
    #[error("noncanonical queue-plan admission context: {reason}")]
    NonCanonical {
        /// Exact canonicality failure.
        reason: String,
    },
}

/// Exact lane-local proposal slot that may take ownership of queued transactions.
///
/// The two identity hashes are supplied by lane consensus: `reservation_owner_hash` identifies
/// the leader/session taking ownership, while `proposal_identity_hash` identifies the provisional
/// proposal slot before its transaction-dependent final descriptor is assembled.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Encode, Decode)]
pub struct LaneQueueReservationScopeV1 {
    /// Lane allowed to coordinate execution of selected transactions.
    pub lane_id: LaneId,
    /// Dataspace bound to the coordinator lane.
    pub dataspace_id: DataSpaceId,
    /// Exact active lane incarnation at `proposal_height`.
    pub lane_incarnation: Hash,
    /// Global proposal height used to validate lane activation and incarnation.
    pub proposal_height: u64,
    /// Lane-local block height that will own the reservation.
    pub lane_block_height: u64,
    /// Lane-local consensus view that will own the reservation.
    pub lane_block_view: u64,
    /// Stable identity of the leader/session taking queue ownership.
    pub reservation_owner_hash: Hash,
    /// Stable provisional proposal-slot identity, independent of selected transaction contents.
    pub proposal_identity_hash: Hash,
}

impl LaneQueueReservationScopeV1 {
    fn validate(self) -> Result<(), LaneQueueReservationError> {
        if self.proposal_height == 0 {
            return Err(LaneQueueReservationError::InvalidIdentity(
                "proposal height must be non-zero".to_owned(),
            ));
        }
        if self.lane_block_height == 0 {
            return Err(LaneQueueReservationError::InvalidIdentity(
                "lane block height must be non-zero".to_owned(),
            ));
        }
        if hash_is_zero(self.lane_incarnation) {
            return Err(LaneQueueReservationError::InvalidIdentity(
                "lane incarnation must be non-zero".to_owned(),
            ));
        }
        if hash_is_zero(self.reservation_owner_hash) {
            return Err(LaneQueueReservationError::InvalidIdentity(
                "reservation owner identity must be non-zero".to_owned(),
            ));
        }
        if hash_is_zero(self.proposal_identity_hash) {
            return Err(LaneQueueReservationError::InvalidIdentity(
                "proposal identity must be non-zero".to_owned(),
            ));
        }
        Ok(())
    }
}

/// Bounded FIFO search and aggregate budgets for one lane reservation attempt.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LaneQueueReservationSelectionLimits {
    /// Maximum number of complete transactions transferred to the lane.
    pub max_transactions: NonZeroUsize,
    /// Maximum number of FIFO slots inspected, including stale and ineligible entries.
    pub max_scan: NonZeroUsize,
    /// Maximum aggregate canonical encoded transaction bytes.
    pub max_encoded_bytes: NonZeroU64,
    /// Maximum aggregate proposal gas.
    pub max_gas: NonZeroU64,
}

/// Routing-plan eligibility applied by bounded autonomous lane selection.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum LaneQueueReservationRoutingMode {
    /// Accept single-route and Native AMX transactions coordinated by the requested lane.
    #[default]
    AnyCoordinatorPlan,
    /// Accept only transactions whose complete routing plan has one coordinator leg.
    SingleRouteOnly,
}

impl LaneQueueReservationRoutingMode {
    fn allows(self, plan: &RoutingPlan) -> bool {
        match self {
            Self::AnyCoordinatorPlan => true,
            Self::SingleRouteOnly => matches!(plan, RoutingPlan::Single(_)),
        }
    }
}

/// Complete exact identity of one durable lane queue reservation.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Encode, Decode)]
#[norito(deny_unknown_fields)]
pub struct LaneQueueReservationKeyV2 {
    /// Exact encoded reservation-key schema version.
    pub version: u16,
    /// Compatibility hash of the signed transaction used by queue indexes.
    pub signed_transaction_hash: HashOf<iroha_data_model::transaction::SignedTransaction>,
    /// Canonical hash of the full transaction entrypoint.
    pub entrypoint_hash: HashOf<TransactionEntrypoint>,
    /// Exact globally committed QueuePlan admission binding authorizing economic ownership.
    pub queue_plan_admission_binding_hash: Hash,
    /// Digest of the complete single-route or Native AMX routing plan.
    pub routing_plan_digest: Hash,
    /// Exact coordinator leg; participant roles are invalid for queue ownership.
    pub coordinator_leg: RouteLeg,
    /// Coordinator lane, repeated explicitly for exact lifecycle pruning.
    pub lane_id: LaneId,
    /// Coordinator dataspace, repeated explicitly for route validation.
    pub dataspace_id: DataSpaceId,
    /// Exact active lane incarnation.
    pub lane_incarnation: Hash,
    /// Global proposal height that validated the lane incarnation.
    pub proposal_height: u64,
    /// Lane-local block height that owns the transaction.
    pub lane_block_height: u64,
    /// Lane-local consensus view that owns the transaction.
    pub lane_block_view: u64,
    /// Stable identity of the leader/session taking queue ownership.
    pub reservation_owner_hash: Hash,
    /// Stable provisional proposal-slot identity.
    pub proposal_identity_hash: Hash,
}

impl LaneQueueReservationKeyV2 {
    /// Current and only accepted reservation-key schema version.
    pub const VERSION: u16 = 2;

    /// Return a digest covering every exact identity field.
    #[must_use]
    pub fn digest(&self) -> Hash {
        Hash::new(
            norito::encode_canonical(self).expect("lane queue reservation identity must encode"),
        )
    }

    /// Validate the current schema version and complete reservation identity.
    pub(crate) fn validate(&self) -> Result<(), &'static str> {
        if self.version != Self::VERSION {
            return Err("unsupported lane queue reservation key version");
        }
        if self.coordinator_leg.role != RouteLegRole::Coordinator {
            return Err("lane reservation route role is not coordinator");
        }
        if self.coordinator_leg.route.lane_id != self.lane_id
            || self.coordinator_leg.route.dataspace_id != self.dataspace_id
        {
            return Err("lane reservation coordinator route does not match its lane scope");
        }
        if self.proposal_height == 0 || self.lane_block_height == 0 {
            return Err("lane reservation heights must be non-zero");
        }
        if hash_is_zero(self.queue_plan_admission_binding_hash)
            || hash_is_zero(self.routing_plan_digest)
            || hash_is_zero(self.lane_incarnation)
            || hash_is_zero(self.reservation_owner_hash)
            || hash_is_zero(self.proposal_identity_hash)
        {
            return Err("lane reservation cryptographic identity contains a zero hash");
        }
        if self.signed_transaction_hash != compatibility_queue_hash(self.entrypoint_hash.clone()) {
            return Err(
                "lane reservation compatibility transaction hash does not match its entrypoint",
            );
        }
        Ok(())
    }
}

/// Durable, process-independent position of one transaction in queue FIFO order.
///
/// Ordinals start at one and are never reused while a transaction remains
/// tracked. The reservation journal retains this identity while the hash is
/// absent from the ordinary FIFO so later admissions cannot overtake it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Encode, Decode)]
#[norito(deny_unknown_fields)]
struct LaneQueueFifoOrderV5 {
    /// FIFO order layout version.
    version: u16,
    /// Monotonic queue admission ordinal.
    ordinal: u64,
}

impl LaneQueueFifoOrderV5 {
    fn new(ordinal: u64) -> Result<Self, LaneQueueReservationError> {
        if ordinal == 0 {
            return Err(LaneQueueReservationError::InvalidIdentity(
                "lane queue FIFO ordinal must be non-zero".to_owned(),
            ));
        }
        Ok(Self {
            version: LANE_QUEUE_RESERVATION_JOURNAL_VERSION,
            ordinal,
        })
    }

    fn validate(self) -> Result<(), &'static str> {
        if self.version != LANE_QUEUE_RESERVATION_JOURNAL_VERSION {
            return Err("unsupported lane queue FIFO order version");
        }
        if self.ordinal == 0 {
            return Err("lane queue FIFO ordinal must be non-zero");
        }
        Ok(())
    }
}

/// Durable journal payload for one live queue reservation.
///
/// Version five is the first-release layout and intentionally rejects every
/// earlier prototype. In particular, V5 binds every reservation to an exact
/// globally committed QueuePlan admission identity and persists atomic ordered
/// release batches.
#[derive(Clone, Debug, PartialEq, Eq, Encode, Decode)]
#[norito(deny_unknown_fields)]
pub(crate) struct LaneQueueReservationRecordV5 {
    /// Record format version.
    version: u16,
    /// Exact reservation identity.
    key: LaneQueueReservationKeyV2,
    /// Original queue admission timestamp retained for release ordering and pressure age.
    enqueue_timestamp_ms: u64,
    /// Original global FIFO position retained while ordinary queue ownership is absent.
    fifo_order: LaneQueueFifoOrderV5,
}

impl LaneQueueReservationRecordV5 {
    fn validate(&self) -> Result<(), &'static str> {
        if self.version != LANE_QUEUE_RESERVATION_JOURNAL_VERSION {
            return Err("unsupported lane queue reservation journal version");
        }
        self.key.validate()?;
        self.fifo_order.validate()
    }
}

/// Exact durable queue-side identity of one autonomous-slot release.
///
/// The retirement digest alone is not sufficient here: retaining the
/// consensus/lifecycle coordinates in the journal lets replay reject an ABA
/// attempt before it can touch a live reservation from a recreated lane.
#[derive(Clone, Debug, PartialEq, Eq, Encode, Decode)]
#[norito(deny_unknown_fields)]
pub(crate) struct LaneQueueReservationReleaseBarrierV3 {
    /// Reservation-journal schema version.
    pub(crate) version: u16,
    /// Chain context of the retired payload.
    pub(crate) chain_id_hash: Hash,
    /// Consensus epoch of the retired payload.
    pub(crate) epoch: u64,
    /// Exact retired coordinator lane.
    pub(crate) lane_id: LaneId,
    /// Exact retired coordinator dataspace.
    pub(crate) dataspace_id: DataSpaceId,
    /// Exact retired lane incarnation.
    pub(crate) lane_incarnation: Hash,
    /// Global proposal height bound by the payload.
    pub(crate) proposal_height: u64,
    /// Lane-local height bound by the payload.
    pub(crate) lane_block_height: u64,
    /// Lane-local view bound by the payload.
    pub(crate) lane_block_view: u64,
    /// Canonical descriptor hash of the retired proposal.
    pub(crate) origin_descriptor_hash: Hash,
    /// Canonical proposal hash of the retired proposal.
    pub(crate) origin_proposal_hash: Hash,
    /// Canonical executable-payload hash.
    pub(crate) executable_payload_hash: Hash,
    /// Digest of the exact durable Kura retirement record.
    pub(crate) retirement_hash: Hash,
    /// Original FIFO-ordered reservation identities.
    pub(crate) ordered_keys: Vec<LaneQueueReservationKeyV2>,
}

impl LaneQueueReservationReleaseBarrierV3 {
    pub(crate) const VERSION: u16 = 3;

    pub(crate) fn validate(&self) -> Result<(), &'static str> {
        if self.version != Self::VERSION {
            return Err("unsupported lane queue release barrier version");
        }
        if self.proposal_height == 0 || self.lane_block_height == 0 {
            return Err("lane queue release barrier heights must be non-zero");
        }
        if self.ordered_keys.is_empty()
            || self.ordered_keys.len() > crate::lane_consensus::MAX_LANE_EXECUTABLE_ENTRYPOINTS
        {
            return Err("lane queue release barrier reservation count is out of bounds");
        }
        if [
            self.chain_id_hash,
            self.lane_incarnation,
            self.origin_descriptor_hash,
            self.origin_proposal_hash,
            self.executable_payload_hash,
            self.retirement_hash,
        ]
        .iter()
        .any(|hash| hash_is_zero(*hash))
        {
            return Err("lane queue release barrier contains a zero identity hash");
        }
        let mut signed_hashes = BTreeSet::new();
        let mut reservation_digests = BTreeSet::new();
        for key in &self.ordered_keys {
            key.validate()?;
            if key.lane_id != self.lane_id
                || key.dataspace_id != self.dataspace_id
                || key.lane_incarnation != self.lane_incarnation
                || key.proposal_height != self.proposal_height
                || key.lane_block_height != self.lane_block_height
                || key.lane_block_view != self.lane_block_view
            {
                return Err("lane queue release barrier key does not match its exact slot");
            }
            if !signed_hashes.insert(key.signed_transaction_hash)
                || !reservation_digests.insert(key.digest())
            {
                return Err("lane queue release barrier contains duplicate reservations");
            }
        }
        Ok(())
    }

    /// Domain-separated identity covering the complete release binding and
    /// its exact FIFO order.
    #[must_use]
    pub(crate) fn digest(&self) -> Hash {
        Hash::new_from_chunks(&[
            b"iroha:queue-lane-reservation-release-barrier:v3\0",
            &norito::encode_canonical(self).expect("validated queue release barrier must encode"),
        ])
    }
}

/// Durable post-claim release state retained until FIFO restoration is safe.
///
/// A completion frame moves the exact live records here atomically. Keeping
/// the original durable ordinals makes a crash between that frame and FIFO
/// reinsertion restartable without changing global queue order.
#[derive(Clone, Debug, PartialEq, Eq, Encode, Decode)]
#[norito(deny_unknown_fields)]
pub(crate) struct LaneQueueReservationReleaseCompletionV5 {
    /// Reservation-journal schema version.
    pub(crate) version: u16,
    /// Exact prepared release barrier.
    pub(crate) barrier: LaneQueueReservationReleaseBarrierV3,
    /// Live records in the barrier's original order.
    pub(crate) ordered_records: Vec<LaneQueueReservationRecordV5>,
}

impl LaneQueueReservationReleaseCompletionV5 {
    fn validate(&self) -> Result<(), &'static str> {
        if self.version != LANE_QUEUE_RESERVATION_JOURNAL_VERSION {
            return Err("unsupported lane queue release completion version");
        }
        self.barrier.validate()?;
        if self.ordered_records.len() != self.barrier.ordered_keys.len() {
            return Err("lane queue release completion record count does not match its barrier");
        }
        for (record, key) in self.ordered_records.iter().zip(&self.barrier.ordered_keys) {
            record.validate()?;
            if record.key != *key {
                return Err("lane queue release completion order does not match its barrier");
            }
        }
        if self
            .ordered_records
            .windows(2)
            .any(|records| records[0].fifo_order.ordinal >= records[1].fifo_order.ordinal)
        {
            return Err("lane queue release completion records are not in original FIFO order");
        }
        Ok(())
    }
}

/// A transaction whose full queue ownership was durably transferred to one lane proposal slot.
#[derive(Clone)]
pub struct LaneReservedTransaction {
    key: LaneQueueReservationKeyV2,
    tx: Arc<CheckedTransaction<'static>>,
    routing_plan: RoutingPlan,
    encoded_len: usize,
    gas_cost: u64,
}

impl LaneReservedTransaction {
    /// Borrow the exact durable reservation identity.
    #[must_use]
    pub fn key(&self) -> &LaneQueueReservationKeyV2 {
        &self.key
    }

    /// Clone the accepted transaction owned by this reservation.
    #[must_use]
    pub fn clone_accepted(&self) -> AcceptedTransaction<'static> {
        self.tx.as_accepted().clone()
    }

    /// Return the exact full routing plan bound by the reservation.
    #[must_use]
    pub fn routing_plan(&self) -> &RoutingPlan {
        &self.routing_plan
    }

    /// Return the queue-retained encoded length used for block budgets.
    #[must_use]
    pub fn encoded_len(&self) -> usize {
        self.encoded_len
    }

    /// Return the proposal gas cost cached at admission.
    #[must_use]
    pub fn gas_cost(&self) -> u64 {
        self.gas_cost
    }
}

impl Deref for LaneReservedTransaction {
    type Target = CheckedTransaction<'static>;

    fn deref(&self) -> &Self::Target {
        &self.tx
    }
}

/// Result of one idempotent reservation retain/release/commit operation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LaneQueueReservationOutcome {
    /// The exact live reservation was retained without changing ownership.
    Retained,
    /// The exact live reservation was durably released or committed.
    Finalized,
    /// No exact live reservation existed; repeating the operation is harmless.
    AlreadyFinalized,
}

/// Summary returned after installing and replaying a reservation journal.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LaneQueueReservationReplaySummary {
    /// Exact live reservations restored from durable frames.
    pub restored: usize,
    /// Restored reservations whose transaction payload has not been replayed into the queue yet.
    pub awaiting_transaction_replay: usize,
    /// Exact commit barriers awaiting QueuePlan tombstones and/or ordered ForgetCommit.
    pub commit_barriers: usize,
    /// Prepared ordered releases whose transactions remain lane-owned.
    pub release_barriers: usize,
    /// Completed releases retained until every transaction can be restored to FIFO.
    pub completed_releases: usize,
}

/// Exact proposal-slot identity shared by one autonomous reservation group.
///
/// This identity deliberately excludes transaction-dependent fields. Every live reservation
/// carrying these exact lifecycle and proposal coordinates belongs to the same immutable group
/// for restart classification, including when journal compaction has flattened the original
/// atomic `PutBatch` frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Encode, Decode)]
#[norito(deny_unknown_fields)]
pub(crate) struct LaneQueueReservationGroupIdentityV1 {
    /// Coordinator lane that owns the group.
    pub(crate) lane_id: LaneId,
    /// Coordinator dataspace that owns the group.
    pub(crate) dataspace_id: DataSpaceId,
    /// Exact active incarnation of the coordinator lane.
    pub(crate) lane_incarnation: Hash,
    /// Global height at which this incarnation was validated.
    pub(crate) proposal_height: u64,
    /// Lane-local proposal height.
    pub(crate) lane_block_height: u64,
    /// Lane-local proposal view.
    pub(crate) lane_block_view: u64,
    /// Stable leader/session owner identity.
    pub(crate) reservation_owner_hash: Hash,
    /// Stable provisional proposal-slot identity.
    pub(crate) proposal_identity_hash: Hash,
}

impl LaneQueueReservationGroupIdentityV1 {
    pub(crate) fn from_key(key: &LaneQueueReservationKeyV2) -> Self {
        Self {
            lane_id: key.lane_id,
            dataspace_id: key.dataspace_id,
            lane_incarnation: key.lane_incarnation,
            proposal_height: key.proposal_height,
            lane_block_height: key.lane_block_height,
            lane_block_view: key.lane_block_view,
            reservation_owner_hash: key.reservation_owner_hash,
            proposal_identity_hash: key.proposal_identity_hash,
        }
    }

    fn slot_key(self) -> (LaneId, DataSpaceId, Hash, u64) {
        (
            self.lane_id,
            self.dataspace_id,
            self.lane_incarnation,
            self.lane_block_height,
        )
    }
}

const LANE_QUEUE_RESERVATION_GROUP_HASH_START_V1: &[u8] =
    b"iroha:queue-lane-reservation-group-hash:start:v1\0";
const LANE_QUEUE_RESERVATION_GROUP_HASH_STEP_V1: &[u8] =
    b"iroha:queue-lane-reservation-group-hash:step:v1\0";
const LANE_QUEUE_RESERVATION_GROUP_HASH_FINAL_V1: &[u8] =
    b"iroha:queue-lane-reservation-group-hash:final:v1\0";

/// Exact payload-free binding of one FIFO-ordered autonomous reservation group.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct LaneQueueReservationGroupBindingV1 {
    /// Lifecycle and provisional proposal-slot identity shared by every key.
    pub(crate) identity: LaneQueueReservationGroupIdentityV1,
    /// Domain-separated digest of every complete key in exact FIFO order.
    pub(crate) reservation_group_hash: Hash,
    /// Number of exact reservation identities covered by the digest.
    pub(crate) reservation_count: u64,
}

/// One bounded Queue-owned autonomous diagnostics input.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct LaneQueueReservationDiagnosticGroupV1 {
    /// Exact durable group binding reconstructed from journal-owned records.
    pub(crate) binding: LaneQueueReservationGroupBindingV1,
    /// Another durable provisional identity claims the same lane-local slot.
    pub(crate) conflict: bool,
}

/// Recompute the canonical binding of complete reservation keys in their exact FIFO order.
///
/// The rolling construction keeps diagnostic snapshots payload-free and lets Queue hash one
/// bounded group without cloning key vectors. Every step includes the complete key digest and
/// its one-based position, so insertion, removal, replacement, and reordering all change the
/// final identity.
pub(crate) fn lane_queue_reservation_group_binding_from_ordered_keys<'a, I>(
    ordered_keys: I,
) -> Result<LaneQueueReservationGroupBindingV1, &'static str>
where
    I: IntoIterator<Item = &'a LaneQueueReservationKeyV2>,
{
    let mut ordered_keys = ordered_keys.into_iter();
    let first = ordered_keys
        .next()
        .ok_or("lane queue reservation diagnostics group must not be empty")?;
    first.validate()?;
    let identity = LaneQueueReservationGroupIdentityV1::from_key(first);
    let identity_bytes = norito::encode_canonical(&identity)
        .map_err(|_| "lane queue reservation diagnostics identity cannot encode")?;
    let mut accumulator = Hash::new_from_chunks(&[
        LANE_QUEUE_RESERVATION_GROUP_HASH_START_V1,
        identity_bytes.as_slice(),
    ]);
    let mut signed_hashes = BTreeSet::new();
    let mut key_digests = BTreeSet::new();
    let mut count = 0_u64;

    for key in core::iter::once(first).chain(ordered_keys) {
        key.validate()?;
        if LaneQueueReservationGroupIdentityV1::from_key(key) != identity {
            return Err("lane queue reservation diagnostics group mixes proposal-slot identities");
        }
        count = count
            .checked_add(1)
            .ok_or("lane queue reservation diagnostics group count overflow")?;
        if usize::try_from(count).unwrap_or(usize::MAX)
            > crate::lane_consensus::MAX_LANE_EXECUTABLE_ENTRYPOINTS
        {
            return Err("lane queue reservation diagnostics group exceeds its protocol bound");
        }
        let key_digest = key.digest();
        if !signed_hashes.insert(key.signed_transaction_hash) || !key_digests.insert(key_digest) {
            return Err("lane queue reservation diagnostics group contains a duplicate key");
        }
        let position = count.to_be_bytes();
        accumulator = Hash::new_from_chunks(&[
            LANE_QUEUE_RESERVATION_GROUP_HASH_STEP_V1,
            accumulator.as_ref(),
            &position,
            key_digest.as_ref(),
        ]);
    }

    let count_bytes = count.to_be_bytes();
    Ok(LaneQueueReservationGroupBindingV1 {
        identity,
        reservation_group_hash: Hash::new_from_chunks(&[
            LANE_QUEUE_RESERVATION_GROUP_HASH_FINAL_V1,
            accumulator.as_ref(),
            &count_bytes,
        ]),
        reservation_count: count,
    })
}

/// Project one exact FIFO-ordered reservation group into the shared
/// first-release carrier identity domain.
///
/// Every production refinement seam uses this function: READY authorization,
/// durable lane certification, canonical WSV application, and post-carrier
/// Queue cleanup.  The group hash covers every complete reservation key in
/// order, including its exact QueuePlan admission binding, so none of those
/// stages can substitute a proposal-only, bundle-only, or per-transaction
/// identity while still claiming one composed carrier trace.
#[must_use]
pub(crate) fn canonical_lane_queue_reservation_group_identity_projection(
    binding: LaneQueueReservationGroupBindingV1,
) -> CanonicalIdentityProjection {
    CanonicalIdentityProjection::from_bytes(
        IDENTITY_DOMAIN_PAYLOAD,
        IDENTITY_KIND_CANONICAL_PAYLOAD,
        *binding.reservation_group_hash.as_ref(),
    )
}

/// One complete live queue owner captured for restart classification.
///
/// The record keeps the durable FIFO identity and exact QueuePlan claim alongside the reservation
/// key. A classifier therefore never needs to consult mutable queue indexes after taking a
/// snapshot.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct LaneQueueReservationReconciliationRecordV1 {
    /// Exact durable reservation identity.
    pub(crate) key: LaneQueueReservationKeyV2,
    /// Exact proposal-slot group reconstructed from the reservation identity.
    pub(crate) group: LaneQueueReservationGroupIdentityV1,
    /// Original queue admission timestamp persisted in both journals.
    pub(crate) enqueue_timestamp_ms: u64,
    /// Original durable global FIFO ordinal.
    pub(crate) fifo_ordinal: u64,
    /// Complete exact QueuePlan claim that authorized reservation ownership.
    pub(crate) durable_admission: QueuePlanDurableAdmissionV2,
}

/// Complete FIFO-ordered membership of one exact autonomous proposal slot.
#[derive(Clone, Debug, PartialEq, Eq, Encode, Decode)]
#[norito(deny_unknown_fields)]
pub(crate) struct LaneQueueReservationReconciliationGroupV1 {
    /// Exact lifecycle and proposal-slot identity.
    pub(crate) identity: LaneQueueReservationGroupIdentityV1,
    /// Complete reservation membership in original global FIFO order.
    pub(crate) ordered_keys: Vec<LaneQueueReservationKeyV2>,
}

/// Immutable, self-contained queue input for restart reservation classification.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct LaneQueueReservationReconciliationSnapshotV1 {
    /// Every live reservation in original durable global FIFO order.
    pub(crate) ordered_records: Vec<LaneQueueReservationReconciliationRecordV1>,
    /// Every exact proposal group, ordered by its first FIFO member.
    pub(crate) ordered_groups: Vec<LaneQueueReservationReconciliationGroupV1>,
}

/// Reservation substrate failure.
#[derive(Debug, Error)]
pub enum LaneQueueReservationError {
    /// A durable reservation journal must be installed before lane selection.
    #[error("lane queue reservation journal is not installed")]
    JournalNotInstalled,
    /// A queue supports exactly one reservation journal installation per process lifetime.
    #[error("lane queue reservation journal is already installed")]
    JournalAlreadyInstalled,
    /// Journal replay cannot overlap ordinary queue selection or in-flight transaction guards.
    #[error(
        "lane queue reservation journal cannot be installed while queue selection is in flight"
    )]
    InflightSelection,
    /// Queue ownership is ambiguous after a failed durability boundary.
    #[error(
        "queue durability is faulted; transaction selection is disabled until restart recovery"
    )]
    DurabilityFault,
    /// Replayed ownership has not completed its State/Kura-aware startup proof.
    #[error(
        "lane queue reservation startup reconciliation is pending; ordinary admission and selection remain closed"
    )]
    StartupReconciliationPending,
    /// Reservation identity is malformed: {0}.
    #[error("invalid lane queue reservation identity: {0}")]
    InvalidIdentity(String),
    /// The requested lane incarnation is stale or inactive.
    #[error("lane queue reservation requested a stale or inactive lane incarnation")]
    StaleLaneIncarnation,
    /// The requested lane/dataspace pair is not active at the proposal height.
    #[error("lane queue reservation requested an inactive lane/dataspace route")]
    InactiveRoute,
    /// A different exact identity already reserves transaction {hash}.
    #[error("conflicting live lane queue reservation for transaction {hash}")]
    Conflict {
        /// Signed transaction hash already owned by another exact reservation.
        hash: HashOf<iroha_data_model::transaction::SignedTransaction>,
    },
    /// A distinct ordered release already owns the same retirement or slot.
    #[error("conflicting lane queue release barrier for retirement {retirement_hash}")]
    ReleaseConflict {
        /// Digest of the requested exact Kura retirement.
        retirement_hash: Hash,
    },
    /// A live reservation has no exact durable QueuePlan claim after startup replay.
    #[error("live lane queue reservation {hash} has no durable QueuePlan claim")]
    ReconciliationMissingDurableClaim {
        /// Queue identity whose claim is absent.
        hash: HashOf<iroha_data_model::transaction::SignedTransaction>,
    },
    /// A live reservation and its indexed durable QueuePlan claim disagree.
    #[error(
        "live lane queue reservation {hash} has a mismatched durable QueuePlan claim: {reason}"
    )]
    ReconciliationDurableClaimMismatch {
        /// Queue identity whose claim is inconsistent.
        hash: HashOf<iroha_data_model::transaction::SignedTransaction>,
        /// Exact failed cross-binding.
        reason: String,
    },
    /// Two distinct live reservations claim the same durable FIFO position.
    #[error(
        "live lane queue reservations {first_hash} and {second_hash} share durable FIFO ordinal {ordinal}"
    )]
    ReconciliationDuplicateFifoOrdinal {
        /// Duplicated durable ordinal.
        ordinal: u64,
        /// First queue identity observed at the ordinal.
        first_hash: HashOf<iroha_data_model::transaction::SignedTransaction>,
        /// Conflicting queue identity observed at the ordinal.
        second_hash: HashOf<iroha_data_model::transaction::SignedTransaction>,
    },
    /// A live record's durable FIFO identity disagrees with the queue's immutable FIFO index.
    #[error("live lane queue reservation {hash} has an inconsistent durable FIFO identity")]
    ReconciliationFifoOrderMismatch {
        /// Queue identity whose FIFO owner is missing or inconsistent.
        hash: HashOf<iroha_data_model::transaction::SignedTransaction>,
    },
    /// Reservation journal I/O or recovery failed.
    #[error("lane queue reservation journal failed: {0}")]
    Journal(#[from] std::io::Error),
}

#[derive(Default)]
struct LaneQueueReservationStore {
    live_by_hash: HashMap<SignedTxHash, LaneQueueReservationRecordV5>,
    commit_barriers: Vec<LaneQueueReservationKeyV2>,
    release_barriers: Vec<LaneQueueReservationReleaseBarrierV3>,
    completed_releases: Vec<LaneQueueReservationReleaseCompletionV5>,
    /// Durable reservation-owner identities whose transaction payload is not
    /// currently materialized in `Queue::txs`.
    missing_payload_hashes: HashSet<SignedTxHash>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PlanJournalDurability {
    /// This call durably appended the exact QueuePlan tombstone.
    SyncedNew,
    /// The exact QueuePlan tombstone was already durable after restart.
    SyncedExisting,
    StartupPending,
}

impl LaneQueueReservationStore {
    fn durable_owned_hashes(&self) -> impl Iterator<Item = SignedTxHash> + '_ {
        self.live_by_hash
            .keys()
            .copied()
            .chain(
                self.commit_barriers
                    .iter()
                    .map(|key| key.signed_transaction_hash),
            )
            .chain(self.release_barriers.iter().flat_map(|barrier| {
                barrier
                    .ordered_keys
                    .iter()
                    .map(|key| key.signed_transaction_hash)
            }))
            .chain(self.completed_releases.iter().flat_map(|completion| {
                completion
                    .ordered_records
                    .iter()
                    .map(|record| record.key.signed_transaction_hash)
            }))
    }

    fn live_hashes(&self) -> HashSet<SignedTxHash> {
        // Every replayed durability barrier owns its exact transaction until the terminal
        // journal record is reconciled. In particular, a Commit barrier must remain excluded
        // from FIFO resync and proposal selection before the plan-journal tombstone is available.
        self.durable_owned_hashes().collect()
    }

    fn exact(&self, key: &LaneQueueReservationKeyV2) -> bool {
        self.live_by_hash
            .get(&key.signed_transaction_hash)
            .is_some_and(|record| record.key == *key)
    }

    fn ensure_no_conflict(
        &self,
        key: &LaneQueueReservationKeyV2,
    ) -> Result<(), LaneQueueReservationError> {
        if self
            .live_by_hash
            .get(&key.signed_transaction_hash)
            .is_some_and(|record| record.key != *key)
        {
            return Err(LaneQueueReservationError::Conflict {
                hash: key.signed_transaction_hash,
            });
        }
        if self.commit_barriers.iter().any(|committed| {
            committed.signed_transaction_hash == key.signed_transaction_hash && committed != key
        }) || self.completed_releases.iter().any(|completion| {
            completion.ordered_records.iter().any(|record| {
                record.key.signed_transaction_hash == key.signed_transaction_hash
                    && record.key != *key
            })
        }) {
            return Err(LaneQueueReservationError::Conflict {
                hash: key.signed_transaction_hash,
            });
        }
        Ok(())
    }

    fn ensure_release_no_conflict(
        &self,
        requested: &LaneQueueReservationReleaseBarrierV3,
    ) -> Result<(), LaneQueueReservationError> {
        let same_slot = |existing: &LaneQueueReservationReleaseBarrierV3| {
            existing.chain_id_hash == requested.chain_id_hash
                && existing.epoch == requested.epoch
                && existing.lane_id == requested.lane_id
                && existing.dataspace_id == requested.dataspace_id
                && existing.lane_incarnation == requested.lane_incarnation
                && existing.proposal_height == requested.proposal_height
                && existing.lane_block_height == requested.lane_block_height
        };
        let overlaps = |existing: &LaneQueueReservationReleaseBarrierV3| {
            existing.ordered_keys.iter().any(|existing_key| {
                requested.ordered_keys.iter().any(|requested_key| {
                    requested_key.signed_transaction_hash == existing_key.signed_transaction_hash
                })
            })
        };
        for existing in self.release_barriers.iter().chain(
            self.completed_releases
                .iter()
                .map(|completion| &completion.barrier),
        ) {
            if existing == requested {
                continue;
            }
            if existing.retirement_hash == requested.retirement_hash
                || same_slot(existing)
                || overlaps(existing)
            {
                return Err(LaneQueueReservationError::ReleaseConflict {
                    retirement_hash: requested.retirement_hash,
                });
            }
        }
        if self.commit_barriers.iter().any(|committed| {
            requested.ordered_keys.iter().any(|requested_key| {
                requested_key.signed_transaction_hash == committed.signed_transaction_hash
            })
        }) {
            return Err(LaneQueueReservationError::ReleaseConflict {
                retirement_hash: requested.retirement_hash,
            });
        }
        Ok(())
    }

    fn ensure_not_release_prepared(
        &self,
        key: &LaneQueueReservationKeyV2,
    ) -> Result<(), LaneQueueReservationError> {
        if let Some(barrier) = self
            .release_barriers
            .iter()
            .find(|barrier| barrier.ordered_keys.iter().any(|prepared| prepared == key))
        {
            return Err(LaneQueueReservationError::ReleaseConflict {
                retirement_hash: barrier.retirement_hash,
            });
        }
        Ok(())
    }
}

fn hash_is_zero(hash: Hash) -> bool {
    hash == Hash::prehashed([0; Hash::LENGTH])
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
        if crate::state::nexus_active_lane_dataspace_at_height(route.lane_id, nexus, block_height)
            != Some(route.dataspace_id)
            && !route_uses_legacy_default_public_lane(route, nexus)
        {
            return Err(RoutingResolveError::InactiveLane {
                lane_id: route.lane_id,
                dataspace_id: route.dataspace_id,
            });
        }
    }
    Ok(())
}

fn route_uses_legacy_default_public_lane(route: RoutingDecision, nexus: &Nexus) -> bool {
    if nexus.enabled || route.lane_id != LaneId::SINGLE {
        return false;
    }
    let Some(default_lane) = nexus
        .lane_catalog
        .lanes()
        .iter()
        .find(|lane| lane.id == LaneId::SINGLE)
    else {
        return false;
    };
    if default_lane.dataspace_id != DataSpaceId::UNIVERSAL
        || default_lane.metadata.contains_key(AUTOSCALE_META_MANAGED)
        || default_lane
            .metadata
            .contains_key(AUTOSCALE_META_CREATED_HEIGHT)
        || default_lane
            .metadata
            .contains_key(AUTOSCALE_META_DRAIN_STATE)
        || default_lane.metadata.contains_key(AUTOSCALE_META_COMMITTEE)
    {
        return false;
    }
    route.dataspace_id == DataSpaceId::UNIVERSAL
        || !nexus
            .lane_catalog
            .lanes()
            .iter()
            .any(|lane| lane.dataspace_id == route.dataspace_id)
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

/// Resolve queue ownership against both the committed catalog and the next
/// proposal height.
///
/// The first check prevents a merely future-created lane from becoming
/// visible before its lifecycle carrier is committed. The second closes an
/// autoscale drain exactly after `close_global_height`: transactions accepted
/// while that height is the committed tip can only execute in the following
/// proposal and therefore must not acquire the closing route.
fn resolve_routing_plan_for_queue_admission(
    plan: RoutingPlan,
    nexus: &Nexus,
    committed_height: u64,
) -> Result<RoutingPlan, RoutingResolveError> {
    let plan = resolve_routing_plan_against_nexus_at_height(plan, nexus, committed_height)?;
    let Some(next_proposal_height) = committed_height.checked_add(1) else {
        let route = plan.coordinator_route();
        return Err(RoutingResolveError::InactiveLane {
            lane_id: route.lane_id,
            dataspace_id: route.dataspace_id,
        });
    };
    ensure_routing_plan_active_at_height(&plan, nexus, next_proposal_height)?;
    Ok(plan)
}

fn state_height_for_routing(state: &State) -> u64 {
    u64::try_from(state.committed_height()).unwrap_or(u64::MAX)
}

pub(crate) fn queue_plan_authoritative_peers_in_view_at_height(
    state_view: &impl StateReadOnly,
    route: RoutingDecision,
    proposal_height: u64,
) -> Vec<PeerId> {
    let validator_set =
        state_view.authoritative_lane_peer_ids_at_height(route.lane_id, proposal_height);
    if !validator_set.is_empty() {
        return validator_set;
    }

    if route_uses_legacy_default_public_lane(route, state_view.nexus()) {
        return state_view.commit_topology().to_vec();
    }
    Vec::new()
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

/// Nexus-derived limits that influence queue telemetry and scheduling defaults.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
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
    /// Build limits using values from the runtime Nexus configuration.
    #[must_use]
    pub fn from_nexus(nexus: &Nexus) -> Self {
        let fallback = LaneSchedulingLimits::new(
            u64::from(nexus.fusion.exit_teu),
            u64::from(nexus.da.rotation.window_slots.get()),
        );
        let mut per_lane = BTreeMap::new();
        if nexus.enabled {
            for lane in nexus.lane_catalog.lanes() {
                let limits = Self::lane_limits_from_metadata(lane, fallback);
                per_lane.insert(lane.id, limits);
            }
        }
        Self { fallback, per_lane }
    }

    /// Derive lane-specific limits from metadata overrides or fall back to the global defaults.
    pub(crate) fn lane_limits_from_metadata(
        lane: &iroha_data_model::nexus::LaneConfig,
        fallback: LaneSchedulingLimits,
    ) -> LaneSchedulingLimits {
        let mut limits = fallback;
        if let Some(raw) = lane.metadata.get("scheduler.teu_capacity") {
            match raw.trim().parse::<u64>() {
                Ok(value) => limits.teu_capacity = value,
                Err(err) => warn!(
                    lane = %lane.alias,
                    value = raw,
                    %err,
                    "invalid scheduler.teu_capacity metadata; using fallback value"
                ),
            }
        }
        if let Some(raw) = lane.metadata.get("scheduler.starvation_bound_slots") {
            match raw.trim().parse::<u64>() {
                Ok(value) => limits.starvation_bound_slots = value,
                Err(err) => warn!(
                    lane = %lane.alias,
                    value = raw,
                    %err,
                    "invalid scheduler.starvation_bound_slots metadata; using fallback value"
                ),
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

/// Lockfree queue for transactions
///
/// Multiple producers, single consumer. Sumeragi must serialize transaction popping and guard
/// returns through one consumer path; producers may continue admitting transactions concurrently.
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
    /// Whether the active router is the Nexus config router.
    routing_uses_config_router: RwLock<bool>,
    /// The queue for transactions
    tx_hashes: ArrayQueue<SignedTxHash>,
    /// Accepted transactions addressed by `Hash`.
    /// Stored behind `Arc` to avoid deep cloning heavy transactions
    /// (including instruction payloads) during queue operations.
    txs: DashMap<SignedTxHash, Arc<CheckedTransaction<'static>>>,
    /// Cached count of transactions tracked by `txs`.
    active_count: AtomicUsize,
    /// Durable reservation owners whose transaction payload has not yet been
    /// restored into `txs`.
    ///
    /// Each owner consumes one configured transaction slot and the minimum
    /// retained-byte charge until exact payload replay materializes it.
    missing_reservation_payload_count: AtomicUsize,
    /// Cached routing decision per transaction hash.
    routing_decisions: DashMap<SignedTxHash, RoutingDecision>,
    /// Cached full routing plan per transaction hash.
    routing_plans: DashMap<SignedTxHash, RoutingPlan>,
    /// Bounded claim index rebuilt from live V4 journal records during startup replay.
    durable_plan_claims: DashMap<SignedTxHash, QueuePlanDurableClaimIndexEntry>,
    /// Cached encoded length per queued transaction hash.
    tx_encoded_len: DashMap<SignedTxHash, usize>,
    /// Cached proposal gas cost per queued transaction hash.
    tx_gas_cost: DashMap<SignedTxHash, u64>,
    /// Local enqueue timestamp in milliseconds for tracked transactions.
    tx_enqueued_at_ms: DashMap<SignedTxHash, u64>,
    /// Local enqueue timestamp in milliseconds for hashes still waiting in `tx_hashes`.
    queued_tx_enqueued_at_ms: DashMap<SignedTxHash, u64>,
    /// Stable FIFO ordinal for every tracked transaction, including lane-owned reservations.
    fifo_order_by_hash: DashMap<SignedTxHash, LaneQueueFifoOrderV5>,
    /// Next FIFO ordinal allocated to a newly admitted transaction.
    next_fifo_ordinal: parking_lot::Mutex<u64>,
    /// FIFO enqueue-age index used to read the oldest queued transaction without scanning.
    /// Also serializes `tx_hashes` updates with this age index.
    queued_age_ring: parking_lot::Mutex<VecDeque<(SignedTxHash, u64)>>,
    /// Cached count of hashes still waiting in `tx_hashes`.
    queued_count: AtomicUsize,
    /// Optional local journal for replaying pending transactions with full routing plans.
    plan_journal: parking_lot::Mutex<Option<QueuePlanJournal>>,
    /// Lock-free publication bit for queue paths that only need to know whether plan durability is
    /// active. This prevents those paths from waiting on a journal fsync while holding the queue
    /// mutation lock.
    plan_journal_installed: AtomicBool,
    /// Serializes startup plan-journal installation without retaining either runtime lock across
    /// path repair and replay I/O.
    plan_journal_install_lock: parking_lot::Mutex<()>,
    /// Durable exact ownership of queue entries selected by independent lane ticks.
    lane_reservations: parking_lot::Mutex<LaneQueueReservationStore>,
    /// Reservation journal writer, intentionally separate from the in-memory owner indexes.
    ///
    /// Durable state machines are serialized by `lane_reservation_transition_lock`. Keeping the
    /// blocking writer behind its own mutex prevents queue readers from convoying behind fsync
    /// while they hold `push_remove_lock`.
    lane_reservation_journal: parking_lot::Mutex<Option<LaneQueueReservationJournal>>,
    /// Live sponsor-program capacity holds keyed by signed transaction hash.
    fee_admission_reservations: parking_lot::Mutex<FeeAdmissionReservationStore>,
    /// Sticky process-lifetime fault after an ambiguous pending-plan journal boundary.
    plan_journal_durability_fault: AtomicBool,
    /// Sticky process-lifetime fault after an ambiguous reservation-journal durability boundary.
    lane_reservation_durability_fault: AtomicBool,
    /// Sticky process-lifetime fault when accepted work exposes internally inconsistent immutable
    /// routing or fee-admission identity. Expected catalog retirement evicts affected work instead.
    accepted_work_validation_fault: AtomicBool,
    /// Startup publication gate retained until V2 has classified every
    /// replayed reservation owner against one State/Kura evidence snapshot.
    ///
    /// QueuePlan replay may materialize quarantined payload bytes while this
    /// bit is set, but ordinary admission, gossip, and global/lane selection
    /// remain closed.
    lane_reservation_reconciliation_pending: AtomicBool,
    /// Exact queue hashes fenced by an in-construction global carrier candidate.
    global_selection_owners: parking_lot::Mutex<BTreeMap<SignedTxHash, u64>>,
    /// Monotonic, nonzero process-local global selection owner identity.
    next_global_selection_owner: AtomicU64,
    /// Hashes of transactions removed from `txs` but still present in `tx_hashes`
    removed_hashes: DashMap<SignedTxHash, ()>,
    /// Amount of transactions per user in the queue
    txs_per_user: DashMap<AccountId, usize>,
    /// Lock to synchronize push and remove operations
    push_remove_lock: parking_lot::Mutex<()>,
    /// Exact hashes whose journal transition is in progress without the queue mutation lock.
    durability_transitions: parking_lot::Mutex<HashSet<SignedTxHash>>,
    /// Wakes exact-hash removals after an off-lock durability transition publishes or rolls back.
    durability_transition_done: parking_lot::Condvar,
    /// Serializes reservation state machines before they acquire the queue mutation lock.
    ///
    /// A waiting reservation operation therefore cannot hold `push_remove_lock` while another
    /// operation is completing a storage barrier.
    lane_reservation_transition_lock: parking_lot::Mutex<()>,
    /// Deterministic test handoff between a durability precheck and its protected recheck.
    #[cfg(test)]
    durability_observer_lock_handoff:
        parking_lot::Mutex<Option<QueueDurabilityObserverLockHandoff>>,
    /// Deterministic test handoff after Nexus snapshots queue hashes but before it observes one.
    #[cfg(test)]
    nexus_revalidation_snapshot_handoff:
        parking_lot::Mutex<Option<QueueDurabilityObserverLockHandoff>>,
    /// One-shot append fault consumed by install-time reservation reconciliation tests.
    #[cfg(test)]
    install_reconciliation_append_fault:
        parking_lot::Mutex<Option<(usize, ReservationJournalAppendFault)>>,
    /// One-shot test crash boundary after durable Commit and plan retirement,
    /// before durable ForgetCommit removes the exact reservation owner.
    #[cfg(test)]
    hold_next_lane_reservation_commit_after_barrier: AtomicBool,
    /// Monotonic counter tagging test guards with their queue order.
    #[cfg(test)]
    guard_sequence: AtomicU64,
    /// Active guards holding queued transactions (used to avoid resyncing during in-flight reads).
    inflight_guards: AtomicUsize,
    /// Queue-pop calls between FIFO ownership and guard publication.
    selection_attempts: AtomicUsize,
    /// The maximum number of transactions in the queue
    capacity: NonZeroUsize,
    /// The maximum number of transactions in the queue per user. Used to apply throttling
    capacity_per_user: NonZeroUsize,
    /// Estimated maximum retained queue memory budget in bytes.
    max_retained_bytes: NonZeroU64,
    /// Estimated retained memory for transactions currently tracked by the queue.
    retained_bytes: AtomicU64,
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
    /// Round-robin ring of queued transaction hashes used for TTL sweeps.
    expiry_ring: parking_lot::Mutex<VecDeque<SignedTxHash>>,
    /// Membership guard for the expiry ring to prevent unbounded growth.
    expiry_ring_members: DashMap<SignedTxHash, ()>,
    /// Queue to gossip transactions
    tx_gossip: ArrayQueue<SignedTxHash>,
    /// Broadcast queue load so producers can observe backpressure.
    backpressure_tx: watch::Sender<BackpressureState>,
    /// Age budget in milliseconds used to mark queue pressure as latency-saturated.
    pressure_age_budget_ms: AtomicU64,
    /// Optional wake handle for the Sumeragi worker when new transactions are enqueued.
    sumeragi_wake: OnceLock<mpsc::SyncSender<()>>,
    /// Limits derived from Nexus configuration (TEU capacity, starvation bounds).
    nexus_limits: RwLock<QueueLimits>,
    /// Cached TEU metadata for queued transactions keyed by hash.
    #[cfg(feature = "telemetry")]
    tx_teu: DashMap<SignedTxHash, TxTeuInfo>,
    /// Aggregated TEU per lane for queued transactions.
    #[cfg(feature = "telemetry")]
    lane_teu_pending: DashMap<LaneId, PendingTeu>,
    /// Aggregated TEU per (lane, dataspace) for queued transactions.
    #[cfg(feature = "telemetry")]
    dataspace_teu_pending: DashMap<(LaneId, DataSpaceId), PendingTeu>,
    /// Governance manifest registry for Nexus lanes.
    lane_manifests: parking_lot::RwLock<LaneManifestRegistryHandle>,
    /// Privacy commitments advertised by lane manifests.
    lane_privacy_registry: parking_lot::RwLock<LanePrivacyRegistryHandle>,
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
            .field(
                "pressure_age_budget_ms",
                &self.pressure_age_budget_ms.load(Ordering::Relaxed),
            )
            .finish_non_exhaustive()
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
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct QueuePressureSnapshot {
    /// Number of transactions tracked by the queue (queued, in-flight, or durably owned while
    /// awaiting exact payload replay).
    pub tracked_tx_count: usize,
    /// Number of transactions still waiting in the queue.
    pub queued_tx_count: usize,
    /// Maximum queue capacity configured for the peer.
    pub capacity: NonZeroUsize,
    /// Estimated retained bytes for all transactions and payload-less durable owners.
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
/// the gossiper, and consensus.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BackpressureState {
    /// Queue has room for new transactions.
    Healthy {
        /// Number of transactions still waiting in the queue.
        queued: usize,
        /// Maximum queue capacity configured for the peer.
        capacity: NonZeroUsize,
    },
    /// Queue reached capacity; callers should defer submissions.
    Saturated {
        /// Number of transactions still waiting in the queue when saturation triggered.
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
    /// Number of transactions still waiting in the queue in the snapshot.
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
#[derive(Clone)]
pub struct GossipBatchEntry {
    /// Accepted transaction to gossip.
    pub tx: AcceptedTransaction<'static>,
    /// Lane/dataspace routing decision cached at admission time.
    pub routing: RoutingDecision,
    /// Full routing plan cached at admission time.
    pub routing_plan: RoutingPlan,
    /// Pre-serialized full-frame transaction payload for retransmit.
    pub payload: Arc<Vec<u8>>,
}

/// Process-local ownership fence for one bounded global candidate snapshot.
///
/// Autonomous reservation skips every fenced hash until candidate construction and local lane
/// binding finish. Ordinary FIFO ownership never leaves the queue, and dropping an abandoned
/// candidate releases only this exact lease.
pub(crate) struct GlobalQueueSelectionLease {
    queue: Weak<Queue>,
    owner: u64,
    hashes: Vec<SignedTxHash>,
}

impl fmt::Debug for GlobalQueueSelectionLease {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("GlobalQueueSelectionLease")
            .field("owner", &self.owner)
            .field("hash_count", &self.hashes.len())
            .finish()
    }
}

impl GlobalQueueSelectionLease {
    /// Release every snapshot hash not present in the exact assembled candidate.
    ///
    /// Candidate construction must fence the whole bounded snapshot while it resolves routing and
    /// payload limits, but retaining rejected/deferred hashes until consensus decides would
    /// unnecessarily block autonomous progress. Any ownership drift is a process-lifetime
    /// selection fault: continuing could let the ordinary and autonomous paths both own a hash.
    pub(crate) fn retain_only(&mut self, retained: &[SignedTxHash]) -> bool {
        if self.owner == 0 {
            return retained.is_empty();
        }
        let Some(queue) = self.queue.upgrade() else {
            return false;
        };
        let retained_set = retained.iter().copied().collect::<HashSet<_>>();
        let leased_set = self.hashes.iter().copied().collect::<HashSet<_>>();
        let exact_subset = retained_set.len() == retained.len()
            && leased_set.len() == self.hashes.len()
            && retained_set.iter().all(|hash| leased_set.contains(hash));
        let first_hash = self
            .hashes
            .first()
            .copied()
            .or_else(|| retained.first().copied());
        let queue_guard = queue.push_remove_lock.lock();
        let mut owners = queue.global_selection_owners.lock();
        let ownership_intact = self
            .hashes
            .iter()
            .all(|hash| owners.get(hash) == Some(&self.owner));
        if !exact_subset || !ownership_intact {
            drop(owners);
            drop(queue_guard);
            if let Some(hash) = first_hash {
                queue.mark_accepted_work_validation_fault(
                    hash,
                    "global_candidate_selection",
                    "global candidate selection lease changed before exact narrowing",
                    None,
                );
            }
            return false;
        }
        for hash in &self.hashes {
            if !retained_set.contains(hash) {
                owners.remove(hash);
            }
        }
        self.hashes.retain(|hash| retained_set.contains(hash));
        true
    }
}

impl Drop for GlobalQueueSelectionLease {
    fn drop(&mut self) {
        if self.owner == 0 {
            return;
        }
        let Some(queue) = self.queue.upgrade() else {
            return;
        };
        let _queue_guard = queue.push_remove_lock.lock();
        let mut owners = queue.global_selection_owners.lock();
        for hash in &self.hashes {
            if owners.get(hash) == Some(&self.owner) {
                owners.remove(hash);
            }
        }
    }
}

/// Result counters from replaying the local pending queue-plan journal.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct QueuePlanJournalReplaySummary {
    /// Records read from the live journal set.
    pub records: usize,
    /// Records admitted back into the queue.
    pub replayed: usize,
    /// Records tombstoned because the transaction was already committed.
    pub tombstoned_committed: usize,
    /// Records tombstoned because the transaction expired before replay.
    pub tombstoned_expired: usize,
    /// Records tombstoned because canonical WSV owns a different authenticated binding.
    pub tombstoned_conflicting_global_admission: usize,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct DeferredQueuePlanJournalFlush(QueuePlanJournalFlush);

impl DeferredQueuePlanJournalFlush {
    fn is_needed(self) -> bool {
        self.0.is_needed()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PlanJournalAdmissionMode {
    Skip,
    /// Require a durable Put when a journal is installed, but allow queues
    /// deliberately constructed without pending-plan persistence.
    OptionalDurable,
    /// Require both an installed journal and a durable exact Put.
    RequiredDurable,
    /// Require a durable Put and return its generation-stable admission claim.
    RequiredDurableClaim,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum QueueAdmissionPreparationMode {
    Ordinary,
    AtomicJournalReplay,
}

#[cfg(test)]
#[derive(Clone)]
struct QueueDurabilityObserverLockHandoff {
    reached: Arc<Barrier>,
    resume: Arc<Barrier>,
}

struct PreparedQueueAdmission {
    checked: CheckedTransaction<'static>,
    hash: SignedTxHash,
    routing_decision: RoutingDecision,
    routing_plan: RoutingPlan,
    encoded_len: usize,
    proposal_gas_cost: u64,
    enqueued_at_ms: u64,
    admission_context: Option<QueuePlanAdmissionContextV2>,
    global_admission_identity: Option<QueuePlanGlobalAdmissionIdentityV2>,
    expected_journal_record_digest: Option<Hash>,
    replayed_journal_record_digest: Option<Hash>,
    fee_reservation: Option<FeeAdmissionReservation>,
    #[cfg(feature = "telemetry")]
    pending_teu: u64,
}

struct PreparedQueuePlanReplayAdmission {
    admission: PreparedQueueAdmission,
    claim: QueuePlanDurableClaimIndexEntry,
    fifo_order: LaneQueueFifoOrderV5,
    restored_reservation: bool,
    replaces_missing_payload: bool,
}

struct PreparedQueuePlanReplay {
    summary: QueuePlanJournalReplaySummary,
    terminal_removals: Vec<QueuePlanJournalRemoval>,
    admissions: Vec<PreparedQueuePlanReplayAdmission>,
    final_fifo: Vec<SignedTxHash>,
    next_fifo_ordinal: u64,
    fee_reservations: FeeAdmissionReservationStore,
    per_user_increments: HashMap<AccountId, usize>,
}

struct QueuePlanReplayReservationShape {
    durable_owned_hashes: HashSet<SignedTxHash>,
    durable_fifo_orders: HashMap<SignedTxHash, LaneQueueFifoOrderV5>,
    missing_payload_hashes: HashSet<SignedTxHash>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum QueuePlanReplayReservationOwner {
    Absent,
    FifoAnchored(LaneQueueFifoOrderV5),
    CommitBarrier,
}

impl QueuePlanReplayReservationOwner {
    const fn is_present(self) -> bool {
        !matches!(self, Self::Absent)
    }

    const fn fifo_order(self) -> Option<LaneQueueFifoOrderV5> {
        match self {
            Self::FifoAnchored(order) => Some(order),
            Self::Absent | Self::CommitBarrier => None,
        }
    }
}

/// Failure to derive a deterministic proposal gas upper bound from an accepted transaction.
#[derive(Clone, Debug, Error, PartialEq, Eq)]
pub(crate) enum ProposalGasCostError {
    /// An executable with runtime-dependent work omitted its signature-bound gas limit.
    #[error("runtime-dependent executable is missing its signed gas limit")]
    MissingSignedGasLimit,
    /// A private Kaigi entrypoint could not be decoded into its metered instruction.
    #[error("private Kaigi proposal gas derivation failed: {reason}")]
    InvalidPrivateKaigi {
        /// Exact deterministic decode failure.
        reason: String,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct QueuePlanDurableClaimIndexEntry {
    entrypoint_hash: HashOf<TransactionEntrypoint>,
    signed_transaction_hash: Option<HashOf<iroha_data_model::transaction::SignedTransaction>>,
    routing_plan: RoutingPlan,
    admission_context: QueuePlanAdmissionContextV2,
    global_admission_identity: Option<QueuePlanGlobalAdmissionIdentityV2>,
    enqueue_timestamp_ms: u64,
    journal_record_digest: Hash,
}

impl QueuePlanDurableClaimIndexEntry {
    fn durable_admission(&self) -> QueuePlanDurableAdmissionV2 {
        QueuePlanDurableAdmissionV2 {
            version: QUEUE_PLAN_DURABLE_ADMISSION_VERSION_V2,
            context: self.admission_context.clone(),
            global_admission_identity: self.global_admission_identity.clone(),
            routing_plan: self.routing_plan.clone(),
            entrypoint_hash: self.entrypoint_hash.clone(),
            signed_transaction_hash: self.signed_transaction_hash.clone(),
            enqueue_timestamp_ms: self.enqueue_timestamp_ms,
            journal_record_digest: self.journal_record_digest,
        }
    }

    fn global_admission_binding(
        &self,
    ) -> Result<crate::torii_proxy::QueuePlanAdmissionBindingV2, String> {
        crate::torii_proxy::QueuePlanAdmissionBindingV2::try_from_durable_admission(
            &self.durable_admission(),
        )
    }
}

/// Exact balance resource held by one queued fee component.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum FeeReservationAssetSource {
    Authority(AssetId),
    SponsorProgram {
        program_id: FeeSponsorProgramId,
        asset_definition_id: AssetDefinitionId,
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

fn relay_lease_reservation_maps(
    program_id: &FeeSponsorProgramId,
    sponsor_charges: &BTreeMap<AssetDefinitionId, Quantity>,
    relay_leases: BTreeMap<AssetDefinitionId, FeeSponsorRelayLeaseCapacity>,
) -> Result<(BTreeMap<Hash, Quantity>, BTreeMap<Hash, Quantity>), Error> {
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

#[derive(Clone, Default)]
struct FeeAdmissionReservationStore {
    live_by_hash: BTreeMap<SignedTxHash, FeeAdmissionReservation>,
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
            let already_reserved = self
                .live_by_hash
                .values()
                .filter_map(|existing| existing.asset_charges.get(source))
                .try_fold(Quantity::zero(), |total, amount| {
                    Self::checked_add(&total, amount, "payer balance capacity")
                })?;
            let required = Self::checked_add(&already_reserved, amount, "payer balance capacity")?;
            let available = reservation
                .asset_remaining
                .get(source)
                .cloned()
                .unwrap_or_else(Quantity::zero);
            if required > available {
                let (code, detail) = match source {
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
            let already_reserved = self
                .live_by_hash
                .values()
                .filter_map(|existing| existing.window_charges.get(key))
                .try_fold(Quantity::zero(), |total, amount| {
                    Self::checked_add(&total, amount, "budget-window capacity")
                })?;
            let required = Self::checked_add(&already_reserved, amount, "budget-window capacity")?;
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
            let already_reserved = self
                .live_by_hash
                .values()
                .filter_map(|existing| existing.relay_lease_charges.get(lease_id))
                .try_fold(Quantity::zero(), |total, amount| {
                    Self::checked_add(&total, amount, "relay spend-lease capacity")
                })?;
            let required =
                Self::checked_add(&already_reserved, amount, "relay spend-lease capacity")?;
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
        hash: SignedTxHash,
        reservation: FeeAdmissionReservation,
    ) -> Result<(), Error> {
        if self.live_by_hash.contains_key(&hash) {
            return Err(Error::IsInQueue);
        }
        self.ensure_capacity(&reservation)?;
        self.live_by_hash.insert(hash, reservation);
        Ok(())
    }

    fn release(&mut self, hash: &SignedTxHash) {
        self.live_by_hash.remove(hash);
    }

    fn refresh(
        &mut self,
        hash: SignedTxHash,
        reservation: Option<FeeAdmissionReservation>,
    ) -> Result<(), Error> {
        let previous = self.live_by_hash.remove(&hash);
        let Some(reservation) = reservation else {
            return Ok(());
        };
        if let Err(err) = self.reserve(hash, reservation) {
            if let Some(previous) = previous {
                self.live_by_hash.insert(hash, previous);
            }
            return Err(err);
        }
        Ok(())
    }
}

struct ExpiredQueueTransaction {
    tx: AcceptedTransaction<'static>,
    routing: RoutingDecision,
}

struct QueueSelectionAttempt<'queue> {
    counter: &'queue AtomicUsize,
}

impl Drop for QueueSelectionAttempt<'_> {
    fn drop(&mut self) {
        let previous = self.counter.fetch_sub(1, Ordering::AcqRel);
        debug_assert!(previous > 0, "queue selection-attempt counter underflow");
    }
}

fn first_batch_duplicate_index(prepared: &[PreparedQueueAdmission]) -> Option<usize> {
    let mut seen = HashSet::with_capacity(prepared.len());
    prepared.iter().enumerate().find_map(|(idx, admission)| {
        if seen.insert(admission.hash) {
            None
        } else {
            Some(idx)
        }
    })
}

#[derive(Clone)]
struct QueueAdmissionNotification {
    hash: SignedTxHash,
    entrypoint_hash: HashOf<TransactionEntrypoint>,
    lane_id: LaneId,
    dataspace_id: DataSpaceId,
    enqueue_timestamp_ms: u64,
    journal_record_digest: Option<Hash>,
    routing_plan: RoutingPlan,
    admission_context: Option<QueuePlanAdmissionContextV2>,
    global_admission_identity: Option<QueuePlanGlobalAdmissionIdentityV2>,
    signed_transaction_hash: Option<HashOf<iroha_data_model::transaction::SignedTransaction>>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct QueuePushOutcome {
    routing_decision: RoutingDecision,
    routing_plan: RoutingPlan,
    entrypoint_hash: HashOf<TransactionEntrypoint>,
    signed_transaction_hash: Option<HashOf<iroha_data_model::transaction::SignedTransaction>>,
    enqueue_timestamp_ms: u64,
    journal_record_digest: Option<Hash>,
    admission_context: Option<QueuePlanAdmissionContextV2>,
    global_admission_identity: Option<QueuePlanGlobalAdmissionIdentityV2>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum GossipEntryState {
    Pending,
    Committed,
    Other,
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

#[cfg(any(test, feature = "telemetry"))]
const IVM_TEU_FALLBACK: u64 = 5_000;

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
#[derive(Error, Clone, Debug, displaydoc::Display)]
#[allow(variant_size_differences)]
pub enum Error {
    /// Queue is full
    Full,
    /// Queue latency budget is saturated
    LatencySaturated,
    /// Transaction expired
    Expired,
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
    /// Confidential policy admission rejected the transaction before queueing: {detail} ({reason})
    ConfidentialPolicyAdmissionRejected {
        /// Reason describing why the confidential policy rejected the transaction.
        reason: TransactionRejectionReason,
        /// Human-readable confidential policy rejection detail.
        detail: String,
    },
    /// Nexus fee admission encountered invalid node configuration [{code}]: {reason}
    NexusFeeAdmissionConfigInvalid {
        /// Stable machine-readable invalid-configuration code.
        code: FeeRejectionCode,
        /// Reason describing which Nexus fee configuration entry is invalid.
        reason: String,
    },
    /// Queue plan journal definitely did not admit the transaction: {reason}
    PlanJournalDurabilityRejected {
        /// Payload-free description of the journal availability or I/O failure.
        reason: String,
    },
    /// Queue plan journal admission outcome is unknown for transaction {transaction_hash}: {reason}
    PlanJournalDurabilityIndeterminate {
        /// Exact signed transaction hash clients must use for reconciliation.
        transaction_hash: HashOf<iroha_data_model::transaction::SignedTransaction>,
        /// Payload-free description of the ambiguous journal boundary.
        reason: String,
    },
}

/// Failure that can pop up when pushing transaction into the queue
#[derive(Debug)]
pub struct Failure {
    /// Transaction failed to be pushed into the queue
    pub tx: Box<AcceptedTransaction<'static>>,
    /// Push failure reason
    pub err: Error,
}

/// Settles popped queue ownership on drop.
///
/// Legacy, non-globally-bound ownership is removed. A live durable claim with a global
/// admission identity is instead restored to its exact FIFO position; if its immutable
/// transaction, claim, or routing identity cannot be revalidated, the queue retains all
/// available ownership evidence and latches a restart-recovery fault.
pub struct TransactionGuard {
    tx: Arc<CheckedTransaction<'static>>,
    queue: Arc<Queue>,
    routing: RoutingDecision,
    routing_plan: RoutingPlan,
    #[cfg(test)]
    queue_position: u64,
    encoded_len: usize,
    gas_cost: u64,
    released: bool,
    #[cfg(feature = "telemetry")]
    telemetry: Option<crate::telemetry::StateTelemetry>,
}

/// Keeps exact queue identities unavailable to removal while their ownership transition is made
/// durable without holding [`Queue::push_remove_lock`].
struct QueueDurabilityTransition<'queue> {
    queue: &'queue Queue,
    hashes: Vec<SignedTxHash>,
}

impl Drop for QueueDurabilityTransition<'_> {
    fn drop(&mut self) {
        let mut active = self.queue.durability_transitions.lock();
        for hash in &self.hashes {
            let removed = active.remove(hash);
            debug_assert!(removed, "durability transition must remain registered");
        }
        self.queue.durability_transition_done.notify_all();
    }
}

/// Outcome of atomically returning popped transaction guards to the scheduling queue.
///
/// Returning a guard never re-admits its transaction: the original queue reservation and
/// metadata remain live while the guard is in flight. The counters below make every terminal or
/// idempotent disposition explicit so callers never have to infer ownership from a failed push.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[cfg(test)]
pub(crate) struct TransactionGuardReturnReport {
    /// Guards whose hashes were appended to the scheduling queue.
    pub(crate) returned: usize,
    /// Guards whose hashes were already present in the scheduling queue.
    pub(crate) already_queued: usize,
    /// Guards whose transactions became canonical while they were in flight.
    pub(crate) committed: usize,
    /// Guards whose transactions expired while they were in flight.
    pub(crate) expired: usize,
    /// Guards that had already been settled by an earlier idempotent call.
    pub(crate) already_released: usize,
}

/// Invariant failure while returning popped transaction guards.
///
/// These failures are detected before any guard is released or any returned hash is appended, so
/// the caller retains the whole batch as the authoritative owner. The caller must retain those
/// guards for retry or quarantine. Dropping a legacy guard removes its queue entry; dropping a
/// globally admitted guard restores exact FIFO ownership or latches restart recovery while
/// retaining its evidence.
#[derive(Debug, Error, PartialEq, Eq)]
#[cfg(test)]
pub(crate) enum TransactionGuardReturnError {
    /// A guard was created by a different queue instance.
    #[error("transaction guard belongs to a different queue")]
    ForeignQueue,
    /// The batch contains two live guards for one transaction hash.
    #[error("transaction guard return batch contains duplicate hash(es): {hashes:?}")]
    DuplicateGuards { hashes: Vec<SignedTxHash> },
    /// A live, non-terminal guard no longer has a tracked transaction entry.
    #[error("transaction guard return is missing tracked transaction(s): {hashes:?}")]
    MissingTrackedTransactions { hashes: Vec<SignedTxHash> },
    /// A transaction can be returned but its original enqueue timestamp is missing.
    #[error("transaction guard return is missing enqueue timestamp(s): {hashes:?}")]
    MissingEnqueueTimestamps { hashes: Vec<SignedTxHash> },
    /// A globally bound guard could not authenticate its immutable WSV marker.
    #[error(
        "transaction guard return cannot validate QueuePlan admission registry for {hash}: {reason}"
    )]
    GlobalAdmissionRegistry {
        /// Transaction whose global admission marker was malformed or unverifiable.
        hash: SignedTxHash,
        /// Fail-closed validation detail.
        reason: String,
    },
    /// The hash index cannot hold all live returns despite the queue reservations.
    #[error(
        "transaction guard return exceeds hash-index capacity: queued={queued}, returning={returning}, capacity={capacity}"
    )]
    HashIndexCapacity {
        queued: usize,
        returning: usize,
        capacity: usize,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg(test)]
enum TransactionGuardReturnPlan {
    Return {
        enqueued_at_ms: u64,
    },
    AlreadyQueued {
        enqueued_at_ms: u64,
    },
    Committed {
        tracked: bool,
        stale_hash_queued: bool,
    },
    Expired {
        tracked: bool,
        stale_hash_queued: bool,
    },
    AlreadyReleased,
}

impl Deref for TransactionGuard {
    type Target = CheckedTransaction<'static>;

    fn deref(&self) -> &Self::Target {
        &self.tx
    }
}

impl TransactionGuard {
    #[must_use]
    /// Clone the accepted transaction protected by this guard.
    pub fn clone_accepted(&self) -> AcceptedTransaction<'static> {
        self.tx.as_accepted().clone()
    }

    #[must_use]
    /// Routing decision associated with the transaction.
    pub fn routing(&self) -> RoutingDecision {
        self.routing
    }

    #[must_use]
    /// Full routing plan associated with the transaction.
    pub fn routing_plan(&self) -> RoutingPlan {
        self.routing_plan.clone()
    }

    #[must_use]
    /// Encoded payload size (bytes) used for queue budgeting.
    pub fn encoded_len(&self) -> usize {
        self.encoded_len
    }

    #[must_use]
    /// Gas cost associated with the queued transaction.
    pub fn gas_cost(&self) -> u64 {
        self.gas_cost
    }

    #[must_use]
    #[cfg(test)]
    pub(crate) fn teu_weight(&self) -> u64 {
        Queue::compute_teu_weight(self.tx.as_accepted())
    }

    #[cfg(test)]
    #[allow(clippy::unused_self)]
    pub(crate) fn record_lane_teu_deferral(&self, lane_id: LaneId, reason: &'static str, teu: u64) {
        #[cfg(feature = "telemetry")]
        if let Some(tel) = self.telemetry.as_ref() {
            tel.inc_nexus_scheduler_lane_teu_deferral(lane_id, reason, teu);
        }
        #[cfg(not(feature = "telemetry"))]
        {
            let _ = (lane_id, reason, teu);
        }
    }
}

impl Drop for TransactionGuard {
    fn drop(&mut self) {
        if self.released {
            return;
        }
        #[cfg(feature = "telemetry")]
        let telemetry_ref: Option<&StateTelemetry> = self.telemetry.as_ref();
        #[cfg(not(feature = "telemetry"))]
        let telemetry_ref: Option<&StateTelemetry> = None;

        let hash = self.tx.hash();
        self.queue.wait_for_durability_transitions(&[hash]);
        let ownership_fault = loop {
            let queue_guard = self.queue.push_remove_lock.lock();
            if self.queue.durability_transition_active(&hash) {
                drop(queue_guard);
                self.queue.wait_for_durability_transitions(&[hash]);
                continue;
            }
            break match self.queue.restore_globally_bound_transaction_guard_locked(
                &self.tx,
                self.routing,
                &self.routing_plan,
            ) {
                Ok(true) => None,
                Ok(false) => {
                    self.queue.remove_transaction_locked(
                        &self.tx,
                        &self.routing_plan,
                        telemetry_ref,
                    );
                    None
                }
                Err(reason) => {
                    let newly_latched = !self
                        .queue
                        .accepted_work_validation_fault
                        .swap(true, Ordering::AcqRel);
                    Some((reason, newly_latched))
                }
            };
        };
        if let Some((reason, newly_latched)) = ownership_fault {
            if newly_latched {
                iroha_logger::error!(
                    tx = %self.tx.hash(),
                    stage = "global_transaction_guard_drop",
                    %reason,
                    "globally admitted queue ownership could not be restored; retained transaction and durable claim and disabled admission and transaction selection until restart recovery"
                );
            }
            status::set_tx_queue_pressure(self.queue.pressure_snapshot());
        }
        self.queue
            .publish_backpressure_state(self.queue.active_len(), telemetry_ref);
        self.queue.release_inflight_guard();
        self.released = true;
    }
}

trait QueueAdmissionStateAccess {
    fn authority_exists(&mut self, authority: &AccountId) -> bool;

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
    ) -> Result<Vec<iroha_data_model::domain::DomainId>, Error>;

    fn validate_confidential_policy_admission(
        &mut self,
        executable: &Executable,
    ) -> Result<(), Error>;
}

struct EagerAdmissionStateAccess<'view, W: WorldReadOnly> {
    world: &'view W,
    nexus: &'view Nexus,
    pipeline: &'view Pipeline,
    next_block_height: u64,
    ledger_time_ms: u64,
}

fn transaction_rejection_detail(reason: &TransactionRejectionReason) -> String {
    match reason {
        TransactionRejectionReason::Validation(iroha_data_model::ValidationFail::NotPermitted(
            detail,
        )) => detail.clone(),
        _ => reason.to_string(),
    }
}

impl<W: WorldReadOnly> EagerAdmissionStateAccess<'_, W> {
    const fn new<'view>(
        world: &'view W,
        nexus: &'view Nexus,
        pipeline: &'view Pipeline,
        next_block_height: u64,
        ledger_time_ms: u64,
    ) -> EagerAdmissionStateAccess<'view, W> {
        EagerAdmissionStateAccess {
            world,
            nexus,
            pipeline,
            next_block_height,
            ledger_time_ms,
        }
    }
}

impl<W: WorldReadOnly> QueueAdmissionStateAccess for EagerAdmissionStateAccess<'_, W> {
    fn authority_exists(&mut self, authority: &AccountId) -> bool {
        self.world.accounts().get(authority).is_some()
    }

    fn recheck_external_nexus_fee_admission(
        &mut self,
        queue: &Queue,
        tx: &AcceptedTransaction<'static>,
        route_dataspace_id: Option<DataSpaceId>,
    ) -> Result<Option<FeeAdmissionReservation>, Error> {
        queue.recheck_external_nexus_fee_admission(
            tx,
            self.world,
            self.nexus,
            self.pipeline,
            self.next_block_height,
            route_dataspace_id,
        )
    }

    fn extract_lane_identity_metadata(
        &mut self,
        authority: &AccountId,
        dataspace_id: DataSpaceId,
        lane_alias: &str,
    ) -> Result<(Option<UniversalAccountId>, Vec<String>), Error> {
        Queue::extract_lane_identity_metadata(self.world, authority, dataspace_id, lane_alias)
    }

    fn extract_lane_authority_domains(
        &mut self,
        authority: &AccountId,
        lane_alias: &str,
    ) -> Result<Vec<iroha_data_model::domain::DomainId>, Error> {
        Queue::extract_lane_authority_domains(
            self.world,
            authority,
            lane_alias,
            self.ledger_time_ms,
        )
    }

    fn validate_confidential_policy_admission(
        &mut self,
        executable: &Executable,
    ) -> Result<(), Error> {
        crate::tx::validate_confidential_policy_admission_for_world(
            executable,
            self.world,
            self.next_block_height,
        )
        .map_err(|reason| Error::ConfidentialPolicyAdmissionRejected {
            detail: transaction_rejection_detail(&reason),
            reason,
        })
    }
}

impl Queue {
    fn collect_lane_privacy_proofs(tx: &CheckedTransaction<'_>) -> Vec<LanePrivacyProof> {
        tx.external()
            .into_iter()
            .flat_map(|signed| signed.attachments().into_iter())
            .into_iter()
            .flat_map(|list| list.as_slice().iter())
            .filter_map(|attachment| attachment.lane_privacy.clone())
            .collect()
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

    fn retained_byte_materialization_delta(encoded_len: usize) -> u64 {
        Self::retained_byte_cost(encoded_len).saturating_sub(TX_RETAINED_OVERHEAD_BYTES)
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

    fn track_retained_bytes(&self, encoded_len: usize) {
        self.retained_bytes
            .fetch_add(Self::retained_byte_cost(encoded_len), Ordering::Relaxed);
    }

    fn untrack_retained_bytes(&self, encoded_len: usize) {
        let cost = Self::retained_byte_cost(encoded_len);
        let mut current = self.retained_bytes.load(Ordering::Relaxed);
        loop {
            let next = current.saturating_sub(cost);
            match self.retained_bytes.compare_exchange_weak(
                current,
                next,
                Ordering::Relaxed,
                Ordering::Relaxed,
            ) {
                Ok(_) => return,
                Err(observed) => current = observed,
            }
        }
    }

    fn insert_tx_encoded_len(&self, hash: SignedTxHash, encoded_len: usize) {
        if let Some(old_len) = self.tx_encoded_len.insert(hash, encoded_len) {
            self.untrack_retained_bytes(old_len);
        }
        self.track_retained_bytes(encoded_len);
    }

    fn remove_tx_encoded_len(&self, hash: &SignedTxHash) {
        if let Some((_, encoded_len)) = self.tx_encoded_len.remove(hash) {
            self.untrack_retained_bytes(encoded_len);
        }
    }

    fn encode_gossip_payload(tx: &AcceptedTransaction<'_>) -> Arc<Vec<u8>> {
        tx.entrypoint_bytes()
    }

    /// Install the local pending queue-plan journal during startup and return the number of
    /// replayable records.
    ///
    /// Installation is startup-only and requires an empty in-memory queue and durable-claim
    /// index. Startup replay is performed by the caller with the fully initialized state
    /// snapshot. Replay preserves every non-terminal record exactly and fails closed when its
    /// admitted route evidence cannot be revalidated; only committed or expired records are
    /// tombstoned.
    ///
    /// # Errors
    /// Returns an invalid-state error when startup was finalized, the journal is already
    /// installed, or in-memory ownership is nonempty. Also returns journal open or frame-decode
    /// I/O errors.
    pub fn install_plan_journal(
        &self,
        path: impl AsRef<Path>,
        max_bytes_before_compact: u64,
        durable_writes: bool,
    ) -> std::io::Result<usize> {
        let max_frame_payload_bytes = self.max_retained_bytes.get().min(u64::from(u32::MAX));
        let max_file_bytes = max_bytes_before_compact
            .checked_add(self.max_retained_bytes.get())
            .and_then(|bytes| bytes.checked_add(max_frame_payload_bytes))
            .ok_or_else(|| {
                std::io::Error::new(
                    std::io::ErrorKind::InvalidInput,
                    "queue plan journal file limit overflow",
                )
            })?;
        let limits = QueuePlanJournalLimits::new(
            max_bytes_before_compact,
            max_frame_payload_bytes,
            max_file_bytes,
            self.capacity.get(),
        );
        let _installation_guard = self.plan_journal_install_lock.lock();
        {
            let _queue_guard = self.push_remove_lock.lock();
            if self.plan_journal_installed.load(Ordering::Acquire) {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::AlreadyExists,
                    "queue plan journal is already installed",
                ));
            }
            if !self.txs.is_empty() || !self.durable_plan_claims.is_empty() {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::InvalidInput,
                    "queue plan journal installation is startup-only and requires an empty active queue and durable-claim index",
                ));
            }
        }
        // Opening can repair/truncate and fsync the journal. The installation mutex prevents a
        // competing opener, while ordinary queue mutation remains available.
        let journal = QueuePlanJournal::open_with_limits(path, limits, durable_writes)?;
        let replayable = journal.live_record_count()?;
        {
            let _queue_guard = self.push_remove_lock.lock();
            if self.plan_journal_installed.load(Ordering::Acquire) {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::AlreadyExists,
                    "queue plan journal is already installed",
                ));
            }
            if !self.txs.is_empty() || !self.durable_plan_claims.is_empty() {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::InvalidInput,
                    "queue plan journal installation raced with active queue ownership",
                ));
            }
            *self.plan_journal.lock() = Some(journal);
            self.plan_journal_installed.store(true, Ordering::Release);
        }
        Ok(replayable)
    }

    /// Install and replay the crash-safe lane queue reservation journal.
    ///
    /// This may be called before or after pending queue-plan replay. Existing matching queue
    /// entries are removed from ordinary FIFO eligibility; records whose transaction has not yet
    /// been replayed remain live and suppress later resync/reinsertion.
    ///
    /// # Errors
    /// Returns an error for malformed/conflicting durable identities, a second installation, or
    /// journal I/O and recovery failures.
    pub fn install_lane_reservation_journal(
        &self,
        path: impl AsRef<Path>,
        max_bytes_before_compact: u64,
    ) -> Result<LaneQueueReservationReplaySummary, LaneQueueReservationError> {
        let max_frame_payload_bytes = self.max_retained_bytes.get().min(u64::from(u32::MAX));
        let max_file_bytes = max_bytes_before_compact
            .checked_add(self.max_retained_bytes.get())
            .and_then(|bytes| bytes.checked_add(max_frame_payload_bytes))
            .ok_or_else(|| {
                LaneQueueReservationError::Journal(std::io::Error::new(
                    std::io::ErrorKind::InvalidInput,
                    "lane reservation journal file limit overflow",
                ))
            })?;
        let max_owned_by_retained_bytes = usize::try_from(
            self.max_retained_bytes
                .get()
                .checked_div(TX_RETAINED_OVERHEAD_BYTES)
                .unwrap_or(0),
        )
        .unwrap_or(usize::MAX)
        .max(1);
        let limits = LaneQueueReservationJournalLimits::new(
            max_bytes_before_compact,
            max_frame_payload_bytes,
            max_file_bytes,
            self.capacity.get().min(max_owned_by_retained_bytes),
        );
        // Installation is startup-only. The transition lock excludes another installer before
        // either can touch storage, while the expensive open/repair/replay runs without the queue
        // lock. Publication rechecks selection state under the queue lock.
        let reservation_transition_guard = self.lane_reservation_transition_lock.lock();
        {
            let _queue_guard = self.push_remove_lock.lock();
            if self.inflight_guards.load(Ordering::Acquire) != 0
                || self.selection_attempts.load(Ordering::Acquire) != 0
            {
                return Err(LaneQueueReservationError::InflightSelection);
            }
        }
        if self.lane_reservation_journal.lock().is_some() {
            return Err(LaneQueueReservationError::JournalAlreadyInstalled);
        }
        let (journal, replay) = LaneQueueReservationJournal::open_with_limits(path, limits)?;
        let mut restored = HashMap::with_capacity(replay.records().len());
        for record in replay.records() {
            record
                .validate()
                .map_err(|reason| LaneQueueReservationError::InvalidIdentity(reason.to_owned()))?;
            if let Some(existing) =
                restored.insert(record.key.signed_transaction_hash, record.clone())
                && existing != *record
            {
                return Err(LaneQueueReservationError::Conflict {
                    hash: record.key.signed_transaction_hash,
                });
            }
        }
        let mut commit_barriers = Vec::with_capacity(replay.committed().len());
        for key in replay.committed() {
            key.validate()
                .map_err(|reason| LaneQueueReservationError::InvalidIdentity(reason.to_owned()))?;
            if !commit_barriers.contains(key) {
                commit_barriers.push(*key);
            }
        }
        let mut release_barriers = Vec::with_capacity(replay.release_barriers().len());
        for barrier in replay.release_barriers() {
            barrier
                .validate()
                .map_err(|reason| LaneQueueReservationError::InvalidIdentity(reason.to_owned()))?;
            if !release_barriers.contains(barrier) {
                release_barriers.push(barrier.clone());
            }
        }
        let mut completed_releases = Vec::with_capacity(replay.completed_releases().len());
        for completion in replay.completed_releases() {
            completion
                .validate()
                .map_err(|reason| LaneQueueReservationError::InvalidIdentity(reason.to_owned()))?;
            if !completed_releases.contains(completion) {
                completed_releases.push(completion.clone());
            }
        }

        let queue_guard = self.push_remove_lock.lock();
        if self.inflight_guards.load(Ordering::Acquire) != 0
            || self.selection_attempts.load(Ordering::Acquire) != 0
        {
            return Err(LaneQueueReservationError::InflightSelection);
        }
        if self.lane_reservation_journal.lock().is_some() {
            return Err(LaneQueueReservationError::JournalAlreadyInstalled);
        }
        let mut store = self.lane_reservations.lock();
        for record in restored.values() {
            self.validate_live_reservation_against_queue(record)?;
        }
        let missing_payload_hashes = restored
            .keys()
            .copied()
            .chain(
                commit_barriers
                    .iter()
                    .map(|key| key.signed_transaction_hash),
            )
            .chain(release_barriers.iter().flat_map(|barrier| {
                barrier
                    .ordered_keys
                    .iter()
                    .map(|key| key.signed_transaction_hash)
            }))
            .chain(completed_releases.iter().flat_map(|completion| {
                completion
                    .ordered_records
                    .iter()
                    .map(|record| record.key.signed_transaction_hash)
            }))
            .filter(|hash| !self.txs.contains_key(hash))
            .collect::<HashSet<_>>();
        let tracked_after_install = self
            .materialized_active_len()
            .saturating_add(missing_payload_hashes.len());
        if tracked_after_install > self.capacity.get() {
            return Err(LaneQueueReservationError::InvalidIdentity(format!(
                "replayed queue ownership would track {tracked_after_install} transactions, exceeding configured capacity {}",
                self.capacity
            )));
        }
        let retained_after_install = self.materialized_retained_bytes().saturating_add(
            Self::retained_byte_cost_floor_for_transactions(missing_payload_hashes.len()),
        );
        if retained_after_install > self.max_retained_bytes.get() {
            return Err(LaneQueueReservationError::InvalidIdentity(format!(
                "replayed queue ownership would retain at least {retained_after_install} bytes, exceeding configured limit {}",
                self.max_retained_bytes
            )));
        }
        let awaiting_transaction_replay = restored
            .keys()
            .filter(|hash| !self.txs.contains_key(hash))
            .count();
        let hashes: HashSet<_> = restored
            .keys()
            .copied()
            .chain(
                commit_barriers
                    .iter()
                    .map(|key| key.signed_transaction_hash),
            )
            .chain(release_barriers.iter().flat_map(|barrier| {
                barrier
                    .ordered_keys
                    .iter()
                    .map(|key| key.signed_transaction_hash)
            }))
            .chain(completed_releases.iter().flat_map(|completion| {
                completion
                    .ordered_records
                    .iter()
                    .map(|record| record.key.signed_transaction_hash)
            }))
            .collect();
        let durable_fifo_records = restored
            .values()
            .cloned()
            .chain(
                completed_releases
                    .iter()
                    .flat_map(|completion| completion.ordered_records.iter().cloned()),
            )
            .collect::<Vec<_>>();
        self.reconcile_durable_fifo_orders_locked(&durable_fifo_records)?;
        self.remove_hashes_from_fifo_locked(&hashes);
        store.live_by_hash = restored;
        store.commit_barriers = commit_barriers;
        store.release_barriers = release_barriers;
        store.completed_releases = completed_releases;
        self.lane_reservation_reconciliation_pending.store(
            !store.live_by_hash.is_empty()
                || !store.commit_barriers.is_empty()
                || !store.release_barriers.is_empty()
                || !store.completed_releases.is_empty(),
            Ordering::Release,
        );
        for barrier in &store.release_barriers {
            store.ensure_release_no_conflict(barrier)?;
            if !barrier.ordered_keys.iter().all(|key| store.exact(key)) {
                return Err(LaneQueueReservationError::InvalidIdentity(
                    "replayed queue release barrier is missing an exact live reservation"
                        .to_owned(),
                ));
            }
        }
        store.missing_payload_hashes = missing_payload_hashes;
        self.missing_reservation_payload_count
            .store(store.missing_payload_hashes.len(), Ordering::Relaxed);
        let mut journal_guard = self.lane_reservation_journal.lock();
        *journal_guard = Some(journal);
        #[cfg(test)]
        if let Some((successful_appends_before_fault, fault)) =
            self.install_reconciliation_append_fault.lock().take()
        {
            journal_guard
                .as_mut()
                .expect("reservation journal was just installed")
                .inject_append_fault_after(successful_appends_before_fault, fault);
        }
        drop(journal_guard);
        drop(store);
        drop(queue_guard);
        drop(reservation_transition_guard);

        let store = self.lane_reservations.lock();
        let summary = LaneQueueReservationReplaySummary {
            restored: store.live_by_hash.len(),
            awaiting_transaction_replay,
            commit_barriers: store.commit_barriers.len(),
            release_barriers: store.release_barriers.len(),
            completed_releases: store.completed_releases.len(),
        };
        drop(store);
        if self.lane_reservation_durability_faulted() {
            self.publish_latched_lane_reservation_durability_fault(None);
        } else {
            self.publish_backpressure_state(self.active_len(), None);
        }
        Ok(summary)
    }

    /// Durably reserve the earliest FIFO transactions coordinated by one exact lane route.
    ///
    /// Selection and ordinary block popping serialize on the queue lock. Selected hashes leave
    /// FIFO behind an exact transition fence, the queue lock is released, and the full reservation
    /// batch is synced as one journal frame. Success publishes the durable lane owner; failure
    /// restores the original FIFO ordinals. Native AMX participant legs are intentionally
    /// ineligible: only `RoutingPlan::coordinator_leg()` is compared with the requested
    /// lane/dataspace route.
    ///
    /// # Errors
    /// Returns an error when the journal is absent, the lane incarnation/route is stale, an exact
    /// identity conflicts, or the durable batch write fails.
    #[cfg(test)]
    pub fn reserve_transactions_for_lane(
        &self,
        state: &State,
        scope: LaneQueueReservationScopeV1,
        max_transactions: NonZeroUsize,
    ) -> Result<Vec<LaneReservedTransaction>, LaneQueueReservationError> {
        self.reserve_transactions_for_lane_excluding(
            state,
            scope,
            max_transactions,
            &BTreeSet::new(),
        )
    }

    /// Durably reserve the earliest eligible FIFO transactions not already owned by a locked
    /// global block body.
    ///
    /// `excluded_entrypoint_hashes` must be derived from the exact locked global body while its
    /// ownership remains stable. Excluded transactions retain ordinary FIFO ownership and order;
    /// they are never temporarily removed and reinserted by lane selection.
    ///
    /// # Errors
    /// Returns an exact-identity, lifecycle, authority, bound, or durability
    /// error before publishing autonomous ownership.
    #[cfg(test)]
    pub fn reserve_transactions_for_lane_excluding(
        &self,
        state: &State,
        scope: LaneQueueReservationScopeV1,
        max_transactions: NonZeroUsize,
        excluded_entrypoint_hashes: &BTreeSet<HashOf<TransactionEntrypoint>>,
    ) -> Result<Vec<LaneReservedTransaction>, LaneQueueReservationError> {
        self.reserve_transactions_for_lane_bounded(
            state,
            AutonomousLaneReservationSelectionAuthorization::single_validator_for_test(scope),
            LaneQueueReservationSelectionLimits {
                max_transactions,
                max_scan: self.capacity,
                max_encoded_bytes: NonZeroU64::new(u64::MAX)
                    .expect("u64::MAX is a non-zero byte budget"),
                max_gas: NonZeroU64::new(u64::MAX).expect("u64::MAX is a non-zero gas budget"),
            },
            excluded_entrypoint_hashes,
            LaneQueueReservationRoutingMode::AnyCoordinatorPlan,
        )
    }

    /// Durably reserve a bounded FIFO prefix eligible for one autonomous lane slot.
    ///
    /// Every FIFO slot visited—including a stale, already reserved, excluded, or
    /// differently routed hash—consumes one `max_scan` unit. Once the next eligible
    /// complete transaction would exceed the transaction, encoded-byte, or gas
    /// aggregate, selection stops without removing it or considering later hashes.
    /// A transaction containing an executable batch is one indivisible queue entry.
    ///
    /// # Errors
    /// Returns an error when slot authority, lifecycle, route, identity, bounds,
    /// or reservation-journal durability cannot be proven exactly.
    pub(crate) fn reserve_transactions_for_lane_bounded(
        &self,
        state: &State,
        authorization: AutonomousLaneReservationSelectionAuthorization,
        limits: LaneQueueReservationSelectionLimits,
        excluded_entrypoint_hashes: &BTreeSet<HashOf<TransactionEntrypoint>>,
        routing_mode: LaneQueueReservationRoutingMode,
    ) -> Result<Vec<LaneReservedTransaction>, LaneQueueReservationError> {
        if limits.max_transactions.get() > iroha_data_model::merge::MAX_MERGE_EXECUTION_ENTRYPOINTS
        {
            return Err(LaneQueueReservationError::InvalidIdentity(format!(
                "autonomous lane reservation limit {} exceeds the first-release maximum {}",
                limits.max_transactions,
                iroha_data_model::merge::MAX_MERGE_EXECUTION_ENTRYPOINTS,
            )));
        }
        let scope = authorization.scope();
        let validator_count = authorization.validator_count();
        let producer = authorization.producer();
        if validator_count == 0 || validator_count > 128 {
            return Err(LaneQueueReservationError::InvalidIdentity(
                "autonomous lane selection requires a 1..=128 validator committee".to_owned(),
            ));
        }
        let validator_mask = if validator_count == 128 {
            u128::MAX
        } else {
            (1_u128 << validator_count) - 1
        };
        if producer == 0 || producer & !validator_mask != 0 || producer & (producer - 1) != 0 {
            return Err(LaneQueueReservationError::InvalidIdentity(
                "autonomous lane selection has noncanonical committee authority".to_owned(),
            ));
        }
        if self.lane_reservation_startup_reconciliation_pending() {
            return Err(LaneQueueReservationError::StartupReconciliationPending);
        }
        // Autonomous-lane selection is a production consumer of the queue. Run the bounded
        // residence sweep before taking lifecycle/queue ownership so expired entries cannot
        // accumulate indefinitely when the legacy pop path is unused.
        let _ = self.cull_expired_entries_if_due();
        if self.transaction_selection_durability_faulted() {
            return Err(LaneQueueReservationError::DurabilityFault);
        }
        scope.validate()?;
        // Serialize reservation state machines before either queue or journal ownership. A
        // competing reservation operation waits here, so it cannot acquire the queue lock and
        // convoy unrelated queue work behind this operation's storage barrier.
        let _reservation_transition_guard = self.lane_reservation_transition_lock.lock();
        // Lifecycle publication and queue ownership use one lock order:
        // lifecycle first, then queue. Retain the fence through the durable
        // reservation append and FIFO removal so either the reservation is
        // visible to drain validation or this operation observes the closed
        // incarnation and fails before taking ownership.
        let _lifecycle_guard = state.lock_lane_lifecycle_work_admission();
        // Publish the current router/catalog generation before taking exclusive selection
        // ownership. Already accepted work keeps its immutable admitted plan across policy
        // changes; the reconfiguration pass only revalidates that ownership.
        let _ = self.sync_nexus_routing_with_state(state);
        // Capture one complete state generation before queue ownership. Acquiring a state view
        // after `push_remove_lock` would invert the normal state-view -> queue lock order and can
        // deadlock behind a pending state writer.
        let routing_state_view = state.view();
        self.sync_nexus_routing_with_view(&routing_state_view);
        Self::validate_reservation_scope_against_view(&routing_state_view, scope)?;

        let queue_guard = self.push_remove_lock.lock();
        if self.lane_reservation_startup_reconciliation_pending() {
            return Err(LaneQueueReservationError::StartupReconciliationPending);
        }
        if self.transaction_selection_durability_faulted() {
            return Err(LaneQueueReservationError::DurabilityFault);
        }
        let routing_nexus = routing_state_view.nexus().clone();
        let routing_height = state_view_height_for_routing(&routing_state_view);

        // Ordinary proposal guards can return an older hash after a later admission. Durable
        // ordinals remain authoritative across that retry boundary, so normalize before a lane
        // takes ownership and records a supposedly FIFO-ordered batch.
        let fifo = self.fifo_with_released_reservations_locked(&[])?;
        self.replace_fifo_locked(&fifo);
        let live_hashes = self.lane_reservations.lock().live_hashes();
        let global_selection_hashes = self
            .global_selection_owners
            .lock()
            .keys()
            .copied()
            .collect::<BTreeSet<_>>();
        let mut selected = Vec::<(
            LaneQueueReservationRecordV5,
            Arc<CheckedTransaction<'static>>,
            RoutingPlan,
            usize,
            u64,
        )>::new();
        let mut selected_encoded_bytes = 0_u64;
        let mut selected_gas = 0_u64;
        let mut rejected_conflicting_admissions = 0_usize;
        let mut conflicting_admissions = Vec::<(
            SignedTxHash,
            Arc<CheckedTransaction<'static>>,
            RoutingPlan,
            crate::torii_proxy::QueuePlanAdmissionBindingV2,
        )>::new();

        for hash in fifo.into_iter().take(limits.max_scan.get()) {
            if selected.len() >= limits.max_transactions.get() {
                break;
            }
            if live_hashes.contains(&hash) {
                continue;
            }
            if global_selection_hashes.contains(&hash) {
                continue;
            }
            if self.durability_transition_active(&hash) {
                continue;
            }
            let Some(tx) = self.txs.get(&hash).map(|entry| Arc::clone(entry.value())) else {
                continue;
            };
            if excluded_entrypoint_hashes.contains(&tx.as_accepted().hash_as_entrypoint()) {
                continue;
            }
            if routing_state_view.transactions.get(&hash).is_some() {
                continue;
            }
            let routing_plan = match self.immutable_queued_routing_plan_in_view(
                hash,
                tx.as_ref(),
                &routing_state_view,
                &routing_nexus,
                routing_height,
            ) {
                Ok(routing_plan) => routing_plan,
                Err(error) => {
                    self.mark_accepted_work_validation_fault(
                        hash,
                        "lane_reservation_routing",
                        &error,
                        None,
                    );
                    return Err(LaneQueueReservationError::DurabilityFault);
                }
            };
            let Some(durable_claim) = self
                .durable_plan_claims
                .get(&hash)
                .map(|claim| claim.value().clone())
            else {
                // Autonomous ownership is unavailable until a global admission binding exists.
                // Ordinary FIFO ownership and order remain untouched.
                continue;
            };
            let admission_binding = match durable_claim.global_admission_binding() {
                Ok(binding) => binding,
                Err(reason) => {
                    self.mark_accepted_work_validation_fault(
                        hash,
                        "lane_reservation_global_admission",
                        &reason,
                        None,
                    );
                    return Err(LaneQueueReservationError::DurabilityFault);
                }
            };
            let queue_plan_admission_binding_hash = admission_binding.canonical_hash();
            match queue_plan_admission_registry_match(
                &routing_state_view,
                admission_binding.entrypoint_hash.clone(),
                queue_plan_admission_binding_hash,
            ) {
                Ok(QueuePlanAdmissionRegistryMatch::Absent) => {
                    // The certificate has not entered the canonical carrier yet. Preserve exact
                    // FIFO ownership and retry on a later lane tick.
                    continue;
                }
                Ok(QueuePlanAdmissionRegistryMatch::Exact) => {}
                Ok(QueuePlanAdmissionRegistryMatch::Conflict) => {
                    conflicting_admissions.push((hash, tx, routing_plan, admission_binding));
                    continue;
                }
                Err(reason) => {
                    // Malformed registry evidence is not an authenticated losing claim. Retain
                    // the only durable queue owner and stop selection until restart/repair.
                    self.mark_accepted_work_validation_fault(
                        hash,
                        "lane_reservation_global_admission_registry",
                        &reason,
                        None,
                    );
                    return Err(LaneQueueReservationError::DurabilityFault);
                }
            }
            if !routing_mode.allows(&routing_plan) {
                continue;
            }
            let coordinator = routing_plan.coordinator_leg();
            if coordinator.role != RouteLegRole::Coordinator
                || coordinator.route.lane_id != scope.lane_id
                || coordinator.route.dataspace_id != scope.dataspace_id
            {
                continue;
            }
            let key = LaneQueueReservationKeyV2 {
                version: LaneQueueReservationKeyV2::VERSION,
                signed_transaction_hash: hash,
                entrypoint_hash: tx.as_accepted().hash_as_entrypoint(),
                queue_plan_admission_binding_hash,
                routing_plan_digest: routing_plan.digest(),
                coordinator_leg: coordinator,
                lane_id: scope.lane_id,
                dataspace_id: scope.dataspace_id,
                lane_incarnation: scope.lane_incarnation,
                proposal_height: scope.proposal_height,
                lane_block_height: scope.lane_block_height,
                lane_block_view: scope.lane_block_view,
                reservation_owner_hash: scope.reservation_owner_hash,
                proposal_identity_hash: scope.proposal_identity_hash,
            };
            key.validate()
                .map_err(|reason| LaneQueueReservationError::InvalidIdentity(reason.to_owned()))?;
            let enqueue_timestamp_ms = self
                .tx_enqueued_at_ms
                .get(&hash)
                .map_or(0, |entry| *entry.value());
            let encoded_len = self.tx_encoded_len.get(&hash).map_or_else(
                || Self::compute_tx_encoded_len(tx.as_accepted()),
                |entry| *entry,
            );
            let gas_cost = if let Some(entry) = self.tx_gas_cost.get(&hash) {
                *entry
            } else {
                match Self::compute_proposal_gas_cost(tx.as_accepted()) {
                    Ok(gas_cost) => gas_cost,
                    Err(error) => {
                        self.mark_accepted_work_validation_fault(
                            hash,
                            "lane_reservation_proposal_gas",
                            &error,
                            None,
                        );
                        return Err(LaneQueueReservationError::DurabilityFault);
                    }
                }
            };
            let Ok(encoded_len_u64) = u64::try_from(encoded_len) else {
                break;
            };
            let Some(next_encoded_bytes) = selected_encoded_bytes.checked_add(encoded_len_u64)
            else {
                break;
            };
            let Some(next_gas) = selected_gas.checked_add(gas_cost) else {
                break;
            };
            if next_encoded_bytes > limits.max_encoded_bytes.get()
                || next_gas > limits.max_gas.get()
            {
                break;
            }
            let fifo_order = self
                .fifo_order_by_hash
                .get(&hash)
                .map(|entry| *entry.value())
                .ok_or_else(|| {
                    LaneQueueReservationError::InvalidIdentity(format!(
                        "queued transaction {hash} is missing its FIFO order identity"
                    ))
                })?;
            fifo_order
                .validate()
                .map_err(|reason| LaneQueueReservationError::InvalidIdentity(reason.to_owned()))?;
            selected.push((
                LaneQueueReservationRecordV5 {
                    version: LANE_QUEUE_RESERVATION_JOURNAL_VERSION,
                    key,
                    enqueue_timestamp_ms,
                    fifo_order,
                },
                tx,
                routing_plan,
                encoded_len,
                gas_cost,
            ));
            selected_encoded_bytes = next_encoded_bytes;
            selected_gas = next_gas;
        }
        if selected.is_empty() && conflicting_admissions.is_empty() {
            // An installed journal is still mandatory even when the lane currently has no work;
            // otherwise a misconfigured scheduler could appear healthy until its first payload.
            if self.lane_reservation_journal.lock().is_none() {
                return Err(LaneQueueReservationError::JournalNotInstalled);
            }
            if rejected_conflicting_admissions > 0 {
                self.publish_backpressure_state(self.active_len(), None);
            }
            return Ok(Vec::new());
        }

        #[cfg(feature = "telemetry")]
        let backpressure_telemetry = Some(state.metrics());
        #[cfg(not(feature = "telemetry"))]
        let backpressure_telemetry = None;
        {
            let store = self.lane_reservations.lock();
            for (record, ..) in &selected {
                store.ensure_no_conflict(&record.key)?;
            }
        }
        if self.lane_reservation_journal.lock().is_none() {
            return Err(LaneQueueReservationError::JournalNotInstalled);
        }
        let checked_reservation_fsync = if selected.is_empty() {
            None
        } else {
            let group_binding = lane_queue_reservation_group_binding_from_ordered_keys(
                selected.iter().map(|(record, ..)| &record.key),
            )
            .map_err(|reason| LaneQueueReservationError::InvalidIdentity(reason.to_owned()))?;
            let selected_count = u64::try_from(selected.len()).map_err(|_| {
                LaneQueueReservationError::InvalidIdentity(
                    "autonomous lane selection count does not fit u64".to_owned(),
                )
            })?;
            if selected_count != group_binding.reservation_count {
                return Err(LaneQueueReservationError::InvalidIdentity(
                    "autonomous lane selection differs from its exact reservation group".to_owned(),
                ));
            }
            let binding_a =
                canonical_lane_queue_reservation_group_identity_projection(group_binding);
            let initial = ProductionInFlightFirstReleaseStateProjection {
                validator_count,
                producer,
                producer_selected_owner: producer,
                replicated_carrier_owners: validator_mask & !producer,
                payload_binding_a: producer,
                binding_a,
                queue: ProductionInFlightFirstReleaseQueueProjection {
                    plan_state: IN_FLIGHT_FIRST_RELEASE_QUEUE_PLAN_ABSENT,
                    selected_count: 0,
                    reservation_state: IN_FLIGHT_FIRST_RELEASE_RESERVATION_ABSENT,
                },
                carrier: ProductionInFlightFirstReleaseCarrierProjection::default(),
                session: ProductionInFlightFirstReleaseSessionProjection {
                    bodies: producer,
                    producer_alive: true,
                    ..ProductionInFlightFirstReleaseSessionProjection::default()
                },
                history: ProductionInFlightFirstReleaseHistoryProjection::default(),
                decision: ProductionInFlightFirstReleaseDecisionProjection::default(),
                release: ProductionInFlightFirstReleaseReleaseProjection::default(),
            };
            let mut selected_state = initial;
            selected_state.queue.plan_state = IN_FLIGHT_FIRST_RELEASE_QUEUE_PLAN_SELECTED;
            selected_state.queue.selected_count = selected_count;
            selected_state.history.ever_queue_plan_v4 = true;
            let selected_projection = ProductionInFlightFirstReleaseTransitionProjection {
                action: IN_FLIGHT_FIRST_RELEASE_ACTION_SELECT_QUEUE_PLAN_V4,
                actor: 0,
                target: 0,
                before: initial,
                after: selected_state,
            };
            let checked_selection = check_production_in_flight_first_release_transition(
                selected_projection,
            )
            .ok_or(LaneQueueReservationError::InvalidIdentity(String::from(
                "QueuePlan conjunction failed the composed first-release transition gate",
            )))?;
            if checked_selection.into_projection() != selected_projection {
                return Err(LaneQueueReservationError::InvalidIdentity(
                    "checked QueuePlan conjunction changed before reservation ownership".to_owned(),
                ));
            }

            let mut reserved_state = selected_state;
            reserved_state.queue.reservation_state = IN_FLIGHT_FIRST_RELEASE_RESERVATION_LIVE;
            reserved_state.history.ever_reservation_v5 = true;
            let reservation_fsync_projection = ProductionInFlightFirstReleaseTransitionProjection {
                action: IN_FLIGHT_FIRST_RELEASE_ACTION_FSYNC_RESERVATION_V5,
                actor: 0,
                target: 0,
                before: selected_state,
                after: reserved_state,
            };
            let invalid_fsync = LaneQueueReservationError::InvalidIdentity(String::from(
                "reservation V5 fsync failed the composed first-release transition gate",
            ));
            let checked =
                check_production_in_flight_first_release_transition(reservation_fsync_projection)
                    .ok_or(invalid_fsync)?;
            Some((checked, reservation_fsync_projection))
        };
        let selected_hashes = selected
            .iter()
            .map(|(record, ..)| record.key.signed_transaction_hash)
            .collect::<Vec<_>>();
        let transition_hashes = selected_hashes
            .iter()
            .copied()
            .chain(conflicting_admissions.iter().map(|(hash, ..)| *hash))
            .collect::<Vec<_>>();
        let transition = self
            .begin_durability_transition_locked(transition_hashes)
            .map_err(|hash| LaneQueueReservationError::Conflict { hash })?;
        self.remove_hashes_from_fifo_locked(
            &selected_hashes.iter().copied().collect::<HashSet<_>>(),
        );
        drop(queue_guard);

        for (hash, tx, routing_plan, admission_binding) in conflicting_admissions {
            if let Err(error) = self.tombstone_conflicting_global_admission(&admission_binding) {
                let queue_guard = self.push_remove_lock.lock();
                for selected_hash in &selected_hashes {
                    if let Err(reason) = self.restore_popped_hash_locked(*selected_hash) {
                        self.accepted_work_validation_fault
                            .store(true, Ordering::Release);
                        iroha_logger::error!(
                            tx = %selected_hash,
                            %reason,
                            "failed to restore FIFO ownership after conflict tombstone failure"
                        );
                    }
                }
                drop(transition);
                drop(queue_guard);
                return Err(error);
            }
            let queue_guard = self.push_remove_lock.lock();
            if let Err(error) = self.finalize_conflicting_global_admission_locked(
                hash,
                &tx,
                &routing_plan,
                &admission_binding,
            ) {
                let fault = std::io::Error::new(std::io::ErrorKind::InvalidData, error.to_string());
                self.mark_plan_journal_durability_fault(&fault, None);
                return Err(error);
            }
            rejected_conflicting_admissions = rejected_conflicting_admissions.saturating_add(1);
            drop(queue_guard);
        }

        if selected.is_empty() {
            drop(transition);
            if rejected_conflicting_admissions > 0 {
                self.publish_backpressure_state(self.active_len(), backpressure_telemetry);
            }
            return Ok(Vec::new());
        }

        let (checked_reservation_fsync, reservation_fsync_projection) =
            checked_reservation_fsync.expect("non-empty selection has checked V5 fsync evidence");
        let append_result = self.apply_lane_reservation_journal(|journal| {
            if checked_reservation_fsync.into_projection() != reservation_fsync_projection {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    "checked reservation V5 fsync projection changed before append",
                ));
            }
            journal.put_batch(selected.iter().map(|(record, ..)| record.clone()).collect())
        });

        let queue_guard = self.push_remove_lock.lock();
        if let Err(error) = append_result {
            for hash in &selected_hashes {
                if let Err(reason) = self.restore_popped_hash_locked(*hash) {
                    self.accepted_work_validation_fault
                        .store(true, Ordering::Release);
                    iroha_logger::error!(
                        tx = %hash,
                        %reason,
                        "failed to restore FIFO ownership after reservation durability failure"
                    );
                }
            }
            drop(transition);
            drop(queue_guard);
            return Err(error);
        }

        let mut store = self.lane_reservations.lock();
        for (record, ..) in &selected {
            store
                .live_by_hash
                .insert(record.key.signed_transaction_hash, record.clone());
        }
        self.reconcile_missing_reservation_payloads_locked(&mut store);
        drop(store);
        drop(transition);
        drop(queue_guard);
        let publish_fault = self.compact_lane_reservations_off_lock();
        if publish_fault {
            self.publish_latched_lane_reservation_durability_fault(backpressure_telemetry);
        }
        if rejected_conflicting_admissions > 0 {
            self.publish_backpressure_state(self.active_len(), backpressure_telemetry);
        }

        Ok(selected
            .into_iter()
            .map(
                |(record, tx, routing_plan, encoded_len, gas_cost)| LaneReservedTransaction {
                    key: record.key,
                    tx,
                    routing_plan,
                    encoded_len,
                    gas_cost,
                },
            )
            .collect())
    }

    /// Idempotently confirm that one exact reservation remains live.
    ///
    /// # Errors
    /// Returns a conflict when the same signed hash is owned by a different plan, proposal, role,
    /// or lane incarnation.
    pub fn retain_lane_reservation(
        &self,
        key: &LaneQueueReservationKeyV2,
    ) -> Result<LaneQueueReservationOutcome, LaneQueueReservationError> {
        if self.transaction_selection_durability_faulted() {
            return Err(LaneQueueReservationError::DurabilityFault);
        }
        key.validate()
            .map_err(|reason| LaneQueueReservationError::InvalidIdentity(reason.to_owned()))?;
        let _reservation_transition_guard = self.lane_reservation_transition_lock.lock();
        let _queue_guard = self.push_remove_lock.lock();
        if self.transaction_selection_durability_faulted() {
            return Err(LaneQueueReservationError::DurabilityFault);
        }
        let store = self.lane_reservations.lock();
        store.ensure_no_conflict(key)?;
        Ok(if store.exact(key) {
            LaneQueueReservationOutcome::Retained
        } else {
            LaneQueueReservationOutcome::AlreadyFinalized
        })
    }

    /// Durably release one exact reservation back to ordinary FIFO ownership.
    ///
    /// Repeating an exact release is harmless. A stale release cannot affect a re-admitted signed
    /// hash with a different full routing plan or proposal identity.
    ///
    /// # Errors
    /// Returns an exact-identity conflict or durable journal failure.
    pub fn release_lane_reservation(
        &self,
        key: &LaneQueueReservationKeyV2,
    ) -> Result<LaneQueueReservationOutcome, LaneQueueReservationError> {
        if self.transaction_selection_durability_faulted() {
            return Err(LaneQueueReservationError::DurabilityFault);
        }
        key.validate()
            .map_err(|reason| LaneQueueReservationError::InvalidIdentity(reason.to_owned()))?;
        let _reservation_transition_guard = self.lane_reservation_transition_lock.lock();
        let queue_guard = self.push_remove_lock.lock();
        if self.transaction_selection_durability_faulted() {
            return Err(LaneQueueReservationError::DurabilityFault);
        }
        let store = self.lane_reservations.lock();
        store.ensure_no_conflict(key)?;
        store.ensure_not_release_prepared(key)?;
        let Some(record) = store
            .live_by_hash
            .get(&key.signed_transaction_hash)
            .cloned()
        else {
            return Ok(LaneQueueReservationOutcome::AlreadyFinalized);
        };
        self.validate_live_reservation_against_queue(&record)?;
        let restored_fifo =
            self.fifo_with_released_reservations_locked(core::slice::from_ref(&record))?;
        let transition = self
            .begin_durability_transition_locked([key.signed_transaction_hash])
            .map_err(|hash| LaneQueueReservationError::Conflict { hash })?;
        drop(store);
        drop(queue_guard);

        self.apply_lane_reservation_journal(|journal| journal.release(*key))?;

        let queue_guard = self.push_remove_lock.lock();
        let mut store = self.lane_reservations.lock();
        store.live_by_hash.remove(&key.signed_transaction_hash);
        self.replace_fifo_locked(&restored_fifo);
        self.reconcile_missing_reservation_payloads_locked(&mut store);
        drop(store);
        drop(transition);
        drop(queue_guard);
        let publish_fault = self.compact_lane_reservations_off_lock();
        if publish_fault {
            self.publish_latched_lane_reservation_durability_fault(None);
        }
        Ok(LaneQueueReservationOutcome::Finalized)
    }

    /// Durably release an exact reservation batch in caller-supplied FIFO order.
    ///
    /// This is the crash-recovery companion to a durable autonomous-slot retirement record. The
    /// caller supplies the byte-identical reservation vector retained by that record. Queue
    /// selection remains excluded for the whole operation, so an ordinary block cannot consume a
    /// released prefix before the remaining live suffix is returned. One atomic release-batch
    /// frame is synced before any transaction re-enters FIFO; after a crash, retrying the same
    /// ordered vector is idempotent whether the complete batch reached stable storage or not.
    ///
    /// # Errors
    /// Returns an error for duplicate or malformed identities, an identity conflict, a missing
    /// journal when work remains live, or a durable journal failure.
    pub fn release_lane_reservations_in_order(
        &self,
        keys: &[LaneQueueReservationKeyV2],
    ) -> Result<usize, LaneQueueReservationError> {
        if self.transaction_selection_durability_faulted() {
            return Err(LaneQueueReservationError::DurabilityFault);
        }
        let mut signed_hashes = BTreeSet::new();
        for key in keys {
            key.validate()
                .map_err(|reason| LaneQueueReservationError::InvalidIdentity(reason.to_owned()))?;
            if !signed_hashes.insert(key.signed_transaction_hash) {
                return Err(LaneQueueReservationError::InvalidIdentity(
                    "ordered lane reservation release contains a duplicate signed transaction"
                        .to_owned(),
                ));
            }
        }

        let _reservation_transition_guard = self.lane_reservation_transition_lock.lock();
        let queue_guard = self.push_remove_lock.lock();
        if self.transaction_selection_durability_faulted() {
            return Err(LaneQueueReservationError::DurabilityFault);
        }
        let store = self.lane_reservations.lock();
        for key in keys {
            store.ensure_no_conflict(key)?;
            store.ensure_not_release_prepared(key)?;
        }
        let records = keys
            .iter()
            .filter_map(|key| {
                store
                    .live_by_hash
                    .get(&key.signed_transaction_hash)
                    .cloned()
                    .map(|record| (*key, record))
            })
            .collect::<Vec<_>>();
        for (_, record) in &records {
            self.validate_live_reservation_against_queue(record)?;
        }
        if records
            .windows(2)
            .any(|records| records[0].1.fifo_order.ordinal >= records[1].1.fifo_order.ordinal)
        {
            return Err(LaneQueueReservationError::InvalidIdentity(
                "ordered lane reservation release does not follow original global FIFO order"
                    .to_owned(),
            ));
        }
        let released_records = records
            .iter()
            .map(|(_, record)| record.clone())
            .collect::<Vec<_>>();
        let restored_fifo = self.fifo_with_released_reservations_locked(&released_records)?;
        let transition = self
            .begin_durability_transition_locked(
                records.iter().map(|(key, _)| key.signed_transaction_hash),
            )
            .map_err(|hash| LaneQueueReservationError::Conflict { hash })?;
        let release_keys = records.iter().map(|(key, _)| *key).collect();
        drop(store);
        drop(queue_guard);

        self.apply_lane_reservation_journal(|journal| journal.release_batch(release_keys))?;

        let queue_guard = self.push_remove_lock.lock();
        let mut store = self.lane_reservations.lock();
        for (key, _) in &records {
            store.live_by_hash.remove(&key.signed_transaction_hash);
        }
        self.replace_fifo_locked(&restored_fifo);
        self.reconcile_missing_reservation_payloads_locked(&mut store);
        drop(store);
        drop(transition);
        drop(queue_guard);
        let publish_fault = self.compact_lane_reservations_off_lock();
        if publish_fault {
            self.publish_latched_lane_reservation_durability_fault(None);
        }
        Ok(records.len())
    }

    /// Revalidate one complete FIFO-ordered pre-Kura group while the caller
    /// holds both the reservation-transition and queue ownership locks.
    ///
    /// The same predicate feeds the mutually exclusive producer activation
    /// and direct-release paths. This prevents either path from drifting to a
    /// weaker definition of live V4/V5 ownership.
    fn revalidate_complete_live_pre_kura_group_locked(
        &self,
        expected_group: LaneQueueReservationGroupBindingV1,
        keys: &[LaneQueueReservationKeyV2],
    ) -> Result<Vec<LaneQueueReservationRecordV5>, LaneQueueReservationError> {
        if self.lane_reservation_journal.lock().is_none() {
            return Err(LaneQueueReservationError::JournalNotInstalled);
        }
        let store = self.lane_reservations.lock();
        for key in keys {
            store.ensure_no_conflict(key)?;
            store.ensure_not_release_prepared(key)?;
        }
        let mut records = store
            .live_by_hash
            .values()
            .filter(|record| {
                LaneQueueReservationGroupIdentityV1::from_key(&record.key)
                    == expected_group.identity
            })
            .cloned()
            .collect::<Vec<_>>();
        records.sort_by_key(|record| {
            (
                record.fifo_order.ordinal,
                record.key.signed_transaction_hash,
            )
        });
        if records.len() != keys.len()
            || records
                .iter()
                .zip(keys)
                .any(|(record, expected)| record.key != *expected)
        {
            return Err(LaneQueueReservationError::InvalidIdentity(
                "pre-Kura autonomous batch does not name the complete FIFO-ordered live group"
                    .to_owned(),
            ));
        }
        if records
            .windows(2)
            .any(|records| records[0].fifo_order.ordinal >= records[1].fifo_order.ordinal)
        {
            return Err(LaneQueueReservationError::InvalidIdentity(
                "pre-Kura autonomous batch contains non-increasing durable FIFO ordinals"
                    .to_owned(),
            ));
        }
        for record in &records {
            record
                .validate()
                .map_err(|reason| LaneQueueReservationError::InvalidIdentity(reason.to_owned()))?;
            self.validate_live_reservation_against_queue(record)?;
            let hash = record.key.signed_transaction_hash;
            if self
                .fifo_order_by_hash
                .get(&hash)
                .is_none_or(|fifo_order| *fifo_order.value() != record.fifo_order)
            {
                return Err(LaneQueueReservationError::ReconciliationFifoOrderMismatch { hash });
            }
            let claim = self
                .durable_plan_claims
                .get(&hash)
                .ok_or(LaneQueueReservationError::ReconciliationMissingDurableClaim { hash })?;
            let binding = claim.global_admission_binding().map_err(|reason| {
                LaneQueueReservationError::ReconciliationDurableClaimMismatch { hash, reason }
            })?;
            binding
                .validate_for_lane_reservation_commit(&record.key)
                .map_err(|reason| {
                    LaneQueueReservationError::ReconciliationDurableClaimMismatch { hash, reason }
                })?;
            let _authenticated =
                Self::reconciliation_record_from_durable_claim(record, claim.value())?;
        }
        let actual_group = lane_queue_reservation_group_binding_from_ordered_keys(
            records.iter().map(|record| &record.key),
        )
        .map_err(|reason| LaneQueueReservationError::InvalidIdentity(reason.to_owned()))?;
        if actual_group != expected_group {
            return Err(LaneQueueReservationError::InvalidIdentity(
                "pre-Kura autonomous durable V5 group differs from its pending batch".to_owned(),
            ));
        }
        Ok(records)
    }

    /// Durably restore one exact locally pending autonomous batch before Kura activation.
    ///
    /// The move-only context can be derived only from the local pending batch. Under the
    /// reservation transition and queue locks this method re-authenticates every complete V4
    /// QueuePlan claim against its V5 owner, the exact proposal group, and immutable FIFO order.
    /// It then consumes the checked composed `Live -> DirectReleased` transition immediately
    /// before the atomic release-batch append. This is not the idempotent restart-release path and
    /// establishes no remote-validator payload custody.
    ///
    /// # Errors
    /// Returns a typed identity, FIFO, durable-claim, composed-transition, or journal error before
    /// publishing any in-memory release.
    pub(crate) fn release_pre_kura_autonomous_reservation_batch(
        &self,
        context: PreKuraDirectReleaseContext,
    ) -> Result<usize, LaneQueueReservationError> {
        if self.transaction_selection_durability_faulted() {
            return Err(LaneQueueReservationError::DurabilityFault);
        }
        let validator_count = context.validator_count();
        let producer = context.producer();
        let expected_group = context.expected_group();
        let keys = context.ordered_keys();
        if keys.is_empty() {
            return Err(LaneQueueReservationError::InvalidIdentity(
                "pre-Kura direct release requires at least one reservation".to_owned(),
            ));
        }
        if validator_count == 0 || validator_count > 128 {
            return Err(LaneQueueReservationError::InvalidIdentity(
                "pre-Kura direct release requires a 1..=128 validator committee".to_owned(),
            ));
        }
        let validator_mask = if validator_count == 128 {
            u128::MAX
        } else {
            (1_u128 << validator_count) - 1
        };
        if producer == 0 || producer & !validator_mask != 0 || producer & (producer - 1) != 0 {
            return Err(LaneQueueReservationError::InvalidIdentity(
                "pre-Kura direct release has a noncanonical producer committee index".to_owned(),
            ));
        }
        let mut signed_hashes = BTreeSet::new();
        for key in keys {
            key.validate()
                .map_err(|reason| LaneQueueReservationError::InvalidIdentity(reason.to_owned()))?;
            if !signed_hashes.insert(key.signed_transaction_hash) {
                return Err(LaneQueueReservationError::InvalidIdentity(
                    "pre-Kura direct release contains a duplicate signed transaction".to_owned(),
                ));
            }
        }
        let context_group = lane_queue_reservation_group_binding_from_ordered_keys(keys)
            .map_err(|reason| LaneQueueReservationError::InvalidIdentity(reason.to_owned()))?;
        if context_group != expected_group {
            return Err(LaneQueueReservationError::InvalidIdentity(
                "pre-Kura direct-release context has a mismatched reservation-group binding"
                    .to_owned(),
            ));
        }

        let _reservation_transition_guard = self.lane_reservation_transition_lock.lock();
        let queue_guard = self.push_remove_lock.lock();
        if self.transaction_selection_durability_faulted() {
            return Err(LaneQueueReservationError::DurabilityFault);
        }
        let records = self.revalidate_complete_live_pre_kura_group_locked(expected_group, keys)?;

        let selected_count = u64::try_from(records.len()).map_err(|_| {
            LaneQueueReservationError::InvalidIdentity(
                "pre-Kura direct-release count exceeds u64".to_owned(),
            )
        })?;
        let binding_a = CanonicalIdentityProjection::from_bytes(
            IDENTITY_DOMAIN_PAYLOAD,
            IDENTITY_KIND_CANONICAL_PAYLOAD,
            *expected_group.reservation_group_hash.as_ref(),
        );
        let before = ProductionInFlightFirstReleaseStateProjection {
            validator_count,
            producer,
            producer_selected_owner: producer,
            replicated_carrier_owners: validator_mask & !producer,
            payload_binding_a: producer,
            binding_a,
            queue: ProductionInFlightFirstReleaseQueueProjection {
                plan_state: IN_FLIGHT_FIRST_RELEASE_QUEUE_PLAN_SELECTED,
                selected_count,
                reservation_state: IN_FLIGHT_FIRST_RELEASE_RESERVATION_LIVE,
            },
            carrier: ProductionInFlightFirstReleaseCarrierProjection::default(),
            session: ProductionInFlightFirstReleaseSessionProjection {
                bodies: producer,
                producer_alive: true,
                ..ProductionInFlightFirstReleaseSessionProjection::default()
            },
            history: ProductionInFlightFirstReleaseHistoryProjection {
                ever_queue_plan_v4: true,
                ever_reservation_v5: true,
                ..ProductionInFlightFirstReleaseHistoryProjection::default()
            },
            decision: ProductionInFlightFirstReleaseDecisionProjection::default(),
            release: ProductionInFlightFirstReleaseReleaseProjection::default(),
        };
        let mut after = before;
        after.queue.reservation_state = IN_FLIGHT_FIRST_RELEASE_RESERVATION_DIRECT_RELEASED;
        after.release.fifo_restored = true;
        let projection = ProductionInFlightFirstReleaseTransitionProjection {
            action: IN_FLIGHT_FIRST_RELEASE_ACTION_RELEASE_RESERVATION_DIRECT,
            actor: 0,
            target: 0,
            before,
            after,
        };
        let checked =
            check_production_in_flight_first_release_transition(projection).ok_or_else(|| {
                LaneQueueReservationError::InvalidIdentity(
                    "pre-Kura direct release failed the composed first-release transition gate"
                        .to_owned(),
                )
            })?;
        let terminal =
            production_in_flight_first_release_terminal_owner(after).ok_or_else(|| {
                LaneQueueReservationError::InvalidIdentity(
                    "pre-Kura direct release has no terminal ownership projection".to_owned(),
                )
            })?;
        if !terminal.ordinary_fifo_owner
            || terminal.canonical_wsv_owner
            || terminal.commit_terminal
            || !terminal.release_terminal
        {
            return Err(LaneQueueReservationError::InvalidIdentity(
                "pre-Kura direct release does not end with FIFO-only terminal ownership".to_owned(),
            ));
        }

        let restored_fifo = self.fifo_with_released_reservations_locked(&records)?;
        let transition = self
            .begin_durability_transition_locked(
                records
                    .iter()
                    .map(|record| record.key.signed_transaction_hash),
            )
            .map_err(|hash| LaneQueueReservationError::Conflict { hash })?;
        let release_keys = records.iter().map(|record| record.key).collect();

        // Retain exclusive queue ownership through the checked durability append. No admission,
        // selection, removal, or FIFO rewrite can invalidate the final locked projection before
        // its token is consumed.
        self.apply_lane_reservation_journal(|journal| {
            let authorized_projection = checked.into_projection();
            if authorized_projection != projection {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    "checked pre-Kura direct-release projection changed before append",
                ));
            }
            journal.release_batch(release_keys)
        })?;

        let mut store = self.lane_reservations.lock();
        for record in &records {
            store
                .live_by_hash
                .remove(&record.key.signed_transaction_hash);
        }
        self.replace_fifo_locked(&restored_fifo);
        self.reconcile_missing_reservation_payloads_locked(&mut store);
        drop(store);
        drop(transition);
        drop(queue_guard);
        let publish_fault = self.compact_lane_reservations_off_lock();
        if publish_fault {
            self.publish_latched_lane_reservation_durability_fault(None);
        }
        Ok(records.len())
    }

    /// Durably prepare the queue half of an autonomous-slot release.
    ///
    /// Every reservation remains in `live_by_hash` after this method returns,
    /// so neither ordinary block selection nor a new lane proposal can observe
    /// it as available.  The exact ordered barrier is the durable proof Kura
    /// requires before changing matching entrypoint claims from
    /// `ReleasePending` to `Released`.
    ///
    /// # Errors
    /// Returns an exact binding conflict, a partial/missing live batch, or a
    /// durable journal failure.
    pub(crate) fn prepare_lane_reservation_release_barrier(
        &self,
        barrier: &LaneQueueReservationReleaseBarrierV3,
    ) -> Result<LaneQueueReservationOutcome, LaneQueueReservationError> {
        barrier
            .validate()
            .map_err(|reason| LaneQueueReservationError::InvalidIdentity(reason.to_owned()))?;
        let _reservation_transition_guard = self.lane_reservation_transition_lock.lock();
        let queue_guard = self.push_remove_lock.lock();
        if self.transaction_selection_durability_faulted() {
            return Err(LaneQueueReservationError::DurabilityFault);
        }
        let store = self.lane_reservations.lock();
        store.ensure_release_no_conflict(barrier)?;
        if store
            .completed_releases
            .iter()
            .any(|completion| completion.barrier == *barrier)
        {
            return Ok(LaneQueueReservationOutcome::Retained);
        }
        if store
            .release_barriers
            .iter()
            .any(|prepared| prepared == barrier)
        {
            if barrier.ordered_keys.iter().all(|key| store.exact(key)) {
                return Ok(LaneQueueReservationOutcome::Retained);
            }
            return Err(LaneQueueReservationError::InvalidIdentity(
                "durable lane queue release barrier is missing an exact live reservation"
                    .to_owned(),
            ));
        }

        for key in &barrier.ordered_keys {
            store.ensure_no_conflict(key)?;
        }
        let live = barrier
            .ordered_keys
            .iter()
            .filter(|key| store.exact(key))
            .count();
        if live == 0 {
            return Ok(LaneQueueReservationOutcome::AlreadyFinalized);
        }
        if live != barrier.ordered_keys.len() {
            return Err(LaneQueueReservationError::InvalidIdentity(
                "ordered lane queue release barrier is only partially live".to_owned(),
            ));
        }
        let transition = self
            .begin_durability_transition_locked(
                barrier
                    .ordered_keys
                    .iter()
                    .map(|key| key.signed_transaction_hash),
            )
            .map_err(|hash| LaneQueueReservationError::Conflict { hash })?;
        drop(store);
        drop(queue_guard);

        self.apply_lane_reservation_journal(|journal| journal.prepare_release(barrier.clone()))?;

        let queue_guard = self.push_remove_lock.lock();
        let mut store = self.lane_reservations.lock();
        store.release_barriers.push(barrier.clone());
        self.reconcile_missing_reservation_payloads_locked(&mut store);
        drop(store);
        drop(transition);
        drop(queue_guard);
        let publish_fault = self.compact_lane_reservations_off_lock();
        if publish_fault {
            self.publish_latched_lane_reservation_durability_fault(None);
        }
        Ok(LaneQueueReservationOutcome::Finalized)
    }

    /// Complete one exact prepared release after Kura claims are durably
    /// `Released`.
    ///
    /// The completion frame atomically moves all live records out of lane
    /// ownership and retains their original timestamps. FIFO reinsertion is
    /// performed while queue selection is excluded; the completion is then
    /// forgotten durably. A restart resumes either side of every append.
    ///
    /// # Errors
    /// Returns an exact binding conflict, a missing prepared barrier, or a
    /// durable journal failure.
    pub(crate) fn finalize_lane_reservation_release_barrier(
        &self,
        barrier: &LaneQueueReservationReleaseBarrierV3,
    ) -> Result<usize, LaneQueueReservationError> {
        barrier
            .validate()
            .map_err(|reason| LaneQueueReservationError::InvalidIdentity(reason.to_owned()))?;
        let _reservation_transition_guard = self.lane_reservation_transition_lock.lock();
        let queue_guard = self.push_remove_lock.lock();
        if self.transaction_selection_durability_faulted() {
            return Err(LaneQueueReservationError::DurabilityFault);
        }
        let store = self.lane_reservations.lock();
        store.ensure_release_no_conflict(barrier)?;
        let existing_completion = store
            .completed_releases
            .iter()
            .find(|completion| completion.barrier == *barrier)
            .cloned();
        let (completion, barrier_index, finalized) = if let Some(completion) = existing_completion {
            (completion, None, 0)
        } else {
            let Some(barrier_index) = store
                .release_barriers
                .iter()
                .position(|prepared| prepared == barrier)
            else {
                for key in &barrier.ordered_keys {
                    store.ensure_no_conflict(key)?;
                }
                if barrier.ordered_keys.iter().any(|key| store.exact(key)) {
                    return Err(LaneQueueReservationError::InvalidIdentity(
                        "live lane reservations cannot be released without their durable ordered barrier"
                            .to_owned(),
                    ));
                }
                return Ok(0);
            };
            let mut ordered_records = Vec::with_capacity(barrier.ordered_keys.len());
            for key in &barrier.ordered_keys {
                let Some(record) = store
                    .live_by_hash
                    .get(&key.signed_transaction_hash)
                    .filter(|record| record.key == *key)
                    .cloned()
                else {
                    return Err(LaneQueueReservationError::InvalidIdentity(
                        "prepared lane queue release lost an exact live reservation".to_owned(),
                    ));
                };
                self.validate_live_reservation_against_queue(&record)?;
                ordered_records.push(record);
            }
            let completion = LaneQueueReservationReleaseCompletionV5 {
                version: LANE_QUEUE_RESERVATION_JOURNAL_VERSION,
                barrier: barrier.clone(),
                ordered_records,
            };
            completion
                .validate()
                .map_err(|reason| LaneQueueReservationError::InvalidIdentity(reason.to_owned()))?;
            let finalized = completion.ordered_records.len();
            (completion, Some(barrier_index), finalized)
        };
        let transition = self
            .begin_durability_transition_locked(
                completion
                    .ordered_records
                    .iter()
                    .map(|record| record.key.signed_transaction_hash),
            )
            .map_err(|hash| LaneQueueReservationError::Conflict { hash })?;
        drop(store);
        drop(queue_guard);

        if barrier_index.is_some() {
            self.apply_lane_reservation_journal(|journal| {
                journal.complete_release(completion.clone())
            })?;
            let queue_guard = self.push_remove_lock.lock();
            let mut store = self.lane_reservations.lock();
            for key in &barrier.ordered_keys {
                store.live_by_hash.remove(&key.signed_transaction_hash);
            }
            let barrier_index =
                barrier_index.expect("new completion retains its prepared barrier index");
            debug_assert_eq!(store.release_barriers[barrier_index], *barrier);
            store.release_barriers.remove(barrier_index);
            store.completed_releases.push(completion.clone());
            self.reconcile_missing_reservation_payloads_locked(&mut store);
            drop(store);
            drop(queue_guard);
        }

        let queue_guard = self.push_remove_lock.lock();
        let mut store = self.lane_reservations.lock();
        // Restore the group only when every payload is present. This avoids a crash-replay prefix
        // overtaking a missing earlier reservation.
        for record in &completion.ordered_records {
            if !self.txs.contains_key(&record.key.signed_transaction_hash) {
                self.reconcile_missing_reservation_payloads_locked(&mut store);
                drop(store);
                drop(transition);
                drop(queue_guard);
                let publish_fault = self.compact_lane_reservations_off_lock();
                if publish_fault {
                    self.publish_latched_lane_reservation_durability_fault(None);
                }
                return Ok(finalized);
            }
            self.validate_live_reservation_against_queue(record)?;
        }
        let restored_fifo =
            self.fifo_with_released_reservations_locked(&completion.ordered_records)?;
        // Keep the durable completion owner live while its hashes are put back into FIFO. If the
        // following ForgetRelease append fails or the process crashes, recovery replays this
        // exact ordered completion and selectors continue to exclude the restored hashes.
        self.replace_fifo_locked(&restored_fifo);
        drop(store);
        drop(queue_guard);

        self.apply_lane_reservation_journal(|journal| {
            journal.forget_release(completion.barrier.clone())
        })?;

        let queue_guard = self.push_remove_lock.lock();
        let mut store = self.lane_reservations.lock();
        let completion_index = store
            .completed_releases
            .iter()
            .position(|candidate| *candidate == completion)
            .expect("transition lock retains the durably forgotten completion owner");
        store.completed_releases.remove(completion_index);
        self.reconcile_missing_reservation_payloads_locked(&mut store);
        drop(store);
        drop(transition);
        drop(queue_guard);
        let publish_fault = self.compact_lane_reservations_off_lock();
        if publish_fault {
            self.publish_latched_lane_reservation_durability_fault(None);
        }
        self.publish_backpressure_state(self.active_len(), None);
        Ok(finalized)
    }

    /// Return every exact release which may need startup reconciliation.
    ///
    /// Prepared barriers and post-completion FIFO repair records are unified
    /// and deterministically ordered; exact duplicates are removed.
    #[must_use]
    pub(crate) fn lane_reservation_release_barriers(
        &self,
    ) -> Vec<LaneQueueReservationReleaseBarrierV3> {
        let store = self.lane_reservations.lock();
        let mut barriers = store.release_barriers.clone();
        for completion in &store.completed_releases {
            if !barriers.contains(&completion.barrier) {
                barriers.push(completion.barrier.clone());
            }
        }
        barriers.sort_by_key(LaneQueueReservationReleaseBarrierV3::digest);
        barriers
    }

    /// Durably commit one complete FIFO-ordered autonomous reservation group.
    ///
    /// Every key and every live Queue owner is preflighted before the first
    /// mutation. The transition lock and per-hash durability ownership are
    /// then retained across the complete bounded group, so a semantic conflict
    /// in a later member can never partially consume an earlier member. I/O
    /// failure may leave a durable prefix, which an exact retry resumes using
    /// the same full-group identity.
    ///
    /// # Errors
    /// Returns an exact-identity conflict or durable journal failure.
    pub fn commit_lane_reservation_group(
        &self,
        ordered_keys: &[LaneQueueReservationKeyV2],
    ) -> Result<usize, LaneQueueReservationError> {
        self.commit_lane_reservation_group_prefix(ordered_keys, ordered_keys.len())
    }

    #[cfg(test)]
    /// Persist only the leading reservation-Commit prefix of one complete
    /// group, leaving its QueuePlan and Commit barriers for crash recovery.
    pub(crate) fn commit_lane_reservation_group_prefix_for_test(
        &self,
        ordered_keys: &[LaneQueueReservationKeyV2],
        prefix_len: usize,
    ) -> Result<usize, LaneQueueReservationError> {
        self.commit_lane_reservation_group_prefix(ordered_keys, prefix_len)
    }

    #[cfg(test)]
    pub(crate) fn commit_lane_reservation_for_test(
        &self,
        key: &LaneQueueReservationKeyV2,
    ) -> Result<LaneQueueReservationOutcome, LaneQueueReservationError> {
        Ok(
            if self.commit_lane_reservation_group(core::slice::from_ref(key))? == 1 {
                LaneQueueReservationOutcome::Finalized
            } else {
                LaneQueueReservationOutcome::AlreadyFinalized
            },
        )
    }

    fn commit_lane_reservation_group_prefix(
        &self,
        ordered_keys: &[LaneQueueReservationKeyV2],
        prefix_len: usize,
    ) -> Result<usize, LaneQueueReservationError> {
        if self.transaction_selection_durability_faulted() {
            return Err(LaneQueueReservationError::DurabilityFault);
        }
        let group_binding =
            lane_queue_reservation_group_binding_from_ordered_keys(ordered_keys.iter())
                .map_err(|reason| LaneQueueReservationError::InvalidIdentity(reason.to_owned()))?;
        if prefix_len == 0 || prefix_len > ordered_keys.len() {
            return Err(LaneQueueReservationError::InvalidIdentity(
                "lane reservation commit prefix is outside its exact non-empty group".to_owned(),
            ));
        }

        let _reservation_transition_guard = self.lane_reservation_transition_lock.lock();
        let queue_guard = self.push_remove_lock.lock();
        if self.transaction_selection_durability_faulted() {
            return Err(LaneQueueReservationError::DurabilityFault);
        }
        let store = self.lane_reservations.lock();
        let mut seen_live = false;
        let mut seen_commit_barrier = false;
        let mut seen_finalized = false;
        for key in ordered_keys {
            store.ensure_no_conflict(key)?;
            store.ensure_not_release_prepared(key)?;
            let live_record = store
                .live_by_hash
                .get(&key.signed_transaction_hash)
                .cloned();
            let retrying_commit_barrier = store.commit_barriers.contains(key);
            if live_record.is_none() && !retrying_commit_barrier {
                if seen_live || seen_commit_barrier {
                    return Err(LaneQueueReservationError::InvalidIdentity(
                        "lane reservation group has a finalized member after a live or Commit-barrier prefix"
                            .to_owned(),
                    ));
                }
                seen_finalized = true;
                let hash = key.signed_transaction_hash;
                if self.txs.contains_key(&hash)
                    || self.routing_plans.contains_key(&hash)
                    || self.durable_plan_claims.contains_key(&hash)
                    || self.fifo_order_by_hash.contains_key(&hash)
                {
                    return Err(LaneQueueReservationError::Conflict { hash });
                }
                continue;
            }
            if let Some(record) = live_record.as_ref() {
                if seen_finalized {
                    return Err(LaneQueueReservationError::InvalidIdentity(
                        "lane reservation group has a live member after a finalized prefix"
                            .to_owned(),
                    ));
                }
                seen_live = true;
                self.validate_live_reservation_against_queue(record)?;
            } else {
                if seen_live {
                    return Err(LaneQueueReservationError::InvalidIdentity(
                        "lane reservation group has a Commit barrier after a live suffix"
                            .to_owned(),
                    ));
                }
                seen_commit_barrier = true;
            }
            let hash = key.signed_transaction_hash;
            if let Some(tx) = self.txs.get(&hash).map(|entry| Arc::clone(entry.value())) {
                let plan = self
                    .routing_plans
                    .get(&hash)
                    .map(|entry| entry.clone())
                    .ok_or(LaneQueueReservationError::Conflict { hash })?;
                if tx.as_accepted().hash_as_entrypoint() != key.entrypoint_hash
                    || plan.digest() != key.routing_plan_digest
                    || plan.coordinator_leg() != key.coordinator_leg
                {
                    return Err(LaneQueueReservationError::Conflict { hash });
                }
            } else if self.routing_plans.contains_key(&hash)
                || self.routing_decisions.contains_key(&hash)
            {
                return Err(LaneQueueReservationError::Conflict { hash });
            }
        }
        let durability_transition = self
            .begin_durability_transition_locked(
                ordered_keys.iter().map(|key| key.signed_transaction_hash),
            )
            .map_err(|hash| LaneQueueReservationError::Conflict { hash })?;
        drop(store);
        drop(queue_guard);
        let stop_after_commit_prefix = (prefix_len < ordered_keys.len()).then_some(prefix_len);
        let finalized =
            self.commit_lane_reservation(ordered_keys, group_binding, stop_after_commit_prefix)?;
        drop(durability_transition);
        Ok(finalized)
    }

    /// Commit one complete group while its transition and per-hash
    /// durability authority are held by [`Self::commit_lane_reservation_group`].
    fn commit_lane_reservation(
        &self,
        ordered_keys: &[LaneQueueReservationKeyV2],
        group_binding: LaneQueueReservationGroupBindingV1,
        stop_after_commit_prefix: Option<usize>,
    ) -> Result<usize, LaneQueueReservationError> {
        if self.transaction_selection_durability_faulted() {
            return Err(LaneQueueReservationError::DurabilityFault);
        }
        if ordered_keys.is_empty()
            || usize::try_from(group_binding.reservation_count).ok() != Some(ordered_keys.len())
            || ordered_keys.iter().any(|key| {
                LaneQueueReservationGroupIdentityV1::from_key(key) != group_binding.identity
            })
        {
            return Err(LaneQueueReservationError::InvalidIdentity(
                "lane reservation commit input differs from its exact ordered group".to_owned(),
            ));
        }
        // Every cleanup frame is one ordered key in the composed model. Bind
        // the complete three-phase prefix trace to the same exact FIFO-ordered
        // QueuePlan conjunction used by READY, lane certification, and
        // canonical WSV application. Retain the already-established canonical
        // WSV owner throughout Commit -> plan tombstone -> ForgetCommit.
        let binding_a = canonical_lane_queue_reservation_group_identity_projection(group_binding);
        let cleanup_state = |plan_state, reservation_state, committed, tombstoned, forgotten| {
            ProductionInFlightFirstReleaseStateProjection {
                validator_count: 1,
                producer: 1,
                producer_selected_owner: 1,
                replicated_carrier_owners: 0,
                payload_binding_a: 1,
                binding_a,
                queue: ProductionInFlightFirstReleaseQueueProjection {
                    plan_state,
                    selected_count: group_binding.reservation_count,
                    reservation_state,
                },
                carrier: ProductionInFlightFirstReleaseCarrierProjection {
                    kura_active: 1,
                    execution_input_durable: 1,
                    ready_qc_durable: true,
                },
                session: ProductionInFlightFirstReleaseSessionProjection {
                    bodies: 1,
                    ready_authorized: 1,
                    crashed: 0,
                    producer_alive: true,
                },
                history: ProductionInFlightFirstReleaseHistoryProjection {
                    ever_queue_plan_v4: true,
                    ever_reservation_v5: true,
                    ever_execution_input_durable: 1,
                    ever_ready_authorized: 1,
                    ready_signed: 1,
                    ever_ready_qc_durable: true,
                    reservation_committed_prefix: committed,
                    queue_plan_tombstoned_prefix: tombstoned,
                    reservation_commit_forgotten_prefix: forgotten,
                    pending_high_water: 0,
                    released_high_water: 0,
                },
                decision: ProductionInFlightFirstReleaseDecisionProjection {
                    lane_commit_scope: binding_a,
                    release_scope: CanonicalIdentityProjection::zero(),
                    lane_commit_owner: 1,
                    release_owner: 0,
                    wsv_committed: true,
                    application_count: 1,
                    applied_by: 1,
                },
                release: ProductionInFlightFirstReleaseReleaseProjection::default(),
            }
        };
        let commit_limit = stop_after_commit_prefix.unwrap_or(ordered_keys.len());
        let mut newly_committed = 0usize;
        for (index, key) in ordered_keys.iter().take(commit_limit).enumerate() {
            let queue_guard = self.push_remove_lock.lock();
            if self.transaction_selection_durability_faulted() {
                return Err(LaneQueueReservationError::DurabilityFault);
            }
            let store = self.lane_reservations.lock();
            store.ensure_no_conflict(key)?;
            store.ensure_not_release_prepared(key)?;
            let live_record = store
                .live_by_hash
                .get(&key.signed_transaction_hash)
                .cloned();
            let retrying_commit_barrier = store.commit_barriers.contains(key);
            if live_record.is_none() {
                drop(store);
                drop(queue_guard);
                if retrying_commit_barrier {
                    continue;
                }
                continue;
            }
            self.validate_live_reservation_against_queue(
                live_record
                    .as_ref()
                    .expect("live reservation was just classified"),
            )?;
            drop(store);
            drop(queue_guard);

            let committed_before = u64::try_from(index).map_err(|_| {
                LaneQueueReservationError::InvalidIdentity(
                    "lane reservation Commit prefix does not fit u64".to_owned(),
                )
            })?;
            let committed_after = committed_before.saturating_add(1);
            let before = cleanup_state(
                IN_FLIGHT_FIRST_RELEASE_QUEUE_PLAN_SELECTED,
                IN_FLIGHT_FIRST_RELEASE_RESERVATION_LIVE,
                committed_before,
                0,
                0,
            );
            let after = cleanup_state(
                IN_FLIGHT_FIRST_RELEASE_QUEUE_PLAN_SELECTED,
                if committed_after == group_binding.reservation_count {
                    IN_FLIGHT_FIRST_RELEASE_RESERVATION_COMMITTED
                } else {
                    IN_FLIGHT_FIRST_RELEASE_RESERVATION_LIVE
                },
                committed_after,
                0,
                0,
            );
            let projection = ProductionInFlightFirstReleaseTransitionProjection {
                action: IN_FLIGHT_FIRST_RELEASE_ACTION_PERSIST_RESERVATION_COMMITTED,
                actor: 0,
                target: u128::from(committed_after),
                before,
                after,
            };
            let checked = check_production_in_flight_first_release_transition(projection)
                .ok_or_else(|| {
                    LaneQueueReservationError::InvalidIdentity(
                        "reservation Commit failed the composed first-release transition gate"
                            .to_owned(),
                    )
                })?;
            self.apply_lane_reservation_journal(|journal| {
                if checked.into_projection() != projection {
                    return Err(std::io::Error::new(
                        std::io::ErrorKind::InvalidData,
                        "checked reservation Commit projection changed before append",
                    ));
                }
                journal.commit(*key)
            })?;
            let queue_guard = self.push_remove_lock.lock();
            let mut store = self.lane_reservations.lock();
            store.live_by_hash.remove(&key.signed_transaction_hash);
            if !store.commit_barriers.contains(key) {
                store.commit_barriers.push(*key);
            }
            self.reconcile_missing_reservation_payloads_locked(&mut store);
            drop(store);
            drop(queue_guard);
            newly_committed = newly_committed.saturating_add(1);
        }

        let publish_fault = self.compact_lane_reservations_off_lock();
        if publish_fault {
            self.publish_latched_lane_reservation_durability_fault(None);
            return Err(LaneQueueReservationError::DurabilityFault);
        }
        if stop_after_commit_prefix.is_some() {
            self.publish_backpressure_state(self.active_len(), None);
            return Ok(newly_committed);
        }

        let forgotten_prefix = {
            let store = self.lane_reservations.lock();
            let prefix = ordered_keys
                .iter()
                .take_while(|key| {
                    !store
                        .live_by_hash
                        .contains_key(&key.signed_transaction_hash)
                        && !store.commit_barriers.contains(key)
                })
                .count();
            if ordered_keys.iter().any(|key| {
                store
                    .live_by_hash
                    .contains_key(&key.signed_transaction_hash)
            }) {
                return Err(LaneQueueReservationError::InvalidIdentity(
                    "lane reservation Commit phase ended with a live member".to_owned(),
                ));
            }
            u64::try_from(prefix).map_err(|_| {
                LaneQueueReservationError::InvalidIdentity(
                    "lane reservation forgotten prefix does not fit u64".to_owned(),
                )
            })?
        };

        // Phase two durably tombstones every exact QueuePlan only after every
        // reservation Commit is durable. A crash leaves a bounded tombstone
        // prefix behind the complete Commit-barrier group.
        for (index, key) in ordered_keys.iter().enumerate() {
            let queue_guard = self.push_remove_lock.lock();
            if self.transaction_selection_durability_faulted() {
                return Err(LaneQueueReservationError::DurabilityFault);
            }
            let store = self.lane_reservations.lock();
            store.ensure_no_conflict(key)?;
            store.ensure_not_release_prepared(key)?;
            if store
                .live_by_hash
                .contains_key(&key.signed_transaction_hash)
            {
                return Err(LaneQueueReservationError::InvalidIdentity(
                    "QueuePlan tombstone phase observed a live reservation".to_owned(),
                ));
            }
            if !store.commit_barriers.contains(key) {
                drop(store);
                drop(queue_guard);
                continue;
            }
            let hash = key.signed_transaction_hash;
            let queued_owner =
                if let Some(tx) = self.txs.get(&hash).map(|entry| Arc::clone(entry.value())) {
                    let plan = self
                        .routing_plans
                        .get(&hash)
                        .map(|entry| entry.clone())
                        .ok_or(LaneQueueReservationError::Conflict { hash })?;
                    if tx.as_accepted().hash_as_entrypoint() != key.entrypoint_hash
                        || plan.digest() != key.routing_plan_digest
                        || plan.coordinator_leg() != key.coordinator_leg
                    {
                        return Err(LaneQueueReservationError::Conflict { hash });
                    }
                    Some((tx, plan))
                } else {
                    None
                };
            drop(store);
            drop(queue_guard);

            let tombstoned_before = u64::try_from(index).map_err(|_| {
                LaneQueueReservationError::InvalidIdentity(
                    "QueuePlan tombstone prefix does not fit u64".to_owned(),
                )
            })?;
            let tombstoned_after = tombstoned_before.saturating_add(1);
            let before = cleanup_state(
                IN_FLIGHT_FIRST_RELEASE_QUEUE_PLAN_SELECTED,
                IN_FLIGHT_FIRST_RELEASE_RESERVATION_COMMITTED,
                group_binding.reservation_count,
                tombstoned_before,
                forgotten_prefix,
            );
            let after = cleanup_state(
                if tombstoned_after == group_binding.reservation_count {
                    IN_FLIGHT_FIRST_RELEASE_QUEUE_PLAN_TOMBSTONED
                } else {
                    IN_FLIGHT_FIRST_RELEASE_QUEUE_PLAN_SELECTED
                },
                IN_FLIGHT_FIRST_RELEASE_RESERVATION_COMMITTED,
                group_binding.reservation_count,
                tombstoned_after,
                forgotten_prefix,
            );
            let plan_tombstone_projection = ProductionInFlightFirstReleaseTransitionProjection {
                action: IN_FLIGHT_FIRST_RELEASE_ACTION_PERSIST_PLAN_TOMBSTONE,
                actor: 0,
                target: u128::from(tombstoned_after),
                before,
                after,
            };
            let checked_plan_tombstone =
                check_production_in_flight_first_release_transition(plan_tombstone_projection)
                    .ok_or_else(|| {
                        LaneQueueReservationError::InvalidIdentity(
                            "QueuePlan tombstone failed the composed first-release transition gate"
                                .to_owned(),
                        )
                    })?;
            let journal_durability = match self.remove_plan_journal_for_reservation_commit(key) {
                Ok(PlanJournalDurability::SyncedNew) => {
                    if checked_plan_tombstone.into_projection() != plan_tombstone_projection {
                        let error = std::io::Error::new(
                            std::io::ErrorKind::InvalidData,
                            "checked QueuePlan tombstone projection changed during append",
                        );
                        let publish_fault =
                            self.latch_lane_reservation_post_plan_fault_locked(&error);
                        if publish_fault {
                            self.publish_latched_lane_reservation_durability_fault(None);
                        }
                        self.publish_backpressure_state(self.active_len(), None);
                        return Err(LaneQueueReservationError::Journal(error));
                    }
                    PlanJournalDurability::SyncedNew
                }
                Ok(PlanJournalDurability::SyncedExisting) => {
                    // Restart found the exact tombstone already durable. No
                    // second abstract action occurred, so the capability is
                    // not consumed.
                    drop(checked_plan_tombstone);
                    PlanJournalDurability::SyncedExisting
                }
                Ok(PlanJournalDurability::StartupPending) => {
                    // Keep the complete Commit-barrier group indefinitely when
                    // no pending-plan journal is installed.
                    drop(checked_plan_tombstone);
                    PlanJournalDurability::StartupPending
                }
                Err(error) => {
                    let publish_fault = self.compact_lane_reservations_off_lock();
                    if publish_fault {
                        self.publish_latched_lane_reservation_durability_fault(None);
                    }
                    self.publish_backpressure_state(self.active_len(), None);
                    return Err(LaneQueueReservationError::Journal(error));
                }
            };
            let queue_guard = self.push_remove_lock.lock();
            let mut store = self.lane_reservations.lock();
            self.remove_hashes_from_fifo_locked(&HashSet::from([hash]));
            if let Some((tx, plan)) = queued_owner {
                self.remove_transaction_locked(&tx, &plan, None);
            }
            // Payload-less startup owners still carry the FIFO identity
            // reconstructed from their reservation journal. The canonical
            // carrier consumes that identity even when no transaction body
            // needed materializing in this process.
            self.fifo_order_by_hash.remove(&hash);
            self.remove_queued_age(&hash);
            self.removed_hashes.remove(&hash);
            self.reconcile_missing_reservation_payloads_locked(&mut store);
            drop(store);
            drop(queue_guard);
            if journal_durability == PlanJournalDurability::StartupPending {
                let publish_fault = self.compact_lane_reservations_off_lock();
                if publish_fault {
                    self.publish_latched_lane_reservation_durability_fault(None);
                }
                self.publish_backpressure_state(self.active_len(), None);
                return Ok(newly_committed);
            }
            #[cfg(test)]
            if self
                .hold_next_lane_reservation_commit_after_barrier
                .swap(false, Ordering::AcqRel)
            {
                let publish_fault = self.compact_lane_reservations_off_lock();
                if publish_fault {
                    self.publish_latched_lane_reservation_durability_fault(None);
                }
                self.publish_backpressure_state(self.active_len(), None);
                return Ok(newly_committed);
            }
        }

        // Phase three forgets the Commit barriers in the same exact order only
        // after the complete QueuePlan tombstone prefix is durable.
        for (index, key) in ordered_keys.iter().enumerate() {
            let queue_guard = self.push_remove_lock.lock();
            let store = self.lane_reservations.lock();
            store.ensure_no_conflict(key)?;
            if store
                .live_by_hash
                .contains_key(&key.signed_transaction_hash)
            {
                return Err(LaneQueueReservationError::InvalidIdentity(
                    "reservation ForgetCommit phase observed a live reservation".to_owned(),
                ));
            }
            if !store.commit_barriers.contains(key) {
                drop(store);
                drop(queue_guard);
                continue;
            }
            drop(store);
            drop(queue_guard);

            let forgotten_before = u64::try_from(index).map_err(|_| {
                LaneQueueReservationError::InvalidIdentity(
                    "reservation ForgetCommit prefix does not fit u64".to_owned(),
                )
            })?;
            let forgotten_after = forgotten_before.saturating_add(1);
            let before = cleanup_state(
                IN_FLIGHT_FIRST_RELEASE_QUEUE_PLAN_TOMBSTONED,
                IN_FLIGHT_FIRST_RELEASE_RESERVATION_COMMITTED,
                group_binding.reservation_count,
                group_binding.reservation_count,
                forgotten_before,
            );
            let after = cleanup_state(
                IN_FLIGHT_FIRST_RELEASE_QUEUE_PLAN_TOMBSTONED,
                if forgotten_after == group_binding.reservation_count {
                    IN_FLIGHT_FIRST_RELEASE_RESERVATION_COMMIT_FORGOTTEN
                } else {
                    IN_FLIGHT_FIRST_RELEASE_RESERVATION_COMMITTED
                },
                group_binding.reservation_count,
                group_binding.reservation_count,
                forgotten_after,
            );
            let projection = ProductionInFlightFirstReleaseTransitionProjection {
                action: IN_FLIGHT_FIRST_RELEASE_ACTION_FORGET_RESERVATION_COMMIT,
                actor: 0,
                target: u128::from(forgotten_after),
                before,
                after,
            };
            let checked = check_production_in_flight_first_release_transition(projection)
                .ok_or_else(|| {
                    LaneQueueReservationError::InvalidIdentity(
                        "reservation ForgetCommit failed the composed first-release transition gate"
                            .to_owned(),
                    )
                })?;
            if let Err(error) = self.apply_lane_reservation_journal(|journal| {
                if checked.into_projection() != projection {
                    return Err(std::io::Error::new(
                        std::io::ErrorKind::InvalidData,
                        "checked reservation ForgetCommit projection changed before append",
                    ));
                }
                journal.forget_commit(*key)
            }) {
                let fault = std::io::Error::other(error.to_string());
                let publish_fault = self.latch_lane_reservation_post_plan_fault_locked(&fault);
                if publish_fault {
                    self.publish_latched_lane_reservation_durability_fault(None);
                }
                self.publish_backpressure_state(self.active_len(), None);
                return Err(error);
            }
            let queue_guard = self.push_remove_lock.lock();
            let mut store = self.lane_reservations.lock();
            store
                .commit_barriers
                .retain(|committed_key| committed_key != key);
            self.reconcile_missing_reservation_payloads_locked(&mut store);
            drop(store);
            drop(queue_guard);
        }

        let publish_fault = self.compact_lane_reservations_off_lock();
        if publish_fault {
            self.publish_latched_lane_reservation_durability_fault(None);
        }
        self.publish_backpressure_state(self.active_len(), None);
        Ok(newly_committed)
    }

    /// Return exact live reservation identities for restart reconciliation and diagnostics.
    #[must_use]
    pub fn live_lane_reservations(&self) -> Vec<LaneQueueReservationKeyV2> {
        let mut keys: Vec<_> = self
            .lane_reservations
            .lock()
            .live_by_hash
            .values()
            .map(|record| record.key.clone())
            .collect();
        keys.sort_by_key(LaneQueueReservationKeyV2::digest);
        keys
    }

    fn reconciliation_record_from_durable_claim(
        record: &LaneQueueReservationRecordV5,
        claim: &QueuePlanDurableClaimIndexEntry,
    ) -> Result<LaneQueueReservationReconciliationRecordV1, LaneQueueReservationError> {
        let key = record.key;
        let mismatch =
            |reason: String| LaneQueueReservationError::ReconciliationDurableClaimMismatch {
                hash: key.signed_transaction_hash,
                reason,
            };
        let durable_admission = claim.durable_admission();
        let binding = claim
            .global_admission_binding()
            .map_err(|reason| mismatch(reason))?;
        if durable_admission.entrypoint_hash != key.entrypoint_hash {
            return Err(mismatch(
                "entrypoint identity differs from the reservation key".to_owned(),
            ));
        }
        if durable_admission.routing_plan.digest() != key.routing_plan_digest {
            return Err(mismatch(
                "routing-plan digest differs from the reservation key".to_owned(),
            ));
        }
        if durable_admission.routing_plan.coordinator_leg() != key.coordinator_leg {
            return Err(mismatch(
                "coordinator leg differs from the reservation key".to_owned(),
            ));
        }
        if durable_admission.enqueue_timestamp_ms != record.enqueue_timestamp_ms {
            return Err(mismatch(
                "enqueue timestamp differs from the durable reservation record".to_owned(),
            ));
        }
        let Some(coordinator_context) = durable_admission.context.route_incarnations.first() else {
            return Err(mismatch(
                "admission context omits the coordinator route".to_owned(),
            ));
        };
        if coordinator_context.leg != key.coordinator_leg
            || coordinator_context.lane_incarnation != key.lane_incarnation
        {
            return Err(mismatch(
                "coordinator route/incarnation differs from the reservation key".to_owned(),
            ));
        }
        if durable_admission.context.proposal_height > key.proposal_height {
            return Err(mismatch(
                "admission proposal height is newer than the reservation proposal height"
                    .to_owned(),
            ));
        }
        if binding.canonical_hash() != key.queue_plan_admission_binding_hash {
            return Err(mismatch(
                "global admission binding differs from the reservation key".to_owned(),
            ));
        }
        Ok(LaneQueueReservationReconciliationRecordV1 {
            key,
            group: LaneQueueReservationGroupIdentityV1::from_key(&key),
            enqueue_timestamp_ms: record.enqueue_timestamp_ms,
            fifo_ordinal: record.fifo_order.ordinal,
            durable_admission,
        })
    }

    /// Bind one replayed QueuePlan record to its exact reservation-side owner.
    ///
    /// A Commit barrier deliberately has no FIFO anchor: it quarantines the
    /// transaction until State/Kura-aware startup reconciliation proves the
    /// canonical carrier and consumes the barrier. Live and completed-release
    /// owners retain their journaled FIFO identity. Every variant authenticates
    /// the complete global-admission binding before QueuePlan replay may
    /// materialize transaction bytes.
    fn queue_plan_replay_reservation_owner(
        &self,
        hash: SignedTxHash,
        claim: &QueuePlanDurableClaimIndexEntry,
    ) -> Result<QueuePlanReplayReservationOwner, LaneQueueReservationError> {
        let store = self.lane_reservations.lock();
        let commit = store
            .commit_barriers
            .iter()
            .find(|key| key.signed_transaction_hash == hash);
        let mut records = store.live_by_hash.get(&hash).into_iter().chain(
            store
                .completed_releases
                .iter()
                .flat_map(|completion| completion.ordered_records.iter())
                .filter(|record| record.key.signed_transaction_hash == hash),
        );
        let record = records.next();
        if records.next().is_some() || (commit.is_some() && record.is_some()) {
            return Err(
                LaneQueueReservationError::ReconciliationDurableClaimMismatch {
                    hash,
                    reason: "multiple durable reservation owner states name one queue identity"
                        .to_owned(),
                },
            );
        }

        if let Some(key) = commit {
            claim
                .global_admission_binding()
                .and_then(|binding| binding.validate_for_lane_reservation_commit(key))
                .map_err(|reason| {
                    LaneQueueReservationError::ReconciliationDurableClaimMismatch { hash, reason }
                })?;
            return Ok(QueuePlanReplayReservationOwner::CommitBarrier);
        }

        if let Some(record) = record {
            let key = &record.key;
            claim
                .global_admission_binding()
                .and_then(|binding| binding.validate_for_lane_reservation_commit(key))
                .map_err(|reason| {
                    LaneQueueReservationError::ReconciliationDurableClaimMismatch { hash, reason }
                })?;
            let authenticated = Self::reconciliation_record_from_durable_claim(record, claim)?;
            return Ok(QueuePlanReplayReservationOwner::FifoAnchored(
                LaneQueueFifoOrderV5::new(authenticated.fifo_ordinal).map_err(|reason| {
                    LaneQueueReservationError::ReconciliationDurableClaimMismatch {
                        hash,
                        reason: reason.to_string(),
                    }
                })?,
            ));
        }

        if store.release_barriers.iter().any(|barrier| {
            barrier
                .ordered_keys
                .iter()
                .any(|key| key.signed_transaction_hash == hash)
        }) {
            return Err(
                LaneQueueReservationError::ReconciliationDurableClaimMismatch {
                    hash,
                    reason: "prepared release barrier lost its exact live reservation".to_owned(),
                },
            );
        }
        Ok(QueuePlanReplayReservationOwner::Absent)
    }

    /// Capture every live reservation and its exact durable QueuePlan claim for restart
    /// classification.
    ///
    /// Records are returned in original durable global FIFO order, independent of reservation
    /// digest order. Proposal groups contain the complete matching key set in that same order and
    /// are themselves ordered by their first FIFO member. The transition and queue locks make the
    /// clone atomic with respect to every ownership, FIFO, and claim mutation; no queue or journal
    /// state is changed by this observer.
    ///
    /// # Errors
    /// Returns a typed durability, journal-installation, record, claim, FIFO, or group-consistency
    /// error instead of exposing a partial snapshot.
    pub(crate) fn lane_reservation_reconciliation_snapshot(
        &self,
    ) -> Result<LaneQueueReservationReconciliationSnapshotV1, LaneQueueReservationError> {
        if self.transaction_selection_durability_faulted() {
            return Err(LaneQueueReservationError::DurabilityFault);
        }
        let _reservation_transition_guard = self.lane_reservation_transition_lock.lock();
        let _queue_guard = self.push_remove_lock.lock();
        if self.transaction_selection_durability_faulted() {
            return Err(LaneQueueReservationError::DurabilityFault);
        }
        if self.lane_reservation_journal.lock().is_none() {
            return Err(LaneQueueReservationError::JournalNotInstalled);
        }

        let store = self.lane_reservations.lock();
        let mut ordered_records = Vec::with_capacity(store.live_by_hash.len());
        for record in store.live_by_hash.values() {
            record
                .validate()
                .map_err(|reason| LaneQueueReservationError::InvalidIdentity(reason.to_owned()))?;
            self.validate_live_reservation_against_queue(record)?;
            let hash = record.key.signed_transaction_hash;
            if self
                .fifo_order_by_hash
                .get(&hash)
                .is_none_or(|fifo_order| *fifo_order.value() != record.fifo_order)
            {
                return Err(LaneQueueReservationError::ReconciliationFifoOrderMismatch { hash });
            }
            let claim = self
                .durable_plan_claims
                .get(&hash)
                .ok_or(LaneQueueReservationError::ReconciliationMissingDurableClaim { hash })?;
            ordered_records.push(Self::reconciliation_record_from_durable_claim(
                record,
                claim.value(),
            )?);
        }
        drop(store);

        ordered_records
            .sort_by_key(|record| (record.fifo_ordinal, record.key.signed_transaction_hash));
        for records in ordered_records.windows(2) {
            if records[0].fifo_ordinal == records[1].fifo_ordinal {
                return Err(
                    LaneQueueReservationError::ReconciliationDuplicateFifoOrdinal {
                        ordinal: records[0].fifo_ordinal,
                        first_hash: records[0].key.signed_transaction_hash,
                        second_hash: records[1].key.signed_transaction_hash,
                    },
                );
            }
        }

        let mut group_indexes = BTreeMap::new();
        let mut ordered_groups = Vec::<LaneQueueReservationReconciliationGroupV1>::new();
        for record in &ordered_records {
            let group_index = match group_indexes.get(&record.group).copied() {
                Some(index) => index,
                None => {
                    let index = ordered_groups.len();
                    group_indexes.insert(record.group, index);
                    ordered_groups.push(LaneQueueReservationReconciliationGroupV1 {
                        identity: record.group,
                        ordered_keys: Vec::new(),
                    });
                    index
                }
            };
            let group = &mut ordered_groups[group_index];
            group.ordered_keys.push(record.key);
            if group.ordered_keys.len() > crate::lane_consensus::MAX_LANE_EXECUTABLE_ENTRYPOINTS {
                return Err(LaneQueueReservationError::InvalidIdentity(format!(
                    "lane queue reconciliation group {:?} exceeds the maximum {} reservations",
                    group.identity,
                    crate::lane_consensus::MAX_LANE_EXECUTABLE_ENTRYPOINTS
                )));
            }
        }

        Ok(LaneQueueReservationReconciliationSnapshotV1 {
            ordered_records,
            ordered_groups,
        })
    }

    /// Derive a bounded, deterministic, payload-free snapshot of durable reservation groups.
    ///
    /// Route quotas divide the global row limit deterministically, so a busy route cannot hide
    /// every other active route. Each quota retains its newest groups plus one overflow sentinel
    /// while selecting; the sentinel is discarded before any key references are collected. The
    /// returned summaries contain only exact group identities, counts, and hashes. Transaction
    /// bodies and reservation-key vectors never leave the transition-fenced Queue snapshot.
    ///
    /// # Errors
    ///
    /// Returns a typed durability, installation, FIFO, identity, or bound error instead of
    /// exposing a partial or proposer-cache-derived view.
    pub(crate) fn lane_reservation_diagnostic_groups_bounded(
        &self,
        active_routes: &[(LaneId, DataSpaceId, Hash)],
        limit: NonZeroUsize,
    ) -> Result<Vec<LaneQueueReservationDiagnosticGroupV1>, LaneQueueReservationError> {
        if active_routes.is_empty() {
            return Ok(Vec::new());
        }
        let limit = limit.get();
        let mut canonical_routes = BTreeSet::new();
        for route in active_routes {
            if !canonical_routes.contains(route) && canonical_routes.len() == limit {
                return Err(LaneQueueReservationError::InvalidIdentity(
                    "lane reservation diagnostics route input exceeds its row bound".to_owned(),
                ));
            }
            canonical_routes.insert(*route);
        }
        let canonical_routes = canonical_routes.into_iter().collect::<Vec<_>>();
        let route_count = canonical_routes.len();
        let quota_base = limit / route_count;
        let quota_remainder = limit % route_count;
        let route_quotas = canonical_routes
            .iter()
            .copied()
            .enumerate()
            .map(|(index, route)| {
                (
                    route,
                    quota_base.saturating_add(usize::from(index < quota_remainder)),
                )
            })
            .collect::<BTreeMap<_, _>>();

        if self.transaction_selection_durability_faulted() {
            return Err(LaneQueueReservationError::DurabilityFault);
        }
        let _reservation_transition_guard = self.lane_reservation_transition_lock.lock();
        let _queue_guard = self.push_remove_lock.lock();
        if self.transaction_selection_durability_faulted() {
            return Err(LaneQueueReservationError::DurabilityFault);
        }
        if self.lane_reservation_journal.lock().is_none() {
            return Err(LaneQueueReservationError::JournalNotInstalled);
        }

        let store = self.lane_reservations.lock();
        let mut selected_by_route = canonical_routes
            .iter()
            .copied()
            .map(|route| (route, BTreeSet::new()))
            .collect::<BTreeMap<_, BTreeSet<LaneQueueReservationGroupIdentityV1>>>();
        for record in store.live_by_hash.values() {
            let identity = LaneQueueReservationGroupIdentityV1::from_key(&record.key);
            let route = (
                identity.lane_id,
                identity.dataspace_id,
                identity.lane_incarnation,
            );
            let Some(selected) = selected_by_route.get_mut(&route) else {
                continue;
            };
            record
                .validate()
                .map_err(|reason| LaneQueueReservationError::InvalidIdentity(reason.to_owned()))?;
            self.validate_live_reservation_against_queue(record)?;
            let hash = record.key.signed_transaction_hash;
            if self
                .fifo_order_by_hash
                .get(&hash)
                .is_none_or(|fifo_order| *fifo_order.value() != record.fifo_order)
            {
                return Err(LaneQueueReservationError::ReconciliationFifoOrderMismatch { hash });
            }
            selected.insert(identity);
            let quota_with_sentinel = route_quotas[&route].saturating_add(1);
            while selected.len() > quota_with_sentinel {
                selected.pop_first();
            }
        }
        for (route, selected) in &mut selected_by_route {
            let quota = route_quotas[route];
            while selected.len() > quota {
                selected.pop_first();
            }
        }

        let selected = selected_by_route
            .into_values()
            .flatten()
            .collect::<BTreeSet<_>>();
        let mut records_by_group = selected
            .iter()
            .copied()
            .map(|identity| (identity, Vec::new()))
            .collect::<BTreeMap<_, Vec<&LaneQueueReservationRecordV5>>>();
        let mut selected_by_slot = BTreeMap::<
            (LaneId, DataSpaceId, Hash, u64),
            Vec<LaneQueueReservationGroupIdentityV1>,
        >::new();
        for identity in &selected {
            selected_by_slot
                .entry(identity.slot_key())
                .or_default()
                .push(*identity);
        }
        let mut conflicts = BTreeSet::new();
        for record in store.live_by_hash.values() {
            let identity = LaneQueueReservationGroupIdentityV1::from_key(&record.key);
            if let Some(records) = records_by_group.get_mut(&identity) {
                if records.len() == crate::lane_consensus::MAX_LANE_EXECUTABLE_ENTRYPOINTS {
                    return Err(LaneQueueReservationError::InvalidIdentity(
                        "lane reservation diagnostics group exceeds its protocol bound".to_owned(),
                    ));
                }
                records.push(record);
            }
            if let Some(slot_identities) = selected_by_slot.get(&identity.slot_key()) {
                for selected_identity in slot_identities {
                    if *selected_identity != identity {
                        conflicts.insert(*selected_identity);
                    }
                }
            }
        }

        let mut summaries = Vec::with_capacity(records_by_group.len());
        for (identity, mut records) in records_by_group {
            records.sort_by_key(|record| {
                (
                    record.fifo_order.ordinal,
                    record.key.signed_transaction_hash,
                )
            });
            for pair in records.windows(2) {
                if pair[0].fifo_order.ordinal == pair[1].fifo_order.ordinal {
                    return Err(
                        LaneQueueReservationError::ReconciliationDuplicateFifoOrdinal {
                            ordinal: pair[0].fifo_order.ordinal,
                            first_hash: pair[0].key.signed_transaction_hash,
                            second_hash: pair[1].key.signed_transaction_hash,
                        },
                    );
                }
            }
            let binding = lane_queue_reservation_group_binding_from_ordered_keys(
                records.iter().map(|record| &record.key),
            )
            .map_err(|reason| LaneQueueReservationError::InvalidIdentity(reason.to_owned()))?;
            if binding.identity != identity {
                return Err(LaneQueueReservationError::InvalidIdentity(
                    "lane reservation diagnostics selection changed under its transition fence"
                        .to_owned(),
                ));
            }
            summaries.push(LaneQueueReservationDiagnosticGroupV1 {
                binding,
                conflict: conflicts.contains(&identity),
            });
        }
        Ok(summaries)
    }

    /// Return whether durable replay state proves that an exact committed group
    /// no longer has queue ownership or an unfinished crash barrier.
    ///
    /// This observer is intentionally useful only together with an independently
    /// validated canonical application receipt. Absence from the reservation
    /// journal alone does not prove application, but after application it proves
    /// the local Commit/Forget boundary is complete. The reservation store lock
    /// serializes this snapshot with every ownership and barrier transition.
    #[must_use]
    pub fn lane_reservation_group_is_finalized_for_diagnostics(
        &self,
        keys: &[LaneQueueReservationKeyV2],
    ) -> bool {
        if keys.is_empty()
            || keys.len() > iroha_data_model::merge::MAX_MERGE_EXECUTION_ENTRYPOINTS
            || self.transaction_selection_durability_faulted()
        {
            return false;
        }
        let mut transaction_hashes = HashSet::with_capacity(keys.len());
        if keys.iter().any(|key| {
            key.validate().is_err() || !transaction_hashes.insert(key.signed_transaction_hash)
        }) {
            return false;
        }

        #[cfg(test)]
        self.wait_for_durability_observer_lock_handoff_for_test();
        let _reservation_transition_guard = self.lane_reservation_transition_lock.lock();
        let store = self.lane_reservations.lock();
        if self.transaction_selection_durability_faulted() {
            return false;
        }
        if self.lane_reservation_journal.lock().is_none() {
            return false;
        }
        let owns_transaction = |hash: SignedTxHash| {
            store.live_by_hash.contains_key(&hash)
                || store
                    .commit_barriers
                    .iter()
                    .any(|barrier| barrier.signed_transaction_hash == hash)
                || store.release_barriers.iter().any(|barrier| {
                    barrier
                        .ordered_keys
                        .iter()
                        .any(|key| key.signed_transaction_hash == hash)
                })
                || store.completed_releases.iter().any(|completion| {
                    completion
                        .ordered_records
                        .iter()
                        .any(|record| record.key.signed_transaction_hash == hash)
                })
        };
        transaction_hashes
            .into_iter()
            .all(|hash| !owns_transaction(hash))
    }

    /// Return whether a lane incarnation still owns or may receive queued work.
    ///
    /// The snapshot is serialized with queue selection and reservation
    /// publication. Ordinary queued/in-flight transactions block when any
    /// coordinator or participant leg names the route. Exact live
    /// reservations and post-commit tombstone barriers additionally bind the
    /// incarnation so a recreated lane is never blocked by an older owner.
    #[must_use]
    pub(crate) fn lane_has_pending_work(
        &self,
        lane_id: LaneId,
        dataspace_id: DataSpaceId,
        lane_incarnation: Hash,
    ) -> bool {
        if hash_is_zero(lane_incarnation) || self.transaction_selection_durability_faulted() {
            return true;
        }
        #[cfg(test)]
        self.wait_for_durability_observer_lock_handoff_for_test();
        let _reservation_transition_guard = self.lane_reservation_transition_lock.lock();
        let _queue_guard = self.push_remove_lock.lock();
        if self.transaction_selection_durability_faulted() {
            return true;
        }
        let reservations = self.lane_reservations.lock();
        let exact_reservation = |key: &LaneQueueReservationKeyV2| {
            key.lane_id == lane_id
                && key.dataspace_id == dataspace_id
                && key.lane_incarnation == lane_incarnation
        };
        let reservation_owned_hashes = reservations
            .live_by_hash
            .keys()
            .copied()
            .chain(
                reservations
                    .commit_barriers
                    .iter()
                    .map(|key| key.signed_transaction_hash),
            )
            .chain(
                reservations
                    .completed_releases
                    .iter()
                    .flat_map(|completion| {
                        completion
                            .ordered_records
                            .iter()
                            .map(|record| record.key.signed_transaction_hash)
                    }),
            )
            .collect::<HashSet<_>>();
        if reservations
            .live_by_hash
            .values()
            .any(|record| exact_reservation(&record.key))
            || reservations.commit_barriers.iter().any(exact_reservation)
            || reservations.release_barriers.iter().any(|barrier| {
                barrier.lane_id == lane_id
                    && barrier.dataspace_id == dataspace_id
                    && barrier.lane_incarnation == lane_incarnation
            })
            || reservations.completed_releases.iter().any(|completion| {
                completion.barrier.lane_id == lane_id
                    && completion.barrier.dataspace_id == dataspace_id
                    && completion.barrier.lane_incarnation == lane_incarnation
            })
        {
            return true;
        }
        drop(reservations);

        self.routing_plans.iter().any(|entry| {
            !reservation_owned_hashes.contains(entry.key())
                && self.txs.contains_key(entry.key())
                && entry.value().legs().into_iter().any(|leg| {
                    leg.route.lane_id == lane_id && leg.route.dataspace_id == dataspace_id
                })
        })
    }

    /// Return whether crash-safe lane reservation ownership is available on this queue.
    #[must_use]
    pub fn lane_reservation_journal_installed(&self) -> bool {
        self.lane_reservation_journal.lock().is_some()
    }

    /// Return whether replayed reservation ownership is still quarantined
    /// behind the State/Kura-aware startup publication gate.
    #[must_use]
    pub(crate) fn lane_reservation_startup_reconciliation_pending(&self) -> bool {
        self.lane_reservation_reconciliation_pending
            .load(Ordering::Acquire)
    }

    /// Publish successful State/Kura-aware reservation reconciliation.
    ///
    /// Commit and release crash barriers must already be fully consumed, and
    /// every retained live owner must have recovered its exact QueuePlan
    /// payload. Live current/certified reservations may remain quarantined from
    /// ordinary FIFO ownership; the V2 lane adapter resumes those after this
    /// publication boundary.
    pub(crate) fn complete_lane_reservation_startup_reconciliation(
        &self,
    ) -> Result<(), LaneQueueReservationError> {
        let _reservation_transition_guard = self.lane_reservation_transition_lock.lock();
        let queue_guard = self.push_remove_lock.lock();
        if self.transaction_selection_durability_faulted() {
            return Err(LaneQueueReservationError::DurabilityFault);
        }
        let store = self.lane_reservations.lock();
        if !store.commit_barriers.is_empty()
            || !store.release_barriers.is_empty()
            || !store.completed_releases.is_empty()
        {
            return Err(LaneQueueReservationError::InvalidIdentity(
                "startup reconciliation cannot publish while a durable commit or release barrier remains"
                    .to_owned(),
            ));
        }
        if !store.missing_payload_hashes.is_empty() {
            return Err(LaneQueueReservationError::InvalidIdentity(
                "startup reconciliation cannot publish while a durable reservation payload is missing"
                    .to_owned(),
            ));
        }
        drop(store);
        self.lane_reservation_reconciliation_pending
            .store(false, Ordering::Release);
        drop(queue_guard);
        self.publish_backpressure_state(self.active_len(), None);
        status::set_tx_queue_pressure(self.pressure_snapshot());
        Ok(())
    }

    /// Return whether pending-plan durability is ambiguous until restart recovery.
    #[must_use]
    pub fn plan_journal_durability_faulted(&self) -> bool {
        self.plan_journal_durability_fault.load(Ordering::Acquire)
    }

    /// Return whether transaction selection is disabled after an ambiguous reservation-journal
    /// durability boundary.
    ///
    /// This fault is intentionally sticky for the process lifetime. Restart journal recovery is
    /// the only safe way to decide whether the attempted ownership transfer reached durable
    /// storage.
    #[must_use]
    pub fn lane_reservation_durability_faulted(&self) -> bool {
        self.lane_reservation_durability_fault
            .load(Ordering::Acquire)
    }

    /// Return whether queue ownership requires restart recovery after a journal or semantic
    /// revalidation fault.
    #[must_use]
    pub fn transaction_selection_durability_faulted(&self) -> bool {
        self.plan_journal_durability_faulted()
            || self.lane_reservation_durability_faulted()
            || self.accepted_work_validation_faulted()
    }

    /// Return whether accepted queue ownership requires restart recovery after an internal
    /// identity-consistency failure.
    #[must_use]
    pub fn accepted_work_validation_faulted(&self) -> bool {
        self.accepted_work_validation_fault.load(Ordering::Acquire)
    }

    fn mark_accepted_work_validation_fault(
        &self,
        hash: SignedTxHash,
        stage: &'static str,
        reason: &(impl fmt::Display + ?Sized),
        telemetry: Option<&StateTelemetry>,
    ) {
        if !self
            .accepted_work_validation_fault
            .swap(true, Ordering::AcqRel)
        {
            iroha_logger::error!(
                tx = %hash,
                stage,
                %reason,
                "accepted queue ownership failed immutable revalidation; retaining work and disabling admission and transaction selection until restart recovery"
            );
        }
        self.publish_backpressure_state(self.active_len(), telemetry);
        status::set_tx_queue_pressure(self.pressure_snapshot());
    }

    #[cfg(test)]
    fn wait_for_durability_observer_lock_handoff_for_test(&self) {
        let handoff = self.durability_observer_lock_handoff.lock().take();
        if let Some(handoff) = handoff {
            handoff.reached.wait();
            handoff.resume.wait();
        }
    }

    #[cfg(test)]
    fn wait_for_nexus_revalidation_snapshot_handoff_for_test(&self) {
        let handoff = self.nexus_revalidation_snapshot_handoff.lock().take();
        if let Some(handoff) = handoff {
            handoff.reached.wait();
            handoff.resume.wait();
        }
    }

    fn mark_plan_journal_durability_fault(
        &self,
        error: &std::io::Error,
        telemetry: Option<&StateTelemetry>,
    ) {
        if !self
            .plan_journal_durability_fault
            .swap(true, Ordering::AcqRel)
        {
            iroha_logger::error!(
                %error,
                "queue plan journal durability became ambiguous; disabling admission and transaction selection until restart recovery"
            );
        }
        self.publish_backpressure_state(self.active_len(), telemetry);
        status::set_tx_queue_pressure(self.pressure_snapshot());
    }

    /// Latch an ambiguous reservation-journal boundary while its writer is locked.
    ///
    /// Returning `true` means callers must publish the resulting fail-closed backpressure state
    /// only after releasing the reservation-store lock.
    fn latch_lane_reservation_durability_fault_locked(
        &self,
        journal: Option<&LaneQueueReservationJournal>,
        error: &std::io::Error,
    ) -> bool {
        if !journal.is_some_and(LaneQueueReservationJournal::durability_ambiguous) {
            return false;
        }
        let newly_latched = !self
            .lane_reservation_durability_fault
            .swap(true, Ordering::AcqRel);
        if newly_latched {
            iroha_logger::error!(
                %error,
                "lane queue reservation durability became ambiguous; disabling all transaction selection until restart recovery"
            );
        }
        true
    }

    /// Fail closed after a queue-plan tombstone has made reservation reconciliation irreversible
    /// in this process, even when the following reservation-journal error looks deterministic.
    ///
    /// Every consumed queue owner is removed before this boundary. Restart replay is therefore
    /// the only supported way to decide which commit barriers still need `ForgetCommit`.
    fn latch_lane_reservation_post_plan_fault_locked(&self, error: &std::io::Error) -> bool {
        let newly_latched = !self
            .lane_reservation_durability_fault
            .swap(true, Ordering::AcqRel);
        if newly_latched {
            iroha_logger::error!(
                %error,
                "lane queue reservation reconciliation failed after durable plan consumption; disabling all transaction selection until restart recovery"
            );
        }
        true
    }

    /// Execute one blocking reservation-journal transition without queue or owner-index locks.
    ///
    /// The caller holds `lane_reservation_transition_lock`, which keeps the in-memory snapshot
    /// stable across this durability boundary. Exact queue hashes that can otherwise be removed
    /// concurrently must additionally be protected by [`QueueDurabilityTransition`].
    fn apply_lane_reservation_journal<T>(
        &self,
        operation: impl FnOnce(&mut LaneQueueReservationJournal) -> std::io::Result<T>,
    ) -> Result<T, LaneQueueReservationError> {
        let mut journal_guard = self.lane_reservation_journal.lock();
        let journal = journal_guard
            .as_mut()
            .ok_or(LaneQueueReservationError::JournalNotInstalled)?;
        match operation(journal) {
            Ok(value) => Ok(value),
            Err(error) => {
                let publish_fault =
                    self.latch_lane_reservation_durability_fault_locked(Some(journal), &error);
                drop(journal_guard);
                if publish_fault {
                    self.publish_latched_lane_reservation_durability_fault(None);
                }
                Err(LaneQueueReservationError::Journal(error))
            }
        }
    }

    /// Compact reservation history without holding the global queue mutation lock.
    ///
    /// The in-memory owner snapshot and blocking writer use separate mutexes. Callers serialize
    /// state machines with `lane_reservation_transition_lock`, so the snapshot remains exact while
    /// compaction performs filesystem I/O without either the queue or owner-index lock.
    fn compact_lane_reservations_off_lock(&self) -> bool {
        let (live, committed, release_barriers, completed_releases) = {
            let store = self.lane_reservations.lock();
            (
                store.live_by_hash.values().cloned().collect::<Vec<_>>(),
                store.commit_barriers.clone(),
                store.release_barriers.clone(),
                store.completed_releases.clone(),
            )
        };
        let mut journal_guard = self.lane_reservation_journal.lock();
        let Some(journal) = journal_guard.as_mut() else {
            return false;
        };
        let Err(error) = journal
            .compact_if_needed(&live, &committed, &release_barriers, &completed_releases)
            .map(|_| ())
        else {
            return false;
        };
        warn!(%error, "failed to compact lane queue reservation journal");
        self.latch_lane_reservation_durability_fault_locked(Some(journal), &error)
    }

    /// Rebuild the capacity owners whose exact transaction bytes are not in memory.
    ///
    /// The caller holds `push_remove_lock` and the reservation-store lock, so the durable
    /// ownership union and `txs` membership cannot change between the set and counter updates.
    fn reconcile_missing_reservation_payloads_locked(&self, store: &mut LaneQueueReservationStore) {
        let missing_payload_hashes = store
            .durable_owned_hashes()
            .filter(|hash| !self.txs.contains_key(hash))
            .collect();
        store.missing_payload_hashes = missing_payload_hashes;
        self.missing_reservation_payload_count
            .store(store.missing_payload_hashes.len(), Ordering::Relaxed);
    }

    /// Publish a reservation durability fault after every reservation-store guard is released.
    fn publish_latched_lane_reservation_durability_fault(
        &self,
        telemetry: Option<&StateTelemetry>,
    ) {
        self.publish_backpressure_state(self.active_len(), telemetry);
        status::set_tx_queue_pressure(self.pressure_snapshot());
    }

    /// Return exact crash barriers awaiting QueuePlan tombstones and/or ordered ForgetCommit.
    #[must_use]
    pub fn lane_reservation_commit_barriers(&self) -> Vec<LaneQueueReservationKeyV2> {
        let mut keys = self.lane_reservations.lock().commit_barriers.clone();
        keys.sort_by_key(LaneQueueReservationKeyV2::digest);
        keys
    }

    /// Retain the next exact Commit barrier at the crash boundary immediately
    /// before ForgetCommit. Test-only because production always drives the
    /// terminal journal transition.
    #[cfg(test)]
    pub(crate) fn hold_next_lane_reservation_commit_after_barrier_for_test(&self) {
        self.hold_next_lane_reservation_commit_after_barrier
            .store(true, Ordering::Release);
    }

    /// Require the production startup shape before queue-plan replay publishes ownership.
    ///
    /// Reservation replay may already have installed missing-owner counters and exact durable FIFO
    /// identities. It must not, however, have published any materialized queue owner or ancillary
    /// index; accepting that partial shape would make journal replay bless an arbitrary prefix.
    ///
    /// Caller must hold `push_remove_lock`.
    fn ensure_plan_journal_replay_startup_shape_locked(&self) -> std::io::Result<()> {
        let materialized_shape_is_empty = self.txs.is_empty()
            && self.materialized_active_len() == 0
            && self.materialized_retained_bytes() == 0
            && self.tx_hashes.is_empty()
            && self.queued_count.load(Ordering::Acquire) == 0
            && self.routing_decisions.is_empty()
            && self.routing_plans.is_empty()
            && self.durable_plan_claims.is_empty()
            && self.tx_encoded_len.is_empty()
            && self.tx_gas_cost.is_empty()
            && self.tx_enqueued_at_ms.is_empty()
            && self.queued_tx_enqueued_at_ms.is_empty()
            && self.queued_age_ring.lock().is_empty()
            && self.removed_hashes.is_empty()
            && self.txs_per_user.is_empty()
            && self
                .fee_admission_reservations
                .lock()
                .live_by_hash
                .is_empty()
            && self.expiry_ring.lock().is_empty()
            && self.expiry_ring_members.is_empty()
            && self.tx_gossip.is_empty();
        #[cfg(feature = "telemetry")]
        let materialized_shape_is_empty = materialized_shape_is_empty
            && self.tx_teu.is_empty()
            && self
                .lane_teu_pending
                .iter()
                .all(|entry| entry.value().tx_count == 0 && entry.value().teu == 0)
            && self
                .dataspace_teu_pending
                .iter()
                .all(|entry| entry.value().tx_count == 0 && entry.value().teu == 0);
        if !materialized_shape_is_empty {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "queue-plan journal replay requires an empty materialized startup queue; only exact durable reservation FIFO identities may pre-exist",
            ));
        }
        Ok(())
    }

    /// Snapshot and authenticate every reservation-side owner relevant to queue-plan replay.
    ///
    /// The caller holds both `lane_reservation_transition_lock` and `push_remove_lock`, so the
    /// durable-owner union, payload materialization, FIFO identities, and missing-owner accounting
    /// cannot change while the returned shape is used for replay preflight.
    fn plan_journal_replay_reservation_shape_locked(
        &self,
    ) -> std::io::Result<QueuePlanReplayReservationShape> {
        let invalid = |reason: String| std::io::Error::new(std::io::ErrorKind::InvalidData, reason);
        let store = self.lane_reservations.lock();
        let durable_owned_hashes = store.durable_owned_hashes().collect::<HashSet<_>>();
        let expected_missing_payload_hashes = durable_owned_hashes
            .iter()
            .copied()
            .filter(|hash| !self.txs.contains_key(hash))
            .collect::<HashSet<_>>();
        if expected_missing_payload_hashes != store.missing_payload_hashes {
            return Err(invalid(
                "queue-plan replay found inconsistent durable reservation payload ownership"
                    .to_owned(),
            ));
        }
        if self
            .missing_reservation_payload_count
            .load(Ordering::Acquire)
            != store.missing_payload_hashes.len()
        {
            return Err(invalid(
                "queue-plan replay found inconsistent missing-reservation capacity accounting"
                    .to_owned(),
            ));
        }

        let mut durable_fifo_orders = HashMap::new();
        for record in store.live_by_hash.values().chain(
            store
                .completed_releases
                .iter()
                .flat_map(|completion| completion.ordered_records.iter()),
        ) {
            record.validate().map_err(|reason| {
                invalid(format!(
                    "queue-plan replay found malformed durable reservation ownership: {reason}"
                ))
            })?;
            let hash = record.key.signed_transaction_hash;
            if durable_fifo_orders
                .insert(hash, record.fifo_order)
                .is_some()
            {
                return Err(invalid(format!(
                    "queue-plan replay found multiple durable FIFO owners for {hash}"
                )));
            }
        }

        Ok(QueuePlanReplayReservationShape {
            durable_owned_hashes,
            durable_fifo_orders,
            missing_payload_hashes: store.missing_payload_hashes.clone(),
        })
    }

    #[allow(clippy::too_many_lines)]
    fn prepare_plan_journal_replay_locked(
        &self,
        records: Vec<QueuePlanJournalRecordV4>,
        state: &State,
        state_view: &StateView<'_>,
        #[cfg(feature = "telemetry")] telemetry_handle: &StateTelemetry,
    ) -> std::io::Result<PreparedQueuePlanReplay> {
        let invalid = |reason: String| std::io::Error::new(std::io::ErrorKind::InvalidData, reason);
        self.ensure_plan_journal_replay_startup_shape_locked()?;
        let mut summary = QueuePlanJournalReplaySummary {
            records: records.len(),
            ..QueuePlanJournalReplaySummary::default()
        };
        let mut terminal_removals = Vec::new();
        let mut pending_admissions = Vec::new();
        let mut seen_hashes = HashSet::with_capacity(records.len());
        let reservation_shape = self.plan_journal_replay_reservation_shape_locked()?;
        let journal_hashes = records
            .iter()
            .map(|record| compatibility_queue_hash(record.entrypoint_hash))
            .collect::<HashSet<_>>();
        if journal_hashes.len() != records.len() {
            return Err(invalid(
                "queue-plan journal replay contains duplicate queue identities".to_owned(),
            ));
        }
        let commit_barrier_hashes = self
            .lane_reservations
            .lock()
            .commit_barriers
            .iter()
            .map(|key| key.signed_transaction_hash)
            .collect::<HashSet<_>>();
        for hash in reservation_shape
            .missing_payload_hashes
            .difference(&journal_hashes)
        {
            // A crash after the exact QueuePlan tombstone but before
            // ForgetCommit legitimately leaves no payload record. Only an
            // already-committed State member behind an exact Commit barrier
            // may use this corridor; V2 still authenticates its Kura merge
            // binding before forgetting the barrier.
            if !commit_barrier_hashes.contains(hash) || state_view.transactions.get(hash).is_none()
            {
                return Err(invalid(format!(
                    "queue-plan replay cannot recover payload-less durable reservation {hash} from the authenticated plan journal"
                )));
            }
        }
        let (max_clock_drift, transaction_limits) = state.transaction_admission_limits();
        let crypto = state.crypto();
        let chain_id = state.chain_id_ref().clone();
        let replay_observed_at = self.time_source.get_unix_time();

        for record in records {
            let entrypoint_hash = record.entrypoint_hash;
            let hash = compatibility_queue_hash(entrypoint_hash);
            if !seen_hashes.insert(hash) {
                return Err(invalid(format!(
                    "queue-plan journal replay contains duplicate queue identity {hash}"
                )));
            }
            let recorded_routing_plan = record.routing_plan.clone();
            let recorded_admission_context = record.admission_context.clone();
            let recorded_global_admission_identity = record.global_admission_identity;
            let recorded_signed_transaction_hash = record.signed_transaction_hash;
            let enqueue_timestamp_ms = record.enqueue_timestamp_ms;
            let recorded_journal_digest = record.claim_digest().map_err(|error| {
                invalid(format!(
                    "failed to rebuild V4 queue-plan journal claim: {error}"
                ))
            })?;
            let accepted = AcceptedTransaction::accept_entrypoint_at_time(
                record.entrypoint,
                &chain_id,
                max_clock_drift,
                transaction_limits.clone(),
                crypto.as_ref(),
                Duration::from_millis(enqueue_timestamp_ms),
            )
            .map_err(|error| {
                invalid(format!(
                    "queue-plan journal transaction {hash} failed canonical stateless validation; retaining its durable record: {error}"
                ))
            })?;
            if accepted.hash_as_entrypoint() != entrypoint_hash
                || exact_signed_transaction_hash(accepted.entrypoint())
                    != recorded_signed_transaction_hash
            {
                return Err(invalid(format!(
                    "queue-plan journal transaction {hash} changed identity during stateless validation"
                )));
            }

            let claim = QueuePlanDurableClaimIndexEntry {
                entrypoint_hash,
                signed_transaction_hash: recorded_signed_transaction_hash,
                routing_plan: recorded_routing_plan.clone(),
                admission_context: recorded_admission_context.clone(),
                global_admission_identity: recorded_global_admission_identity,
                enqueue_timestamp_ms,
                journal_record_digest: recorded_journal_digest,
            };
            let reservation_owner = self
                .queue_plan_replay_reservation_owner(hash, &claim)
                .map_err(|error| {
                    invalid(format!(
                        "queue-plan journal transaction {hash} conflicts with durable reservation ownership: {error}"
                    ))
                })?;
            if reservation_shape.durable_owned_hashes.contains(&hash)
                != reservation_owner.is_present()
            {
                return Err(invalid(format!(
                    "queue-plan journal transaction {hash} has inconsistent durable reservation ownership"
                )));
            }
            let has_materialized_owner = self.txs.contains_key(&hash);
            let has_durable_reservation_owner = reservation_owner.is_present();
            let state_committed = state_view.transactions.get(&hash).is_some();
            if state_committed && !has_durable_reservation_owner {
                if has_materialized_owner {
                    return Err(invalid(format!(
                        "queue-plan journal transaction {hash} is canonically committed while an unowned in-memory transaction remains live"
                    )));
                }
                summary.tombstoned_committed = summary.tombstoned_committed.saturating_add(1);
                terminal_removals.push((
                    entrypoint_hash,
                    recorded_routing_plan.digest(),
                    recorded_journal_digest,
                ));
                continue;
            }
            // A committed reservation owner is quarantined for the later
            // State/Kura-aware all-groups proof. Its immutable QueuePlan claim
            // has already been authenticated above; current fee, registry,
            // manifest, and route policy must not reject accepted work after
            // canonical application.
            let global_registry_match = if state_committed {
                None
            } else if recorded_global_admission_identity.is_some() {
                let binding =
                    crate::torii_proxy::QueuePlanAdmissionBindingV2::try_from_durable_admission(
                        &QueuePlanDurableAdmissionV2 {
                            version: QUEUE_PLAN_DURABLE_ADMISSION_VERSION_V2,
                            context: recorded_admission_context.clone(),
                            global_admission_identity: recorded_global_admission_identity,
                            routing_plan: recorded_routing_plan.clone(),
                            entrypoint_hash,
                            signed_transaction_hash: recorded_signed_transaction_hash,
                            enqueue_timestamp_ms,
                            journal_record_digest: recorded_journal_digest,
                        },
                    )
                    .map_err(|reason| {
                        invalid(format!(
                            "queue-plan journal transaction {hash} has a malformed global admission binding; retaining its durable record: {reason}"
                        ))
                    })?;
                let expected_chain_id_digest =
                    crate::torii_proxy::queue_plan_admission_chain_id_digest(state_view.chain_id());
                if binding.chain_id_digest != expected_chain_id_digest {
                    return Err(invalid(format!(
                        "queue-plan journal transaction {hash} belongs to another chain; retaining its durable record"
                    )));
                }
                Some(
                    queue_plan_admission_registry_match(
                        state_view,
                        binding.entrypoint_hash,
                        binding.canonical_hash(),
                    )
                    .map_err(|reason| {
                        invalid(format!(
                            "queue-plan journal transaction {hash} cannot validate its global admission registry marker; retaining its durable record: {reason}"
                        ))
                    })?,
                )
            } else {
                None
            };
            if global_registry_match == Some(QueuePlanAdmissionRegistryMatch::Conflict) {
                if has_materialized_owner || has_durable_reservation_owner {
                    return Err(invalid(format!(
                        "queue-plan journal transaction {hash} conflicts with canonical global admission while queue or reservation ownership remains live"
                    )));
                }
                summary.tombstoned_conflicting_global_admission = summary
                    .tombstoned_conflicting_global_admission
                    .saturating_add(1);
                terminal_removals.push((
                    entrypoint_hash,
                    recorded_routing_plan.digest(),
                    recorded_journal_digest,
                ));
                continue;
            }
            if self.is_expired_at_with_enqueue_timestamp(
                &accepted,
                replay_observed_at,
                Some(enqueue_timestamp_ms),
            ) && global_registry_match.is_none()
                && !has_durable_reservation_owner
            {
                if has_materialized_owner {
                    return Err(invalid(format!(
                        "queue-plan journal transaction {hash} expired while an in-memory queue owner remains live"
                    )));
                }
                summary.tombstoned_expired = summary.tombstoned_expired.saturating_add(1);
                terminal_removals.push((
                    entrypoint_hash,
                    recorded_routing_plan.digest(),
                    recorded_journal_digest,
                ));
                continue;
            }

            if !state_committed {
                let active_recorded_plan = resolve_routing_plan_for_queue_admission(
                    recorded_routing_plan.clone(),
                    state_view.nexus(),
                    state_view_height_for_routing(state_view),
                )
                .map_err(|error| {
                    invalid(format!(
                        "queue-plan journal transaction {hash} no longer has its admitted routing plan active; retaining immutable ownership evidence: {error}"
                    ))
                })?;
                if active_recorded_plan != recorded_routing_plan
                    || !Self::durable_plan_claim_context_revalidates_in_view(
                        state_view,
                        &recorded_routing_plan,
                        &recorded_admission_context,
                    )
                {
                    return Err(invalid(format!(
                        "queue-plan journal transaction {hash} no longer authenticates its admitted route generation or active lane incarnations; retaining immutable ownership evidence"
                    )));
                }
            }
            if self.durable_plan_claims.contains_key(&hash)
                || self.routing_decisions.contains_key(&hash)
                || self.routing_plans.contains_key(&hash)
                || self.tx_encoded_len.contains_key(&hash)
                || self.tx_gas_cost.contains_key(&hash)
                || self.tx_enqueued_at_ms.contains_key(&hash)
                || self.queued_tx_enqueued_at_ms.contains_key(&hash)
                || self.removed_hashes.contains_key(&hash)
                || self.global_selection_owners.lock().contains_key(&hash)
            {
                return Err(invalid(format!(
                    "queue-plan journal transaction {hash} conflicts with orphaned in-memory queue metadata"
                )));
            }

            let checked = CheckedTransaction::new_unchecked(accepted);
            let enforce_pending_limits = !state_committed;
            let mut admission = if state_committed {
                let proposal_gas_cost =
                    Self::compute_proposal_gas_cost(checked.as_accepted()).map_err(|error| {
                        invalid(format!(
                            "committed reservation-owned queue-plan transaction {hash} has an invalid proposal gas bound: {error}"
                        ))
                    })?;
                PreparedQueueAdmission {
                    encoded_len: Self::compute_tx_encoded_len(checked.as_accepted()),
                    proposal_gas_cost,
                    routing_decision: recorded_routing_plan.coordinator_route(),
                    routing_plan: recorded_routing_plan,
                    checked,
                    hash,
                    enqueued_at_ms: enqueue_timestamp_ms,
                    admission_context: None,
                    global_admission_identity: None,
                    expected_journal_record_digest: None,
                    replayed_journal_record_digest: None,
                    fee_reservation: None,
                    #[cfg(feature = "telemetry")]
                    pending_teu: 0,
                }
            } else {
                let next_block_height = state_view_height_for_routing(state_view).saturating_add(1);
                let mut state_access = EagerAdmissionStateAccess::new(
                    state_view.world(),
                    &state_view.nexus,
                    &state_view.pipeline,
                    next_block_height,
                    state_view.latest_block().map_or(0, |block| {
                        u64::try_from(block.header().creation_time().as_millis())
                            .unwrap_or(u64::MAX)
                    }),
                );
                self.prepare_checked_for_enqueue(
                    checked,
                    recorded_routing_plan,
                    &mut state_access,
                    None,
                    QueueAdmissionPreparationMode::AtomicJournalReplay,
                    #[cfg(feature = "telemetry")]
                    telemetry_handle,
                )
                .map_err(|failure| {
                    invalid(format!(
                        "queue-plan journal transaction {hash} failed current admission; retaining its durable record: {}",
                        failure.err
                    ))
                })?
            };
            admission.enqueued_at_ms = enqueue_timestamp_ms;
            admission.admission_context = Some(recorded_admission_context);
            admission.global_admission_identity = recorded_global_admission_identity;
            admission.expected_journal_record_digest = Some(recorded_journal_digest);
            admission.replayed_journal_record_digest = Some(recorded_journal_digest);
            let replaces_missing_payload = reservation_shape.missing_payload_hashes.contains(&hash);
            pending_admissions.push((
                admission,
                claim,
                reservation_owner.fifo_order(),
                reservation_owner.is_present(),
                replaces_missing_payload,
                enforce_pending_limits,
            ));
        }

        if self.transaction_selection_durability_faulted() {
            return Err(std::io::Error::new(
                std::io::ErrorKind::Other,
                "queue-plan journal replay requires healthy queue durability state",
            ));
        }
        if !self.durability_transitions.lock().is_empty()
            || self.inflight_guards.load(Ordering::Acquire) != 0
            || self.selection_attempts.load(Ordering::Acquire) != 0
            || !self.global_selection_owners.lock().is_empty()
        {
            return Err(std::io::Error::new(
                std::io::ErrorKind::WouldBlock,
                "queue-plan journal replay cannot overlap an in-flight queue ownership transition",
            ));
        }

        let mut projected_active = self.active_len();
        let mut projected_retained = self.retained_bytes();
        let mut per_user_increments = HashMap::<AccountId, usize>::new();
        let mut projected_fee_reservations = self.fee_admission_reservations.lock().clone();
        for (
            admission,
            _claim,
            _restored_fifo_order,
            _restored_reservation,
            replaces_missing_payload,
            enforce_pending_limits,
        ) in &pending_admissions
        {
            let capacity_slots = usize::from(!*replaces_missing_payload);
            projected_active = projected_active
                .checked_add(capacity_slots)
                .ok_or_else(|| invalid("queue-plan replay capacity arithmetic overflow".into()))?;
            let retained_cost = if *replaces_missing_payload {
                Self::retained_byte_materialization_delta(admission.encoded_len)
            } else {
                Self::retained_byte_cost(admission.encoded_len)
            };
            projected_retained =
                projected_retained
                    .checked_add(retained_cost)
                    .ok_or_else(|| {
                        invalid("queue-plan replay retained-byte arithmetic overflow".into())
                    })?;
            if projected_active > self.capacity.get()
                || projected_retained > self.max_retained_bytes.get()
            {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::OutOfMemory,
                    "queue-plan journal replay exceeds aggregate queue capacity",
                ));
            }
            if *enforce_pending_limits {
                if let Some(authority) = admission.checked.as_ref().authority_opt() {
                    let delta = per_user_increments.entry(authority.clone()).or_default();
                    *delta = delta.checked_add(1).ok_or_else(|| {
                        invalid("queue-plan replay per-user count overflow".into())
                    })?;
                    let projected = self
                        .queued_tx_count_for_user(authority)
                        .checked_add(*delta)
                        .ok_or_else(|| {
                            invalid("queue-plan replay per-user count overflow".into())
                        })?;
                    if projected > self.capacity_per_user.get() {
                        return Err(std::io::Error::new(
                            std::io::ErrorKind::PermissionDenied,
                            format!(
                                "queue-plan journal replay exceeds the per-user capacity for {authority}"
                            ),
                        ));
                    }
                }
                if let Some(reservation) = admission.fee_reservation.clone() {
                    projected_fee_reservations
                        .reserve(admission.hash, reservation)
                        .map_err(|error| {
                            invalid(format!(
                                "queue-plan journal transaction {} exceeds aggregate fee capacity: {error}",
                                admission.hash
                            ))
                        })?;
                }
            }
        }

        let mut fifo_orders = HashMap::<SignedTxHash, LaneQueueFifoOrderV5>::new();
        let mut fifo_ordinal_owners = BTreeMap::<u64, SignedTxHash>::new();
        for entry in &self.fifo_order_by_hash {
            let hash = *entry.key();
            let order = *entry.value();
            order.validate().map_err(|reason| {
                invalid(format!(
                    "queue-plan replay found invalid FIFO identity for {hash}: {reason}"
                ))
            })?;
            if let Some(existing) = fifo_ordinal_owners.insert(order.ordinal, hash)
                && existing != hash
            {
                return Err(invalid(format!(
                    "queue-plan replay found FIFO ordinal {} owned by both {existing} and {hash}",
                    order.ordinal
                )));
            }
            if !self.txs.contains_key(&hash)
                && !reservation_shape.durable_fifo_orders.contains_key(&hash)
            {
                return Err(invalid(format!(
                    "queue-plan replay found orphaned FIFO identity for {hash}"
                )));
            }
            fifo_orders.insert(hash, order);
        }
        for (hash, durable_order) in &reservation_shape.durable_fifo_orders {
            if fifo_orders.get(hash) != Some(durable_order) {
                return Err(invalid(format!(
                    "queue-plan replay found missing or conflicting FIFO identity for durable reservation {hash}"
                )));
            }
        }
        if !self.fifo_snapshot_locked().is_empty() {
            return Err(invalid(
                "queue-plan replay found pre-existing ordinary FIFO membership".to_owned(),
            ));
        }

        // Pending-plan append order is the original global FIFO order. Immutable reservation
        // ordinals are fixed anchors in that sequence; fit every ordinary replay entry into the
        // open ordinal intervals around those anchors. Appending ordinary entries from the current
        // `next_fifo_ordinal` would move an entry that preceded a restored reservation behind it.
        let anchors = pending_admissions
            .iter()
            .enumerate()
            .filter_map(|(index, tuple)| tuple.2.map(|order| (index, order)))
            .collect::<Vec<_>>();
        if anchors
            .windows(2)
            .any(|anchors| anchors[0].1.ordinal >= anchors[1].1.ordinal)
        {
            return Err(invalid(
                "queue-plan replay reservation FIFO anchors disagree with authenticated journal order"
                    .to_owned(),
            ));
        }
        if anchors.len() != reservation_shape.durable_fifo_orders.len() {
            return Err(invalid(
                "queue-plan replay did not bind every durable FIFO anchor to one authenticated plan record"
                    .to_owned(),
            ));
        }

        let mut assigned_orders = vec![None; pending_admissions.len()];
        let mut used_ordinals = fifo_ordinal_owners.keys().copied().collect::<BTreeSet<_>>();
        let mut lower_ordinal = 0_u64;
        let mut cursor = 0_usize;
        for (anchor_index, anchor_order) in anchors {
            anchor_order.validate().map_err(|reason| {
                invalid(format!(
                    "queue-plan replay restored invalid FIFO anchor: {reason}"
                ))
            })?;
            let needed = anchor_index.saturating_sub(cursor);
            let mut candidate = lower_ordinal.checked_add(1).ok_or_else(|| {
                invalid("queue-plan replay exhausted the FIFO ordinal space".to_owned())
            })?;
            for slot in cursor..anchor_index {
                while used_ordinals.contains(&candidate) {
                    candidate = candidate.checked_add(1).ok_or_else(|| {
                        invalid("queue-plan replay exhausted the FIFO ordinal space".to_owned())
                    })?;
                }
                if candidate >= anchor_order.ordinal {
                    return Err(invalid(format!(
                        "{needed} queue-plan replay entries do not fit before durable FIFO ordinal {}",
                        anchor_order.ordinal
                    )));
                }
                let order = LaneQueueFifoOrderV5::new(candidate)
                    .map_err(|error| invalid(error.to_string()))?;
                assigned_orders[slot] = Some(order);
                used_ordinals.insert(candidate);
                candidate = candidate.checked_add(1).unwrap_or(0);
            }
            assigned_orders[anchor_index] = Some(anchor_order);
            lower_ordinal = anchor_order.ordinal;
            cursor = anchor_index.saturating_add(1);
        }
        let mut candidate = lower_ordinal.checked_add(1).ok_or_else(|| {
            invalid("queue-plan replay exhausted the FIFO ordinal space".to_owned())
        })?;
        for slot in cursor..pending_admissions.len() {
            while used_ordinals.contains(&candidate) {
                candidate = candidate.checked_add(1).ok_or_else(|| {
                    invalid("queue-plan replay exhausted the FIFO ordinal space".to_owned())
                })?;
            }
            let order =
                LaneQueueFifoOrderV5::new(candidate).map_err(|error| invalid(error.to_string()))?;
            assigned_orders[slot] = Some(order);
            used_ordinals.insert(candidate);
            candidate = candidate.checked_add(1).unwrap_or(0);
        }

        let mut final_fifo = Vec::with_capacity(pending_admissions.len());
        let mut admissions = Vec::with_capacity(pending_admissions.len());
        for (
            (
                admission,
                claim,
                restored_fifo_order,
                restored_reservation,
                replaces_missing_payload,
                _enforce_pending_limits,
            ),
            assigned_order,
        ) in pending_admissions.into_iter().zip(assigned_orders)
        {
            let hash = admission.hash;
            if restored_reservation != replaces_missing_payload {
                return Err(invalid(format!(
                    "queue-plan replay found inconsistent missing-payload ownership for {hash}"
                )));
            }
            let fifo_order = assigned_order.expect("every replay entry receives a FIFO identity");
            if restored_fifo_order.is_some_and(|durable| durable != fifo_order) {
                return Err(invalid(format!(
                    "queue-plan replay changed durable FIFO identity for {hash}"
                )));
            }
            if fifo_orders
                .get(&hash)
                .is_some_and(|existing| *existing != fifo_order)
                || fifo_ordinal_owners
                    .get(&fifo_order.ordinal)
                    .is_some_and(|owner| *owner != hash)
            {
                return Err(invalid(format!(
                    "queue-plan replay assigned conflicting FIFO identity for {hash}"
                )));
            }
            fifo_orders.insert(hash, fifo_order);
            fifo_ordinal_owners.insert(fifo_order.ordinal, hash);

            if restored_reservation {
                debug_assert!(!final_fifo.contains(&hash));
            } else {
                final_fifo.push(hash);
            }
            admissions.push(PreparedQueuePlanReplayAdmission {
                admission,
                claim,
                fifo_order,
                restored_reservation,
                replaces_missing_payload,
            });
        }
        let next_fifo_ordinal = fifo_orders
            .values()
            .map(|order| order.ordinal)
            .max()
            .unwrap_or(0)
            .checked_add(1)
            .unwrap_or(0);
        if final_fifo.len() > self.tx_hashes.capacity() {
            return Err(std::io::Error::new(
                std::io::ErrorKind::OutOfMemory,
                "queue-plan journal replay exceeds FIFO capacity",
            ));
        }
        final_fifo.sort_unstable_by_key(|hash| {
            fifo_orders
                .get(hash)
                .expect("preflighted FIFO member must have an exact order")
                .ordinal
        });
        summary.replayed = admissions.len();
        Ok(PreparedQueuePlanReplay {
            summary,
            terminal_removals,
            admissions,
            final_fifo,
            next_fifo_ordinal,
            fee_reservations: projected_fee_reservations,
            per_user_increments,
        })
    }

    #[cfg_attr(not(feature = "telemetry"), allow(unused_variables))]
    fn apply_plan_journal_replay_locked(
        &self,
        replay: PreparedQueuePlanReplay,
    ) -> (
        QueuePlanJournalReplaySummary,
        Vec<QueueAdmissionNotification>,
    ) {
        let PreparedQueuePlanReplay {
            summary,
            terminal_removals: _,
            admissions,
            final_fifo,
            next_fifo_ordinal,
            fee_reservations,
            per_user_increments,
        } = replay;
        *self.fee_admission_reservations.lock() = fee_reservations;
        *self.next_fifo_ordinal.lock() = next_fifo_ordinal;

        let mut notifications = Vec::with_capacity(admissions.len());
        for replayed in admissions {
            let PreparedQueuePlanReplayAdmission {
                admission,
                claim,
                fifo_order,
                restored_reservation,
                replaces_missing_payload,
            } = replayed;
            let PreparedQueueAdmission {
                checked,
                hash,
                routing_decision,
                routing_plan,
                encoded_len,
                proposal_gas_cost,
                enqueued_at_ms,
                admission_context,
                global_admission_identity,
                expected_journal_record_digest: _,
                replayed_journal_record_digest,
                fee_reservation: _,
                #[cfg(feature = "telemetry")]
                pending_teu,
            } = admission;
            debug_assert_eq!(claim.routing_plan, routing_plan);
            debug_assert_eq!(claim.enqueue_timestamp_ms, enqueued_at_ms);
            debug_assert_eq!(
                replayed_journal_record_digest,
                Some(claim.journal_record_digest)
            );
            debug_assert_eq!(restored_reservation, replaces_missing_payload);

            let lane_id = routing_decision.lane_id;
            let dataspace_id = routing_decision.dataspace_id;
            let authority = checked.as_ref().authority_opt().cloned();
            let tx_arc = Arc::new(checked);
            self.fifo_order_by_hash.insert(hash, fifo_order);
            self.txs.insert(hash, Arc::clone(&tx_arc));
            self.track_active_transaction();
            self.routing_decisions.insert(hash, routing_decision);
            self.routing_plans.insert(hash, routing_plan.clone());
            self.record_routing_plan_in_ledger(hash, routing_plan.clone());
            self.tx_enqueued_at_ms.insert(hash, enqueued_at_ms);
            self.insert_tx_encoded_len(hash, encoded_len);
            self.tx_gas_cost.insert(hash, proposal_gas_cost);
            self.durable_plan_claims.insert(hash, claim.clone());
            self.track_expiry_hash(hash);
            #[cfg(feature = "telemetry")]
            self.record_teu_enqueue_locked(
                hash,
                TxTeuInfo {
                    lane_id,
                    dataspace_id,
                    teu: pending_teu,
                },
            );
            if !restored_reservation {
                notifications.push(QueueAdmissionNotification {
                    hash,
                    entrypoint_hash: claim.entrypoint_hash,
                    lane_id,
                    dataspace_id,
                    enqueue_timestamp_ms: enqueued_at_ms,
                    journal_record_digest: Some(claim.journal_record_digest),
                    routing_plan,
                    admission_context,
                    global_admission_identity,
                    signed_transaction_hash: claim.signed_transaction_hash,
                });
            }
            let _ = authority;
        }
        self.apply_per_user_tx_count_increments(per_user_increments);
        {
            let mut store = self.lane_reservations.lock();
            self.reconcile_missing_reservation_payloads_locked(&mut store);
        }
        self.replace_fifo_locked(&final_fifo);
        (summary, notifications)
    }

    /// Replay live pending queue-plan journal records against the current state.
    ///
    /// A still-active record is requeued with its exact original routing plan and durable claim.
    /// Ordinary height, validator-roster, and current routing-policy advancement therefore cannot
    /// mutate acknowledged ownership. If the recorded route was retired or any recorded lane ID
    /// now denotes a different incarnation, startup fails with the record retained; delayed work
    /// from an earlier generation is never rebound into a recreated lane.
    ///
    /// Only semantically terminal records (committed or expired) are tombstoned. Any malformed or
    /// unverifiable routing, context, stateless-validation, admission, or durability result leaves
    /// the live record intact and aborts startup.
    ///
    /// # Errors
    /// Returns journal replay I/O or frame decode errors.
    pub fn replay_plan_journal(
        &self,
        state: &State,
    ) -> std::io::Result<QueuePlanJournalReplaySummary> {
        #[cfg(feature = "telemetry")]
        let telemetry_handle = state.metrics();
        #[cfg(feature = "telemetry")]
        let backpressure_telemetry: Option<&StateTelemetry> = Some(telemetry_handle);
        #[cfg(not(feature = "telemetry"))]
        let backpressure_telemetry: Option<&StateTelemetry> = None;
        let plan_journal_install_guard = self.plan_journal_install_lock.lock();
        let reservation_transition_guard = self.lane_reservation_transition_lock.lock();
        let lifecycle_guard = state.lock_lane_lifecycle_work_admission();
        let generation_before = state.state_view_generation();
        if generation_before % 2 != 0 {
            return Err(std::io::Error::new(
                std::io::ErrorKind::WouldBlock,
                "queue-plan journal replay observed an in-progress State generation",
            ));
        }
        let state_view = state.view();
        let replay_state_generation = state.state_view_generation();
        if replay_state_generation != generation_before || replay_state_generation % 2 != 0 {
            return Err(std::io::Error::new(
                std::io::ErrorKind::WouldBlock,
                "queue-plan journal replay could not bind one stable State generation",
            ));
        }
        if self.plan_journal_installed.load(Ordering::Acquire) {
            let queue_guard = self.push_remove_lock.lock();
            self.ensure_plan_journal_replay_startup_shape_locked()?;
            drop(queue_guard);
        }
        self.sync_nexus_routing_with_view(&state_view);

        // Startup replay is one publication transition. The lifecycle guard binds the route
        // generation, the reservation transition guard freezes durable lane owners, and the queue
        // lock excludes every in-memory owner/index mutation until all records validate.
        let mut journal_guard = self.plan_journal.lock();
        let Some(journal) = journal_guard.as_mut() else {
            return Ok(QueuePlanJournalReplaySummary::default());
        };
        let queue_guard = self.push_remove_lock.lock();
        let records = journal.prepare_replay()?.into_verified_records()?;
        let expected_record_claims = records
            .iter()
            .map(|record| {
                record.claim_digest().map(|claim_digest| {
                    (record.entrypoint_hash, record.plan_digest(), claim_digest)
                })
            })
            .collect::<Result<Vec<_>, _>>()
            .map_err(|error| {
                std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    format!(
                        "queue-plan journal replay could not bind its verified record set: {error}"
                    ),
                )
            })?;
        let prepared = self.prepare_plan_journal_replay_locked(
            records,
            state,
            &state_view,
            #[cfg(feature = "telemetry")]
            telemetry_handle,
        )?;
        if state.state_view_generation() != replay_state_generation {
            return Err(std::io::Error::new(
                std::io::ErrorKind::WouldBlock,
                "queue-plan journal replay State generation changed before publication",
            ));
        }

        // Re-open and authenticate the complete live set immediately before the durability and
        // visibility boundary. The journal mutex excludes trusted writers; this second bounded
        // comparison also fails closed on same-path external replacement or content drift.
        let observed_record_claims = journal
            .prepare_replay()?
            .into_verified_records()?
            .iter()
            .map(|record| {
                record.claim_digest().map(|claim_digest| {
                    (
                        record.entrypoint_hash,
                        record.plan_digest(),
                        claim_digest,
                    )
                })
            })
            .collect::<Result<Vec<_>, _>>()
            .map_err(|error| {
                std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    format!(
                        "queue-plan journal replay could not rebind its verified record set: {error}"
                    ),
                )
            })?;
        if observed_record_claims != expected_record_claims {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "queue-plan journal live record set changed before atomic publication",
            ));
        }

        let terminal_removals = prepared.terminal_removals.clone();
        if !terminal_removals.is_empty() {
            match journal.remove_all_live_exact_atomic_strict_durable(&terminal_removals) {
                Ok(()) => {}
                Err(error) => {
                    drop(journal_guard);
                    drop(queue_guard);
                    drop(reservation_transition_guard);
                    drop(state_view);
                    drop(lifecycle_guard);
                    drop(plan_journal_install_guard);
                    self.mark_plan_journal_durability_fault(&error, backpressure_telemetry);
                    return Err(error);
                }
            }
        }
        let (summary, notifications) = self.apply_plan_journal_replay_locked(prepared);
        drop(journal_guard);
        drop(queue_guard);
        drop(reservation_transition_guard);
        drop(state_view);
        drop(lifecycle_guard);
        drop(plan_journal_install_guard);
        #[cfg(feature = "telemetry")]
        {
            let dirty_lanes = notifications
                .iter()
                .map(|notification| notification.lane_id)
                .collect::<BTreeSet<_>>();
            let dirty_dataspaces = notifications
                .iter()
                .map(|notification| (notification.lane_id, notification.dataspace_id))
                .collect::<BTreeSet<_>>();
            self.publish_teu_backlog_metric_keys(
                backpressure_telemetry,
                dirty_lanes.into_iter(),
                dirty_dataspaces.into_iter(),
            );
        }
        self.publish_admission_notifications(&notifications);
        self.publish_backpressure_state(self.active_len(), backpressure_telemetry);
        status::set_tx_queue_pressure(self.pressure_snapshot());
        Ok(summary)
    }

    fn record_plan_journal_put_durable(
        &self,
        tx: &AcceptedTransaction<'_>,
        routing_plan: &RoutingPlan,
        admission_context: &QueuePlanAdmissionContextV2,
        enqueue_timestamp_ms: u64,
        global_admission_identity: Option<&QueuePlanGlobalAdmissionIdentityV2>,
        expected_record_digest: Option<Hash>,
        required: bool,
    ) -> Result<Option<Hash>, (std::io::Error, bool)> {
        let mut guard = self.plan_journal.lock();
        let Some(journal) = guard.as_mut() else {
            if !required {
                return Ok(None);
            }
            return Err((
                std::io::Error::new(
                    std::io::ErrorKind::NotConnected,
                    "queue plan journal startup is incomplete",
                ),
                false,
            ));
        };
        let record = QueuePlanJournalRecordV4::new(
            tx.entrypoint().clone(),
            routing_plan.clone(),
            admission_context.clone(),
            enqueue_timestamp_ms,
            global_admission_identity.cloned(),
        );
        let record_digest = record.claim_digest().map_err(|error| {
            (
                std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    format!("failed to encode queue plan journal admission claim: {error}"),
                ),
                false,
            )
        })?;
        if expected_record_digest.is_some_and(|expected| expected != record_digest) {
            return Err((
                std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    "queue plan journal record differs from the ingress-bound exact claim",
                ),
                false,
            ));
        }
        if let Err(error) = journal.replace_strict_durable(record) {
            let indeterminate = error.is_indeterminate();
            let journal_faulted = error.journal_faulted();
            let error = error.into_source();
            drop(guard);
            if journal_faulted {
                self.mark_plan_journal_durability_fault(&error, None);
            }
            return Err((error, indeterminate));
        }
        Ok(Some(record_digest))
    }

    #[cfg(test)]
    fn inject_plan_journal_fault(&self, fault: QueuePlanJournalTestFault) {
        self.plan_journal
            .lock()
            .as_ref()
            .expect("queue plan journal must be installed before fault injection")
            .inject_fault(fault);
    }

    #[cfg(test)]
    fn inject_plan_journal_fault_script(
        &self,
        faults: impl IntoIterator<Item = QueuePlanJournalTestFault>,
    ) {
        self.plan_journal
            .lock()
            .as_ref()
            .expect("queue plan journal must be installed before fault injection")
            .inject_fault_script(faults);
    }

    fn record_plan_journal_remove(&self, removal: QueuePlanJournalRemoval) {
        let flush = self.record_plan_journal_removes_deferred(vec![removal]);
        self.flush_plan_journal_deferred(flush);
    }

    /// Force-sync one exact losing global-admission tombstone without the queue mutation lock.
    fn tombstone_conflicting_global_admission(
        &self,
        binding: &crate::torii_proxy::QueuePlanAdmissionBindingV2,
    ) -> Result<(), LaneQueueReservationError> {
        let removal = {
            let mut guard = self.plan_journal.lock();
            let journal = guard
                .as_mut()
                .ok_or(LaneQueueReservationError::JournalNotInstalled)?;
            match journal.remove_exact_strict_durable(
                binding.entrypoint_hash.clone(),
                binding.routing_plan_digest,
                binding.journal_record_digest,
            ) {
                Ok(removal) => removal,
                Err(error) => {
                    drop(guard);
                    self.mark_plan_journal_durability_fault(&error, None);
                    return Err(LaneQueueReservationError::Journal(error));
                }
            }
        };
        if removal != QueuePlanJournalExactRemoveResult::Removed {
            let error = std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "losing QueuePlan admission has live queue ownership without an exact journal record",
            );
            self.mark_plan_journal_durability_fault(&error, None);
            return Err(LaneQueueReservationError::Journal(error));
        }
        Ok(())
    }

    /// Remove an already tombstoned losing admission from the in-memory queue.
    ///
    /// The caller holds `push_remove_lock` and the hash's durability transition.
    fn finalize_conflicting_global_admission_locked(
        &self,
        hash: SignedTxHash,
        transaction: &Arc<CheckedTransaction<'static>>,
        routing_plan: &RoutingPlan,
        binding: &crate::torii_proxy::QueuePlanAdmissionBindingV2,
    ) -> Result<(), LaneQueueReservationError> {
        if transaction.as_accepted().hash_as_entrypoint() != binding.entrypoint_hash
            || routing_plan.digest() != binding.routing_plan_digest
        {
            return Err(LaneQueueReservationError::InvalidIdentity(
                "conflicting QueuePlan admission rejection changed transaction or routing identity"
                    .to_owned(),
            ));
        }
        self.durable_plan_claims.remove(&hash);
        self.remove_hashes_from_fifo_locked(&HashSet::from([hash]));
        self.remove_transaction_locked(transaction, routing_plan, None);
        self.removed_hashes.insert(hash, ());
        Ok(())
    }

    /// Durably release queue ownership for one exact authenticated losing admission binding.
    ///
    /// This operation is idempotent and content-bound. It removes the live journal claim,
    /// FIFO entry, and transaction only when the queue still owns the byte-for-byte binding
    /// supplied by the caller. An absent claim or a newer/different binding is left untouched.
    ///
    /// # Errors
    /// Returns an identity or durability error when the binding is malformed or the queue's
    /// live ownership cannot be reconciled with its exact durable journal claim.
    pub fn reject_exact_queue_plan_admission_claim(
        &self,
        binding: &crate::torii_proxy::QueuePlanAdmissionBindingV2,
    ) -> Result<bool, LaneQueueReservationError> {
        binding
            .validate_structure()
            .map_err(LaneQueueReservationError::InvalidIdentity)?;
        let hash = compatibility_queue_hash(binding.entrypoint_hash.clone());
        loop {
            let queue_guard = self.push_remove_lock.lock();
            if self.durability_transition_active(&hash) {
                drop(queue_guard);
                self.wait_for_durability_transitions(&[hash]);
                continue;
            }
            let Some(indexed_claim) = self
                .durable_plan_claims
                .get(&hash)
                .map(|claim| claim.value().clone())
            else {
                if self.txs.contains_key(&hash) {
                    let error = std::io::Error::new(
                        std::io::ErrorKind::InvalidData,
                        "queue transaction has no durable QueuePlan admission claim during exact rejection",
                    );
                    self.mark_plan_journal_durability_fault(&error, None);
                    return Err(LaneQueueReservationError::Journal(error));
                }
                return Ok(false);
            };
            let indexed_binding = indexed_claim
                .global_admission_binding()
                .map_err(LaneQueueReservationError::InvalidIdentity)?;
            if &indexed_binding != binding {
                // A delayed losing certificate must not delete a later admission for the same
                // entrypoint, including an ABA replacement with the same routing-plan digest.
                return Ok(false);
            }
            let transaction = self
                .txs
                .get(&hash)
                .map(|entry| Arc::clone(entry.value()))
                .ok_or_else(|| {
                    LaneQueueReservationError::InvalidIdentity(
                        "durable QueuePlan admission claim has no live queue transaction"
                            .to_owned(),
                    )
                })?;
            let transition = self
                .begin_durability_transition_locked([hash])
                .expect("active exact rejection was checked under the queue lock");
            drop(queue_guard);

            self.tombstone_conflicting_global_admission(binding)?;

            let queue_guard = self.push_remove_lock.lock();
            self.finalize_conflicting_global_admission_locked(
                hash,
                &transaction,
                &indexed_claim.routing_plan,
                binding,
            )?;
            drop(transition);
            drop(queue_guard);
            return Ok(true);
        }
    }

    /// Append and force-sync one exact pending-plan tombstone for reservation commit ordering.
    ///
    /// Reservation commit barriers are forgotten only after this succeeds. This deliberately
    /// forces durability even when the ordinary pending-plan journal was configured for deferred
    /// writes, because otherwise a crash could resurrect a transaction already owned by a lane.
    fn remove_plan_journal_for_reservation_commit(
        &self,
        key: &LaneQueueReservationKeyV2,
    ) -> std::io::Result<PlanJournalDurability> {
        let hash = key.signed_transaction_hash;
        let mut guard = self.plan_journal.lock();
        let Some(journal) = guard.as_mut() else {
            return Ok(PlanJournalDurability::StartupPending);
        };

        let indexed_claim = self
            .durable_plan_claims
            .get(&hash)
            .map(|claim| claim.value().clone());
        if let Some(claim) = indexed_claim.as_ref() {
            let indexed_binding = match claim.global_admission_binding() {
                Ok(binding) => binding,
                Err(reason) => {
                    let error = std::io::Error::new(std::io::ErrorKind::InvalidData, reason);
                    drop(guard);
                    self.mark_plan_journal_durability_fault(&error, None);
                    return Err(error);
                }
            };
            if let Err(reason) = indexed_binding.validate_for_lane_reservation_commit(key) {
                let error = std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    format!(
                        "reservation commit identity conflicts with the indexed durable queue-plan claim: {reason}"
                    ),
                );
                drop(guard);
                self.mark_plan_journal_durability_fault(&error, None);
                return Err(error);
            }
        }
        if self.txs.contains_key(&hash) && indexed_claim.is_none() {
            let error = std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "reservation commit found an in-memory transaction without its durable queue-plan claim",
            );
            drop(guard);
            self.mark_plan_journal_durability_fault(&error, None);
            return Err(error);
        }

        let removal_result = if let Some(claim) = indexed_claim.as_ref() {
            journal.remove_exact_strict_durable(
                key.entrypoint_hash,
                key.routing_plan_digest,
                claim.journal_record_digest,
            )
        } else {
            // After a crash, the reservation Commit frame is replayed before pending-plan
            // payloads by construction. Reconstruct the exact globally certified binding from
            // the live plan record itself so startup can durably tombstone it without first
            // resurrecting a transaction that the lane already committed.
            journal.remove_exact_global_admission_binding_strict_durable(key)
        };
        let removal = match removal_result {
            Ok(removal) => removal,
            Err(error) => {
                drop(guard);
                self.mark_plan_journal_durability_fault(&error, None);
                return Err(error);
            }
        };
        if removal == QueuePlanJournalExactRemoveResult::AlreadyAbsent
            && (indexed_claim.is_some() || self.txs.contains_key(&hash))
        {
            let error = std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "reservation commit journal tombstone is absent while in-memory ownership remains live",
            );
            drop(guard);
            self.mark_plan_journal_durability_fault(&error, None);
            return Err(error);
        }
        if removal == QueuePlanJournalExactRemoveResult::Removed {
            self.durable_plan_claims.remove(&hash);
        }
        Ok(match removal {
            QueuePlanJournalExactRemoveResult::Removed => PlanJournalDurability::SyncedNew,
            QueuePlanJournalExactRemoveResult::AlreadyAbsent => {
                PlanJournalDurability::SyncedExisting
            }
        })
    }

    fn record_plan_journal_removes_deferred(
        &self,
        removals: Vec<QueuePlanJournalRemoval>,
    ) -> DeferredQueuePlanJournalFlush {
        if removals.is_empty() {
            return DeferredQueuePlanJournalFlush::default();
        }
        let removed = removals.len();
        let mut guard = self.plan_journal.lock();
        let Some(journal) = guard.as_mut() else {
            return DeferredQueuePlanJournalFlush::default();
        };
        match journal.remove_many_deferred_flush(removals) {
            Ok(flush) => DeferredQueuePlanJournalFlush(flush),
            Err(error) => {
                warn!(%error, removed, "failed to append queue plan journal removes");
                drop(guard);
                self.mark_plan_journal_durability_fault(&error, None);
                DeferredQueuePlanJournalFlush::default()
            }
        }
    }

    fn flush_plan_journal_deferred(&self, flush: DeferredQueuePlanJournalFlush) {
        if !flush.is_needed() {
            return;
        }
        let mut guard = self.plan_journal.lock();
        let Some(journal) = guard.as_mut() else {
            return;
        };
        let result = (|| {
            if flush.0.sync_data() {
                journal.sync_data_verified()?;
            }
            if flush.0.compact() {
                journal.compact_if_needed()?;
            }
            Ok::<(), std::io::Error>(())
        })();
        if let Err(error) = result {
            warn!(%error, "failed to durably flush queue plan journal");
            drop(guard);
            self.mark_plan_journal_durability_fault(&error, None);
        }
    }

    fn signed_executable_proposal_gas_cost(
        signed: &iroha_data_model::transaction::SignedTransaction,
    ) -> Result<u64, ProposalGasCostError> {
        let executable = signed.instructions();
        if executable.requires_transaction_gas_limit() {
            return iroha_data_model::transaction::require_transaction_gas_limit(
                signed.fee_payment_intent(),
            )
            .map_err(|_| ProposalGasCostError::MissingSignedGasLimit);
        }

        match executable {
            Executable::Instructions(batch) => Ok(gas::meter_instructions(batch.as_ref())),
            Executable::Batch(items) => {
                let instructions = items
                    .iter()
                    .filter_map(|item| match item {
                        ExecutableBatchItem::Instruction(instruction) => Some(instruction.clone()),
                        ExecutableBatchItem::ContractCall(_) => None,
                    })
                    .collect::<Vec<_>>();
                Ok(gas::meter_instructions(&instructions))
            }
            Executable::ContractCall(_) | Executable::Ivm(_) | Executable::IvmProved(_) => {
                Err(ProposalGasCostError::MissingSignedGasLimit)
            }
        }
    }

    /// Derive the deterministic upper bound charged to proposal gas selection.
    ///
    /// Runtime-dependent executables are charged their signature-bound gas limit. Native
    /// instruction executables are charged the deterministic instruction meter, while system
    /// entrypoints use their dedicated fixed accounting.
    ///
    /// # Errors
    ///
    /// Returns an error when an accepted runtime-dependent executable has no signed gas limit or
    /// when a private entrypoint cannot be decoded into its metered instruction.
    pub(crate) fn compute_proposal_gas_cost(
        tx: &AcceptedTransaction<'_>,
    ) -> Result<u64, ProposalGasCostError> {
        match tx.entrypoint() {
            iroha_data_model::transaction::TransactionEntrypoint::External(signed) => {
                Self::signed_executable_proposal_gas_cost(signed)
            }
            iroha_data_model::transaction::TransactionEntrypoint::SealedCommitment(_) => {
                Ok(gas::meter_sealed_transaction_commitment(tx.encoded_len()))
            }
            iroha_data_model::transaction::TransactionEntrypoint::SealedReveal(reveal) => {
                Self::signed_executable_proposal_gas_cost(reveal.signed_transaction())
            }
            iroha_data_model::transaction::TransactionEntrypoint::PrivateKaigi(private) => {
                crate::smartcontracts::isi::kaigi::private_instruction_box(private)
                    .map(|instruction| gas::meter_instruction(&instruction))
                    .map_err(|error| ProposalGasCostError::InvalidPrivateKaigi {
                        reason: error.to_string(),
                    })
            }
            iroha_data_model::transaction::TransactionEntrypoint::Time(_) => Ok(0),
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
    ) -> Result<Vec<iroha_data_model::domain::DomainId>, Error> {
        extract_directory_authority_domains(world, authority, now_ms).map_err(|err| {
            Error::LaneComplianceDenied {
                alias: lane_alias.to_string(),
                reason: format!("authority alias domain resolution failed: {err}"),
            }
        })
    }

    /// Install governance manifests for Nexus lanes (idempotent).
    pub fn install_lane_manifests(&self, manifests: &LaneManifestRegistryHandle) {
        let _ = self.replace_lane_manifests(manifests, false, None);
    }

    /// Install one manifest snapshot into state and queue while ingress is paused.
    pub fn install_lane_manifests_with_state(
        &self,
        manifests: &LaneManifestRegistryHandle,
        state: &State,
    ) {
        let _ = self.replace_lane_manifests(manifests, false, Some(state));
    }

    fn install_lane_manifests_if_consensus_compatible(
        &self,
        manifests: &LaneManifestRegistryHandle,
    ) -> bool {
        self.replace_lane_manifests(manifests, true, None)
    }

    fn install_lane_manifests_with_state_if_consensus_compatible(
        &self,
        manifests: &LaneManifestRegistryHandle,
        state: &State,
    ) -> bool {
        self.replace_lane_manifests(manifests, true, Some(state))
    }

    fn replace_lane_manifests(
        &self,
        manifests: &LaneManifestRegistryHandle,
        require_consensus_compatibility: bool,
        state: Option<&State>,
    ) -> bool {
        // Admission holds a read guard while checking manifest semantics. Keep
        // this write guard across the state-side install so no transaction can
        // observe a queue/state split generation.
        let mut guard = self.lane_manifests.write();
        if require_consensus_compatibility {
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
        }
        let previous_missing = guard.missing_aliases();
        if let Some(state) = state {
            state.install_lane_manifests(manifests);
        }
        *guard = Arc::clone(manifests);
        drop(guard);

        let current_missing = manifests.missing_aliases();
        for alias in current_missing.difference(&previous_missing) {
            iroha_logger::warn!(
                lane = alias,
                "governance manifest missing; lane is sealed until a manifest is installed"
            );
        }
        for alias in previous_missing.difference(&current_missing) {
            iroha_logger::info!(lane = alias, "governance manifest loaded");
        }

        let statuses_snapshot = manifests.statuses();
        status::update_lane_governance_from_statuses(&statuses_snapshot);
        let mut privacy_guard = self.lane_privacy_registry.write();
        *privacy_guard = Arc::new(LanePrivacyRegistry::from_statuses(&statuses_snapshot));
        true
    }

    /// Snapshot of lane privacy commitments derived from manifests.
    #[must_use]
    pub fn lane_privacy_registry(&self) -> LanePrivacyRegistryHandle {
        self.lane_privacy_registry.read().clone()
    }

    /// Background task that reloads lane manifests on the configured schedule.
    pub async fn watch_lane_manifests_task(
        self: Arc<Self>,
        telemetry: Option<StateTelemetry>,
        governance: Arc<GovernanceCatalog>,
        registry_cfg: LaneRegistry,
        state: Option<Arc<State>>,
    ) {
        let lane_catalog = self.lane_catalog.read().clone();
        let source_snapshot = Arc::new(LaneManifestSourceSnapshot::load(&registry_cfg));
        let initial = Arc::new(source_snapshot.bind(&lane_catalog, &governance));
        if let Err(err) = initial.validate_active_coverage() {
            iroha_logger::warn!(
                reason = %err,
                "refusing to install incomplete initial lane-manifest snapshot"
            );
            return;
        }
        let initial_applied = if let Some(state_handle) = state.as_ref() {
            self.install_lane_manifests_with_state_if_consensus_compatible(&initial, state_handle)
        } else {
            self.install_lane_manifests_if_consensus_compatible(&initial)
        };
        if initial_applied {
            if let Some(telemetry_handle) = telemetry.as_ref() {
                telemetry_handle.set_lane_manifest_registry(Arc::clone(&initial));
            }
        }

        if registry_cfg.poll_interval.is_zero() {
            return;
        }

        let mut ticker = interval(registry_cfg.poll_interval);
        ticker.set_missed_tick_behavior(MissedTickBehavior::Skip);
        loop {
            ticker.tick().await;
            let lane_catalog = self.lane_catalog.read().clone();
            let source_snapshot = Arc::new(LaneManifestSourceSnapshot::load(&registry_cfg));
            let registry = Arc::new(source_snapshot.bind(&lane_catalog, &governance));
            if let Err(err) = registry.validate_active_coverage() {
                iroha_logger::warn!(
                    reason = %err,
                    "refusing lane-manifest hot reload without exact active-lane coverage"
                );
                continue;
            }
            let applied = if let Some(state_handle) = state.as_ref() {
                self.install_lane_manifests_with_state_if_consensus_compatible(
                    &registry,
                    state_handle,
                )
            } else {
                self.install_lane_manifests_if_consensus_compatible(&registry)
            };
            if !applied {
                continue;
            }
            if let Some(telemetry_handle) = telemetry.as_ref() {
                telemetry_handle.set_lane_manifest_registry(Arc::clone(&registry));
            }
        }
    }

    fn ensure_lane_governance(&self, lane_id: LaneId) -> Result<(), GovernanceGuardError> {
        let guard = self.lane_manifests.read();
        guard.ensure_lane_ready(lane_id)
    }

    fn enforcement_error(alias: &str, reason: impl Into<String>) -> Error {
        Error::GovernanceNotPermitted {
            alias: alias.to_string(),
            reason: reason.into(),
        }
    }

    fn enforce_manifest_quorum(
        alias: &str,
        rules: &GovernanceRules,
        tx: &CheckedTransaction<'_>,
    ) -> Result<(), Error> {
        if let Executable::Instructions(instructions) = tx.as_ref().as_ref().instructions()
            && instructions_allow_multisig_envelope_authority(instructions)
        {
            return Ok(());
        }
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
                .downcast_ref::<ProposeRuntimeUpgrade>()
                .is_some()
                || instruction
                    .as_any()
                    .downcast_ref::<ActivateRuntimeUpgrade>()
                    .is_some()
                || instruction
                    .as_any()
                    .downcast_ref::<CancelRuntimeUpgrade>()
                    .is_some()
        };
        match tx.as_ref().as_ref().instructions() {
            Executable::Instructions(instructions) => instructions.iter().any(contains),
            Executable::Batch(items) => items.iter().any(|item| match item {
                ExecutableBatchItem::Instruction(instruction) => contains(instruction),
                ExecutableBatchItem::ContractCall(_) => false,
            }),
            Executable::ContractCall(_) | Executable::Ivm(_) | Executable::IvmProved(_) => false,
        }
    }

    fn tx_touches_manifest_protected_namespace_surface(tx: &CheckedTransaction<'_>) -> bool {
        let signed = tx.as_ref().as_ref();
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
                        if any.is::<RegisterSmartContractCode>()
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
                                if any.is::<RegisterSmartContractCode>()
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
        let entries = raw.try_into_any_norito::<Vec<String>>().map_err(|_| {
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

        let signed = tx.as_ref().as_ref();
        let metadata = signed.metadata();
        let metadata_governance_contract_address = metadata
            .get(&*GOV_CONTRACT_ADDRESS_METADATA_KEY)
            .map(|value| {
                let raw = value.try_into_any_norito::<String>().map_err(|_| {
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
                let raw = value.try_into_any_norito::<String>().map_err(|_| {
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
                            any.is::<RegisterSmartContractCode>()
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
                                if any.is::<RegisterSmartContractCode>()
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
        let signed = tx.as_ref().as_ref();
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
            let metadata = signed.metadata();
            let Some(raw_value) = metadata.get(key) else {
                return Err(Self::enforcement_error(
                    alias,
                    format!("runtime upgrade hook requires metadata `{}`", key.as_ref()),
                ));
            };
            let value = raw_value.try_into_any_norito::<String>().map_err(|_| {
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
        let router: Arc<dyn LaneRouter> = Arc::new(SingleLaneRouter::new());
        let lane_catalog = Arc::new(LaneCatalog::default());
        let dataspace_catalog = Arc::new(DataSpaceCatalog::default());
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
            plan_journal_max_bytes,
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
                plan_journal_max_bytes,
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
            plan_journal_max_bytes,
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
                plan_journal_max_bytes,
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
            plan_journal_max_bytes: _,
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
        let lane_privacy_registry = Arc::new(LanePrivacyRegistry::from_manifest_registry(
            lane_manifests.as_ref(),
        ));
        let queue = {
            let queue = Self {
                events_sender,
                router: RwLock::new(router),
                lane_compliance: RwLock::new(lane_compliance),
                lane_catalog: RwLock::new(Arc::clone(lane_catalog)),
                dataspace_catalog: RwLock::new(Arc::clone(dataspace_catalog)),
                routing_policy: RwLock::new(LaneRoutingPolicy::default()),
                routing_uses_config_router: RwLock::new(false),
                tx_hashes: ArrayQueue::new(capacity.get()),
                txs: DashMap::new(),
                active_count: AtomicUsize::new(0),
                missing_reservation_payload_count: AtomicUsize::new(0),
                removed_hashes: DashMap::new(),
                txs_per_user: DashMap::new(),
                routing_decisions: DashMap::new(),
                routing_plans: DashMap::new(),
                durable_plan_claims: DashMap::new(),
                tx_encoded_len: DashMap::new(),
                tx_gas_cost: DashMap::new(),
                tx_enqueued_at_ms: DashMap::new(),
                queued_tx_enqueued_at_ms: DashMap::new(),
                fifo_order_by_hash: DashMap::new(),
                next_fifo_ordinal: parking_lot::Mutex::new(1),
                queued_age_ring: parking_lot::Mutex::new(VecDeque::new()),
                queued_count: AtomicUsize::new(0),
                plan_journal: parking_lot::Mutex::new(None),
                plan_journal_installed: AtomicBool::new(false),
                plan_journal_install_lock: parking_lot::Mutex::new(()),
                lane_reservations: parking_lot::Mutex::new(LaneQueueReservationStore::default()),
                lane_reservation_journal: parking_lot::Mutex::new(None),
                fee_admission_reservations: parking_lot::Mutex::new(
                    FeeAdmissionReservationStore::default(),
                ),
                plan_journal_durability_fault: AtomicBool::new(false),
                lane_reservation_durability_fault: AtomicBool::new(false),
                accepted_work_validation_fault: AtomicBool::new(false),
                lane_reservation_reconciliation_pending: AtomicBool::new(false),
                global_selection_owners: parking_lot::Mutex::new(BTreeMap::new()),
                next_global_selection_owner: AtomicU64::new(1),
                push_remove_lock: parking_lot::Mutex::new(()),
                durability_transitions: parking_lot::Mutex::new(HashSet::new()),
                durability_transition_done: parking_lot::Condvar::new(),
                lane_reservation_transition_lock: parking_lot::Mutex::new(()),
                #[cfg(test)]
                durability_observer_lock_handoff: parking_lot::Mutex::new(None),
                #[cfg(test)]
                nexus_revalidation_snapshot_handoff: parking_lot::Mutex::new(None),
                #[cfg(test)]
                install_reconciliation_append_fault: parking_lot::Mutex::new(None),
                #[cfg(test)]
                hold_next_lane_reservation_commit_after_barrier: AtomicBool::new(false),
                #[cfg(test)]
                guard_sequence: AtomicU64::new(0),
                inflight_guards: AtomicUsize::new(0),
                selection_attempts: AtomicUsize::new(0),
                capacity,
                capacity_per_user,
                max_retained_bytes,
                retained_bytes: AtomicU64::new(0),
                time_source: TimeSource::new_system(),
                tx_time_to_live: transaction_time_to_live,
                expired_cull_interval,
                expired_cull_batch,
                last_expired_cull_ms: AtomicU64::new(0),
                expiry_ring: parking_lot::Mutex::new(VecDeque::new()),
                expiry_ring_members: DashMap::new(),
                tx_gossip: ArrayQueue::new(capacity.get()),
                backpressure_tx,
                pressure_age_budget_ms: AtomicU64::new(Self::default_pressure_age_budget_ms()),
                sumeragi_wake: OnceLock::new(),
                nexus_limits: RwLock::new(limits),
                #[cfg(feature = "telemetry")]
                tx_teu: DashMap::new(),
                #[cfg(feature = "telemetry")]
                lane_teu_pending: DashMap::new(),
                #[cfg(feature = "telemetry")]
                dataspace_teu_pending: DashMap::new(),
                lane_manifests: parking_lot::RwLock::new(lane_manifests),
                lane_privacy_registry: parking_lot::RwLock::new(lane_privacy_registry),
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
        queue.publish_backpressure_state(0, None);
        queue
    }

    pub(crate) fn set_sumeragi_wake(&self, wake: mpsc::SyncSender<()>) {
        let _ = self.sumeragi_wake.set(wake);
    }

    fn wake_sumeragi(&self) {
        if let Some(wake) = self.sumeragi_wake.get() {
            let _ = wake.try_send(());
        }
    }

    fn global_admission_registry_match_for_hash(
        &self,
        hash: SignedTxHash,
        state_view: &impl StateReadOnly,
    ) -> Result<
        Option<(
            crate::torii_proxy::QueuePlanAdmissionBindingV2,
            QueuePlanAdmissionRegistryMatch,
        )>,
        String,
    > {
        let Some(claim) = self
            .durable_plan_claims
            .get(&hash)
            .map(|claim| claim.value().clone())
        else {
            return Ok(None);
        };
        if claim.global_admission_identity.is_none() {
            return Ok(None);
        }
        let binding = claim.global_admission_binding()?;
        let expected_chain_id_digest =
            crate::torii_proxy::queue_plan_admission_chain_id_digest(state_view.chain_id());
        if binding.chain_id_digest != expected_chain_id_digest {
            return Err("durable QueuePlan admission binding belongs to another chain".to_owned());
        }
        let registry_match = queue_plan_admission_registry_match(
            state_view,
            binding.entrypoint_hash.clone(),
            binding.canonical_hash(),
        )?;
        Ok(Some((binding, registry_match)))
    }

    fn has_globally_bound_durable_claim(&self, hash: SignedTxHash) -> bool {
        self.durable_plan_claims
            .get(&hash)
            .is_some_and(|claim| claim.global_admission_identity.is_some())
    }

    fn is_pending(&self, tx: &CheckedTransaction<'static>, state_view: &StateView) -> bool {
        if self.durability_transition_active(&tx.hash()) {
            return false;
        }
        if tx.is_in_blockchain(state_view) {
            return false;
        }
        if !self.is_expired(tx.as_accepted()) {
            return true;
        }
        let hash = tx.hash();
        match self.global_admission_registry_match_for_hash(hash, state_view) {
            Ok(Some((
                _,
                QueuePlanAdmissionRegistryMatch::Absent | QueuePlanAdmissionRegistryMatch::Exact,
            ))) => true,
            Ok(None | Some((_, QueuePlanAdmissionRegistryMatch::Conflict))) => false,
            Err(reason) => {
                self.mark_accepted_work_validation_fault(
                    hash,
                    "global_candidate_expiry_registry",
                    &reason,
                    None,
                );
                false
            }
        }
    }

    /// Checks if the transaction is waiting longer than its TTL or than the TTL from [`Config`].
    pub fn is_expired(&self, tx: &AcceptedTransaction<'static>) -> bool {
        self.is_expired_at(tx, self.time_source.get_unix_time())
    }

    /// Checks if the transaction is expired at a specific time.
    fn is_expired_at(&self, tx: &AcceptedTransaction<'static>, now: Duration) -> bool {
        let enqueue_timestamp_ms =
            if matches!(tx.entrypoint(), TransactionEntrypoint::SealedCommitment(_)) {
                self.tx_enqueued_at_ms
                    .get(&tx.hash())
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
        if matches!(tx.entrypoint(), TransactionEntrypoint::SealedCommitment(_)) {
            // Sealed commitments have no signed wall-clock creation timestamp. Bound their local
            // queue residence from the admission timestamp instead; reveal-height validation
            // remains the consensus rule after inclusion, but cannot reclaim a commitment that
            // never reaches a block.
            let Some(enqueued_at_ms) = enqueue_timestamp_ms else {
                // A transaction being checked before admission has no queue residence yet.
                return false;
            };
            let now_ms = Self::duration_to_millis(now);
            return now_ms.saturating_sub(enqueued_at_ms)
                > Self::duration_to_millis(self.tx_time_to_live);
        }
        let tx_creation_time = tx.creation_time();
        let time_limit = self.effective_tx_time_to_live(tx);

        now.saturating_sub(tx_creation_time) > time_limit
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

    fn map_nexus_fee_admission_error(err: NexusFeeAdmissionError) -> Error {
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

    fn recheck_external_nexus_fee_admission(
        &self,
        tx: &AcceptedTransaction<'static>,
        world: &impl WorldReadOnly,
        nexus: &Nexus,
        pipeline: &Pipeline,
        next_block_height: u64,
        route_dataspace_id: Option<DataSpaceId>,
    ) -> Result<Option<FeeAdmissionReservation>, Error> {
        let Some(transaction) = tx.external() else {
            return Ok(None);
        };
        let observation_time_ms = self.nexus_fee_admission_observation_time_ms(tx);
        let quote = quote_external_nexus_fee_admission(
            world,
            nexus,
            pipeline,
            transaction,
            observation_time_ms,
            next_block_height,
            route_dataspace_id,
        )
        .map_err(Self::map_nexus_fee_admission_error)?;
        quote
            .map(|quote| {
                Self::fee_admission_reservation_from_quote(
                    world,
                    transaction.authority(),
                    next_block_height,
                    quote,
                )
            })
            .transpose()
    }

    fn fee_admission_reservation_from_quote(
        world: &impl WorldReadOnly,
        beneficiary: &AccountId,
        next_block_height: u64,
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
        let revision = world
            .fee_sponsor_program_revisions()
            .get(&FeeSponsorProgramRevisionKey::new(
                program_id.clone(),
                program_revision,
            ))
            .ok_or_else(|| Error::NexusFeeAdmissionConfigInvalid {
                code: FeeRejectionCode::InvalidProgramConfiguration,
                reason: format!(
                    "sponsor program `{program_id}` revision {program_revision} disappeared while preparing its queue reservation"
                ),
            })?;

        let sponsor_charges = sponsored_charge_totals(&charges)?;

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
            };
            asset_charges.insert(source.clone(), amount.clone());
            asset_remaining.insert(source, available_vault);

            let budget = revision
                .asset_budgets
                .iter()
                .find(|budget| budget.asset_definition_id == *asset_definition_id)
                .ok_or_else(|| Error::NexusFeeAdmissionConfigInvalid {
                    code: FeeRejectionCode::InvalidProgramConfiguration,
                    reason: format!(
                        "sponsor program `{program_id}` revision {program_revision} has no budget for `{asset_definition_id}`"
                    ),
                })?;
            let epoch = next_block_height.saturating_sub(1) / budget.epoch_length_blocks.get();
            let windows = [
                (
                    FeeSponsorBudgetWindow::Block(FeeSponsorBlockBudgetWindow {
                        height: next_block_height,
                    }),
                    capacity.block_remaining.clone(),
                ),
                (
                    FeeSponsorBudgetWindow::ProgramEpoch(FeeSponsorProgramEpochBudgetWindow {
                        epoch,
                    }),
                    capacity.program_epoch_remaining.clone(),
                ),
                (
                    FeeSponsorBudgetWindow::BeneficiaryEpoch(
                        FeeSponsorBeneficiaryEpochBudgetWindow {
                            epoch,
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

    /// Returns all pending transactions.
    pub fn all_transactions<'state>(
        &'state self,
        state_view: &'state StateView,
    ) -> impl Iterator<Item = AcceptedTransaction<'static>> + 'state {
        self.txs.iter().filter_map(|tx| {
            let tx_arc = tx.value();
            let tx_ref = tx_arc.as_ref();
            if self.is_pending(tx_ref, state_view) {
                // Deep-clone underlying transaction to preserve queue semantics
                return Some(tx_ref.as_accepted().clone());
            }

            None
        })
    }

    /// Clone at most `max_scan` pending transactions from the stable enqueue
    /// ring without popping queue ownership.
    ///
    /// Sumeragi v2 uses this bounded snapshot so an abandoned candidate cannot
    /// lose transactions through `TransactionGuard` drop semantics. The ring
    /// order is serialized with queue insertion, unlike `DashMap` iteration,
    /// and every inspected slot counts against the explicit scan bound even if
    /// the slot became stale concurrently. The returned lease prevents an
    /// autonomous lane from reserving a cloned transaction until the candidate
    /// has either been locally bound or abandoned.
    pub(crate) fn bounded_pending_snapshot(
        self: &Arc<Self>,
        state_view: &StateView<'_>,
        max_scan: NonZeroUsize,
    ) -> Option<(Vec<AcceptedTransaction<'static>>, GlobalQueueSelectionLease)> {
        if self.lane_reservation_startup_reconciliation_pending() {
            return None;
        }
        // This is the normal Sumeragi v2 proposal path. Keep TTL reclamation reachable even when
        // the legacy destructive pop API is never called.
        let _ = self.cull_expired_entries_if_due();
        if self.transaction_selection_durability_faulted() {
            return None;
        }
        let queue_guard = self.push_remove_lock.lock();
        if self.transaction_selection_durability_faulted()
            || self.lane_reservation_startup_reconciliation_pending()
        {
            return None;
        }
        let live_reservations = self.lane_reservations.lock().live_hashes();
        let mut global_owners = self.global_selection_owners.lock();
        let mut age_ring = self.queued_age_ring.lock();
        if self.transaction_selection_durability_faulted()
            || self.lane_reservation_startup_reconciliation_pending()
        {
            return None;
        }
        let mut remaining_scan = max_scan.get();
        while remaining_scan > 0
            && let Some((hash, enqueued_at_ms)) = age_ring.front().copied()
        {
            let is_current = self
                .queued_tx_enqueued_at_ms
                .get(&hash)
                .is_some_and(|entry| *entry.value() == enqueued_at_ms)
                && !self.removed_hashes.contains_key(&hash);
            if is_current {
                break;
            }
            age_ring.pop_front();
            remaining_scan = remaining_scan.saturating_sub(1);
        }
        if remaining_scan == 0 {
            return Some((
                Vec::new(),
                GlobalQueueSelectionLease {
                    queue: Arc::downgrade(self),
                    owner: 0,
                    hashes: Vec::new(),
                },
            ));
        }
        let mut seen = HashSet::with_capacity(remaining_scan);
        let pending = age_ring
            .iter()
            .take(remaining_scan)
            .filter_map(|(hash, enqueued_at_ms)| {
                let is_current = self
                    .queued_tx_enqueued_at_ms
                    .get(hash)
                    .is_some_and(|entry| *entry.value() == *enqueued_at_ms);
                if !is_current
                    || !seen.insert(*hash)
                    || self.removed_hashes.contains_key(hash)
                    || live_reservations.contains(hash)
                    || global_owners.contains_key(hash)
                {
                    return None;
                }
                let transaction = self.txs.get(hash)?;
                self.is_pending(transaction.value().as_ref(), state_view)
                    .then(|| (*hash, Arc::clone(transaction.value())))
            })
            .collect::<Vec<_>>();
        if pending.is_empty() {
            return Some((
                Vec::new(),
                GlobalQueueSelectionLease {
                    queue: Arc::downgrade(self),
                    owner: 0,
                    hashes: Vec::new(),
                },
            ));
        }
        let hashes = pending.iter().map(|(hash, _)| *hash).collect::<Vec<_>>();
        let owner = match self.next_global_selection_owner.fetch_update(
            Ordering::AcqRel,
            Ordering::Acquire,
            |current| current.checked_add(1),
        ) {
            Ok(owner) if owner != 0 => owner,
            Ok(_) | Err(_) => {
                let hash = hashes[0];
                drop(age_ring);
                drop(global_owners);
                drop(queue_guard);
                self.mark_accepted_work_validation_fault(
                    hash,
                    "global_candidate_selection",
                    "global candidate selection owner identity exhausted",
                    None,
                );
                return None;
            }
        };
        for hash in &hashes {
            if global_owners.insert(*hash, owner).is_some() {
                let reason = "global candidate selection ownership changed under the queue lock";
                for installed in &hashes {
                    if global_owners.get(installed) == Some(&owner) {
                        global_owners.remove(installed);
                    }
                }
                let hash = *hash;
                drop(age_ring);
                drop(global_owners);
                drop(queue_guard);
                self.mark_accepted_work_validation_fault(
                    hash,
                    "global_candidate_selection",
                    reason,
                    None,
                );
                return None;
            }
        }
        // Ownership is now published. Drop every queue lock before deep-cloning payloads so large
        // transactions cannot serialize admission, removal, and independent lane selection.
        drop(age_ring);
        drop(global_owners);
        drop(queue_guard);
        let pending = pending
            .into_iter()
            .map(|(_, transaction)| transaction.as_accepted().clone())
            .collect();
        Some((
            pending,
            GlobalQueueSelectionLease {
                queue: Arc::downgrade(self),
                owner,
                hashes,
            },
        ))
    }

    /// Returns `n` transactions in a batch for gossiping
    pub fn gossip_batch(&self, n: u32, state_view: &StateView) -> Vec<GossipBatchEntry> {
        if self.transaction_selection_durability_faulted()
            || self.lane_reservation_startup_reconciliation_pending()
        {
            return Vec::new();
        }
        #[cfg(feature = "telemetry")]
        let backpressure_telemetry: Option<&StateTelemetry> = Some(state_view.telemetry);
        #[cfg(not(feature = "telemetry"))]
        let backpressure_telemetry: Option<&StateTelemetry> = None;
        self.gossip_batch_inner(
            n,
            |_, tx_ref| {
                if self.is_expired(tx_ref.as_accepted()) {
                    GossipEntryState::Other
                } else if tx_ref.is_in_blockchain(state_view) {
                    GossipEntryState::Committed
                } else {
                    GossipEntryState::Pending
                }
            },
            |hash, tx_ref| self.immutable_queued_routing_plan_with_view(hash, tx_ref, state_view),
            backpressure_telemetry,
        )
    }

    /// Returns `n` transactions in a batch for gossiping from one lifecycle-fenced state view.
    pub fn gossip_batch_with_state(&self, n: u32, state: &State) -> Vec<GossipBatchEntry> {
        if self.transaction_selection_durability_faulted()
            || self.lane_reservation_startup_reconciliation_pending()
        {
            return Vec::new();
        }
        let _lifecycle_guard = state.lock_lane_lifecycle_work_admission();
        let _ = self.sync_nexus_routing_with_state(state);
        let state_view = state.view();
        self.sync_nexus_routing_with_view(&state_view);
        self.gossip_batch(n, &state_view)
    }

    fn gossip_batch_inner<F, R>(
        &self,
        n: u32,
        mut entry_state: F,
        mut resolve_immutable_routing: R,
        backpressure_telemetry: Option<&StateTelemetry>,
    ) -> Vec<GossipBatchEntry>
    where
        F: FnMut(SignedTxHash, &CheckedTransaction<'static>) -> GossipEntryState,
        R: FnMut(
            SignedTxHash,
            &CheckedTransaction<'static>,
        ) -> Result<Option<RoutingPlan>, RoutingResolveError>,
    {
        let mut batch = Vec::with_capacity(n as usize);
        while let Some(hash) = self.tx_gossip.pop() {
            let Some(tx_arc) = self.txs.get(&hash).map(|entry| Arc::clone(entry.value())) else {
                // NOTE: Transaction already in the blockchain
                continue;
            };
            let tx_ref = tx_arc.as_ref();
            match entry_state(hash, tx_ref) {
                GossipEntryState::Pending => {
                    let routing_plan = match resolve_immutable_routing(hash, tx_ref) {
                        Ok(Some(routing_plan)) => routing_plan,
                        Ok(None) => {
                            if let Err(requeue_hash) = self.tx_gossip.push(hash) {
                                warn!(
                                    tx = %requeue_hash,
                                    "failed to restore transitioning queued transaction to gossip backlog"
                                );
                            }
                            break;
                        }
                        Err(err) => {
                            iroha_logger::error!(
                                tx = %hash,
                                reason = %err,
                                reason_label = err.as_label(),
                                "queued transaction failed immutable routing validation before gossip"
                            );
                            if let Err(requeue_hash) = self.tx_gossip.push(hash) {
                                warn!(
                                    tx = %requeue_hash,
                                    "failed to restore immutable queued transaction to gossip backlog"
                                );
                            }
                            self.mark_accepted_work_validation_fault(
                                hash,
                                "gossip_routing",
                                &err,
                                backpressure_telemetry,
                            );
                            break;
                        }
                    };
                    let routing = routing_plan.coordinator_route();
                    let payload = Self::encode_gossip_payload(tx_ref.as_accepted());
                    // Deep clone to produce an owned AcceptedTransaction for gossip
                    batch.push(GossipBatchEntry {
                        tx: tx_ref.as_accepted().clone(),
                        routing,
                        routing_plan,
                        payload,
                    });
                    if batch.len() >= n as usize {
                        break;
                    }
                }
                GossipEntryState::Committed => {
                    drop(tx_arc);
                    self.remove_committed_hashes([hash], backpressure_telemetry);
                }
                GossipEntryState::Other => {}
            }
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

    fn sync_nexus_routing_with_state(&self, state: &State) -> Nexus {
        let nexus = state.nexus_snapshot();
        self.reconfigure_nexus_with_state_if_needed(&nexus, state, self.lane_compliance_engine());
        nexus
    }

    fn sync_nexus_routing_with_view(&self, state_view: &StateView<'_>) {
        let nexus = state_view.nexus();
        if !self.nexus_routing_matches(nexus) {
            self.reconfigure_nexus(nexus, state_view, self.lane_compliance_engine());
        }
    }

    /// Resolve a full routing plan for an inbound gossip transaction with the current state.
    pub(crate) fn route_plan_for_gossip_with_state(
        &self,
        tx: &AcceptedTransaction<'_>,
        state: &State,
    ) -> Result<RoutingPlan, RoutingResolveError> {
        self.route_plan_with_state(tx, state)
    }

    fn record_routing_plan_in_ledger(&self, hash: SignedTxHash, plan: RoutingPlan) {
        routing_ledger::record_plan_bounded(hash, plan, self.capacity.get());
    }

    fn prune_durable_plan_claim_index_locked(&self) {
        self.durable_plan_claims
            .retain(|hash, _| self.txs.contains_key(hash));
        debug_assert!(
            self.durable_plan_claims.len() <= self.capacity.get(),
            "durable queue-plan claim index must remain bounded by queue capacity"
        );
    }

    fn durable_plan_claim_context_revalidates_in_view(
        state_view: &impl StateReadOnly,
        routing_plan: &RoutingPlan,
        admission_context: &QueuePlanAdmissionContextV2,
    ) -> bool {
        if admission_context
            .validate_for_routing_plan(routing_plan)
            .is_err()
        {
            return false;
        }
        let current_authority_height = u64::try_from(state_view.height()).unwrap_or(u64::MAX);
        if admission_context.authority_height > current_authority_height {
            return false;
        }
        let exact_predecessor = if admission_context.authority_height == 0 {
            None
        } else {
            let Ok(predecessor_index) =
                usize::try_from(admission_context.authority_height.saturating_sub(1))
            else {
                return false;
            };
            state_view.block_hashes().get(predecessor_index).copied()
        };
        if exact_predecessor != admission_context.predecessor_block_hash {
            return false;
        }
        let Some(current_proposal_height) = current_authority_height.checked_add(1) else {
            return false;
        };
        admission_context.route_incarnations.iter().all(|bound| {
            state_view.lane_incarnation_at_height(bound.leg.route.lane_id, current_proposal_height)
                == Some(bound.lane_incarnation)
        })
    }

    /// Revalidate an indexed strict claim without comparing its historical authority height,
    /// predecessor, or roster to the current admission generation.
    ///
    /// Caller must hold `push_remove_lock`. The exact historical predecessor remains bound and
    /// is checked at its original height, while every route must still use the same active
    /// incarnation at the next proposal height. Current routing policy is deliberately irrelevant
    /// to already-admitted ownership. This permits a lost-response retry after ordinary
    /// height/roster/policy advancement without accepting a lane-ID ABA.
    fn revalidated_durable_plan_claim_retry_locked(
        &self,
        tx: &AcceptedTransaction<'_>,
        state_view: &impl StateReadOnly,
        routing_plan: &RoutingPlan,
        expected_admission_context: &QueuePlanAdmissionContextV2,
    ) -> Result<Option<QueuePlanDurableClaimIndexEntry>, &'static str> {
        let tx_hash = tx.hash();
        let Some(existing) = self.durable_plan_claims.get(&tx_hash) else {
            return Ok(None);
        };
        let exact_match = existing.entrypoint_hash == tx.hash_as_entrypoint()
            && existing.signed_transaction_hash == exact_signed_transaction_hash(tx.entrypoint())
            && &existing.routing_plan == routing_plan
            && &existing.admission_context == expected_admission_context
            && self.txs.contains_key(&tx_hash)
            && self
                .routing_plans
                .get(&tx_hash)
                .is_some_and(|queued| queued.value() == routing_plan);
        if !exact_match {
            return Err(
                "existing durable queue-plan claim conflicts with the exact transaction, plan, or queued admission context",
            );
        }
        if !Self::durable_plan_claim_context_revalidates_in_view(
            state_view,
            routing_plan,
            &existing.admission_context,
        ) {
            return Err(
                "existing durable queue-plan claim no longer matches its predecessor or the active lane incarnation",
            );
        }
        Ok(Some(existing.value().clone()))
    }

    /// Return an existing same-plan claim that may be rebound to the exact current context.
    ///
    /// Caller holds the queue lock and has already verified that `current_context` was captured
    /// under the lifecycle guard for `routing_plan`. The old claim must still authenticate its
    /// original predecessor and every active lane incarnation; only height and authority-roster
    /// generation may advance.
    fn durable_plan_claim_rollover_candidate_locked(
        &self,
        tx: &AcceptedTransaction<'_>,
        state_view: &impl StateReadOnly,
        routing_plan: &RoutingPlan,
        requested_context: &QueuePlanAdmissionContextV2,
        current_context: &QueuePlanAdmissionContextV2,
    ) -> Result<Option<QueuePlanDurableClaimIndexEntry>, &'static str> {
        let tx_hash = tx.hash();
        let Some(existing) = self.durable_plan_claims.get(&tx_hash) else {
            return Ok(None);
        };
        if requested_context != current_context {
            return Err(
                "requested durable queue-plan claim context is neither the existing claim nor the exact current generation",
            );
        }
        let exact_owner = existing.entrypoint_hash == tx.hash_as_entrypoint()
            && existing.signed_transaction_hash == exact_signed_transaction_hash(tx.entrypoint())
            && &existing.routing_plan == routing_plan
            && self.txs.contains_key(&tx_hash)
            && self
                .routing_plans
                .get(&tx_hash)
                .is_some_and(|queued| queued.value() == routing_plan);
        if !exact_owner {
            return Err(
                "existing durable queue-plan claim conflicts with the exact transaction or immutable routing plan",
            );
        }
        if !Self::durable_plan_claim_context_revalidates_in_view(
            state_view,
            routing_plan,
            &existing.admission_context,
        ) {
            return Err(
                "existing durable queue-plan claim no longer matches its predecessor or active lane incarnation",
            );
        }
        Ok(Some(existing.value().clone()))
    }

    fn immutable_queued_routing_plan_in_view(
        &self,
        hash: SignedTxHash,
        tx: &CheckedTransaction<'static>,
        state_view: &impl StateReadOnly,
        nexus: &Nexus,
        committed_height: u64,
    ) -> Result<RoutingPlan, RoutingResolveError> {
        if tx.hash() != hash {
            return Err(RoutingResolveError::StaleRoutingPlan);
        }
        let Some(tracked_entry) = self.txs.get(&hash) else {
            return Err(RoutingResolveError::StaleRoutingPlan);
        };
        let tracked_tx = tracked_entry.value().as_ref().as_accepted();
        if tracked_tx.entrypoint() != tx.as_accepted().entrypoint()
            || tracked_tx.hash_as_entrypoint() != tx.as_accepted().hash_as_entrypoint()
            || exact_signed_transaction_hash(tracked_tx.entrypoint())
                != exact_signed_transaction_hash(tx.as_accepted().entrypoint())
        {
            return Err(RoutingResolveError::StaleRoutingPlan);
        }
        drop(tracked_entry);

        let Some(plan) = self
            .routing_plans
            .get(&hash)
            .map(|entry| entry.value().clone())
        else {
            return Err(RoutingResolveError::StaleRoutingPlan);
        };
        let resolved =
            resolve_routing_plan_for_queue_admission(plan.clone(), nexus, committed_height)?;
        if resolved != plan {
            return Err(RoutingResolveError::StaleRoutingPlan);
        }
        if self
            .routing_decisions
            .get(&hash)
            .is_none_or(|entry| *entry.value() != plan.coordinator_route())
        {
            return Err(RoutingResolveError::StaleRoutingPlan);
        }

        if let Some(claim) = self.durable_plan_claims.get(&hash) {
            let exact_claim = claim.entrypoint_hash == tx.as_accepted().hash_as_entrypoint()
                && claim.signed_transaction_hash
                    == exact_signed_transaction_hash(tx.as_accepted().entrypoint())
                && claim.routing_plan == plan
                && Self::durable_plan_claim_context_revalidates_in_view(
                    state_view,
                    &plan,
                    &claim.admission_context,
                );
            if !exact_claim {
                return Err(RoutingResolveError::StaleRoutingPlan);
            }
        } else if self.plan_journal_installed.load(Ordering::Acquire) {
            // A production queue with an installed journal must never select ownership that lacks
            // the exact durable claim rebuilt or inserted alongside its immutable routing plan.
            return Err(RoutingResolveError::StaleRoutingPlan);
        }

        Ok(plan)
    }

    /// Resolve immutable ownership only while its exact durable state is stable.
    ///
    /// Holding the transition index across validation prevents a plan-claim rollover from
    /// publishing between the availability check and the claim read. `None` is a temporary,
    /// non-faulting unavailability signal; callers must retain or defer the transaction.
    fn immutable_queued_routing_plan_if_available_in_view(
        &self,
        hash: SignedTxHash,
        tx: &CheckedTransaction<'static>,
        state_view: &impl StateReadOnly,
        nexus: &Nexus,
        committed_height: u64,
    ) -> Result<Option<RoutingPlan>, RoutingResolveError> {
        let active = self.durability_transitions.lock();
        if active.contains(&hash) {
            return Ok(None);
        }
        let result = self.immutable_queued_routing_plan_in_view(
            hash,
            tx,
            state_view,
            nexus,
            committed_height,
        );
        drop(active);
        result.map(Some)
    }

    fn immutable_queued_routing_plan_with_view(
        &self,
        hash: SignedTxHash,
        tx: &CheckedTransaction<'static>,
        state_view: &StateView<'_>,
    ) -> Result<Option<RoutingPlan>, RoutingResolveError> {
        self.sync_nexus_routing_with_view(state_view);
        self.immutable_queued_routing_plan_if_available_in_view(
            hash,
            tx,
            state_view,
            state_view.nexus(),
            state_view_height_for_routing(state_view),
        )
    }

    fn exact_plan_journal_removal(
        &self,
        hash: SignedTxHash,
        plan_digest: Hash,
    ) -> Option<QueuePlanJournalRemoval> {
        self.durable_plan_claims.get(&hash).and_then(|claim| {
            (claim.routing_plan.digest() == plan_digest).then(|| {
                (
                    claim.entrypoint_hash.clone(),
                    plan_digest,
                    claim.journal_record_digest,
                )
            })
        })
    }

    fn remove_routing_metadata_plan_first(
        &self,
        hash: SignedTxHash,
    ) -> (
        RoutingDecision,
        Option<RoutingPlan>,
        Option<QueuePlanJournalRemoval>,
    ) {
        let indexed_removal = self.durable_plan_claims.get(&hash).map(|claim| {
            (
                claim.entrypoint_hash.clone(),
                claim.routing_plan.digest(),
                claim.journal_record_digest,
            )
        });
        self.durable_plan_claims.remove(&hash);
        if let Some((_, plan)) = self.routing_plans.remove(&hash) {
            self.routing_decisions.remove(&hash);
            let _ = routing_ledger::take_route(&hash);
            let journal_removal =
                indexed_removal.filter(|(_, plan_digest, _)| *plan_digest == plan.digest());
            return (plan.coordinator_route(), Some(plan), journal_removal);
        }

        if let Some(plan) = routing_ledger::take_plan(&hash) {
            self.routing_decisions.remove(&hash);
            let _ = routing_ledger::take(&hash);
            let journal_removal =
                indexed_removal.filter(|(_, plan_digest, _)| *plan_digest == plan.digest());
            return (plan.coordinator_route(), Some(plan), journal_removal);
        }

        if let Some((_, decision)) = self.routing_decisions.remove(&hash) {
            routing_ledger::discard_if_matches(&hash, decision);
            return (decision, None, indexed_removal);
        }

        (
            routing_ledger::take_route(&hash).unwrap_or_default(),
            None,
            indexed_removal,
        )
    }

    /// Resolve routing for an admitted transaction against the current state.
    ///
    /// This is used by Torii ingress proxying to compute the authoritative lane
    /// before deciding whether the request can be executed locally.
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
    pub fn route_plan_with_state(
        &self,
        tx: &AcceptedTransaction<'_>,
        state: &State,
    ) -> Result<RoutingPlan, RoutingResolveError> {
        let _lifecycle_guard = state.lock_lane_lifecycle_work_admission();
        let _ = self.sync_nexus_routing_with_state(state);
        let state_view = state.view();
        self.sync_nexus_routing_with_view(&state_view);
        let hash = tx.hash();
        if let Some(tracked) = self.txs.get(&hash).map(|entry| Arc::clone(entry.value())) {
            let exact_owner = tracked.as_accepted().entrypoint() == tx.entrypoint()
                && tracked.as_accepted().hash_as_entrypoint() == tx.hash_as_entrypoint()
                && exact_signed_transaction_hash(tracked.as_accepted().entrypoint())
                    == exact_signed_transaction_hash(tx.entrypoint());
            if !exact_owner {
                return Err(RoutingResolveError::StaleRoutingPlan);
            }
            let result = self.immutable_queued_routing_plan_if_available_in_view(
                hash,
                tracked.as_ref(),
                &state_view,
                state_view.nexus(),
                state_view_height_for_routing(&state_view),
            );
            let result = match result {
                Ok(Some(plan)) => Ok(plan),
                Ok(None) => return Err(RoutingResolveError::StaleRoutingPlan),
                Err(error) => Err(error),
            };
            if let Err(error) = result.as_ref() {
                self.mark_accepted_work_validation_fault(hash, "queued_route_lookup", error, None);
            }
            if self.transaction_selection_durability_faulted() {
                return Err(RoutingResolveError::StaleRoutingPlan);
            }
            return result;
        }
        let plan = {
            let router = self.router.read();
            match router.try_route_plan_without_state(tx)? {
                Some(plan) => plan,
                None => router.try_route_plan_with_view(tx, &state_view)?,
            }
        };
        resolve_routing_plan_for_queue_admission(
            plan,
            state_view.nexus(),
            state_view_height_for_routing(&state_view),
        )
    }

    fn queue_plan_admission_context_in_view_at_height(
        state_view: &impl StateReadOnly,
        routing_plan: &RoutingPlan,
        authority_height: u64,
    ) -> Result<QueuePlanAdmissionContextV2, QueuePlanAdmissionContextError> {
        let proposal_height =
            authority_height
                .checked_add(1)
                .ok_or_else(|| RoutingResolveError::InactiveLane {
                    lane_id: routing_plan.coordinator_route().lane_id,
                    dataspace_id: routing_plan.coordinator_route().dataspace_id,
                })?;
        let predecessor_block_hash = if authority_height == 0 {
            None
        } else {
            let predecessor_index =
                usize::try_from(authority_height.saturating_sub(1)).map_err(|_| {
                    QueuePlanAdmissionContextError::MissingPredecessor { authority_height }
                })?;
            Some(
                state_view
                    .block_hashes()
                    .get(predecessor_index)
                    .copied()
                    .ok_or(QueuePlanAdmissionContextError::MissingPredecessor {
                        authority_height,
                    })?,
            )
        };
        ensure_routing_plan_active_at_height(routing_plan, state_view.nexus(), proposal_height)?;
        let mut route_incarnations = Vec::with_capacity(routing_plan.legs().len());
        for leg in routing_plan.legs() {
            let Some(lane_incarnation) =
                state_view.lane_incarnation_at_height(leg.route.lane_id, proposal_height)
            else {
                return Err(RoutingResolveError::InactiveLane {
                    lane_id: leg.route.lane_id,
                    dataspace_id: leg.route.dataspace_id,
                }
                .into());
            };
            let exact_route_active = crate::state::nexus_active_lane_dataspace_at_height(
                leg.route.lane_id,
                state_view.nexus(),
                proposal_height,
            ) == Some(leg.route.dataspace_id);
            if !exact_route_active
                && !route_uses_legacy_default_public_lane(leg.route, state_view.nexus())
            {
                return Err(RoutingResolveError::InactiveLane {
                    lane_id: leg.route.lane_id,
                    dataspace_id: leg.route.dataspace_id,
                }
                .into());
            }
            let validator_set = queue_plan_authoritative_peers_in_view_at_height(
                state_view,
                leg.route,
                proposal_height,
            );
            if validator_set.is_empty() {
                return Err(QueuePlanAdmissionContextError::MissingAuthority {
                    lane_id: leg.route.lane_id,
                    dataspace_id: leg.route.dataspace_id,
                    proposal_height,
                });
            }
            if validator_set.len() > MAX_LANE_CONSENSUS_VALIDATORS {
                return Err(QueuePlanAdmissionContextError::AuthorityBoundExceeded {
                    lane_id: leg.route.lane_id,
                    dataspace_id: leg.route.dataspace_id,
                    validator_count: validator_set.len(),
                    max_validator_count: MAX_LANE_CONSENSUS_VALIDATORS,
                });
            }
            if validator_set.iter().collect::<BTreeSet<_>>().len() != validator_set.len() {
                return Err(QueuePlanAdmissionContextError::DuplicateAuthority {
                    lane_id: leg.route.lane_id,
                    dataspace_id: leg.route.dataspace_id,
                    proposal_height,
                });
            }
            let validator_count = u16::try_from(validator_set.len())
                .expect("bounded lane validator count must fit u16");
            let durability_threshold = u16::try_from(validator_set.len().div_ceil(3))
                .expect("bounded durable attestation threshold must fit u16");
            let validator_set_hash = HashOf::new(&validator_set);
            route_incarnations.push(QueuePlanRouteIncarnationV2 {
                leg,
                lane_incarnation,
                validator_set_hash_version:
                    iroha_data_model::consensus::VALIDATOR_SET_HASH_VERSION_V1,
                validator_set_hash,
                validator_set,
                validator_count,
                durability_threshold,
            });
        }
        let context = QueuePlanAdmissionContextV2 {
            version: QUEUE_PLAN_ADMISSION_CONTEXT_VERSION_V2,
            authority_height,
            proposal_height,
            predecessor_block_hash,
            routing_plan_digest: routing_plan.digest(),
            route_incarnations,
        };
        context
            .validate_for_routing_plan(routing_plan)
            .map_err(|reason| QueuePlanAdmissionContextError::NonCanonical { reason })?;
        Ok(context)
    }

    fn queue_plan_admission_context_in_view(
        state_view: &impl StateReadOnly,
        routing_plan: &RoutingPlan,
    ) -> Result<QueuePlanAdmissionContextV2, QueuePlanAdmissionContextError> {
        let authority_height = u64::try_from(state_view.height()).unwrap_or(u64::MAX);
        Self::queue_plan_admission_context_in_view_at_height(
            state_view,
            routing_plan,
            authority_height,
        )
    }

    /// Capture the exact active route incarnations for a precomputed admission plan.
    ///
    /// The lifecycle admission guard is held while the plan is revalidated against
    /// the current catalogs and while every coordinator/participant incarnation is
    /// read, preventing a mixed-generation context.
    ///
    /// # Errors
    /// Returns a routing error when the plan is malformed, inactive, or no longer
    /// valid at the contiguous next proposal height.
    pub fn plan_admission_context_with_state(
        &self,
        state: &State,
        routing_plan: &RoutingPlan,
    ) -> Result<QueuePlanAdmissionContextV2, QueuePlanAdmissionContextError> {
        let _lifecycle_guard = state.lock_lane_lifecycle_work_admission();
        let state_view = state.view();
        self.sync_nexus_routing_with_view(&state_view);
        let routing_plan = resolve_routing_plan_for_queue_admission(
            routing_plan.clone(),
            state_view.nexus(),
            state_view_height_for_routing(&state_view),
        )?;
        Self::queue_plan_admission_context_in_view(&state_view, &routing_plan)
    }

    /// Sample the queue time source once for a shared global admission binding.
    ///
    /// The returned value must be carried unchanged to every durable authority; authorities must
    /// not replace it with their own local clock sample.
    #[must_use]
    pub fn queue_plan_admission_timestamp_ms(&self) -> u64 {
        Self::duration_to_millis(self.time_source.get_unix_time())
    }

    /// Recover the exact still-owned durable admission claim for a public retry.
    ///
    /// Callers do not supply a plan or context: accepting those mutable inputs would let a lost
    /// response be retried under a newer routing generation. The indexed journal claim is
    /// returned only when the complete transaction identity, queued plan, historical predecessor,
    /// and every currently active lane incarnation still revalidate.
    ///
    /// # Errors
    /// Returns [`RoutingResolveError::StaleRoutingPlan`] when indexed ownership exists but any
    /// exact identity or lifecycle binding has drifted.
    pub fn durable_plan_admission_claim_with_state(
        &self,
        tx: &AcceptedTransaction<'_>,
        state: &State,
    ) -> Result<Option<QueuePlanDurableAdmissionV2>, RoutingResolveError> {
        let _lifecycle_guard = state.lock_lane_lifecycle_work_admission();
        let state_view = state.view();
        self.sync_nexus_routing_with_view(&state_view);
        let hash = tx.hash();
        if state_view.transactions.get(&hash).is_some() {
            return Ok(None);
        }
        let _queue_guard = self.push_remove_lock.lock();
        let Some(claim) = self
            .durable_plan_claims
            .get(&hash)
            .map(|claim| claim.value().clone())
        else {
            return Ok(None);
        };
        let exact_owner = claim.entrypoint_hash == tx.hash_as_entrypoint()
            && claim.signed_transaction_hash == exact_signed_transaction_hash(tx.entrypoint())
            && self.txs.get(&hash).is_some_and(|queued| {
                let queued = queued.value().as_accepted();
                queued.entrypoint() == tx.entrypoint()
                    && queued.hash_as_entrypoint() == tx.hash_as_entrypoint()
                    && exact_signed_transaction_hash(queued.entrypoint())
                        == exact_signed_transaction_hash(tx.entrypoint())
            })
            && self
                .routing_plans
                .get(&hash)
                .is_some_and(|queued| queued.value() == &claim.routing_plan)
            && Self::durable_plan_claim_context_revalidates_in_view(
                &state_view,
                &claim.routing_plan,
                &claim.admission_context,
            );
        let active_plan = exact_owner
            .then(|| {
                resolve_routing_plan_for_queue_admission(
                    claim.routing_plan.clone(),
                    state_view.nexus(),
                    state_view_height_for_routing(&state_view),
                )
            })
            .transpose()?;
        if active_plan.as_ref() != Some(&claim.routing_plan) {
            drop(_queue_guard);
            self.mark_accepted_work_validation_fault(
                hash,
                "durable_public_retry_lookup",
                "indexed durable queue-plan claim failed exact retry revalidation",
                None,
            );
            return Err(RoutingResolveError::StaleRoutingPlan);
        }
        Ok(Some(QueuePlanDurableAdmissionV2 {
            version: QUEUE_PLAN_DURABLE_ADMISSION_VERSION_V2,
            context: claim.admission_context,
            global_admission_identity: claim.global_admission_identity,
            routing_plan: claim.routing_plan,
            entrypoint_hash: claim.entrypoint_hash,
            signed_transaction_hash: claim.signed_transaction_hash,
            enqueue_timestamp_ms: claim.enqueue_timestamp_ms,
            journal_record_digest: claim.journal_record_digest,
        }))
    }

    /// Return whether an exact, still-owned durable claim can be retried safely.
    ///
    /// This is intended for ingress layers that otherwise compare a historical claim context to
    /// the current height before calling strict queue admission. Both the exact old context and an
    /// exact freshly captured context are accepted after ordinary height or authority-roster
    /// advancement. The latter is durably rebound by strict admission. Both require the
    /// transaction to remain uncommitted and queued under the same routing plan and active lane
    /// incarnation for every leg.
    #[must_use]
    pub fn has_revalidatable_durable_plan_claim_with_state(
        &self,
        tx: &AcceptedTransaction<'_>,
        state: &State,
        routing_plan: &RoutingPlan,
        expected_admission_context: &QueuePlanAdmissionContextV2,
    ) -> bool {
        let _lifecycle_guard = state.lock_lane_lifecycle_work_admission();
        let state_view = state.view();
        self.sync_nexus_routing_with_view(&state_view);
        let tx_hash = tx.hash();
        if state_view.transactions.get(&tx_hash).is_some() {
            return false;
        }
        let _queue_guard = self.push_remove_lock.lock();
        let immutable_owner = self.durable_plan_claims.get(&tx_hash).is_some_and(|claim| {
            claim.entrypoint_hash == tx.hash_as_entrypoint()
                && claim.signed_transaction_hash == exact_signed_transaction_hash(tx.entrypoint())
                && &claim.routing_plan == routing_plan
                && self.txs.contains_key(&tx_hash)
                && self
                    .routing_plans
                    .get(&tx_hash)
                    .is_some_and(|queued| queued.value() == routing_plan)
        });
        let current_plan = if immutable_owner {
            resolve_routing_plan_for_queue_admission(
                routing_plan.clone(),
                state_view.nexus(),
                state_view_height_for_routing(&state_view),
            )
        } else {
            self.resolve_precomputed_routing_plan_with_view(tx, &state_view, routing_plan.clone())
        };
        let Ok(current_plan) = current_plan else {
            return false;
        };
        match self.revalidated_durable_plan_claim_retry_locked(
            tx,
            &state_view,
            &current_plan,
            expected_admission_context,
        ) {
            Ok(Some(_)) => true,
            Ok(None) => false,
            Err(_) => {
                let Ok(current_context) =
                    Self::queue_plan_admission_context_in_view(&state_view, &current_plan)
                else {
                    return false;
                };
                matches!(
                    self.durable_plan_claim_rollover_candidate_locked(
                        tx,
                        &state_view,
                        &current_plan,
                        expected_admission_context,
                        &current_context,
                    ),
                    Ok(Some(_))
                )
            }
        }
    }

    /// Resolve the exact authority roster used by durable queue-plan admission.
    ///
    /// The legacy single-lane deployment uses the global commit topology;
    /// multilane deployments use the lane authority source at `proposal_height`.
    /// The lifecycle admission guard keeps the catalog generation stable while
    /// the roster is captured.
    #[must_use]
    pub fn plan_admission_authorities_with_state(
        &self,
        state: &State,
        route: RoutingDecision,
        proposal_height: u64,
    ) -> Vec<PeerId> {
        let _lifecycle_guard = state.lock_lane_lifecycle_work_admission();
        let state_view = state.view();
        queue_plan_authoritative_peers_in_view_at_height(&state_view, route, proposal_height)
    }

    /// Resolve the coordinator lane and dataspace for an exact unsigned payload.
    ///
    /// This follows the same router and catalog-resolution path as queue admission;
    /// signatures and envelope attachments cannot change the result.
    pub fn route_payload_with_state(
        &self,
        payload: &TransactionPayload,
        state: &State,
    ) -> Result<RoutingDecision, RoutingResolveError> {
        self.route_payload_plan_with_state(payload, state)
            .map(|plan| plan.coordinator_route())
    }

    /// Resolve the complete routing plan for an exact unsigned payload.
    ///
    /// Native AMX participant legs are retained alongside the coordinator route.
    pub fn route_payload_plan_with_state(
        &self,
        payload: &TransactionPayload,
        state: &State,
    ) -> Result<RoutingPlan, RoutingResolveError> {
        let _lifecycle_guard = state.lock_lane_lifecycle_work_admission();
        let nexus = self.sync_nexus_routing_with_state(state);
        let plan = self
            .router
            .read()
            .try_route_plan_with_state(payload, state)?;
        resolve_routing_plan_for_queue_admission(plan, &nexus, state_height_for_routing(state))
    }

    /// Returns whether the queue currently tracks the transaction hash.
    ///
    /// This is used by gossip fast paths to skip expensive re-validation for
    /// entries that are already known locally.
    pub(crate) fn contains_transaction_hash(&self, hash: SignedTxHash) -> bool {
        self.txs.contains_key(&hash)
    }

    /// Returns whether the queue still tracks `hash` as pending (not expired/committed).
    #[must_use]
    pub fn contains_pending_hash(&self, hash: SignedTxHash, state: &State) -> bool {
        if self.durability_transition_active(&hash) {
            return false;
        }
        let Some(entry) = self.txs.get(&hash) else {
            return false;
        };
        let tx = entry.value().as_ref();
        if state.has_committed_transaction(hash) {
            return false;
        }
        if !self.is_expired(tx.as_accepted()) {
            return true;
        }
        let state_view = state.view();
        match self.global_admission_registry_match_for_hash(hash, &state_view) {
            Ok(Some((
                _,
                QueuePlanAdmissionRegistryMatch::Absent | QueuePlanAdmissionRegistryMatch::Exact,
            ))) => true,
            Ok(None | Some((_, QueuePlanAdmissionRegistryMatch::Conflict))) => false,
            Err(reason) => {
                self.mark_accepted_work_validation_fault(
                    hash,
                    "contains_pending_global_admission_registry",
                    &reason,
                    None,
                );
                false
            }
        }
    }

    /// Return transactions back to the gossip backlog by their hashes.
    pub fn requeue_gossip_hashes(&self, hashes: impl IntoIterator<Item = SignedTxHash>) {
        for hash in hashes {
            if !self.txs.contains_key(&hash) {
                continue;
            }
            if let Err(err_hash) = self.tx_gossip.push(hash) {
                warn!(
                    tx = %err_hash,
                    "Gossiper is lagging behind, not able to requeue tx for gossiping"
                );
                break;
            }
        }
    }

    fn check_tx(&self, tx: &CheckedTransaction<'static>, in_blockchain: bool) -> Result<(), Error> {
        if in_blockchain {
            Err(Error::InBlockchain)
        } else if self.is_expired(tx.as_accepted()) {
            Err(Error::Expired)
        } else {
            Ok(())
        }
    }

    /// Push transaction into queue.
    ///
    /// # Errors
    /// See [`enum@Error`]
    #[allow(clippy::too_many_lines)]
    fn push_with_lane_internal(
        &self,
        tx: AcceptedTransaction<'static>,
        state_view: &StateView<'_>,
        gossip_payload: Option<Arc<Vec<u8>>>,
    ) -> Result<RoutingDecision, Failure> {
        self.sync_nexus_routing_with_view(state_view);
        let routing_plan = match self
            .router
            .read()
            .try_route_plan_with_view(&tx, state_view)
            .and_then(|plan| Self::resolve_view_routing_plan(plan, state_view))
        {
            Ok(plan) => plan,
            Err(err) => {
                return Err(Failure {
                    tx: tx.into(),
                    err: Error::UnresolvedRoute {
                        reason: err.to_string(),
                    },
                });
            }
        };
        let routing_decision = routing_plan.coordinator_route();
        let lane_id = routing_decision.lane_id;
        let dataspace_id = routing_decision.dataspace_id;

        trace!(
            lane_id = %lane_id,
            dataspace_id = %dataspace_id,
            tx = %tx.hash(),
            "Pushing to the queue"
        );
        let checked = match tx.into_checked(state_view) {
            Ok(checked) => checked,
            Err((original, _)) => {
                return Err(Failure {
                    tx: original.into(),
                    err: Error::InBlockchain,
                });
            }
        };
        let admission_context = if self.plan_journal_installed.load(Ordering::Acquire) {
            Some(
                Self::queue_plan_admission_context_in_view(state_view, &routing_plan).map_err(
                    |err| Failure {
                        tx: checked.as_accepted().clone().into(),
                        err: Error::UnresolvedRoute {
                            reason: err.to_string(),
                        },
                    },
                )?,
            )
        } else {
            None
        };
        if self.is_expired(checked.as_accepted()) {
            return Err(Failure {
                tx: Box::new(checked.into_accepted()),
                err: Error::Expired,
            });
        }
        #[cfg(feature = "telemetry")]
        let telemetry_handle = state_view.telemetry;
        let next_block_height = u64::try_from(state_view.height())
            .unwrap_or(u64::MAX)
            .saturating_add(1);
        let mut state_access = EagerAdmissionStateAccess::new(
            state_view.world(),
            &state_view.nexus,
            &state_view.pipeline,
            next_block_height,
            state_view.latest_block().map_or(0, |block| {
                u64::try_from(block.header().creation_time().as_millis()).unwrap_or(u64::MAX)
            }),
        );
        self.push_checked_with_lane_context(
            checked,
            routing_plan,
            admission_context,
            None,
            None,
            None,
            &mut state_access,
            gossip_payload,
            PlanJournalAdmissionMode::OptionalDurable,
            #[cfg(feature = "telemetry")]
            telemetry_handle,
        )
        .map(|outcome| outcome.routing_decision)
    }

    /// Push transaction into queue using narrow state accessors where possible.
    ///
    /// # Errors
    /// See [`enum@Error`]
    #[allow(clippy::too_many_lines)]
    fn push_with_lane_internal_with_state(
        &self,
        tx: AcceptedTransaction<'static>,
        state: &State,
        gossip_payload: Option<Arc<Vec<u8>>>,
    ) -> Result<RoutingDecision, Failure> {
        self.push_with_lane_internal_with_state_and_routing(
            tx,
            state,
            None,
            None,
            None,
            gossip_payload,
            PlanJournalAdmissionMode::OptionalDurable,
        )
        .map(|outcome| outcome.routing_decision)
    }

    #[allow(clippy::too_many_lines)]
    fn push_with_lane_internal_with_state_and_routing(
        &self,
        tx: AcceptedTransaction<'static>,
        state: &State,
        routing_plan: Option<RoutingPlan>,
        expected_admission_context: Option<&QueuePlanAdmissionContextV2>,
        expected_admission_binding: Option<&crate::torii_proxy::QueuePlanAdmissionBindingV2>,
        gossip_payload: Option<Arc<Vec<u8>>>,
        plan_journal_mode: PlanJournalAdmissionMode,
    ) -> Result<QueuePushOutcome, Failure> {
        let _lifecycle_guard = state.lock_lane_lifecycle_work_admission();
        let state_view = state.view();
        self.sync_nexus_routing_with_view(&state_view);
        let supplied_routing_plan = routing_plan.clone();
        let immutable_durable_retry =
            if plan_journal_mode == PlanJournalAdmissionMode::RequiredDurableClaim {
                supplied_routing_plan.as_ref().is_some_and(|supplied_plan| {
                    let tx_hash = tx.hash();
                    let _queue_guard = self.push_remove_lock.lock();
                    self.durable_plan_claims.get(&tx_hash).is_some_and(|claim| {
                        claim.entrypoint_hash == tx.hash_as_entrypoint()
                            && claim.signed_transaction_hash
                                == exact_signed_transaction_hash(tx.entrypoint())
                            && &claim.routing_plan == supplied_plan
                            && self.txs.contains_key(&tx_hash)
                            && self
                                .routing_plans
                                .get(&tx_hash)
                                .is_some_and(|queued| queued.value() == supplied_plan)
                    })
                })
            } else {
                false
            };
        let routing_plan = match routing_plan {
            Some(plan) if immutable_durable_retry => resolve_routing_plan_for_queue_admission(
                plan,
                state_view.nexus(),
                state_view_height_for_routing(&state_view),
            ),
            Some(plan) => self.resolve_precomputed_routing_plan_with_view(&tx, &state_view, plan),
            None => self
                .router
                .read()
                .try_route_plan_with_view(&tx, &state_view)
                .and_then(|plan| {
                    resolve_routing_plan_for_queue_admission(
                        plan,
                        state_view.nexus(),
                        state_view_height_for_routing(&state_view),
                    )
                }),
        };
        let routing_plan = match routing_plan {
            Ok(plan) => plan,
            Err(err) => {
                return Err(Failure {
                    tx: tx.into(),
                    err: Error::UnresolvedRoute {
                        reason: err.to_string(),
                    },
                });
            }
        };
        if expected_admission_context.is_some() && expected_admission_binding.is_some() {
            return Err(Failure {
                tx: tx.into(),
                err: Error::UnresolvedRoute {
                    reason:
                        "strict durable queue admission cannot carry both a bare context and a global binding"
                            .to_owned(),
                },
            });
        }
        if let Some(binding) = expected_admission_binding
            && let Err(reason) =
                binding.validate_for_request(state.chain_id_ref(), tx.entrypoint(), &routing_plan)
        {
            return Err(Failure {
                tx: tx.into(),
                err: Error::UnresolvedRoute { reason },
            });
        }
        let expected_admission_context = expected_admission_binding
            .map(|binding| &binding.admission_context)
            .or(expected_admission_context);
        let tx_hash = tx.hash();
        if state_view.transactions.get(&tx_hash).is_some() {
            return Err(Failure {
                tx: tx.into(),
                err: Error::InBlockchain,
            });
        }
        if plan_journal_mode == PlanJournalAdmissionMode::RequiredDurableClaim {
            let Some(expected_admission_context) = expected_admission_context else {
                return Err(Failure {
                    tx: tx.into(),
                    err: Error::UnresolvedRoute {
                        reason:
                            "strict durable queue-plan claims require an exact admission context"
                                .to_owned(),
                    },
                });
            };
            loop {
                let queue_guard = self.push_remove_lock.lock();
                if self.durability_transition_active(&tx_hash) {
                    drop(queue_guard);
                    self.wait_for_durability_transitions(&[tx_hash]);
                    continue;
                }
                match self.revalidated_durable_plan_claim_retry_locked(
                    &tx,
                    &state_view,
                    &routing_plan,
                    expected_admission_context,
                ) {
                    Ok(Some(existing)) => {
                        if let Some(binding) = expected_admission_binding {
                            let exact_global_claim = existing.global_admission_identity
                                == Some(binding.global_admission_identity())
                                && existing.enqueue_timestamp_ms == binding.enqueue_timestamp_ms
                                && existing.journal_record_digest == binding.journal_record_digest;
                            if !exact_global_claim {
                                return Err(Failure {
                                    tx: tx.into(),
                                    err: Error::UnresolvedRoute {
                                        reason: "existing durable queue-plan claim conflicts with the exact global admission binding".to_owned(),
                                    },
                                });
                            }
                        }
                        return Ok(QueuePushOutcome {
                            routing_decision: existing.routing_plan.coordinator_route(),
                            routing_plan: existing.routing_plan,
                            entrypoint_hash: existing.entrypoint_hash,
                            signed_transaction_hash: existing.signed_transaction_hash,
                            enqueue_timestamp_ms: existing.enqueue_timestamp_ms,
                            journal_record_digest: Some(existing.journal_record_digest),
                            admission_context: Some(existing.admission_context),
                            global_admission_identity: existing.global_admission_identity,
                        });
                    }
                    Ok(None) if self.removed_hashes.contains_key(&tx_hash) => {
                        return Err(Failure {
                            tx: tx.into(),
                            err: Error::UnresolvedRoute {
                                reason: "a previously removed durable queue-plan claim cannot be retried as live ownership".to_owned(),
                            },
                        });
                    }
                    Ok(None) if immutable_durable_retry => {
                        return Err(Failure {
                            tx: tx.into(),
                            err: Error::UnresolvedRoute {
                                reason:
                                    "immutable durable queue-plan ownership changed during retry"
                                        .to_owned(),
                            },
                        });
                    }
                    Ok(None) => break,
                    Err(reason) => {
                        let current_context =
                            Self::queue_plan_admission_context_in_view(&state_view, &routing_plan)
                                .map_err(|error| Failure {
                                    tx: tx.clone().into(),
                                    err: Error::UnresolvedRoute {
                                        reason: error.to_string(),
                                    },
                                })?;
                        let rollover = self
                            .durable_plan_claim_rollover_candidate_locked(
                                &tx,
                                &state_view,
                                &routing_plan,
                                expected_admission_context,
                                &current_context,
                            )
                            .map_err(|rollover_reason| Failure {
                                tx: tx.clone().into(),
                                err: Error::UnresolvedRoute {
                                    reason: rollover_reason.to_owned(),
                                },
                            })?;
                        let Some(existing) = rollover else {
                            return Err(Failure {
                                tx: tx.into(),
                                err: Error::UnresolvedRoute {
                                    reason: reason.to_owned(),
                                },
                            });
                        };
                        let transition = self
                            .begin_durability_transition_locked([tx_hash])
                            .expect("active durable retry was checked under the queue lock");
                        drop(queue_guard);

                        let journal_record_digest = match self.record_plan_journal_put_durable(
                            &tx,
                            &routing_plan,
                            &current_context,
                            existing.enqueue_timestamp_ms,
                            existing.global_admission_identity.as_ref(),
                            None,
                            true,
                        ) {
                            Ok(Some(digest)) => digest,
                            Ok(None) => {
                                return Err(Failure {
                                    tx: tx.into(),
                                    err: Error::PlanJournalDurabilityRejected {
                                        reason: "required durable claim replacement produced no journal digest"
                                            .to_owned(),
                                    },
                                });
                            }
                            Err((error, indeterminate)) => {
                                return Err(Failure {
                                    tx: tx.into(),
                                    err: if indeterminate {
                                        Error::PlanJournalDurabilityIndeterminate {
                                            transaction_hash: tx_hash,
                                            reason: error.to_string(),
                                        }
                                    } else {
                                        Error::PlanJournalDurabilityRejected {
                                            reason: error.to_string(),
                                        }
                                    },
                                });
                            }
                        };
                        let queue_guard = self.push_remove_lock.lock();
                        let claim_unchanged = self
                            .durable_plan_claims
                            .get(&tx_hash)
                            .is_some_and(|claim| *claim.value() == existing)
                            && self.txs.contains_key(&tx_hash);
                        if !claim_unchanged {
                            let reason =
                                "durable claim ownership changed during its journal rollover";
                            self.accepted_work_validation_fault
                                .store(true, Ordering::Release);
                            return Err(Failure {
                                tx: tx.into(),
                                err: Error::PlanJournalDurabilityIndeterminate {
                                    transaction_hash: tx_hash,
                                    reason: reason.to_owned(),
                                },
                            });
                        }
                        let rebound = QueuePlanDurableClaimIndexEntry {
                            entrypoint_hash: existing.entrypoint_hash,
                            signed_transaction_hash: existing.signed_transaction_hash,
                            routing_plan: existing.routing_plan,
                            admission_context: current_context,
                            global_admission_identity: existing.global_admission_identity,
                            enqueue_timestamp_ms: existing.enqueue_timestamp_ms,
                            journal_record_digest,
                        };
                        self.durable_plan_claims.insert(tx_hash, rebound.clone());
                        drop(transition);
                        drop(queue_guard);
                        return Ok(QueuePushOutcome {
                            routing_decision: rebound.routing_plan.coordinator_route(),
                            routing_plan: rebound.routing_plan,
                            entrypoint_hash: rebound.entrypoint_hash,
                            signed_transaction_hash: rebound.signed_transaction_hash,
                            enqueue_timestamp_ms: rebound.enqueue_timestamp_ms,
                            journal_record_digest: Some(rebound.journal_record_digest),
                            admission_context: Some(rebound.admission_context),
                            global_admission_identity: rebound.global_admission_identity,
                        });
                    }
                }
            }
        }
        let context_required = match plan_journal_mode {
            PlanJournalAdmissionMode::Skip => false,
            PlanJournalAdmissionMode::OptionalDurable => {
                self.plan_journal_installed.load(Ordering::Acquire)
            }
            PlanJournalAdmissionMode::RequiredDurable
            | PlanJournalAdmissionMode::RequiredDurableClaim => true,
        };
        let current_context = context_required
            .then(|| Self::queue_plan_admission_context_in_view(&state_view, &routing_plan))
            .transpose()
            .map_err(|err| Failure {
                tx: tx.clone().into(),
                err: Error::UnresolvedRoute {
                    reason: err.to_string(),
                },
            })?;
        let admission_context = if plan_journal_mode
            == PlanJournalAdmissionMode::RequiredDurableClaim
        {
            match expected_admission_context {
                Some(expected_context) if current_context.as_ref() == Some(expected_context) => {}
                Some(_) => {
                    return Err(Failure {
                        tx: tx.into(),
                        err: Error::UnresolvedRoute {
                            reason: "queue-plan admission context no longer matches the active lane/authority generation".to_owned(),
                        },
                    });
                }
                None => {
                    return Err(Failure {
                        tx: tx.into(),
                        err: Error::UnresolvedRoute {
                            reason: "strict durable queue-plan claims require an exact admission context".to_owned(),
                        },
                    });
                }
            }
            current_context
        } else {
            debug_assert!(expected_admission_context.is_none());
            debug_assert!(expected_admission_binding.is_none());
            current_context
        };
        let routing_decision = routing_plan.coordinator_route();
        let lane_id = routing_decision.lane_id;
        let dataspace_id = routing_decision.dataspace_id;

        trace!(
            lane_id = %lane_id,
            dataspace_id = %dataspace_id,
            tx = %tx.hash(),
            "Pushing to the queue"
        );

        let checked = CheckedTransaction::new_unchecked(tx);
        if self.is_expired(checked.as_accepted()) {
            return Err(Failure {
                tx: Box::new(checked.into_accepted()),
                err: Error::Expired,
            });
        }

        #[cfg(feature = "telemetry")]
        let telemetry_handle = state_view.telemetry;
        let next_block_height = state_view_height_for_routing(&state_view).saturating_add(1);
        let mut state_access = EagerAdmissionStateAccess::new(
            state_view.world(),
            &state_view.nexus,
            &state_view.pipeline,
            next_block_height,
            state_view.latest_block().map_or(0, |block| {
                u64::try_from(block.header().creation_time().as_millis()).unwrap_or(u64::MAX)
            }),
        );
        let outcome = self.push_checked_with_lane_context(
            checked,
            routing_plan,
            admission_context.clone(),
            expected_admission_binding.map(|binding| binding.global_admission_identity()),
            expected_admission_binding.map(|binding| binding.enqueue_timestamp_ms),
            expected_admission_binding.map(|binding| binding.journal_record_digest),
            &mut state_access,
            gossip_payload,
            plan_journal_mode,
            #[cfg(feature = "telemetry")]
            telemetry_handle,
        )?;
        Ok(outcome)
    }

    /// Shared admission logic once routing + committed-hash checks have been performed.
    #[allow(clippy::too_many_lines)]
    fn push_checked_with_lane_context<C: QueueAdmissionStateAccess>(
        &self,
        checked: CheckedTransaction<'static>,
        routing_plan: RoutingPlan,
        admission_context: Option<QueuePlanAdmissionContextV2>,
        global_admission_identity: Option<QueuePlanGlobalAdmissionIdentityV2>,
        enqueue_timestamp_override_ms: Option<u64>,
        expected_journal_record_digest: Option<Hash>,
        state_access: &mut C,
        gossip_payload: Option<Arc<Vec<u8>>>,
        plan_journal_mode: PlanJournalAdmissionMode,
        #[cfg(feature = "telemetry")] telemetry_handle: &StateTelemetry,
    ) -> Result<QueuePushOutcome, Failure> {
        let routing_decision = routing_plan.coordinator_route();
        let mut prepared = self.prepare_checked_for_enqueue(
            checked,
            routing_plan,
            state_access,
            gossip_payload,
            QueueAdmissionPreparationMode::Ordinary,
            #[cfg(feature = "telemetry")]
            telemetry_handle,
        )?;
        prepared.admission_context = admission_context;
        prepared.global_admission_identity = global_admission_identity;
        prepared.expected_journal_record_digest = expected_journal_record_digest;
        if let Some(enqueue_timestamp_ms) = enqueue_timestamp_override_ms {
            prepared.enqueued_at_ms = enqueue_timestamp_ms;
        }
        #[cfg(feature = "telemetry")]
        let backpressure_telemetry: Option<&StateTelemetry> = Some(telemetry_handle);
        #[cfg(not(feature = "telemetry"))]
        let backpressure_telemetry: Option<&StateTelemetry> = None;

        match self.enqueue_prepared_admissions(
            vec![prepared],
            backpressure_telemetry,
            plan_journal_mode,
        ) {
            Ok(notifications) => {
                let notification = notifications
                    .first()
                    .cloned()
                    .expect("single queue admission must publish one notification");
                self.publish_admission_notifications(&notifications);
                Ok(QueuePushOutcome {
                    routing_decision,
                    routing_plan: notification.routing_plan,
                    entrypoint_hash: notification.entrypoint_hash,
                    signed_transaction_hash: notification.signed_transaction_hash,
                    enqueue_timestamp_ms: notification.enqueue_timestamp_ms,
                    journal_record_digest: notification.journal_record_digest,
                    admission_context: notification.admission_context,
                    global_admission_identity: notification.global_admission_identity,
                })
            }
            Err((notifications, failure)) => {
                self.publish_admission_notifications(&notifications);
                Err(failure)
            }
        }
    }

    /// Run admission checks that do not require mutating queue indexes.
    #[allow(clippy::too_many_lines)]
    fn prepare_checked_for_enqueue<C: QueueAdmissionStateAccess>(
        &self,
        checked: CheckedTransaction<'static>,
        routing_plan: RoutingPlan,
        state_access: &mut C,
        _gossip_payload: Option<Arc<Vec<u8>>>,
        preparation_mode: QueueAdmissionPreparationMode,
        #[cfg(feature = "telemetry")] telemetry_handle: &StateTelemetry,
    ) -> Result<PreparedQueueAdmission, Failure> {
        // Reclaim bounded stale work and reject cheap saturation/duplication cases before fee,
        // manifest, privacy-proof, compliance, and gas analysis.
        if preparation_mode == QueueAdmissionPreparationMode::Ordinary {
            let _ = self.cull_expired_entries_if_due();
        }
        let hash = checked.as_ref().hash();
        let encoded_len = Self::compute_tx_encoded_len(checked.as_accepted());
        let replaces_missing_payload = self
            .lane_reservations
            .lock()
            .missing_payload_hashes
            .contains(&hash);
        let retained_cost = if replaces_missing_payload {
            Self::retained_byte_materialization_delta(encoded_len)
        } else {
            Self::retained_byte_cost(encoded_len)
        };
        let cheap_error = if preparation_mode == QueueAdmissionPreparationMode::Ordinary
            && self.lane_reservation_startup_reconciliation_pending()
        {
            Some(Error::PlanJournalDurabilityRejected {
                reason: "replayed lane reservation ownership is awaiting State/Kura startup reconciliation"
                    .to_owned(),
            })
        } else if self.transaction_selection_durability_faulted() {
            Some(Error::PlanJournalDurabilityRejected {
                reason: "queue ownership requires restart recovery".to_owned(),
            })
        } else if preparation_mode == QueueAdmissionPreparationMode::AtomicJournalReplay {
            None
        } else if self.txs.contains_key(&hash) {
            Some(Error::IsInQueue)
        } else if (!replaces_missing_payload && self.active_len() >= self.capacity.get())
            || self.retained_bytes().saturating_add(retained_cost) > self.max_retained_bytes.get()
        {
            Some(Error::Full)
        } else {
            checked.as_ref().authority_opt().and_then(|authority| {
                self.txs_per_user
                    .get(authority)
                    .is_some_and(|count| *count.value() >= self.capacity_per_user.get())
                    .then_some(Error::MaximumTransactionsPerUser)
            })
        };
        if let Some(err) = cheap_error {
            return Err(Failure {
                tx: Box::new(checked.as_accepted().clone()),
                err,
            });
        }

        if let Some(transaction) = checked.as_accepted().external() {
            let authority = transaction.authority();
            if !state_access.authority_exists(authority)
                && !allows_unregistered_authority(transaction.instructions(), authority)
            {
                return Err(Failure {
                    tx: Box::new(checked.as_accepted().clone()),
                    err: Error::UnregisteredAuthority {
                        authority: authority.clone(),
                    },
                });
            }
        }

        let routing_decision = routing_plan.coordinator_route();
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
                    return Err(Failure {
                        tx: Box::new(checked.as_accepted().clone()),
                        err,
                    });
                }
            }
        } else {
            None
        };

        if let Some(transaction) = checked.as_accepted().external()
            && let Err(err) =
                state_access.validate_confidential_policy_admission(transaction.instructions())
        {
            return Err(Failure {
                tx: Box::new(checked.as_accepted().clone()),
                err,
            });
        }

        #[cfg(feature = "telemetry")]
        let mut manifest_allowed = false;
        let manifest_status = {
            let guard = self.lane_manifests.read();
            guard.status(lane_id).cloned()
        };
        let lane_alias = manifest_status.as_ref().map_or_else(
            || format!("lane-{}", lane_id.as_u32()),
            |status| status.alias.clone(),
        );
        if let Err(err) = self.ensure_lane_governance(lane_id) {
            let reason = err.message();
            iroha_logger::warn!(
                lane = %lane_id.as_u32(),
                reason,
                "rejecting transaction while governance manifest is missing"
            );
            #[cfg(feature = "telemetry")]
            telemetry_handle.record_manifest_admission("missing_manifest");
            return Err(Failure {
                tx: Box::new(checked.as_accepted().clone()),
                err: Error::Governance(err),
            });
        }
        if let Some(status) = manifest_status {
            if status.governance.is_some()
                && let Some(rules) = status.rules()
            {
                let alias = status.alias.clone();
                let allows_multisig_envelope_authority =
                    match checked.as_accepted().as_ref().instructions() {
                        Executable::Instructions(instructions) => {
                            instructions_allow_multisig_envelope_authority(&instructions)
                        }
                        Executable::ContractCall(_)
                        | Executable::IvmProved(_)
                        | Executable::Ivm(_)
                        | Executable::Batch(_) => false,
                    };
                let governance_sensitive =
                    Self::tx_requires_manifest_validator_gating(rules, &checked);
                if governance_sensitive {
                    let manifest_validators = if rules.validators.is_empty() {
                        None
                    } else {
                        match Self::canonical_manifest_validators(&alias, rules) {
                            Ok(validators) => Some(validators),
                            Err(err) => {
                                #[cfg(feature = "telemetry")]
                                telemetry_handle.record_manifest_admission("malformed_validators");
                                return Err(Failure {
                                    tx: Box::new(checked.as_accepted().clone()),
                                    err,
                                });
                            }
                        }
                    };
                    if manifest_validators.is_some() && checked.as_ref().authority_opt().is_none() {
                        #[cfg(feature = "telemetry")]
                        telemetry_handle.record_manifest_admission("missing_authority");
                        return Err(Failure {
                            tx: Box::new(checked.as_accepted().clone()),
                            err: Error::GovernanceNotPermitted {
                                alias: alias.clone(),
                                reason: "authority-free transactions cannot satisfy lane validator gating"
                                    .to_string(),
                            },
                        });
                    }
                    if let Some(authority) = checked.as_ref().authority_opt()
                        && let Some(validators) = manifest_validators.as_ref()
                        && !allows_multisig_envelope_authority
                    {
                        let authority_i105 = match authority.canonical_i105() {
                            Ok(value) => value,
                            Err(err) => {
                                return Err(Failure {
                                    tx: Box::new(checked.as_accepted().clone()),
                                    err: Self::enforcement_error(
                                        &alias,
                                        format!(
                                            "failed to encode authority `{authority}` as i105: {err}"
                                        ),
                                    ),
                                });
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
                            return Err(Failure {
                                tx: Box::new(checked.as_accepted().clone()),
                                err: Error::GovernanceNotPermitted {
                                    alias: alias.clone(),
                                    reason: "authority not part of lane validator set".to_string(),
                                },
                            });
                        }
                    }
                    let quorum_required = !allows_multisig_envelope_authority
                        && rules.quorum.unwrap_or(0).saturating_sub(1) > 0
                        && !rules.validators.is_empty();
                    let quorum_result = Self::enforce_manifest_quorum(&alias, rules, &checked);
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
                                return Err(Failure {
                                    tx: Box::new(checked.as_accepted().clone()),
                                    err,
                                });
                            }
                        }
                    } else if let Err(err) = quorum_result {
                        #[cfg(feature = "telemetry")]
                        telemetry_handle.record_manifest_admission("quorum_rejected");
                        return Err(Failure {
                            tx: Box::new(checked.as_accepted().clone()),
                            err,
                        });
                    }
                }
                let protected_namespace_result =
                    Self::enforce_manifest_protected_namespaces(&alias, rules, &checked);
                let protected_namespace_applied = match protected_namespace_result {
                    Ok(applied) => applied,
                    Err(err) => {
                        #[cfg(feature = "telemetry")]
                        if !rules.protected_namespaces.is_empty() {
                            telemetry_handle.record_protected_namespace_enforcement("rejected");
                        }
                        #[cfg(feature = "telemetry")]
                        telemetry_handle.record_manifest_admission("protected_namespace_rejected");
                        return Err(Failure {
                            tx: Box::new(checked.as_accepted().clone()),
                            err,
                        });
                    }
                };
                #[cfg(feature = "telemetry")]
                if protected_namespace_applied {
                    telemetry_handle.record_protected_namespace_enforcement("allowed");
                }
                #[cfg(not(feature = "telemetry"))]
                let _ = protected_namespace_applied;
                let runtime_hook_result =
                    Self::enforce_runtime_upgrade_hook(&alias, rules, &checked);
                let runtime_hook_applied = match runtime_hook_result {
                    Ok(applied) => applied,
                    Err(err) => {
                        #[cfg(feature = "telemetry")]
                        telemetry_handle
                            .record_manifest_hook_enforcement("runtime_upgrade", "rejected");
                        #[cfg(feature = "telemetry")]
                        telemetry_handle.record_manifest_admission("runtime_hook_rejected");
                        return Err(Failure {
                            tx: Box::new(checked.as_accepted().clone()),
                            err,
                        });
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
        }

        let lane_privacy_registry_handle = self.lane_privacy_registry();
        let privacy_proofs = Self::collect_lane_privacy_proofs(&checked);
        let verified_privacy_commitments = if privacy_proofs.is_empty() {
            BTreeSet::new()
        } else {
            match verify_lane_privacy_proofs(
                lane_privacy_registry_handle.as_ref(),
                lane_id,
                &privacy_proofs,
            ) {
                Ok(verified) => verified,
                Err(err) => {
                    return Err(Failure {
                        tx: Box::new(checked.as_accepted().clone()),
                        err: Error::LanePrivacyProofRejected {
                            alias: lane_alias.clone(),
                            reason: err.to_string(),
                        },
                    });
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
            checked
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
                .map_err(|err| Failure {
                    tx: Box::new(checked.as_accepted().clone()),
                    err,
                })?
                .unwrap_or((None, Vec::new()))
        };

        let lane_compliance = self.lane_compliance.read().clone();
        if !publishes_space_directory_manifest
            && let (Some(engine), Some(authority)) =
                (lane_compliance.as_ref(), checked.as_ref().authority_opt())
        {
            let (uaid_value, capability_tags) = lane_identity;
            let authority_domains = state_access
                .extract_lane_authority_domains(authority, &lane_alias)
                .map_err(|err| Failure {
                    tx: Box::new(checked.as_accepted().clone()),
                    err,
                })?;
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
                        return Err(Failure {
                            tx: Box::new(checked.as_accepted().clone()),
                            err: Error::LaneComplianceDenied {
                                alias: lane_alias.clone(),
                                reason: "no exact lane compliance policy is configured".to_string(),
                            },
                        });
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
                        return Err(Failure {
                            tx: Box::new(checked.as_accepted().clone()),
                            err: Error::LaneComplianceDenied {
                                alias: lane_alias.clone(),
                                reason,
                            },
                        });
                    }
                }
            }
        }
        #[cfg(feature = "telemetry")]
        if manifest_allowed {
            telemetry_handle.record_manifest_admission("allowed");
        }

        let proposal_gas_cost =
            Self::compute_proposal_gas_cost(checked.as_accepted()).map_err(|error| Failure {
                tx: Box::new(checked.as_accepted().clone()),
                err: Error::NexusFeeAdmissionRejected {
                    code: FeeRejectionCode::InvalidGasLimit,
                    reason: error.to_string(),
                },
            })?;
        let enqueued_at_ms = Self::duration_to_millis(self.time_source.get_unix_time());
        #[cfg(feature = "telemetry")]
        let pending_teu = Self::compute_teu_weight(checked.as_accepted());

        Ok(PreparedQueueAdmission {
            checked,
            hash,
            routing_decision,
            routing_plan,
            encoded_len,
            proposal_gas_cost,
            enqueued_at_ms,
            admission_context: None,
            global_admission_identity: None,
            expected_journal_record_digest: None,
            replayed_journal_record_digest: None,
            fee_reservation,
            #[cfg(feature = "telemetry")]
            pending_teu,
        })
    }

    #[cfg_attr(not(feature = "telemetry"), allow(unused_variables))]
    fn enqueue_prepared_admissions(
        &self,
        prepared: Vec<PreparedQueueAdmission>,
        telemetry: Option<&StateTelemetry>,
        plan_journal_mode: PlanJournalAdmissionMode,
    ) -> Result<Vec<QueueAdmissionNotification>, (Vec<QueueAdmissionNotification>, Failure)> {
        let mut notifications = Vec::with_capacity(prepared.len());
        let mut failure = None;
        let batch_duplicate_idx = first_batch_duplicate_index(&prepared);
        #[cfg(feature = "telemetry")]
        let mut dirty_teu_lanes = BTreeSet::new();
        #[cfg(feature = "telemetry")]
        let mut dirty_teu_dataspaces = BTreeSet::new();
        for (idx, admission) in prepared.into_iter().enumerate() {
            let PreparedQueueAdmission {
                checked,
                hash,
                routing_decision,
                routing_plan,
                encoded_len,
                proposal_gas_cost,
                enqueued_at_ms,
                admission_context,
                global_admission_identity,
                expected_journal_record_digest,
                replayed_journal_record_digest,
                fee_reservation,
                #[cfg(feature = "telemetry")]
                pending_teu,
            } = admission;
            let lane_id = routing_decision.lane_id;
            let dataspace_id = routing_decision.dataspace_id;
            let authority = checked.as_ref().authority_opt().cloned();
            let queue_guard = self.push_remove_lock.lock();
            self.prune_durable_plan_claim_index_locked();

            if self.lane_reservation_startup_reconciliation_pending() {
                failure = Some(Failure {
                    tx: checked.as_accepted().clone().into(),
                    err: Error::PlanJournalDurabilityRejected {
                        reason: "replayed lane reservation ownership is awaiting State/Kura startup reconciliation"
                            .to_owned(),
                    },
                });
                break;
            }
            if plan_journal_mode != PlanJournalAdmissionMode::Skip
                && self.transaction_selection_durability_faulted()
            {
                let reason = if self.plan_journal_durability_faulted() {
                    "queue plan journal is faulted; restart recovery is required"
                } else if self.lane_reservation_durability_faulted() {
                    "queue reservation journal is faulted; restart recovery is required"
                } else {
                    "accepted queue ownership failed semantic revalidation; restart recovery is required"
                };
                failure = Some(Failure {
                    tx: checked.as_accepted().clone().into(),
                    err: Error::PlanJournalDurabilityRejected {
                        reason: reason.to_owned(),
                    },
                });
                break;
            }
            if self.txs.contains_key(&hash) || batch_duplicate_idx == Some(idx) {
                failure = Some(Failure {
                    tx: checked.as_accepted().clone().into(),
                    err: Error::IsInQueue,
                });
                break;
            }
            let restored_reservation =
                match self.restored_reservation_matches_admission(hash, &checked, &routing_plan) {
                    Ok(restored) => restored,
                    Err(err) => {
                        failure = Some(Failure {
                            tx: checked.as_accepted().clone().into(),
                            err,
                        });
                        break;
                    }
                };
            let replaces_missing_payload = self
                .lane_reservations
                .lock()
                .missing_payload_hashes
                .contains(&hash);
            let capacity_slots = if replaces_missing_payload { 0 } else { 1 };
            let retained_cost = if replaces_missing_payload {
                Self::retained_byte_materialization_delta(encoded_len)
            } else {
                Self::retained_byte_cost(encoded_len)
            };
            if self.active_len().saturating_add(capacity_slots) > self.capacity.get()
                || self.retained_bytes().saturating_add(retained_cost)
                    > self.max_retained_bytes.get()
            {
                failure = Some(Failure {
                    tx: checked.as_accepted().clone().into(),
                    err: Error::Full,
                });
                break;
            }
            if authority.as_ref().is_some_and(|authority| {
                self.queued_tx_count_for_user(authority) >= self.capacity_per_user.get()
            }) {
                failure = Some(Failure {
                    tx: checked.as_accepted().clone().into(),
                    err: Error::MaximumTransactionsPerUser,
                });
                break;
            }

            let fee_reserved = if let Some(reservation) = fee_reservation {
                if let Err(err) = self
                    .fee_admission_reservations
                    .lock()
                    .reserve(hash, reservation)
                {
                    failure = Some(Failure {
                        tx: checked.as_accepted().clone().into(),
                        err,
                    });
                    break;
                }
                true
            } else {
                false
            };
            if !restored_reservation && let Err(error) = self.ensure_fifo_order_locked(hash, None) {
                if fee_reserved {
                    self.fee_admission_reservations.lock().release(&hash);
                }
                failure = Some(Failure {
                    tx: checked.as_accepted().clone().into(),
                    err: Error::PlanJournalDurabilityRejected {
                        reason: error.to_string(),
                    },
                });
                break;
            }

            let transition = self
                .begin_durability_transition_locked([hash])
                .expect("duplicate checks serialize exact admission transitions");
            let tx_arc = Arc::new(checked);
            self.txs.insert(hash, Arc::clone(&tx_arc));
            self.track_active_transaction();
            self.routing_decisions.insert(hash, routing_decision);
            self.routing_plans.insert(hash, routing_plan.clone());
            self.record_routing_plan_in_ledger(hash, routing_plan.clone());
            self.tx_enqueued_at_ms.insert(hash, enqueued_at_ms);
            self.insert_tx_encoded_len(hash, encoded_len);
            self.tx_gas_cost.insert(hash, proposal_gas_cost);
            if let Some(authority) = authority.as_ref() {
                self.apply_per_user_tx_count_increments(HashMap::from([(authority.clone(), 1)]));
            }

            // The transaction consumes capacity and has an exact transition fence, but it has no
            // FIFO membership, expiry membership, durable claim, event, or gossip visibility yet.
            // Storage barriers can therefore run without the global queue mutation lock.
            drop(queue_guard);
            let journal_result = match plan_journal_mode {
                PlanJournalAdmissionMode::Skip => Ok(replayed_journal_record_digest),
                PlanJournalAdmissionMode::OptionalDurable => match admission_context.as_ref() {
                    Some(context) => self.record_plan_journal_put_durable(
                        tx_arc.as_accepted(),
                        &routing_plan,
                        context,
                        enqueued_at_ms,
                        global_admission_identity.as_ref(),
                        expected_journal_record_digest,
                        false,
                    ),
                    None => {
                        if !self.plan_journal_installed.load(Ordering::Acquire) {
                            Ok(None)
                        } else {
                            Err((
                                std::io::Error::new(
                                    std::io::ErrorKind::InvalidData,
                                    "replayable queue-plan Put is missing its exact admission context",
                                ),
                                false,
                            ))
                        }
                    }
                },
                PlanJournalAdmissionMode::RequiredDurable
                | PlanJournalAdmissionMode::RequiredDurableClaim => {
                    let Some(context) = admission_context.as_ref() else {
                        unreachable!(
                            "required durable admission captured its context before enqueue"
                        );
                    };
                    self.record_plan_journal_put_durable(
                        tx_arc.as_accepted(),
                        &routing_plan,
                        context,
                        enqueued_at_ms,
                        global_admission_identity.as_ref(),
                        expected_journal_record_digest,
                        true,
                    )
                }
            };

            let queue_guard = self.push_remove_lock.lock();
            let journal_record_digest = match journal_result {
                Ok(record_digest) => record_digest,
                Err((error, indeterminate)) => {
                    warn!(
                        tx = %hash,
                        %error,
                        "queue admission failed before durable acknowledgement"
                    );
                    self.txs.remove(&hash);
                    self.untrack_active_transaction();
                    if fee_reserved {
                        self.fee_admission_reservations.lock().release(&hash);
                    }
                    if let Some((_, plan)) = self.routing_plans.remove(&hash) {
                        routing_ledger::discard_plan_if_matches(&hash, &plan);
                    }
                    self.routing_decisions.remove(&hash);
                    self.remove_tx_encoded_len(&hash);
                    self.tx_gas_cost.remove(&hash);
                    self.tx_enqueued_at_ms.remove(&hash);
                    self.fifo_order_by_hash.remove(&hash);
                    if let Some(authority) = authority.as_ref() {
                        self.decrease_per_user_tx_count(authority);
                    }
                    let err = if indeterminate {
                        Error::PlanJournalDurabilityIndeterminate {
                            transaction_hash: hash,
                            reason: error.to_string(),
                        }
                    } else {
                        Error::PlanJournalDurabilityRejected {
                            reason: error.to_string(),
                        }
                    };
                    failure = Some(Failure {
                        tx: Box::new(tx_arc.as_accepted().clone()),
                        err,
                    });
                    drop(transition);
                    drop(queue_guard);
                    break;
                }
            };

            let entrypoint_hash = tx_arc.as_accepted().hash_as_entrypoint();
            let signed_transaction_hash =
                exact_signed_transaction_hash(tx_arc.as_accepted().entrypoint());
            if let (Some(context), Some(journal_record_digest)) =
                (admission_context.as_ref(), journal_record_digest)
            {
                self.durable_plan_claims.insert(
                    hash,
                    QueuePlanDurableClaimIndexEntry {
                        entrypoint_hash,
                        signed_transaction_hash,
                        routing_plan: routing_plan.clone(),
                        admission_context: context.clone(),
                        global_admission_identity: global_admission_identity.clone(),
                        enqueue_timestamp_ms: enqueued_at_ms,
                        journal_record_digest,
                    },
                );
            }
            if !restored_reservation && let Err(reason) = self.restore_popped_hash_locked(hash) {
                self.accepted_work_validation_fault
                    .store(true, Ordering::Release);
                failure = Some(Failure {
                    tx: Box::new(tx_arc.as_accepted().clone()),
                    err: Error::PlanJournalDurabilityIndeterminate {
                        transaction_hash: hash,
                        reason: format!(
                            "durable admission could not publish exact FIFO ownership: {reason}"
                        ),
                    },
                });
                drop(transition);
                drop(queue_guard);
                break;
            }
            if replaces_missing_payload {
                let mut store = self.lane_reservations.lock();
                self.reconcile_missing_reservation_payloads_locked(&mut store);
            }
            self.track_expiry_hash(hash);
            #[cfg(feature = "telemetry")]
            {
                self.record_teu_enqueue_locked(
                    hash,
                    TxTeuInfo {
                        lane_id,
                        dataspace_id,
                        teu: pending_teu,
                    },
                );
                dirty_teu_lanes.insert(lane_id);
                dirty_teu_dataspaces.insert((lane_id, dataspace_id));
            }
            notifications.push(QueueAdmissionNotification {
                hash,
                entrypoint_hash,
                lane_id,
                dataspace_id,
                enqueue_timestamp_ms: enqueued_at_ms,
                journal_record_digest,
                routing_plan,
                admission_context,
                global_admission_identity,
                signed_transaction_hash,
            });
            drop(transition);
            drop(queue_guard);
        }
        #[cfg(feature = "telemetry")]
        self.publish_teu_backlog_metric_keys(
            telemetry,
            dirty_teu_lanes.into_iter(),
            dirty_teu_dataspaces.into_iter(),
        );
        self.publish_backpressure_state(self.active_len(), telemetry);
        match failure {
            Some(failure) => Err((notifications, failure)),
            None => Ok(notifications),
        }
    }

    fn publish_admission_notifications(&self, notifications: &[QueueAdmissionNotification]) {
        if notifications.is_empty() {
            return;
        }
        for notification in notifications {
            if let Err(err_hash) = self.tx_gossip.push(notification.hash) {
                warn!(
                    lane_id = %notification.lane_id,
                    dataspace_id = %notification.dataspace_id,
                    tx = %err_hash,
                    "Gossiper is lagging behind, not able to queue tx for gossiping"
                );
            }
            let _ = self.events_sender.send(
                TransactionEvent {
                    hash: notification.hash,
                    block_height: None,
                    lane_id: notification.lane_id,
                    dataspace_id: notification.dataspace_id,
                    status: TransactionStatus::Queued,
                }
                .into(),
            );
            iroha_logger::debug!(
                tx = %notification.hash,
                lane_id = %notification.lane_id,
                dataspace_id = %notification.dataspace_id,
                queued = self.tx_hashes.len(),
                "transaction enqueued"
            );
        }
        trace!(
            len = self.tx_hashes.len(),
            "Transaction queue length after batch admission"
        );
        self.wake_sumeragi();
    }

    /// Pushes an accepted transaction into the queue using a cached default full-frame gossip payload.
    ///
    /// # Errors
    /// Propagates [`Failure`] when the queue rejects the transaction (for example, when it is full
    /// or violates lane limits).
    pub fn push_with_gossip_payload_in_view(
        &self,
        tx: AcceptedTransaction<'static>,
        state_view: &StateView<'_>,
        gossip_payload: Option<Arc<Vec<u8>>>,
    ) -> Result<(), Failure> {
        self.push_with_lane_internal(tx, state_view, gossip_payload)
            .map(|_| ())
    }

    /// Pushes an accepted transaction into the queue using a cached default full-frame gossip payload.
    ///
    /// # Errors
    /// Propagates [`Failure`] when the queue rejects the transaction (for example, when it is full
    /// or violates lane limits).
    pub fn push_with_gossip_payload(
        &self,
        tx: AcceptedTransaction<'static>,
        state_view: StateView,
        gossip_payload: Option<Arc<Vec<u8>>>,
    ) -> Result<(), Failure> {
        self.push_with_gossip_payload_in_view(tx, &state_view, gossip_payload)
    }

    /// Pushes an accepted transaction into the queue using narrow state accessors and a cached
    /// default full-frame gossip payload.
    ///
    /// # Errors
    /// Propagates [`Failure`] when the queue rejects the transaction (for example, when it is
    /// full or violates lane limits).
    pub fn push_with_gossip_payload_with_state(
        &self,
        tx: AcceptedTransaction<'static>,
        state: &State,
        gossip_payload: Option<Arc<Vec<u8>>>,
    ) -> Result<(), Failure> {
        self.push_with_lane_internal_with_state(tx, state, gossip_payload)
            .map(|_| ())
    }

    /// Pushes an accepted transaction into the queue using a precomputed full routing plan and a
    /// cached default full-frame gossip payload.
    ///
    /// # Errors
    /// Propagates [`Failure`] when the queue rejects the transaction.
    pub(crate) fn push_with_gossip_payload_with_state_and_routing_plan(
        &self,
        tx: AcceptedTransaction<'static>,
        state: &State,
        routing_plan: RoutingPlan,
        gossip_payload: Option<Arc<Vec<u8>>>,
    ) -> Result<(), Failure> {
        self.push_with_lane_internal_with_state_and_routing(
            tx,
            state,
            Some(routing_plan),
            None,
            None,
            gossip_payload,
            PlanJournalAdmissionMode::OptionalDurable,
        )
        .map(|_| ())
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
        self.push_with_lane_in_view(tx, &state_view)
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
        self.push_with_lane_internal(tx, state_view, None)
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
        self.push_with_lane_internal_with_state(tx, state, None)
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
            None,
            None,
            None,
            PlanJournalAdmissionMode::OptionalDurable,
        )
        .map(|outcome| outcome.routing_decision)
    }

    /// Push a transaction using a caller-provided routing plan and acknowledge only after its
    /// exact pending-plan record crosses a file-and-directory durability boundary.
    ///
    /// # Errors
    /// Fails closed when the queue plan journal is unavailable or its append/sync fails.
    pub fn push_with_lane_with_state_and_routing_plan_strict_durable(
        &self,
        tx: AcceptedTransaction<'static>,
        state: &State,
        routing_plan: RoutingPlan,
    ) -> Result<RoutingDecision, Failure> {
        self.push_with_lane_internal_with_state_and_routing(
            tx,
            state,
            Some(routing_plan),
            None,
            None,
            None,
            PlanJournalAdmissionMode::RequiredDurable,
        )
        .map(|outcome| outcome.routing_decision)
    }

    /// Push a transaction and return evidence of the exact queue-plan record and
    /// lifecycle generation that crossed the strict journal durability boundary.
    ///
    /// # Errors
    /// Fails closed when routing, authority, incarnation, journal availability,
    /// append, or synchronization cannot be established exactly.
    pub fn push_with_lane_with_state_and_routing_plan_strict_durable_claim(
        &self,
        tx: AcceptedTransaction<'static>,
        state: &State,
        routing_plan: RoutingPlan,
        expected_admission_context: &QueuePlanAdmissionContextV2,
    ) -> Result<QueuePlanDurableAdmissionV2, Failure> {
        let outcome = self.push_with_lane_internal_with_state_and_routing(
            tx,
            state,
            Some(routing_plan),
            Some(expected_admission_context),
            None,
            None,
            PlanJournalAdmissionMode::RequiredDurableClaim,
        )?;
        let context = outcome
            .admission_context
            .expect("strict durable claim admission must capture lifecycle context");
        let journal_record_digest = outcome
            .journal_record_digest
            .expect("strict durable claim admission must persist a journal record");
        Ok(QueuePlanDurableAdmissionV2 {
            version: QUEUE_PLAN_DURABLE_ADMISSION_VERSION_V2,
            context,
            global_admission_identity: outcome.global_admission_identity,
            routing_plan: outcome.routing_plan,
            signed_transaction_hash: outcome.signed_transaction_hash,
            entrypoint_hash: outcome.entrypoint_hash,
            enqueue_timestamp_ms: outcome.enqueue_timestamp_ms,
            journal_record_digest,
        })
    }

    /// Push a transaction using one ingress-authored global admission binding.
    ///
    /// Every authority persists byte-identical chain/request identity, context, timestamp, and
    /// journal claim. Existing ownership is returned only when it matches the complete binding;
    /// a same-entrypoint/different-binding retry fails closed.
    ///
    /// # Errors
    /// Fails before acknowledgement when the binding differs from the transaction, routing plan,
    /// active lifecycle generation, existing queue ownership, or exact durable journal record.
    pub fn push_with_lane_with_state_and_routing_plan_strict_global_admission_claim(
        &self,
        tx: AcceptedTransaction<'static>,
        state: &State,
        routing_plan: RoutingPlan,
        expected_binding: &crate::torii_proxy::QueuePlanAdmissionBindingV2,
    ) -> Result<QueuePlanDurableAdmissionV2, Failure> {
        let outcome = self.push_with_lane_internal_with_state_and_routing(
            tx,
            state,
            Some(routing_plan),
            None,
            Some(expected_binding),
            None,
            PlanJournalAdmissionMode::RequiredDurableClaim,
        )?;
        let context = outcome
            .admission_context
            .expect("strict global admission must capture lifecycle context");
        let global_admission_identity = outcome
            .global_admission_identity
            .expect("strict global admission must persist chain/request identity");
        let journal_record_digest = outcome
            .journal_record_digest
            .expect("strict global admission must persist a journal record");
        Ok(QueuePlanDurableAdmissionV2 {
            version: QUEUE_PLAN_DURABLE_ADMISSION_VERSION_V2,
            context,
            global_admission_identity: Some(global_admission_identity),
            routing_plan: outcome.routing_plan,
            signed_transaction_hash: outcome.signed_transaction_hash,
            entrypoint_hash: outcome.entrypoint_hash,
            enqueue_timestamp_ms: outcome.enqueue_timestamp_ms,
            journal_record_digest,
        })
    }

    /// Push an input-ordered batch of accepted transactions using caller-provided full routing
    /// plans.
    ///
    /// # Errors
    /// Returns the first [`Failure`] that would be observed by sequential single admission.
    pub fn push_batch_with_lane_with_state_and_routing_plans(
        &self,
        txs: Vec<(AcceptedTransaction<'static>, RoutingPlan)>,
        state: &State,
    ) -> Result<usize, Failure> {
        if txs.is_empty() {
            return Ok(0);
        }
        let _lifecycle_guard = state.lock_lane_lifecycle_work_admission();

        #[cfg(feature = "telemetry")]
        let telemetry_handle = state.metrics();
        #[cfg(feature = "telemetry")]
        let backpressure_telemetry: Option<&StateTelemetry> = Some(telemetry_handle);
        #[cfg(not(feature = "telemetry"))]
        let backpressure_telemetry: Option<&StateTelemetry> = None;

        let mut prepared = Vec::with_capacity(txs.len());
        let mut precheck_failure = None;
        let state_view = state.view();
        self.sync_nexus_routing_with_view(&state_view);
        let capture_admission_context = self.plan_journal_installed.load(Ordering::Acquire);
        let next_block_height = state_view_height_for_routing(&state_view).saturating_add(1);
        let mut state_access = EagerAdmissionStateAccess::new(
            state_view.world(),
            &state_view.nexus,
            &state_view.pipeline,
            next_block_height,
            state_view.latest_block().map_or(0, |block| {
                u64::try_from(block.header().creation_time().as_millis()).unwrap_or(u64::MAX)
            }),
        );

        for (tx, routing_plan) in txs {
            let routing_plan = match self.resolve_precomputed_routing_plan_with_view(
                &tx,
                &state_view,
                routing_plan,
            ) {
                Ok(plan) => plan,
                Err(err) => {
                    precheck_failure = Some(Failure {
                        tx: tx.into(),
                        err: Error::UnresolvedRoute {
                            reason: err.to_string(),
                        },
                    });
                    break;
                }
            };
            let routing_decision = routing_plan.coordinator_route();
            let lane_id = routing_decision.lane_id;
            let dataspace_id = routing_decision.dataspace_id;
            trace!(
                lane_id = %lane_id,
                dataspace_id = %dataspace_id,
                tx = %tx.hash(),
                "Pushing to the queue in batch"
            );

            let hash = tx.hash();
            if state_view.transactions.get(&hash).is_some() {
                precheck_failure = Some(Failure {
                    tx: tx.into(),
                    err: Error::InBlockchain,
                });
                break;
            }
            let checked = CheckedTransaction::new_unchecked(tx);
            if self.is_expired(checked.as_accepted()) {
                precheck_failure = Some(Failure {
                    tx: Box::new(checked.into_accepted()),
                    err: Error::Expired,
                });
                break;
            }
            let admission_context = if capture_admission_context {
                match Self::queue_plan_admission_context_in_view(&state_view, &routing_plan) {
                    Ok(context) => Some(context),
                    Err(err) => {
                        precheck_failure = Some(Failure {
                            tx: Box::new(checked.into_accepted()),
                            err: Error::UnresolvedRoute {
                                reason: err.to_string(),
                            },
                        });
                        break;
                    }
                }
            } else {
                None
            };
            match self.prepare_checked_for_enqueue(
                checked,
                routing_plan,
                &mut state_access,
                None,
                QueueAdmissionPreparationMode::Ordinary,
                #[cfg(feature = "telemetry")]
                telemetry_handle,
            ) {
                Ok(mut admission) => {
                    admission.admission_context = admission_context;
                    prepared.push(admission);
                }
                Err(failure) => {
                    precheck_failure = Some(failure);
                    break;
                }
            }
        }
        match self.enqueue_prepared_admissions(
            prepared,
            backpressure_telemetry,
            PlanJournalAdmissionMode::OptionalDurable,
        ) {
            Ok(notifications) => {
                let accepted = notifications.len();
                self.publish_admission_notifications(&notifications);
                if let Some(failure) = precheck_failure {
                    Err(failure)
                } else {
                    Ok(accepted)
                }
            }
            Err((notifications, failure)) => {
                self.publish_admission_notifications(&notifications);
                Err(failure)
            }
        }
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
        self.push_in_view(tx, &state_view)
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

    /// Reinsert a previously admitted transaction with a precomputed full routing plan.
    ///
    /// # Errors
    /// Propagates [`Failure`] when queue limits reject the transaction.
    #[cfg(test)]
    pub(crate) fn push_requeued_with_routing_plan(
        &self,
        tx: AcceptedTransaction<'static>,
        routing_plan: RoutingPlan,
        state: &State,
    ) -> Result<(), Failure> {
        let _lifecycle_guard = state.lock_lane_lifecycle_work_admission();
        let hash = tx.hash();
        if state.has_committed_transaction(hash) {
            return Err(Failure {
                tx: Box::new(tx),
                err: Error::InBlockchain,
            });
        }

        let checked = CheckedTransaction::new_unchecked(tx);
        if self.is_expired(checked.as_accepted()) {
            return Err(Failure {
                tx: Box::new(checked.into_accepted()),
                err: Error::Expired,
            });
        }

        let state_view = state.view();
        self.sync_nexus_routing_with_view(&state_view);
        let routing_plan = match self.resolve_precomputed_routing_plan_with_view(
            checked.as_accepted(),
            &state_view,
            routing_plan,
        ) {
            Ok(plan) => plan,
            Err(err) => {
                return Err(Failure {
                    tx: Box::new(checked.into_accepted()),
                    err: Error::UnresolvedRoute {
                        reason: err.to_string(),
                    },
                });
            }
        };
        let admission_context =
            match Self::queue_plan_admission_context_in_view(&state_view, &routing_plan) {
                Ok(context) => context,
                Err(err) => {
                    return Err(Failure {
                        tx: Box::new(checked.into_accepted()),
                        err: Error::UnresolvedRoute {
                            reason: err.to_string(),
                        },
                    });
                }
            };
        drop(state_view);
        let routing_decision = routing_plan.coordinator_route();

        #[cfg(feature = "telemetry")]
        let telemetry_handle = state.metrics();
        #[cfg(feature = "telemetry")]
        let pending_teu = Self::compute_teu_weight(checked.as_accepted());
        #[cfg(feature = "telemetry")]
        let backpressure_telemetry: Option<&StateTelemetry> = Some(telemetry_handle);
        #[cfg(not(feature = "telemetry"))]
        let backpressure_telemetry: Option<&StateTelemetry> = None;

        let encoded_len = Self::compute_tx_encoded_len(checked.as_accepted());
        let proposal_gas_cost =
            Self::compute_proposal_gas_cost(checked.as_accepted()).map_err(|error| Failure {
                tx: Box::new(checked.as_accepted().clone()),
                err: Error::NexusFeeAdmissionRejected {
                    code: FeeRejectionCode::InvalidGasLimit,
                    reason: error.to_string(),
                },
            })?;
        let lane_id = routing_decision.lane_id;
        let dataspace_id = routing_decision.dataspace_id;
        let enqueue_at_ms = Self::duration_to_millis(self.time_source.get_unix_time());
        let prepared = PreparedQueueAdmission {
            checked,
            hash,
            routing_decision,
            routing_plan,
            encoded_len,
            proposal_gas_cost,
            enqueued_at_ms: enqueue_at_ms,
            admission_context: Some(admission_context),
            global_admission_identity: None,
            expected_journal_record_digest: None,
            replayed_journal_record_digest: None,
            fee_reservation: None,
            #[cfg(feature = "telemetry")]
            pending_teu,
        };
        self.enqueue_prepared_admissions(
            vec![prepared],
            backpressure_telemetry,
            PlanJournalAdmissionMode::OptionalDurable,
        )
        .map_err(|(_, failure)| failure)?;
        #[cfg(feature = "telemetry")]
        self.publish_teu_backlog_metric_keys(
            Some(telemetry_handle),
            [lane_id].into_iter(),
            [(lane_id, dataspace_id)].into_iter(),
        );
        iroha_logger::debug!(
            tx = %hash,
            lane_id = %lane_id,
            dataspace_id = %dataspace_id,
            queued = self.tx_hashes.len(),
            "transaction enqueued from consensus requeue"
        );
        self.publish_backpressure_state(self.active_len(), backpressure_telemetry);
        // Consensus requeue batches publish newly restored and already-resident hashes together
        // after the full ownership-transfer pass. Keeping gossip out of this primitive prevents
        // a successfully restored hash from being enqueued twice.
        let _ = self.events_sender.send(
            TransactionEvent {
                hash,
                block_height: None,
                lane_id,
                dataspace_id,
                status: TransactionStatus::Queued,
            }
            .into(),
        );
        trace!(
            lane_id = %lane_id,
            dataspace_id = %dataspace_id,
            len = self.tx_hashes.len(),
            "Transaction queue length"
        );
        self.wake_sumeragi();
        Ok(())
    }

    /// Drop all queued transactions and gossip buffers.
    ///
    /// Used when a peer is removed from the topology so it stops advertising stale transactions.
    pub fn clear_all(&self) {
        self.wait_for_all_durability_transitions();
        let journal_removals;
        {
            let mut queue_guard = self.push_remove_lock.lock();
            while !self.durability_transitions.lock().is_empty() {
                drop(queue_guard);
                self.wait_for_all_durability_transitions();
                queue_guard = self.push_remove_lock.lock();
            }
            journal_removals = self
                .durable_plan_claims
                .iter()
                .map(|claim| {
                    (
                        claim.entrypoint_hash.clone(),
                        claim.routing_plan.digest(),
                        claim.journal_record_digest,
                    )
                })
                .collect::<Vec<_>>();
            let queued_hashes = {
                let mut age_ring = self.queued_age_ring.lock();
                let hashes = core::iter::from_fn(|| self.tx_hashes.pop()).collect::<Vec<_>>();
                self.clear_queued_age_index_locked(&mut age_ring);
                hashes
            };
            for hash in queued_hashes {
                if self.txs.remove(&hash).is_some() {
                    self.untrack_active_transaction();
                }
                self.routing_decisions.remove(&hash);
                if let Some((_, plan)) = self.routing_plans.remove(&hash) {
                    let _ = routing_ledger::take_plan(&hash);
                    let _ = plan;
                } else {
                    let _ = routing_ledger::take_plan(&hash);
                }
                let _ = routing_ledger::take(&hash);
                self.removed_hashes.remove(&hash);
            }
            let remaining_plans = self
                .routing_plans
                .iter()
                .map(|entry| (*entry.key(), entry.value().clone()))
                .collect::<Vec<_>>();
            for (hash, _plan) in remaining_plans {
                let _ = routing_ledger::take(&hash);
                let _ = routing_ledger::take_plan(&hash);
            }
            let remaining_hashes = self
                .txs
                .iter()
                .map(|entry| *entry.key())
                .collect::<Vec<_>>();
            for hash in remaining_hashes {
                if self.txs.remove(&hash).is_some() {
                    self.untrack_active_transaction();
                }
                let _ = routing_ledger::take(&hash);
                let _ = routing_ledger::take_plan(&hash);
                self.removed_hashes.remove(&hash);
            }
            while self.tx_gossip.pop().is_some() {}
            self.fee_admission_reservations.lock().live_by_hash.clear();
            self.txs_per_user.clear();
            self.expiry_ring_members.clear();
            self.expiry_ring.lock().clear();
            self.tx_encoded_len.clear();
            self.retained_bytes.store(0, Ordering::Relaxed);
            self.tx_gas_cost.clear();
            self.tx_enqueued_at_ms.clear();
            self.fifo_order_by_hash.clear();
            *self.next_fifo_ordinal.lock() = 1;
            self.routing_decisions.clear();
            self.routing_plans.clear();
            self.durable_plan_claims.clear();
            {
                let mut store = self.lane_reservations.lock();
                self.reconcile_missing_reservation_payloads_locked(&mut store);
            }
            #[cfg(feature = "telemetry")]
            {
                self.tx_teu.clear();
                self.lane_teu_pending.clear();
                self.dataspace_teu_pending.clear();
            }
        }
        let journal_flush = self.record_plan_journal_removes_deferred(journal_removals);
        self.flush_plan_journal_deferred(journal_flush);
        self.publish_backpressure_state(self.active_len(), None);
    }

    fn record_inflight_guard(&self) {
        self.inflight_guards.fetch_add(1, Ordering::Relaxed);
    }

    fn begin_selection_attempt(&self) -> QueueSelectionAttempt<'_> {
        self.selection_attempts.fetch_add(1, Ordering::AcqRel);
        QueueSelectionAttempt {
            counter: &self.selection_attempts,
        }
    }

    fn release_inflight_guard(&self) {
        let prev = self.inflight_guards.fetch_sub(1, Ordering::Relaxed);
        debug_assert!(prev > 0, "inflight guard counter underflow");
    }

    /// Pop single transaction from the queue. Removes all transactions that fail the `tx_check`.
    ///
    /// This is part of Sumeragi's single-consumer path and must be serialized with every other pop
    /// and every test-only transaction-guard return for this queue.
    fn pop_from_queue(
        self: &Arc<Self>,
        state_view: &StateView,
        expired_transactions: &mut Vec<ExpiredQueueTransaction>,
    ) -> Option<TransactionGuard> {
        if self.lane_reservation_startup_reconciliation_pending() {
            return None;
        }
        let _selection_attempt = self.begin_selection_attempt();
        #[cfg(feature = "telemetry")]
        let backpressure_telemetry: Option<&StateTelemetry> = Some(state_view.telemetry);
        #[cfg(not(feature = "telemetry"))]
        let backpressure_telemetry: Option<&StateTelemetry> = None;
        let next_block_height = u64::try_from(state_view.height())
            .unwrap_or(u64::MAX)
            .saturating_add(1);
        loop {
            let hash = if let Some(hash) = self.pop_queued_hash() {
                hash
            } else {
                if self.resync_hash_queue_if_needed(state_view) {
                    continue;
                }
                return None;
            };
            if self.removed_hashes.remove(&hash).is_some() {
                continue;
            }

            let tx_arc = if let Some(entry) = self.txs.get(&hash) {
                Arc::clone(entry.value())
            } else {
                self.untrack_expiry_hash(&hash);
                #[cfg(test)]
                self.vacant_entry_warnings.fetch_add(1, Ordering::Relaxed);
                warn!("Looks like we're experiencing a high load");
                continue;
            };

            if let Err(e) = self.check_tx(
                tx_arc.as_ref(),
                tx_arc.as_ref().is_in_blockchain(state_view),
            ) {
                if matches!(e, Error::Expired) {
                    match self.global_admission_registry_match_for_hash(hash, state_view) {
                        Ok(Some((
                            _,
                            QueuePlanAdmissionRegistryMatch::Absent
                            | QueuePlanAdmissionRegistryMatch::Exact,
                        ))) => {
                            if let Err(reason) = self
                                .restore_popped_globally_bound_hash(hash, backpressure_telemetry)
                            {
                                self.mark_accepted_work_validation_fault(
                                    hash,
                                    "global_admission_expiry_restore",
                                    &reason,
                                    backpressure_telemetry,
                                );
                            }
                            // Once admission is globally bound, wall-clock TTL cannot revoke
                            // accepted ownership while its carrier is pending or canonical.
                            return None;
                        }
                        Ok(Some((binding, QueuePlanAdmissionRegistryMatch::Conflict))) => {
                            match self.reject_exact_queue_plan_admission_claim(&binding) {
                                Ok(true) => continue,
                                Ok(false) => {
                                    if let Err(reason) = self.restore_popped_globally_bound_hash(
                                        hash,
                                        backpressure_telemetry,
                                    ) {
                                        self.mark_accepted_work_validation_fault(
                                            hash,
                                            "global_admission_conflict_restore",
                                            &reason,
                                            backpressure_telemetry,
                                        );
                                    }
                                    return None;
                                }
                                Err(error) => {
                                    self.retain_popped_hash_after_validation_failure(
                                        hash,
                                        "global_admission_conflict_rejection",
                                        &error,
                                        backpressure_telemetry,
                                    );
                                    return None;
                                }
                            }
                        }
                        Ok(None) => {}
                        Err(reason) => {
                            self.retain_popped_hash_after_validation_failure(
                                hash,
                                "global_admission_expiry_registry",
                                &reason,
                                backpressure_telemetry,
                            );
                            return None;
                        }
                    }
                }
                iroha_logger::warn!(
                    tx = %hash,
                    ?e,
                    "dropping transaction during queue pop (check_tx)"
                );
                iroha_logger::trace!(?hash, ?e, "dropping transaction during queue pop");
                // Drop the cloned arc before removing to keep expiration recovery effective.
                drop(tx_arc);
                self.wait_for_durability_transitions(&[hash]);
                let (removed, journal_removal) = loop {
                    let queue_guard = self.push_remove_lock.lock();
                    if self.durability_transition_active(&hash) {
                        drop(queue_guard);
                        self.wait_for_durability_transitions(&[hash]);
                        continue;
                    }
                    let removed = self.txs.remove(&hash).map(|(_, removed_tx)| {
                        self.fee_admission_reservations.lock().release(&hash);
                        self.untrack_active_transaction();
                        self.untrack_expiry_hash(&hash);
                        if let Some(authority) = removed_tx.as_ref().as_ref().authority_opt() {
                            self.decrease_per_user_tx_count(authority);
                        }
                        let (routing, _removed_plan, journal_removal) =
                            self.remove_routing_metadata_plan_first(hash);
                        #[cfg(feature = "telemetry")]
                        self.record_teu_dequeue(&hash, Some(state_view.telemetry));
                        (removed_tx, routing, journal_removal)
                    });
                    let journal_removal = removed
                        .as_ref()
                        .and_then(|(_, _, journal_removal)| journal_removal.clone());
                    self.remove_tx_encoded_len(&hash);
                    self.tx_gas_cost.remove(&hash);
                    self.tx_enqueued_at_ms.remove(&hash);
                    self.fifo_order_by_hash.remove(&hash);
                    self.remove_queued_age(&hash);
                    break (removed, journal_removal);
                };
                if let Some(removal) = journal_removal {
                    self.record_plan_journal_remove(removal);
                }
                if let Some((removed_tx, routing, _)) = removed {
                    if let Error::Expired = e
                        && let Ok(tx) = Arc::try_unwrap(removed_tx)
                    {
                        expired_transactions.push(ExpiredQueueTransaction {
                            tx: tx.into_accepted(),
                            routing,
                        });
                    }
                }
                continue;
            }

            let routing_plan = match self.immutable_queued_routing_plan_with_view(
                hash,
                tx_arc.as_ref(),
                state_view,
            ) {
                Ok(Some(routing_plan)) => routing_plan,
                Ok(None) => {
                    let queue_guard = self.push_remove_lock.lock();
                    let restore_error = self.restore_popped_hash_locked(hash);
                    drop(queue_guard);
                    if let Err(error) = restore_error {
                        self.mark_accepted_work_validation_fault(
                            hash,
                            "proposal_transition_restore",
                            &error,
                            backpressure_telemetry,
                        );
                    }
                    return None;
                }
                Err(err) => {
                    iroha_logger::error!(
                        tx = %hash,
                        reason = %err,
                        reason_label = err.as_label(),
                        "retaining transaction after immutable routing validation failed during queue pop"
                    );
                    self.retain_popped_hash_after_validation_failure(
                        hash,
                        "proposal_routing",
                        &err,
                        backpressure_telemetry,
                    );
                    return None;
                }
            };
            let routing = routing_plan.coordinator_route();
            if self.transaction_selection_durability_faulted() {
                self.retain_popped_hash_after_validation_failure(
                    hash,
                    "proposal_durability_gate",
                    "queue durability fault latched during routing revalidation",
                    backpressure_telemetry,
                );
                return None;
            }

            let fee_recheck = tx_arc.as_accepted().external().map_or(Ok(()), |_| {
                self.recheck_external_nexus_fee_admission(
                    tx_arc.as_accepted(),
                    state_view.world(),
                    &state_view.nexus,
                    &state_view.pipeline,
                    next_block_height,
                    Some(routing.dataspace_id),
                )
                .and_then(|reservation| {
                    self.fee_admission_reservations
                        .lock()
                        .refresh(hash, reservation)
                })
            });
            if let Err(e) = fee_recheck {
                iroha_logger::error!(
                    tx = %hash,
                    ?e,
                    "retaining transaction after fee revalidation failed during queue pop"
                );
                self.retain_popped_hash_after_validation_failure(
                    hash,
                    "proposal_fee",
                    &e,
                    backpressure_telemetry,
                );
                return None;
            }
            if self.transaction_selection_durability_faulted() {
                self.retain_popped_hash_after_validation_failure(
                    hash,
                    "proposal_durability_gate",
                    "queue durability fault latched during fee revalidation",
                    backpressure_telemetry,
                );
                return None;
            }

            #[cfg(test)]
            let queue_position = self.guard_sequence.fetch_add(1, Ordering::Relaxed);
            let encoded_len = self
                .tx_encoded_len
                .get(&hash)
                .map(|entry| *entry.value())
                .unwrap_or_else(|| Self::compute_tx_encoded_len(tx_arc.as_accepted()));
            let gas_cost = if let Some(entry) = self.tx_gas_cost.get(&hash) {
                *entry
            } else {
                match Self::compute_proposal_gas_cost(tx_arc.as_accepted()) {
                    Ok(gas_cost) => gas_cost,
                    Err(error) => {
                        self.retain_popped_hash_after_validation_failure(
                            hash,
                            "proposal_gas",
                            &error,
                            backpressure_telemetry,
                        );
                        return None;
                    }
                }
            };
            #[cfg(feature = "telemetry")]
            let telemetry_clone = state_view.telemetry.clone();
            self.record_inflight_guard();
            let guard = TransactionGuard {
                tx: tx_arc,
                queue: Arc::clone(self),
                routing,
                routing_plan,
                #[cfg(test)]
                queue_position,
                encoded_len,
                gas_cost,
                released: false,
                #[cfg(feature = "telemetry")]
                telemetry: Some(telemetry_clone),
            };
            self.publish_backpressure_state(self.active_len(), backpressure_telemetry);
            return Some(guard);
        }
    }

    /// Rebuild the hash queue when it is empty but transactions remain in the map.
    /// Skip resync if there are in-flight guards to avoid re-enqueuing active selections.
    fn resync_hash_queue_if_needed_with_telemetry(
        &self,
        backpressure_telemetry: Option<&StateTelemetry>,
    ) -> bool {
        if self.transaction_selection_durability_faulted()
            || self.lane_reservation_startup_reconciliation_pending()
        {
            return false;
        }
        if !self.tx_hashes.is_empty() || self.materialized_active_len() == 0 {
            return false;
        }
        if self.inflight_guards.load(Ordering::Relaxed) > 0 {
            return false;
        }

        let _guard = self.push_remove_lock.lock();
        if self.transaction_selection_durability_faulted()
            || self.lane_reservation_startup_reconciliation_pending()
        {
            return false;
        }
        if !self.tx_hashes.is_empty() || self.materialized_active_len() == 0 {
            return false;
        }

        let total = self.materialized_active_len();
        let live_reservations = self.lane_reservations.lock().live_hashes();
        // Rebuild only from the durable admission ordinals. Hash order is deterministic but is
        // not FIFO and would let an index-recovery boundary reorder already accepted work.
        let ordered_hashes = {
            let mut ordered = Vec::with_capacity(total.saturating_sub(live_reservations.len()));
            let mut seen_ordinals = BTreeSet::new();
            let mut invalid = None;
            for hash in self.txs.iter().map(|entry| *entry.key()).filter(|hash| {
                !live_reservations.contains(hash) && !self.durability_transition_active(hash)
            }) {
                let Some(order) = self
                    .fifo_order_by_hash
                    .get(&hash)
                    .map(|entry| *entry.value())
                else {
                    invalid = Some((
                        hash,
                        "queued transaction is missing its durable FIFO order identity".to_owned(),
                    ));
                    break;
                };
                if let Err(reason) = order.validate() {
                    invalid = Some((hash, reason.to_owned()));
                    break;
                }
                if !seen_ordinals.insert(order.ordinal) {
                    invalid = Some((
                        hash,
                        format!(
                            "durable FIFO ordinal {} is assigned to multiple queued transactions",
                            order.ordinal
                        ),
                    ));
                    break;
                }
                ordered.push((order.ordinal, hash));
            }
            if invalid.is_none() && ordered.len() > self.tx_hashes.capacity() {
                invalid = Some((
                    ordered
                        .first()
                        .expect("non-zero queue capacity makes an oversized recovery nonempty")
                        .1,
                    "durable FIFO recovery exceeds queue capacity".to_owned(),
                ));
            }
            if let Some((hash, reason)) = invalid {
                drop(_guard);
                self.mark_accepted_work_validation_fault(
                    hash,
                    "queue_fifo_resync",
                    &reason,
                    backpressure_telemetry,
                );
                return false;
            }
            ordered.sort_unstable_by_key(|(ordinal, _)| *ordinal);
            ordered
                .into_iter()
                .map(|(_, hash)| hash)
                .collect::<Vec<_>>()
        };

        let inserted = ordered_hashes.len();
        {
            let mut age_ring = self.queued_age_ring.lock();
            for hash in ordered_hashes.iter().copied() {
                self.tx_hashes
                    .push(hash)
                    .expect("preflighted durable FIFO recovery must fit queue capacity");
                self.removed_hashes.remove(&hash);
            }
            if inserted > 0 {
                self.rebuild_queued_age_index_locked(&mut age_ring, ordered_hashes);
            }
        }

        if inserted > 0 {
            self.removed_hashes.clear();
            self.publish_backpressure_state(self.active_len(), backpressure_telemetry);
            warn!(
                queued = self.tx_hashes.len(),
                total, "queue hash index was empty; rebuilt from queued transactions"
            );
            return true;
        }

        false
    }

    /// Rebuild the hash queue when it is empty but transactions remain in the map.
    /// Skip resync if there are in-flight guards to avoid re-enqueuing active selections.
    fn resync_hash_queue_if_needed(&self, state_view: &StateView) -> bool {
        #[cfg(feature = "telemetry")]
        let backpressure_telemetry: Option<&StateTelemetry> = Some(state_view.telemetry);
        #[cfg(not(feature = "telemetry"))]
        let backpressure_telemetry: Option<&StateTelemetry> = None;
        #[cfg(not(feature = "telemetry"))]
        let _ = state_view;
        self.resync_hash_queue_if_needed_with_telemetry(backpressure_telemetry)
    }

    /// Return the number of transactions tracked by the queue.
    ///
    /// Durable reservation owners awaiting exact payload replay consume capacity alongside
    /// materialized queued and in-flight transactions.
    pub fn active_len(&self) -> usize {
        self.materialized_active_len().saturating_add(
            self.missing_reservation_payload_count
                .load(Ordering::Relaxed),
        )
    }

    fn materialized_active_len(&self) -> usize {
        self.active_count.load(Ordering::Relaxed)
    }

    /// Return the number of transactions still awaiting selection from the queue.
    pub fn queued_len(&self) -> usize {
        let _age_ring = self.queued_age_ring.lock();
        if self.tx_hashes.is_empty() {
            return 0;
        }
        self.queued_count.load(Ordering::Relaxed)
    }

    /// Return the queue's estimated retained bytes, including payload-less reservation owners.
    pub fn retained_bytes(&self) -> u64 {
        self.materialized_retained_bytes().saturating_add(
            Self::retained_byte_cost_floor_for_transactions(
                self.missing_reservation_payload_count
                    .load(Ordering::Relaxed),
            ),
        )
    }

    fn materialized_retained_bytes(&self) -> u64 {
        self.retained_bytes.load(Ordering::Relaxed)
    }

    /// Register exact hashes before releasing the queue lock for a durability barrier.
    ///
    /// The returned guard must outlive both the journal operation and the final in-memory
    /// publication or rollback. Exact-hash removals wait on the guard without holding
    /// `push_remove_lock`, while unrelated queue work remains independent.
    fn begin_durability_transition_locked(
        &self,
        hashes: impl IntoIterator<Item = SignedTxHash>,
    ) -> Result<QueueDurabilityTransition<'_>, SignedTxHash> {
        let mut seen = HashSet::new();
        let hashes = hashes
            .into_iter()
            .filter(|hash| seen.insert(*hash))
            .collect::<Vec<_>>();
        let mut active = self.durability_transitions.lock();
        if let Some(hash) = hashes.iter().find(|hash| active.contains(hash)).copied() {
            return Err(hash);
        }
        for hash in &hashes {
            active.insert(*hash);
        }
        drop(active);
        Ok(QueueDurabilityTransition {
            queue: self,
            hashes,
        })
    }

    fn durability_transition_active(&self, hash: &SignedTxHash) -> bool {
        self.durability_transitions.lock().contains(hash)
    }

    fn wait_for_durability_transitions(&self, hashes: &[SignedTxHash]) {
        let mut active = self.durability_transitions.lock();
        while hashes.iter().any(|hash| active.contains(hash)) {
            self.durability_transition_done.wait(&mut active);
        }
    }

    fn wait_for_all_durability_transitions(&self) {
        let mut active = self.durability_transitions.lock();
        while !active.is_empty() {
            self.durability_transition_done.wait(&mut active);
        }
    }

    /// Return the configured retained-byte budget for the queue.
    pub fn max_retained_bytes(&self) -> NonZeroU64 {
        self.max_retained_bytes
    }

    /// Override retained-byte accounting in tests and return the resulting pressure snapshot.
    #[cfg(test)]
    pub fn set_retained_bytes_for_tests(&self, retained_bytes: u64) -> QueuePressureSnapshot {
        self.retained_bytes.store(retained_bytes, Ordering::Relaxed);
        self.pressure_snapshot()
    }

    fn track_active_transaction(&self) {
        self.active_count.fetch_add(1, Ordering::Relaxed);
    }

    fn untrack_active_transaction(&self) {
        Self::decrement_atomic_count(&self.active_count, "active transaction");
    }

    fn track_queued_hash(&self) {
        self.queued_count.fetch_add(1, Ordering::Relaxed);
    }

    fn untrack_queued_hash(&self) {
        Self::decrement_atomic_count(&self.queued_count, "queued transaction");
    }

    #[cfg(test)]
    fn assert_pressure_counters_consistent_for_tests(&self) {
        assert_eq!(
            self.active_len(),
            self.txs.len(),
            "active transaction counter must match tracked transactions"
        );
        assert_eq!(
            self.queued_count.load(Ordering::Relaxed),
            self.queued_tx_enqueued_at_ms.len(),
            "queued transaction counter must match queued-age index"
        );
        if self.tx_hashes.is_empty() {
            assert_eq!(
                self.queued_len(),
                0,
                "empty hash queue must report zero queued transactions"
            );
        } else {
            assert_eq!(
                self.queued_len(),
                self.queued_tx_enqueued_at_ms.len(),
                "queued length must match queued-age index while the hash queue is non-empty"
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

    /// Track a queued transaction hash for TTL sweeps.
    fn track_expiry_hash(&self, hash: SignedTxHash) {
        if self.expiry_ring_members.insert(hash, ()).is_none() {
            let mut ring = self.expiry_ring.lock();
            ring.push_back(hash);
        }
    }

    /// Drop a transaction hash from TTL sweep tracking.
    fn untrack_expiry_hash(&self, hash: &SignedTxHash) {
        self.expiry_ring_members.remove(hash);
    }

    /// Remove expired transactions if the configured sweep interval has elapsed.
    ///
    /// A zero interval disables throttling, not reclamation: every caller runs a
    /// bounded sweep. This keeps the queue live for an explicit zero-duration
    /// configuration instead of turning the TTL mechanism off.
    pub(crate) fn cull_expired_entries_if_due(&self) -> usize {
        if self.lane_reservation_startup_reconciliation_pending() {
            return 0;
        }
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

    /// Gets transactions till they fill whole block or till the end of queue.
    ///
    /// This test helper participates in Sumeragi's single-consumer contract and must not run in
    /// parallel with another pop or transaction-guard return.
    #[cfg(test)]
    fn collect_transactions_for_block(
        self: &Arc<Self>,
        state_view: &StateView,
        max_txs_in_block: NonZeroUsize,
    ) -> Vec<TransactionGuard> {
        let mut transactions = Vec::with_capacity(max_txs_in_block.get());
        self.get_transactions_for_block(state_view, max_txs_in_block, &mut transactions);
        transactions
    }

    /// Put transactions into provided vector until they fill the whole block or there are no more transactions in the queue.
    ///
    /// Sumeragi's single consumer must serialize this operation with every other transaction pop
    /// and transaction-guard return for this queue.
    pub fn get_transactions_for_block(
        self: &Arc<Self>,
        state_view: &StateView,
        max_txs_in_block: NonZeroUsize,
        transactions: &mut Vec<TransactionGuard>,
    ) {
        self.get_transactions_for_block_internal(max_txs_in_block, transactions, |expired| {
            self.pop_from_queue(state_view, expired)
        });
    }

    /// Put transactions into the provided vector from one lifecycle-fenced state generation.
    ///
    /// Sumeragi's single consumer must serialize this operation with every other transaction pop
    /// and transaction-guard return for this queue.
    pub fn get_transactions_for_block_with_state(
        self: &Arc<Self>,
        state: &State,
        max_txs_in_block: NonZeroUsize,
        transactions: &mut Vec<TransactionGuard>,
    ) {
        let _lifecycle_guard = state.lock_lane_lifecycle_work_admission();
        let _ = self.sync_nexus_routing_with_state(state);
        let state_view = state.view();
        self.sync_nexus_routing_with_view(&state_view);
        self.get_transactions_for_block(&state_view, max_txs_in_block, transactions);
    }

    fn get_transactions_for_block_internal<F>(
        self: &Arc<Self>,
        max_txs_in_block: NonZeroUsize,
        transactions: &mut Vec<TransactionGuard>,
        mut pop_next: F,
    ) where
        F: FnMut(&mut Vec<ExpiredQueueTransaction>) -> Option<TransactionGuard>,
    {
        if transactions.len() >= max_txs_in_block.get()
            || self.lane_reservation_startup_reconciliation_pending()
        {
            return;
        }

        // Sweep the bounded expiry ring on the configured cadence before selecting block work.
        // This keeps expired entries from retaining capacity even when the hash FIFO remains
        // populated and makes the configured cull interval effective in production.
        let _ = self.cull_expired_entries_if_due();

        let mut expired_transactions = Vec::new();

        let txs_from_queue = core::iter::from_fn(|| pop_next(&mut expired_transactions));

        let transactions_hashes: IndexSet<SignedTxHash> =
            transactions.iter().map(|tx| tx.as_ref().hash()).collect();
        let txs = txs_from_queue
            .filter(|tx| !transactions_hashes.contains(&tx.as_ref().hash()))
            .take(max_txs_in_block.get() - transactions.len());
        for tx in txs {
            iroha_logger::debug!(tx = %tx.as_ref().hash(), "queue pop selected transaction");
            transactions.push(tx);
        }

        expired_transactions
            .into_iter()
            .map(|expired| {
                let hash = expired.tx.as_ref().hash();
                let routing = expired.routing;
                TransactionEvent {
                    hash,
                    block_height: None,
                    lane_id: routing.lane_id,
                    dataspace_id: routing.dataspace_id,
                    status: TransactionStatus::Expired,
                }
            })
            .for_each(|e| {
                let _ = self.events_sender.send(e.into());
            });
    }

    /// Apply lane-level TEU limits to the provided transaction guards, returning guards whose
    /// transactions must be deferred because their lane would exceed the configured capacity.
    ///
    /// Deferred guards retain the queue's original reservations and metadata. Callers may inspect
    /// their accepted transactions and routing plans, then hand them to the queue's atomic
    /// guard-return path.
    #[cfg(test)]
    pub fn enforce_lane_teu_limits(
        &self,
        guards: &mut Vec<TransactionGuard>,
    ) -> Vec<TransactionGuard> {
        let mut consumed_teu = BTreeMap::new();
        self.enforce_lane_teu_limits_with_consumption(guards, &mut consumed_teu)
    }

    /// Apply lane-level TEU limits and return deferred guards with their full routing plans intact.
    ///
    /// The guards remain authoritative owners of the queue entries; this method never clones a
    /// transaction and drops its guard.
    #[cfg(test)]
    pub fn enforce_lane_teu_limits_with_consumption_and_routing_plans(
        &self,
        guards: &mut Vec<TransactionGuard>,
        consumed_teu: &mut BTreeMap<LaneId, u64>,
    ) -> Vec<TransactionGuard> {
        if guards.is_empty() {
            return Vec::new();
        }

        let mut retained: Vec<TransactionGuard> = Vec::with_capacity(guards.len());
        let mut deferred: Vec<TransactionGuard> = Vec::new();

        let mut drained = std::mem::take(guards);
        drained.sort_by(|left, right| {
            let left_route = left.routing();
            let right_route = right.routing();
            left_route
                .lane_id
                .cmp(&right_route.lane_id)
                .then_with(|| left_route.dataspace_id.cmp(&right_route.dataspace_id))
                .then_with(|| left.queue_position.cmp(&right.queue_position))
                .then_with(|| left.tx.as_ref().hash().cmp(&right.tx.as_ref().hash()))
        });
        for guard in drained {
            let routing = guard.routing();
            let lane_id = routing.lane_id;
            let limits = self.nexus_limits.read().for_lane(lane_id);
            let teu = guard.teu_weight();
            let used = consumed_teu.entry(lane_id).or_insert(0);
            let new_total = used.saturating_add(teu);
            // Admit overweight transactions when the configured TEU cap is zero (disabled) or
            // when the first transaction of the batch already exceeds the cap. Otherwise the
            // pacemaker would livelock, constantly re-queuing an unservable transaction.
            let is_first_for_lane = *used == 0;
            if limits.teu_capacity == 0 || (new_total > limits.teu_capacity && is_first_for_lane) {
                iroha_logger::warn!(
                    lane_id = %lane_id,
                    teu,
                    configured_teu_capacity = limits.teu_capacity,
                    "admitting transaction that exceeds lane TEU capacity to avoid starvation"
                );
                *used = new_total;
                retained.push(guard);
                continue;
            }
            if new_total > limits.teu_capacity {
                guard.record_lane_teu_deferral(lane_id, "cap_exceeded", teu);
                deferred.push(guard);
                continue;
            }
            *used = new_total;
            retained.push(guard);
        }

        *guards = retained;
        deferred
    }

    /// Apply lane-level TEU limits to the provided transaction guards, taking into account any
    /// previously consumed TEU recorded in `consumed_teu`. Returns guards that must be
    /// deferred because serving them would exceed the configured lane capacity.
    #[cfg(test)]
    pub fn enforce_lane_teu_limits_with_consumption(
        &self,
        guards: &mut Vec<TransactionGuard>,
        consumed_teu: &mut BTreeMap<LaneId, u64>,
    ) -> Vec<TransactionGuard> {
        self.enforce_lane_teu_limits_with_consumption_and_routing_plans(guards, consumed_teu)
    }

    fn duration_to_millis(duration: Duration) -> u64 {
        u64::try_from(duration.as_millis()).unwrap_or(u64::MAX)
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

    fn record_queued_age_locked(
        &self,
        age_ring: &mut VecDeque<(SignedTxHash, u64)>,
        hash: SignedTxHash,
        enqueued_at_ms: u64,
    ) {
        if self
            .queued_tx_enqueued_at_ms
            .insert(hash, enqueued_at_ms)
            .is_none()
        {
            self.track_queued_hash();
        }
        age_ring.push_back((hash, enqueued_at_ms));
    }

    fn validate_reservation_scope_against_view(
        state_view: &impl StateReadOnly,
        scope: LaneQueueReservationScopeV1,
    ) -> Result<(), LaneQueueReservationError> {
        let incarnation = state_view
            .lane_incarnation_at_height(scope.lane_id, scope.proposal_height)
            .ok_or(LaneQueueReservationError::StaleLaneIncarnation)?;
        if incarnation != scope.lane_incarnation {
            return Err(LaneQueueReservationError::StaleLaneIncarnation);
        }
        let active_dataspace = crate::state::consensus_lane_dataspace_at_height(
            scope.lane_id,
            state_view.nexus(),
            scope.proposal_height,
        );
        if active_dataspace != Some(scope.dataspace_id) {
            return Err(LaneQueueReservationError::InactiveRoute);
        }
        Ok(())
    }

    fn validate_live_reservation_against_queue(
        &self,
        record: &LaneQueueReservationRecordV5,
    ) -> Result<(), LaneQueueReservationError> {
        let hash = record.key.signed_transaction_hash;
        let Some(tx) = self.txs.get(&hash) else {
            return Ok(());
        };
        let entrypoint_matches =
            tx.as_accepted().hash_as_entrypoint() == record.key.entrypoint_hash;
        let plan_matches = self.routing_plans.get(&hash).is_some_and(|plan| {
            plan.digest() == record.key.routing_plan_digest
                && plan.coordinator_leg() == record.key.coordinator_leg
        });
        if !entrypoint_matches || !plan_matches {
            return Err(LaneQueueReservationError::Conflict { hash });
        }
        Ok(())
    }

    fn restored_reservation_matches_admission(
        &self,
        hash: SignedTxHash,
        tx: &CheckedTransaction<'static>,
        routing_plan: &RoutingPlan,
    ) -> Result<bool, Error> {
        let Some(fifo_order) =
            self.restored_reservation_fifo_order_for_admission(hash, tx, routing_plan)?
        else {
            return Ok(false);
        };
        self.install_fifo_order_locked(hash, fifo_order)
            .map_err(|error| Error::UnresolvedRoute {
                reason: error.to_string(),
            })?;
        Ok(true)
    }

    /// Return the exact restored reservation order without mutating queue indexes.
    ///
    /// Caller must hold `push_remove_lock`.
    fn restored_reservation_fifo_order_for_admission(
        &self,
        hash: SignedTxHash,
        tx: &CheckedTransaction<'static>,
        routing_plan: &RoutingPlan,
    ) -> Result<Option<LaneQueueFifoOrderV5>, Error> {
        self.restored_reservation_fifo_order_for_identity(
            hash,
            tx.as_accepted().hash_as_entrypoint(),
            routing_plan,
        )
    }

    /// Resolve one exact reservation-side payload owner without mutating queue indexes.
    ///
    /// An exact Commit barrier means the plan was already consumed and must not be replayed.
    /// Any different durable identity for the same compatibility hash fails closed instead of
    /// letting queue-plan replay manufacture a second owner.
    ///
    /// Caller must hold `push_remove_lock`.
    fn restored_reservation_fifo_order_for_identity(
        &self,
        hash: SignedTxHash,
        entrypoint_hash: HashOf<TransactionEntrypoint>,
        routing_plan: &RoutingPlan,
    ) -> Result<Option<LaneQueueFifoOrderV5>, Error> {
        let store = self.lane_reservations.lock();
        if let Some(key) = store
            .commit_barriers
            .iter()
            .find(|key| key.signed_transaction_hash == hash)
        {
            if key.entrypoint_hash == entrypoint_hash
                && key.routing_plan_digest == routing_plan.digest()
                && key.coordinator_leg == routing_plan.coordinator_leg()
            {
                // The lane commit frame became durable before the pending-plan tombstone. Treat
                // this exact old plan as already consumed.
                return Err(Error::InBlockchain);
            }
            return Err(Error::UnresolvedRoute {
                reason:
                    "a durable lane commit barrier owns the same queue hash with a different exact identity"
                        .to_owned(),
            });
        }
        let mut records = store.live_by_hash.get(&hash).into_iter().chain(
            store
                .completed_releases
                .iter()
                .flat_map(|completion| completion.ordered_records.iter())
                .filter(|record| record.key.signed_transaction_hash == hash),
        );
        let Some(record) = records.next() else {
            if store.release_barriers.iter().any(|barrier| {
                barrier
                    .ordered_keys
                    .iter()
                    .any(|key| key.signed_transaction_hash == hash)
            }) {
                return Err(Error::UnresolvedRoute {
                    reason:
                        "a durable lane release barrier lost its exact reservation payload owner"
                            .to_owned(),
                });
            }
            return Ok(None);
        };
        if records.next().is_some() {
            return Err(Error::UnresolvedRoute {
                reason: "multiple durable reservation states own the same queue hash".to_owned(),
            });
        }
        if record.key.entrypoint_hash != entrypoint_hash
            || record.key.routing_plan_digest != routing_plan.digest()
            || record.key.coordinator_leg != routing_plan.coordinator_leg()
        {
            return Err(Error::UnresolvedRoute {
                reason: "restored lane reservation does not match the admitted entrypoint and full routing plan"
                    .to_owned(),
            });
        }
        Ok(Some(record.fifo_order))
    }

    /// Install an exact durable FIFO order or allocate one for a new admission.
    ///
    /// Caller must hold `push_remove_lock`.
    fn ensure_fifo_order_locked(
        &self,
        hash: SignedTxHash,
        durable: Option<LaneQueueFifoOrderV5>,
    ) -> Result<LaneQueueFifoOrderV5, LaneQueueReservationError> {
        if let Some(existing) = self
            .fifo_order_by_hash
            .get(&hash)
            .map(|entry| *entry.value())
        {
            if durable.is_some_and(|expected| expected != existing) {
                return Err(LaneQueueReservationError::InvalidIdentity(format!(
                    "transaction {hash} has a conflicting durable FIFO order identity"
                )));
            }
            return Ok(existing);
        }

        let order = if let Some(order) = durable {
            order
                .validate()
                .map_err(|reason| LaneQueueReservationError::InvalidIdentity(reason.to_owned()))?;
            order
        } else {
            let mut next = self.next_fifo_ordinal.lock();
            if *next == 0 {
                return Err(LaneQueueReservationError::InvalidIdentity(
                    "lane queue FIFO ordinal space is exhausted".to_owned(),
                ));
            }
            let order = LaneQueueFifoOrderV5::new(*next)?;
            *next = next.checked_add(1).unwrap_or(0);
            order
        };
        {
            let mut next = self.next_fifo_ordinal.lock();
            if *next != 0 && *next <= order.ordinal {
                *next = order.ordinal.checked_add(1).unwrap_or(0);
            }
        }
        self.fifo_order_by_hash.insert(hash, order);
        Ok(order)
    }

    /// Install a durable FIFO identity, rejecting reuse by a different tracked hash.
    ///
    /// Caller must hold `push_remove_lock`.
    fn install_fifo_order_locked(
        &self,
        hash: SignedTxHash,
        order: LaneQueueFifoOrderV5,
    ) -> Result<(), LaneQueueReservationError> {
        order
            .validate()
            .map_err(|reason| LaneQueueReservationError::InvalidIdentity(reason.to_owned()))?;
        if self
            .fifo_order_by_hash
            .iter()
            .any(|entry| *entry.key() != hash && entry.value().ordinal == order.ordinal)
        {
            return Err(LaneQueueReservationError::InvalidIdentity(format!(
                "durable FIFO ordinal {} is already owned by another transaction",
                order.ordinal
            )));
        }
        let _ = self.ensure_fifo_order_locked(hash, Some(order))?;
        Ok(())
    }

    /// Reconcile replayed FIFO membership around immutable reservation ordinals.
    ///
    /// The pending-plan journal may be replayed before or after the reservation
    /// journal. Existing FIFO order is authoritative for ordinary hashes, while
    /// durable reservation ordinals reserve exact holes into which lane-owned
    /// hashes are restored. Caller must hold `push_remove_lock`.
    fn reconcile_durable_fifo_orders_locked(
        &self,
        records: &[LaneQueueReservationRecordV5],
    ) -> Result<(), LaneQueueReservationError> {
        let mut durable_by_hash = HashMap::<SignedTxHash, LaneQueueFifoOrderV5>::new();
        let mut durable_ordinal_owner = BTreeMap::<u64, SignedTxHash>::new();
        for record in records {
            record
                .validate()
                .map_err(|reason| LaneQueueReservationError::InvalidIdentity(reason.to_owned()))?;
            let hash = record.key.signed_transaction_hash;
            if let Some(existing) = durable_by_hash.insert(hash, record.fifo_order)
                && existing != record.fifo_order
            {
                return Err(LaneQueueReservationError::Conflict { hash });
            }
            if let Some(existing_hash) =
                durable_ordinal_owner.insert(record.fifo_order.ordinal, hash)
                && existing_hash != hash
            {
                return Err(LaneQueueReservationError::InvalidIdentity(format!(
                    "durable FIFO ordinal {} is owned by two reservations",
                    record.fifo_order.ordinal
                )));
            }
        }

        let fifo = self.fifo_snapshot_locked();
        let present_anchors = fifo
            .iter()
            .enumerate()
            .filter_map(|(index, hash)| {
                durable_by_hash
                    .get(hash)
                    .map(|order| (index, order.ordinal))
            })
            .collect::<Vec<_>>();
        if present_anchors
            .windows(2)
            .any(|anchors| anchors[0].1 >= anchors[1].1)
        {
            return Err(LaneQueueReservationError::InvalidIdentity(
                "replayed reservation FIFO anchors disagree with pending-plan replay order"
                    .to_owned(),
            ));
        }

        let mut assigned = HashMap::<SignedTxHash, LaneQueueFifoOrderV5>::new();
        let mut used = durable_ordinal_owner.into_keys().collect::<BTreeSet<_>>();
        let mut lower = 0_u64;
        let mut cursor = 0usize;
        for (anchor_index, anchor_ordinal) in present_anchors {
            let needed = anchor_index.saturating_sub(cursor);
            let mut candidate = lower.checked_add(1).ok_or_else(|| {
                LaneQueueReservationError::InvalidIdentity(
                    "lane queue FIFO ordinal space is exhausted".to_owned(),
                )
            })?;
            for hash in &fifo[cursor..anchor_index] {
                while used.contains(&candidate) {
                    candidate = candidate.checked_add(1).ok_or_else(|| {
                        LaneQueueReservationError::InvalidIdentity(
                            "lane queue FIFO ordinal space is exhausted".to_owned(),
                        )
                    })?;
                }
                if candidate >= anchor_ordinal {
                    return Err(LaneQueueReservationError::InvalidIdentity(format!(
                        "{needed} replayed FIFO entries do not fit before durable ordinal {anchor_ordinal}"
                    )));
                }
                let order = LaneQueueFifoOrderV5::new(candidate)?;
                assigned.insert(*hash, order);
                used.insert(candidate);
                candidate = candidate.checked_add(1).unwrap_or(0);
            }
            let anchor_hash = fifo[anchor_index];
            assigned.insert(
                anchor_hash,
                *durable_by_hash
                    .get(&anchor_hash)
                    .expect("present FIFO anchor has a durable order"),
            );
            lower = anchor_ordinal;
            cursor = anchor_index.saturating_add(1);
        }

        let mut candidate = lower.checked_add(1).ok_or_else(|| {
            LaneQueueReservationError::InvalidIdentity(
                "lane queue FIFO ordinal space is exhausted".to_owned(),
            )
        })?;
        for hash in &fifo[cursor..] {
            while used.contains(&candidate) {
                candidate = candidate.checked_add(1).ok_or_else(|| {
                    LaneQueueReservationError::InvalidIdentity(
                        "lane queue FIFO ordinal space is exhausted".to_owned(),
                    )
                })?;
            }
            let order = LaneQueueFifoOrderV5::new(candidate)?;
            assigned.insert(*hash, order);
            used.insert(candidate);
            candidate = candidate.checked_add(1).unwrap_or(0);
        }

        for (hash, order) in durable_by_hash {
            assigned.insert(hash, order);
        }
        for (hash, order) in assigned {
            self.fifo_order_by_hash.insert(hash, order);
        }
        let max_ordinal = self
            .fifo_order_by_hash
            .iter()
            .map(|entry| entry.value().ordinal)
            .max()
            .unwrap_or(0);
        *self.next_fifo_ordinal.lock() = max_ordinal.checked_add(1).unwrap_or(0);
        Ok(())
    }

    /// Snapshot FIFO order without changing the relative order of any entry.
    /// Caller must hold `push_remove_lock`.
    fn fifo_snapshot_locked(&self) -> Vec<SignedTxHash> {
        let _age_ring = self.queued_age_ring.lock();
        let mut hashes = Vec::with_capacity(self.tx_hashes.len());
        while let Some(hash) = self.tx_hashes.pop() {
            hashes.push(hash);
        }
        for hash in hashes.iter().copied() {
            self.tx_hashes
                .push(hash)
                .expect("FIFO snapshot restores no more than the queue's original capacity");
        }
        hashes
    }

    /// Remove a hash set from FIFO without changing the order of any unrelated hash.
    /// Caller must hold `push_remove_lock`.
    fn remove_hashes_from_fifo_locked(&self, removed: &HashSet<SignedTxHash>) -> usize {
        if removed.is_empty() {
            return 0;
        }
        let mut age_ring = self.queued_age_ring.lock();
        let mut retained = Vec::with_capacity(self.tx_hashes.len());
        let mut removed_count = 0usize;
        while let Some(hash) = self.tx_hashes.pop() {
            if removed.contains(&hash) {
                self.remove_queued_age_locked(&hash);
                removed_count = removed_count.saturating_add(1);
            } else {
                retained.push(hash);
            }
        }
        for hash in retained {
            self.tx_hashes
                .push(hash)
                .expect("FIFO filtering restores no more than the queue's original capacity");
        }
        // Stale age-ring entries are lazily discarded by `oldest_queued_tx_age_ms`; retaining
        // them avoids an O(n) rewrite while the membership map remains authoritative.
        let _ = &mut age_ring;
        removed_count
    }

    /// Build the exact global FIFO resulting from restoration without mutating queue membership.
    ///
    /// Caller must hold `push_remove_lock`.
    fn fifo_with_released_reservations_locked(
        &self,
        records: &[LaneQueueReservationRecordV5],
    ) -> Result<Vec<SignedTxHash>, LaneQueueReservationError> {
        let mut hashes = self.fifo_snapshot_locked();
        let mut members = hashes.iter().copied().collect::<HashSet<_>>();
        for record in records {
            record
                .validate()
                .map_err(|reason| LaneQueueReservationError::InvalidIdentity(reason.to_owned()))?;
            let hash = record.key.signed_transaction_hash;
            self.install_fifo_order_locked(hash, record.fifo_order)?;
            let Some(tx) = self.txs.get(&hash) else {
                continue;
            };
            if self.is_expired(tx.as_accepted()) {
                continue;
            }
            drop(tx);
            if members.insert(hash) {
                hashes.push(hash);
            }
        }
        if hashes.len() > self.tx_hashes.capacity() {
            return Err(LaneQueueReservationError::InvalidIdentity(
                "released lane reservations exceed queue FIFO capacity".to_owned(),
            ));
        }
        let mut ordered = Vec::with_capacity(hashes.len());
        let mut seen_ordinals = BTreeSet::new();
        for hash in hashes {
            let order = self
                .fifo_order_by_hash
                .get(&hash)
                .map(|entry| *entry.value())
                .ok_or_else(|| {
                    LaneQueueReservationError::InvalidIdentity(format!(
                        "queued transaction {hash} is missing its FIFO order identity"
                    ))
                })?;
            order
                .validate()
                .map_err(|reason| LaneQueueReservationError::InvalidIdentity(reason.to_owned()))?;
            if !seen_ordinals.insert(order.ordinal) {
                return Err(LaneQueueReservationError::InvalidIdentity(format!(
                    "FIFO ordinal {} is assigned to multiple queued transactions",
                    order.ordinal
                )));
            }
            ordered.push((order.ordinal, hash));
        }
        ordered.sort_unstable_by_key(|(ordinal, _)| *ordinal);
        Ok(ordered.into_iter().map(|(_, hash)| hash).collect())
    }

    /// Replace FIFO membership with a preflighted exact order.
    ///
    /// Caller must hold `push_remove_lock`.
    fn replace_fifo_locked(&self, hashes: &[SignedTxHash]) {
        let mut age_ring = self.queued_age_ring.lock();
        while self.tx_hashes.pop().is_some() {}
        self.clear_queued_age_index_locked(&mut age_ring);
        for hash in hashes.iter().copied() {
            self.tx_hashes
                .push(hash)
                .expect("preflighted FIFO restoration must fit queue capacity");
            let enqueued_at_ms = self
                .tx_enqueued_at_ms
                .get(&hash)
                .map_or(0, |entry| *entry.value());
            self.record_queued_age_locked(&mut age_ring, hash, enqueued_at_ms);
        }
    }

    /// Restore one hash removed by selection to its exact durable FIFO position.
    ///
    /// Caller must hold `push_remove_lock`. The stable ordinal, rather than the point at which a
    /// failed validation is observed, determines the restored position.
    fn restore_popped_hash_locked(&self, hash: SignedTxHash) -> Result<(), String> {
        if !self.txs.contains_key(&hash) {
            return Err("selected transaction is no longer tracked".to_owned());
        }
        if self
            .queued_tx_enqueued_at_ms
            .get(&hash)
            .is_some_and(|_| !self.removed_hashes.contains_key(&hash))
        {
            return Ok(());
        }
        if self
            .lane_reservations
            .lock()
            .live_by_hash
            .contains_key(&hash)
        {
            return Err(
                "selected transaction concurrently acquired lane reservation ownership".to_owned(),
            );
        }

        let mut hashes = self.fifo_snapshot_locked();
        if !hashes.contains(&hash) {
            hashes.push(hash);
        }
        if hashes.len() > self.tx_hashes.capacity() {
            return Err("restored transaction would exceed FIFO capacity".to_owned());
        }

        let mut ordered = Vec::with_capacity(hashes.len());
        let mut seen_ordinals = BTreeSet::new();
        for queued_hash in hashes {
            let order = self
                .fifo_order_by_hash
                .get(&queued_hash)
                .map(|entry| *entry.value())
                .ok_or_else(|| {
                    format!(
                        "queued transaction {queued_hash} is missing its durable FIFO order identity"
                    )
                })?;
            order.validate().map_err(str::to_owned)?;
            if !seen_ordinals.insert(order.ordinal) {
                return Err(format!(
                    "FIFO ordinal {} is assigned to multiple queued transactions",
                    order.ordinal
                ));
            }
            ordered.push((order.ordinal, queued_hash));
        }
        ordered.sort_unstable_by_key(|(ordinal, _)| *ordinal);
        self.replace_fifo_locked(
            &ordered
                .into_iter()
                .map(|(_, queued_hash)| queued_hash)
                .collect::<Vec<_>>(),
        );
        self.removed_hashes.remove(&hash);
        Ok(())
    }

    /// Restore a popped guard when a live global-admission claim still owns the transaction.
    ///
    /// Returns `Ok(false)` only when no globally bound durable claim remains, allowing the
    /// caller to perform the legacy destructive guard settlement. `Ok(true)` means exact FIFO
    /// ownership was restored. Every error is fail-closed: callers must retain the transaction,
    /// routing metadata, and durable journal claim and latch restart recovery.
    ///
    /// Caller must hold `push_remove_lock`.
    fn restore_globally_bound_transaction_guard_locked(
        &self,
        tx: &CheckedTransaction<'static>,
        routing: RoutingDecision,
        routing_plan: &RoutingPlan,
    ) -> Result<bool, String> {
        let hash = tx.hash();
        let Some(claim) = self
            .durable_plan_claims
            .get(&hash)
            .map(|entry| entry.value().clone())
        else {
            return Ok(false);
        };
        if claim.global_admission_identity.is_none() {
            return Ok(false);
        }

        if claim.entrypoint_hash != tx.as_accepted().hash_as_entrypoint()
            || claim.signed_transaction_hash
                != exact_signed_transaction_hash(tx.as_accepted().entrypoint())
            || &claim.routing_plan != routing_plan
        {
            return Err(
                "globally admitted guard differs from its exact durable transaction or routing claim"
                    .to_owned(),
            );
        }
        let binding = claim.global_admission_binding().map_err(|reason| {
            format!("globally admitted guard has a malformed durable claim: {reason}")
        })?;
        binding
            .validate_for_transaction_and_plan(tx.as_accepted().entrypoint(), routing_plan)
            .map_err(|reason| {
                format!(
                    "globally admitted guard does not match its canonical durable claim: {reason}"
                )
            })?;

        let Some(tracked) = self.txs.get(&hash).map(|entry| Arc::clone(entry.value())) else {
            return Err(
                "globally admitted guard has no live tracked transaction to restore".to_owned(),
            );
        };
        let tracked_transaction = tracked.as_accepted();
        if tracked_transaction.entrypoint() != tx.as_accepted().entrypoint()
            || tracked_transaction.hash_as_entrypoint() != tx.as_accepted().hash_as_entrypoint()
            || exact_signed_transaction_hash(tracked_transaction.entrypoint())
                != exact_signed_transaction_hash(tx.as_accepted().entrypoint())
        {
            return Err(
                "globally admitted guard differs from the live tracked transaction".to_owned(),
            );
        }
        if routing != routing_plan.coordinator_route()
            || self
                .routing_decisions
                .get(&hash)
                .is_none_or(|entry| *entry.value() != routing)
            || self
                .routing_plans
                .get(&hash)
                .is_none_or(|entry| entry.value() != routing_plan)
        {
            return Err(
                "globally admitted guard differs from the live immutable routing indexes"
                    .to_owned(),
            );
        }

        self.restore_popped_hash_locked(hash).map_err(|reason| {
            format!("globally admitted guard failed exact FIFO restoration: {reason}")
        })?;
        Ok(true)
    }

    fn restore_popped_globally_bound_hash(
        &self,
        hash: SignedTxHash,
        telemetry: Option<&StateTelemetry>,
    ) -> Result<(), String> {
        {
            let _queue_guard = self.push_remove_lock.lock();
            self.restore_popped_hash_locked(hash)?;
        }
        self.publish_backpressure_state(self.active_len(), telemetry);
        Ok(())
    }

    fn retain_popped_hash_after_validation_failure(
        &self,
        hash: SignedTxHash,
        stage: &'static str,
        reason: &(impl fmt::Display + ?Sized),
        telemetry: Option<&StateTelemetry>,
    ) {
        let (newly_latched, restore_error) = {
            let _queue_guard = self.push_remove_lock.lock();
            let newly_latched = !self
                .accepted_work_validation_fault
                .swap(true, Ordering::AcqRel);
            let restore_error = self.restore_popped_hash_locked(hash).err();
            (newly_latched, restore_error)
        };
        if newly_latched {
            if let Some(restore_error) = restore_error.as_deref() {
                iroha_logger::error!(
                    tx = %hash,
                    stage,
                    %reason,
                    restore_error,
                    "accepted queue ownership failed immutable revalidation and could not be restored in memory; durable replay is required"
                );
            } else {
                iroha_logger::error!(
                    tx = %hash,
                    stage,
                    %reason,
                    "accepted queue ownership failed immutable revalidation; restored exact FIFO ownership and disabled admission and transaction selection until restart recovery"
                );
            }
        }
        self.publish_backpressure_state(self.active_len(), telemetry);
        status::set_tx_queue_pressure(self.pressure_snapshot());
    }

    #[cfg(test)]
    fn push_queued_hash(&self, hash: SignedTxHash, enqueued_at_ms: u64) -> bool {
        if let Err(error) = self.ensure_fifo_order_locked(hash, None) {
            warn!(tx = %hash, %error, "failed to allocate queue FIFO order identity");
            return false;
        }
        let mut age_ring = self.queued_age_ring.lock();
        if self.tx_hashes.push(hash).is_err() {
            return false;
        }
        self.record_queued_age_locked(&mut age_ring, hash, enqueued_at_ms);
        true
    }

    fn pop_queued_hash(&self) -> Option<SignedTxHash> {
        let mut transition_reorder_error = None;
        let selected = {
            let _queue_guard = self.push_remove_lock.lock();
            if self.transaction_selection_durability_faulted()
                || self.lane_reservation_startup_reconciliation_pending()
            {
                return None;
            }
            let live_reservations = self.lane_reservations.lock().live_hashes();
            let mut skipped_owned = Vec::new();
            let mut transition_blocker = None;
            let selected = loop {
                let Some(hash) = self.tx_hashes.pop() else {
                    break None;
                };
                if live_reservations.contains(&hash) {
                    skipped_owned.push(hash);
                    continue;
                }
                if self.durability_transition_active(&hash) {
                    // A transaction behind this exact durability boundary must not overtake it.
                    // Put every inspected owner back, restore canonical ordinal order, and defer
                    // selection until the transition publishes or rolls back.
                    skipped_owned.push(hash);
                    transition_blocker = Some(hash);
                    break None;
                }
                self.remove_queued_age(&hash);
                break Some(hash);
            };
            for hash in skipped_owned {
                self.tx_hashes
                    .push(hash)
                    .expect("skipped durable owners must fit back into their original FIFO");
            }
            if let Some(blocker) = transition_blocker {
                match self.fifo_with_released_reservations_locked(&[]) {
                    Ok(fifo) => self.replace_fifo_locked(&fifo),
                    Err(error) => transition_reorder_error = Some((blocker, error.to_string())),
                }
            }
            selected
        };
        if let Some((hash, error)) = transition_reorder_error {
            self.mark_accepted_work_validation_fault(
                hash,
                "durability_transition_fifo_restore",
                &error,
                None,
            );
            return None;
        }
        selected
    }

    fn remove_queued_age_locked(&self, hash: &SignedTxHash) {
        if self.queued_tx_enqueued_at_ms.remove(hash).is_some() {
            self.untrack_queued_hash();
        }
    }

    fn remove_queued_age(&self, hash: &SignedTxHash) {
        let _age_ring = self.queued_age_ring.lock();
        self.remove_queued_age_locked(hash);
    }

    fn clear_queued_age_index_locked(&self, age_ring: &mut VecDeque<(SignedTxHash, u64)>) {
        self.queued_tx_enqueued_at_ms.clear();
        age_ring.clear();
        self.queued_count.store(0, Ordering::Relaxed);
    }

    fn oldest_queued_tx_age_ms(&self) -> u64 {
        let mut ring = self.queued_age_ring.lock();
        if self.tx_hashes.is_empty() {
            ring.clear();
            return 0;
        }
        let now_ms = Self::duration_to_millis(self.time_source.get_unix_time());
        while let Some(&(hash, enqueued_at_ms)) = ring.front() {
            if self
                .queued_tx_enqueued_at_ms
                .get(&hash)
                .is_some_and(|entry| *entry.value() == enqueued_at_ms)
            {
                return now_ms.saturating_sub(enqueued_at_ms);
            }
            ring.pop_front();
        }
        0
    }

    fn rebuild_queued_age_index_locked(
        &self,
        age_ring: &mut VecDeque<(SignedTxHash, u64)>,
        queued_hashes: impl IntoIterator<Item = SignedTxHash>,
    ) {
        self.clear_queued_age_index_locked(age_ring);
        let mut age_entries = Vec::new();
        let mut inserted = 0usize;
        for hash in queued_hashes {
            let Some(enqueued_at_ms) = self
                .tx_enqueued_at_ms
                .get(&hash)
                .map(|entry| *entry.value())
            else {
                continue;
            };
            if self
                .queued_tx_enqueued_at_ms
                .insert(hash, enqueued_at_ms)
                .is_none()
            {
                inserted = inserted.saturating_add(1);
            }
            age_entries.push((hash, enqueued_at_ms));
        }
        age_entries.sort_by_key(|(_, enqueued_at_ms)| *enqueued_at_ms);
        age_ring.extend(age_entries);
        self.queued_count.store(inserted, Ordering::Relaxed);
    }

    #[cfg(any(test, feature = "iroha-core-tests"))]
    fn rebuild_queued_age_index(&self, queued_hashes: impl IntoIterator<Item = SignedTxHash>) {
        let mut age_ring = self.queued_age_ring.lock();
        self.rebuild_queued_age_index_locked(&mut age_ring, queued_hashes);
    }

    fn pressure_snapshot_with_tracked_count(
        &self,
        tracked_tx_count: usize,
    ) -> QueuePressureSnapshot {
        let queued_tx_count = self.queued_len();
        let retained_bytes = self.retained_bytes();
        let max_retained_bytes = self.max_retained_bytes;
        let oldest_queued_tx_age_ms = self.oldest_queued_tx_age_ms();
        // Backpressure has no legacy durability-fault dimension. Project the sticky fail-closed
        // state onto count saturation so every existing admission, status, and consensus consumer
        // remains stopped; the component fault accessors expose the exact diagnosis.
        let saturated_by_count = self.transaction_selection_durability_faulted()
            || self.lane_reservation_startup_reconciliation_pending()
            || tracked_tx_count >= self.capacity.get();
        let saturated_by_bytes =
            retained_bytes.saturating_add(TX_RETAINED_OVERHEAD_BYTES) > max_retained_bytes.get();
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

    fn refresh_backpressure_state(
        &self,
        tracked_tx_count: usize,
        telemetry: Option<&StateTelemetry>,
    ) -> BackpressureState {
        let snapshot = self.pressure_snapshot_with_tracked_count(tracked_tx_count);
        let state = snapshot.into_backpressure();

        let _ = self.backpressure_tx.send_if_modified(|current| {
            if *current == state {
                false
            } else {
                *current = state;
                true
            }
        });

        #[cfg(feature = "telemetry")]
        if let Some(tel) = telemetry {
            crate::telemetry::record_state_tx_queue_backpressure(
                tel,
                snapshot.queued_tx_count as u64,
                self.capacity.get() as u64,
                snapshot.retained_bytes,
                snapshot.max_retained_bytes.get(),
                snapshot.saturated_by_count,
                snapshot.saturated_by_bytes,
                snapshot.saturated_by_age,
                snapshot.oldest_queued_tx_age_ms,
            );
        }
        #[cfg(not(feature = "telemetry"))]
        let _ = telemetry;

        state
    }

    /// Remove any entries from `txs` that have expired, emitting expiration
    /// events for TTL-elapsed transactions.
    fn cull_expired_entries(&self, now: Duration) -> usize {
        if self.lane_reservation_startup_reconciliation_pending() {
            return 0;
        }
        const CULL_WARN_MS: u64 = 1_000;
        let scan_start = std::time::Instant::now();
        let tracked_before = self.active_len();
        let mut to_remove = Vec::new();
        let mut expired = 0usize;
        let mut scanned = 0usize;
        let max_scan = self.expired_cull_batch.get();
        let live_reservations = self.lane_reservations.lock().live_hashes();
        let mut ring = self.expiry_ring.lock();
        while scanned < max_scan {
            let Some(hash) = ring.pop_front() else {
                break;
            };
            scanned = scanned.saturating_add(1);
            if !self.expiry_ring_members.contains_key(&hash) {
                continue;
            }
            if live_reservations.contains(&hash) {
                ring.push_back(hash);
                continue;
            }
            if self.durability_transition_active(&hash) {
                ring.push_back(hash);
                continue;
            }
            let Some(entry) = self.txs.get(&hash) else {
                self.expiry_ring_members.remove(&hash);
                continue;
            };
            if self.has_globally_bound_durable_claim(hash) {
                // A globally bound claim remains owned until canonical execution, explicit
                // cancellation, or authenticated conflict reconciliation. The TTL sweeper has
                // no State view and therefore must conservatively retain this durable owner.
                ring.push_back(hash);
                continue;
            }
            if self.is_expired_at(entry.value().as_accepted(), now) {
                expired = expired.saturating_add(1);
                to_remove.push(hash);
                self.expiry_ring_members.remove(&hash);
            } else {
                ring.push_back(hash);
            }
        }
        let ring_len = ring.len();
        drop(ring);
        let scan_ms = Self::duration_to_millis(scan_start.elapsed());
        if to_remove.is_empty() {
            if scan_ms >= CULL_WARN_MS {
                warn!(
                    scan_ms,
                    tracked_before,
                    scanned,
                    ring_len,
                    expired,
                    "queue expiry sweep slow without removals"
                );
            }
            return 0;
        }
        let remove_start = std::time::Instant::now();
        let queue_guard = self.push_remove_lock.lock();
        let mut removed = 0usize;
        let mut journal_removals = Vec::new();
        for hash in to_remove {
            if self.durability_transition_active(&hash) {
                self.track_expiry_hash(hash);
                continue;
            }
            if self.has_globally_bound_durable_claim(hash) {
                self.track_expiry_hash(hash);
                continue;
            }
            if self
                .lane_reservations
                .lock()
                .live_by_hash
                .contains_key(&hash)
            {
                self.track_expiry_hash(hash);
                continue;
            }
            if let Some((_, tx_arc)) = self.txs.remove(&hash) {
                self.fee_admission_reservations.lock().release(&hash);
                self.untrack_active_transaction();
                let (routing, _removed_plan, journal_removal) =
                    self.remove_routing_metadata_plan_first(hash);
                if let Some(removal) = journal_removal {
                    journal_removals.push(removal);
                }
                self.removed_hashes.insert(hash, ());
                self.untrack_expiry_hash(&hash);
                if let Some(authority) = tx_arc.as_ref().as_ref().authority_opt() {
                    self.decrease_per_user_tx_count(authority);
                }
                #[cfg(feature = "telemetry")]
                self.record_teu_dequeue(&hash, None);
                self.tx_enqueued_at_ms.remove(&hash);
                self.fifo_order_by_hash.remove(&hash);
                self.remove_queued_age(&hash);
                if let Ok(tx) = Arc::try_unwrap(tx_arc) {
                    let accepted = tx.into_accepted();
                    if self.is_expired_at(&accepted, now) {
                        let _ = self.events_sender.send(
                            TransactionEvent {
                                hash,
                                block_height: None,
                                lane_id: routing.lane_id,
                                dataspace_id: routing.dataspace_id,
                                status: TransactionStatus::Expired,
                            }
                            .into(),
                        );
                    }
                }
                removed = removed.saturating_add(1);
            }
            self.remove_tx_encoded_len(&hash);
            self.tx_gas_cost.remove(&hash);
        }
        let remove_ms = Self::duration_to_millis(remove_start.elapsed());
        if removed > 0 && !self.removed_hashes.is_empty() && !self.tx_hashes.is_empty() {
            let _ = self.compact_hash_queue_locked();
        }
        if removed > 0 {
            self.publish_backpressure_state(self.active_len(), None);
        }
        drop(queue_guard);
        let journal_flush = self.record_plan_journal_removes_deferred(journal_removals);
        self.flush_plan_journal_deferred(journal_flush);
        let total_ms = scan_ms.saturating_add(remove_ms);
        if total_ms >= CULL_WARN_MS {
            warn!(
                scan_ms,
                remove_ms,
                total_ms,
                tracked_before,
                tracked_after = self.active_len(),
                scanned,
                ring_len,
                expired,
                removed,
                "queue expiry sweep slow"
            );
        }
        removed
    }

    /// Rebuild the hash queue, dropping entries that are no longer tracked in `txs`.
    ///
    /// Caller must hold `push_remove_lock` to exclude concurrent enqueue operations.
    fn compact_hash_queue_locked(&self) -> usize {
        let mut retained = Vec::with_capacity(self.materialized_active_len());
        let mut dropped = 0usize;
        let mut inserted_hashes = Vec::new();
        let live_reservations = self.lane_reservations.lock().live_hashes();
        let mut age_ring = self.queued_age_ring.lock();
        while let Some(hash) = self.tx_hashes.pop() {
            self.removed_hashes.remove(&hash);
            if self.txs.contains_key(&hash) && !live_reservations.contains(&hash) {
                retained.push(hash);
            } else {
                if live_reservations.contains(&hash) {
                    self.remove_queued_age_locked(&hash);
                }
                dropped = dropped.saturating_add(1);
            }
        }
        for hash in retained {
            if self.tx_hashes.push(hash).is_err() {
                warn!(
                    queued = self.tx_hashes.len(),
                    tracked = self.active_len(),
                    "queue hash compaction reached capacity before re-enqueuing all transactions"
                );
                break;
            }
            inserted_hashes.push(hash);
        }
        self.rebuild_queued_age_index_locked(&mut age_ring, inserted_hashes);
        self.removed_hashes.clear();
        dropped
    }

    /// Overview:
    /// 1. Transaction is added to queue using [`Queue::push`] method.
    /// 2. Transaction is moved to [`Sumeragi::transaction_cache`] using [`Queue::pop_from_queue`] method.
    ///    Note that transaction is removed from [`Queue::tx_hashes`], but kept in [`Queue::accepted_tx`],
    ///    this is needed to return `Error::IsInQueue` when adding same transaction twice.
    /// 3. When transaction is removed from [`Sumeragi::transaction_cache`]
    ///    (either because it was expired, or because transaction is committed to blockchain),
    ///    we should remove transaction from [`Queue::accepted_tx`].
    #[cfg_attr(not(feature = "telemetry"), allow(unused_variables))]
    fn remove_transaction_locked(
        &self,
        tx: &CheckedTransaction<'static>,
        routing_plan: &RoutingPlan,
        telemetry: Option<&StateTelemetry>,
    ) {
        let hash = tx.hash();
        if self.txs.remove(&hash).is_some() {
            // Execution has materialized the authoritative vault/counter debit;
            // the in-memory queue hold is no longer needed.
            self.fee_admission_reservations.lock().release(&hash);
            self.untrack_active_transaction();
            self.untrack_expiry_hash(&hash);
            let decision = self
                .routing_decisions
                .remove(&hash)
                .map(|(_, decision)| decision);
            let plan = self
                .routing_plans
                .remove(&hash)
                .map(|(_, plan)| plan)
                .unwrap_or_else(|| routing_plan.clone());
            if let Some(authority) = tx.as_ref().authority_opt() {
                self.decrease_per_user_tx_count(authority);
            }
            if decision.is_some() {
                self.record_routing_plan_in_ledger(hash, plan);
            }
        }
        self.remove_tx_encoded_len(&hash);
        self.tx_gas_cost.remove(&hash);
        self.tx_enqueued_at_ms.remove(&hash);
        self.fifo_order_by_hash.remove(&hash);
        self.remove_queued_age(&hash);
        // Transaction guards always represent popped hashes; clear any stale marker even if
        // the entry was culled while the guard was in-flight.
        self.removed_hashes.remove(&hash);
        #[cfg(feature = "telemetry")]
        self.record_teu_dequeue(&hash, telemetry);
    }

    /// Release a group of popped transaction guards under a single queue lock.
    #[cfg(test)]
    pub(crate) fn release_transaction_guards(&self, guards: &mut Vec<TransactionGuard>) {
        if guards.is_empty() {
            return;
        }
        #[cfg(feature = "telemetry")]
        let telemetry = guards
            .iter()
            .find_map(|guard| guard.telemetry.as_ref())
            .cloned();
        #[cfg(not(feature = "telemetry"))]
        let telemetry: Option<StateTelemetry> = None;

        let hashes = guards
            .iter()
            .filter(|guard| !guard.released)
            .map(|guard| guard.tx.hash())
            .collect::<Vec<_>>();
        self.wait_for_durability_transitions(&hashes);
        loop {
            let queue_guard = self.push_remove_lock.lock();
            if hashes
                .iter()
                .any(|hash| self.durability_transition_active(hash))
            {
                drop(queue_guard);
                self.wait_for_durability_transitions(&hashes);
                continue;
            }
            for guard in guards.iter_mut() {
                if guard.released {
                    continue;
                }
                #[cfg(feature = "telemetry")]
                let guard_telemetry = guard.telemetry.as_ref();
                #[cfg(not(feature = "telemetry"))]
                let guard_telemetry: Option<&StateTelemetry> = None;
                self.remove_transaction_locked(&guard.tx, &guard.routing_plan, guard_telemetry);
                self.release_inflight_guard();
                guard.released = true;
            }
            break;
        }
        self.publish_backpressure_state(self.active_len(), telemetry.as_ref());
        guards.clear();
    }

    /// Atomically return popped transaction guards to the tail of the scheduling queue.
    ///
    /// A guard keeps the transaction's original count, byte, per-user, expiry, routing, journal,
    /// and TEU reservations alive. Returning therefore restores only the scheduling hash and its
    /// age-index membership; it never performs queue admission again. The whole live batch is
    /// preflighted under [`Self::push_remove_lock`] before any guard is released.
    ///
    /// Guards are appended in their original pop order. Transactions that became committed or
    /// expired while in flight are settled explicitly, and a hash already present in the scheduler
    /// is treated as an idempotent success.
    ///
    /// This method shares Sumeragi's single-consumer contract with the pop path: one Sumeragi
    /// consumer must serialize all pops and guard returns for a queue. Concurrent producers remain
    /// supported through the queue mutation lock.
    ///
    /// # Errors
    ///
    /// Returns an invariant error without releasing any guard or appending any returned hash when
    /// the batch belongs to another queue, contains duplicates, has lost non-terminal queue state,
    /// or cannot fit the queue hash index despite its retained reservations. On error, the caller
    /// must keep the guards alive for retry or quarantine; unwinding or dropping the vector would
    /// invoke their removal-on-drop behavior.
    #[cfg(test)]
    pub(crate) fn return_transaction_guards(
        &self,
        guards: &mut Vec<TransactionGuard>,
        state: &State,
    ) -> std::result::Result<TransactionGuardReturnReport, TransactionGuardReturnError> {
        if guards.is_empty() {
            return Ok(TransactionGuardReturnReport::default());
        }
        if guards
            .iter()
            .any(|guard| !std::ptr::eq(guard.queue.as_ref(), self))
        {
            return Err(TransactionGuardReturnError::ForeignQueue);
        }

        guards.sort_by_key(|guard| guard.queue_position);
        let mut seen = BTreeSet::new();
        let mut duplicates = BTreeSet::new();
        for guard in guards.iter().filter(|guard| !guard.released) {
            let hash = guard.tx.hash();
            if !seen.insert(hash) {
                duplicates.insert(hash);
            }
        }
        if !duplicates.is_empty() {
            return Err(TransactionGuardReturnError::DuplicateGuards {
                hashes: duplicates.into_iter().collect(),
            });
        }

        // Read terminal state before taking the queue mutation lock to avoid a State -> Queue /
        // Queue -> State lock inversion. A commit racing after this snapshot is serialized by
        // `remove_committed_hashes`: if removal wins, the missing-entry preflight releases the
        // queue lock and refreshes terminal state; otherwise removal consumes the restored hash.
        let committed = guards
            .iter()
            .filter(|guard| !guard.released)
            .filter_map(|guard| {
                let hash = guard.tx.hash();
                state.has_committed_transaction(hash).then_some(hash)
            })
            .collect::<BTreeSet<_>>();
        let state_view = state.view();
        let mut expired = BTreeSet::new();
        for guard in guards.iter().filter(|guard| !guard.released) {
            if !self.is_expired(guard.tx.as_accepted()) {
                continue;
            }
            let hash = guard.tx.hash();
            match self.global_admission_registry_match_for_hash(hash, &state_view) {
                Ok(Some(_)) => {
                    // Pending, canonical, and conflicting global bindings all retain their
                    // guard here. Authenticated conflict reconciliation owns exact deletion.
                }
                Ok(None) => {
                    expired.insert(hash);
                }
                Err(reason) => {
                    drop(state_view);
                    self.mark_accepted_work_validation_fault(
                        hash,
                        "guard_return_global_admission_registry",
                        &reason,
                        None,
                    );
                    return Err(TransactionGuardReturnError::GlobalAdmissionRegistry {
                        hash,
                        reason,
                    });
                }
            }
        }
        drop(state_view);
        let live_guard_count = guards.iter().filter(|guard| !guard.released).count();
        let transition_hashes = guards
            .iter()
            .filter(|guard| !guard.released)
            .map(|guard| guard.tx.hash())
            .collect::<Vec<_>>();
        self.wait_for_durability_transitions(&transition_hashes);

        #[cfg(feature = "telemetry")]
        let telemetry = guards
            .iter()
            .find_map(|guard| guard.telemetry.as_ref())
            .cloned();
        #[cfg(not(feature = "telemetry"))]
        let telemetry: Option<StateTelemetry> = None;

        let mut report = TransactionGuardReturnReport::default();
        let mut expired_events = Vec::new();
        let journal_removals;
        {
            let mut mutation_guard = self.push_remove_lock.lock();
            while transition_hashes
                .iter()
                .any(|hash| self.durability_transition_active(hash))
            {
                drop(mutation_guard);
                self.wait_for_durability_transitions(&transition_hashes);
                mutation_guard = self.push_remove_lock.lock();
            }

            // Stale hash entries are the only legitimate reason the bounded hash index could look
            // fuller than the still-reserved transaction set. Compact before classifying queue
            // membership whenever the conservative batch bound would exceed capacity.
            if self.tx_hashes.len().saturating_add(live_guard_count) > self.tx_hashes.capacity() {
                let _ = self.compact_hash_queue_locked();
            }

            let mut plans = Vec::with_capacity(guards.len());
            let mut missing_tracked = BTreeSet::new();
            let mut missing_timestamps = BTreeSet::new();
            let mut return_count = 0usize;
            for guard in guards.iter() {
                if guard.released {
                    plans.push(TransactionGuardReturnPlan::AlreadyReleased);
                    continue;
                }
                let hash = guard.tx.hash();
                let tracked = self.txs.contains_key(&hash);
                let queued_at_ms = self
                    .queued_tx_enqueued_at_ms
                    .get(&hash)
                    .map(|entry| *entry.value());
                let stale_hash_queued = queued_at_ms.is_some();
                if committed.contains(&hash) {
                    plans.push(TransactionGuardReturnPlan::Committed {
                        tracked,
                        stale_hash_queued,
                    });
                    continue;
                }
                if expired.contains(&hash) {
                    plans.push(TransactionGuardReturnPlan::Expired {
                        tracked,
                        stale_hash_queued,
                    });
                    continue;
                }
                if !tracked {
                    missing_tracked.insert(hash);
                    plans.push(TransactionGuardReturnPlan::AlreadyReleased);
                    continue;
                }
                if let Some(enqueued_at_ms) = queued_at_ms {
                    plans.push(TransactionGuardReturnPlan::AlreadyQueued { enqueued_at_ms });
                    continue;
                }
                let Some(enqueued_at_ms) = self
                    .tx_enqueued_at_ms
                    .get(&hash)
                    .map(|entry| *entry.value())
                else {
                    missing_timestamps.insert(hash);
                    plans.push(TransactionGuardReturnPlan::AlreadyReleased);
                    continue;
                };
                return_count = return_count.saturating_add(1);
                plans.push(TransactionGuardReturnPlan::Return { enqueued_at_ms });
            }

            if !missing_tracked.is_empty() {
                // A transaction may become committed after the terminal snapshot and then be
                // removed before this lock is acquired. Refresh only after releasing the queue
                // lock; recursive progress is bounded because every retry requires all missing
                // hashes to have reached a monotonic terminal state.
                let missing_hashes = missing_tracked.into_iter().collect::<Vec<_>>();
                drop(mutation_guard);
                let all_now_terminal = missing_hashes.iter().all(|missing_hash| {
                    state.has_committed_transaction(*missing_hash)
                        || guards.iter().any(|guard| {
                            guard.tx.hash() == *missing_hash
                                && self.is_expired(guard.tx.as_accepted())
                        })
                });
                if all_now_terminal {
                    return self.return_transaction_guards(guards, state);
                }
                return Err(TransactionGuardReturnError::MissingTrackedTransactions {
                    hashes: missing_hashes,
                });
            }
            if !missing_timestamps.is_empty() {
                return Err(TransactionGuardReturnError::MissingEnqueueTimestamps {
                    hashes: missing_timestamps.into_iter().collect(),
                });
            }
            let queued = self.tx_hashes.len();
            let capacity = self.tx_hashes.capacity();
            if queued.saturating_add(return_count) > capacity {
                return Err(TransactionGuardReturnError::HashIndexCapacity {
                    queued,
                    returning: return_count,
                    capacity,
                });
            }

            let mut pending_journal_removals = Vec::new();
            for (guard, plan) in guards.iter().zip(plans.iter().copied()) {
                let hash = guard.tx.hash();
                match plan {
                    TransactionGuardReturnPlan::Committed {
                        tracked,
                        stale_hash_queued,
                    } => {
                        if tracked {
                            #[cfg(feature = "telemetry")]
                            let guard_telemetry = guard.telemetry.as_ref();
                            #[cfg(not(feature = "telemetry"))]
                            let guard_telemetry: Option<
                                &StateTelemetry,
                            > = None;
                            self.remove_transaction_locked(
                                &guard.tx,
                                &guard.routing_plan,
                                guard_telemetry,
                            );
                        }
                        let _ = routing_ledger::take(&hash);
                        let _ = routing_ledger::take_plan(&hash);
                        if let Some(removal) =
                            self.exact_plan_journal_removal(hash, guard.routing_plan.digest())
                        {
                            pending_journal_removals.push(removal);
                        }
                        self.durable_plan_claims.remove(&hash);
                        if stale_hash_queued {
                            self.removed_hashes.insert(hash, ());
                        } else {
                            self.removed_hashes.remove(&hash);
                        }
                        report.committed = report.committed.saturating_add(1);
                    }
                    TransactionGuardReturnPlan::Expired {
                        tracked,
                        stale_hash_queued,
                    } => {
                        if tracked {
                            #[cfg(feature = "telemetry")]
                            let guard_telemetry = guard.telemetry.as_ref();
                            #[cfg(not(feature = "telemetry"))]
                            let guard_telemetry: Option<
                                &StateTelemetry,
                            > = None;
                            self.remove_transaction_locked(
                                &guard.tx,
                                &guard.routing_plan,
                                guard_telemetry,
                            );
                        }
                        let _ = routing_ledger::take(&hash);
                        let _ = routing_ledger::take_plan(&hash);
                        if let Some(removal) =
                            self.exact_plan_journal_removal(hash, guard.routing_plan.digest())
                        {
                            pending_journal_removals.push(removal);
                        }
                        self.durable_plan_claims.remove(&hash);
                        if stale_hash_queued {
                            self.removed_hashes.insert(hash, ());
                        } else {
                            self.removed_hashes.remove(&hash);
                        }
                        expired_events.push((hash, guard.routing));
                        report.expired = report.expired.saturating_add(1);
                    }
                    TransactionGuardReturnPlan::AlreadyQueued { .. } => {
                        self.removed_hashes.remove(&hash);
                        report.already_queued = report.already_queued.saturating_add(1);
                    }
                    TransactionGuardReturnPlan::Return { .. }
                    | TransactionGuardReturnPlan::AlreadyReleased => {}
                }
            }

            {
                let mut age_ring = self.queued_age_ring.lock();
                let normalized_age_hashes = guards
                    .iter()
                    .zip(plans.iter().copied())
                    .filter_map(|(guard, plan)| {
                        (!matches!(plan, TransactionGuardReturnPlan::AlreadyReleased))
                            .then_some(guard.tx.hash())
                    })
                    .collect::<BTreeSet<_>>();
                // `pop_queued_hash` removes membership eagerly but leaves the FIFO age entry for
                // lazy pruning. Reusing the original enqueue timestamp would make that old entry
                // valid again, so canonicalize every restored hash before recording it exactly
                // once. Without this step, repeated proposal/view retries grow the age ring
                // without bound while all duplicate entries remain live.
                age_ring.retain(|(hash, _)| !normalized_age_hashes.contains(hash));
                for (guard, plan) in guards.iter().zip(plans.iter().copied()) {
                    let hash = guard.tx.hash();
                    match plan {
                        TransactionGuardReturnPlan::Return { enqueued_at_ms } => {
                            self.tx_hashes
                                .push(hash)
                                .expect("preflighted transaction guard return must fit hash index");
                            self.record_queued_age_locked(&mut age_ring, hash, enqueued_at_ms);
                            self.removed_hashes.remove(&hash);
                            report.returned = report.returned.saturating_add(1);
                        }
                        TransactionGuardReturnPlan::AlreadyQueued { enqueued_at_ms } => {
                            self.record_queued_age_locked(&mut age_ring, hash, enqueued_at_ms);
                        }
                        TransactionGuardReturnPlan::Committed { .. }
                        | TransactionGuardReturnPlan::Expired { .. }
                        | TransactionGuardReturnPlan::AlreadyReleased => {}
                    }
                }
                // Scheduling is FIFO by the hash queue; the age ring is an independent pressure
                // index and must remain chronological when an old transaction returns to the tail.
                age_ring
                    .make_contiguous()
                    .sort_by_key(|(_, enqueued_at_ms)| *enqueued_at_ms);
            }

            journal_removals = pending_journal_removals;
            for (guard, plan) in guards.iter_mut().zip(plans) {
                if matches!(plan, TransactionGuardReturnPlan::AlreadyReleased) {
                    report.already_released = report.already_released.saturating_add(1);
                    continue;
                }
                self.release_inflight_guard();
                guard.released = true;
            }
        }

        let journal_flush = self.record_plan_journal_removes_deferred(journal_removals);
        self.flush_plan_journal_deferred(journal_flush);
        for (hash, routing) in expired_events {
            let _ = self.events_sender.send(
                TransactionEvent {
                    hash,
                    block_height: None,
                    lane_id: routing.lane_id,
                    dataspace_id: routing.dataspace_id,
                    status: TransactionStatus::Expired,
                }
                .into(),
            );
        }
        self.publish_backpressure_state(self.active_len(), telemetry.as_ref());
        if report.returned > 0 {
            self.wake_sumeragi();
        }
        guards.clear();
        Ok(report)
    }

    /// Remove committed transactions from the queue by hash, preserving routing metadata.
    #[cfg_attr(not(feature = "telemetry"), allow(unused_variables))]
    pub(crate) fn remove_committed_hashes(
        &self,
        hashes: impl IntoIterator<Item = SignedTxHash>,
        telemetry: Option<&StateTelemetry>,
    ) -> usize {
        let hashes = hashes.into_iter().collect::<Vec<_>>();
        // A hash being made durable is not yet selectable or externally acknowledged. If a
        // concurrent block nevertheless commits that exact transaction, wait for its journal
        // boundary without owning the global queue mutation lock; unrelated queue work proceeds.
        self.wait_for_durability_transitions(&hashes);
        let journal_removals;
        let publish_backpressure;
        let removed;
        {
            let mut queue_guard = self.push_remove_lock.lock();
            while hashes
                .iter()
                .any(|hash| self.durability_transition_active(hash))
            {
                drop(queue_guard);
                self.wait_for_durability_transitions(&hashes);
                queue_guard = self.push_remove_lock.lock();
            }
            let mut removed_inner = 0usize;
            let mut removals = Vec::new();
            for hash in hashes {
                let stale_fifo_hash_remains = self.queued_tx_enqueued_at_ms.contains_key(&hash);
                let journal_removal = self
                    .routing_plans
                    .get(&hash)
                    .and_then(|plan| self.exact_plan_journal_removal(hash, plan.value().digest()));
                let tx_arc = self.txs.remove(&hash).map(|(_, tx)| tx);
                self.fee_admission_reservations.lock().release(&hash);
                self.untrack_expiry_hash(&hash);
                let _ = self.routing_decisions.remove(&hash);
                let _ = self.routing_plans.remove(&hash);
                if let Some(removal) = journal_removal {
                    removals.push(removal);
                }
                self.durable_plan_claims.remove(&hash);
                let _ = routing_ledger::take(&hash);
                let _ = routing_ledger::take_plan(&hash);
                self.remove_tx_encoded_len(&hash);
                self.tx_gas_cost.remove(&hash);
                self.tx_enqueued_at_ms.remove(&hash);
                self.fifo_order_by_hash.remove(&hash);
                self.remove_queued_age(&hash);
                if let Some(tx_arc) = tx_arc {
                    self.untrack_active_transaction();
                    // Tombstones exist solely to skip hashes still resident in `tx_hashes`.
                    // Lane reservations and popped guards already removed their FIFO hash; adding
                    // a marker for them would create a permanent, unreachable tombstone.
                    if stale_fifo_hash_remains {
                        self.removed_hashes.insert(hash, ());
                    }
                    if let Some(authority) = tx_arc.as_ref().as_ref().authority_opt() {
                        self.decrease_per_user_tx_count(authority);
                    }
                    #[cfg(feature = "telemetry")]
                    self.record_teu_dequeue(&hash, telemetry);
                    removed_inner = removed_inner.saturating_add(1);
                }
            }
            {
                let mut store = self.lane_reservations.lock();
                self.reconcile_missing_reservation_payloads_locked(&mut store);
            }
            journal_removals = removals;
            // Keep removed markers until the consumer drains stale hashes or a push triggers
            // compaction, so committed removals stay observable to in-flight guards.
            publish_backpressure = removed_inner > 0;
            removed = removed_inner;
        }
        let journal_flush = self.record_plan_journal_removes_deferred(journal_removals);
        self.flush_plan_journal_deferred(journal_flush);
        if publish_backpressure {
            self.publish_backpressure_state(self.active_len(), telemetry);
        }
        removed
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

    fn apply_per_user_tx_count_increments(&self, increments: HashMap<AccountId, usize>) {
        for (account_id, delta) in increments {
            if delta == 0 {
                continue;
            }
            self.txs_per_user
                .entry(account_id)
                .and_modify(|count| *count = count.saturating_add(delta))
                .or_insert(delta);
        }
    }

    #[cfg_attr(not(feature = "telemetry"), allow(unused_variables))]
    fn publish_backpressure_state(&self, queued: usize, telemetry: Option<&StateTelemetry>) {
        let _ = self.refresh_backpressure_state(queued, telemetry);
    }

    #[cfg(any(test, feature = "telemetry"))]
    fn compute_teu_weight(tx: &AcceptedTransaction<'static>) -> u64 {
        use iroha_data_model::transaction::Executable;

        match tx.entrypoint() {
            iroha_data_model::transaction::TransactionEntrypoint::External(signed) => {
                match signed.instructions() {
                    Executable::Instructions(batch) => {
                        let instructions: Vec<_> = batch.iter().map(Clone::clone).collect();
                        gas::meter_instructions(&instructions)
                    }
                    Executable::ContractCall(_) => {
                        crate::executor::transaction_gas_limit(signed).unwrap_or(0)
                    }
                    Executable::Batch(items) => {
                        if items
                            .iter()
                            .any(|item| matches!(item, ExecutableBatchItem::ContractCall(_)))
                        {
                            crate::executor::transaction_gas_limit(signed).unwrap_or(0)
                        } else {
                            let instructions = signed
                                .instructions()
                                .explicit_instructions()
                                .cloned()
                                .collect::<Vec<_>>();
                            gas::meter_instructions(&instructions)
                        }
                    }
                    Executable::IvmProved(proved) => {
                        gas::meter_instructions(proved.overlay.as_ref())
                    }
                    Executable::Ivm(bytecode) => Self::compute_ivm_teu_weight(bytecode.as_ref()),
                }
            }
            iroha_data_model::transaction::TransactionEntrypoint::SealedCommitment(_) => {
                gas::meter_sealed_transaction_commitment(tx.encoded_len())
            }
            iroha_data_model::transaction::TransactionEntrypoint::SealedReveal(reveal) => {
                match reveal.signed_transaction().instructions() {
                    Executable::Instructions(batch) => {
                        let instructions: Vec<_> = batch.iter().map(Clone::clone).collect();
                        gas::meter_instructions(&instructions)
                    }
                    Executable::ContractCall(_) => {
                        crate::executor::transaction_gas_limit(reveal.signed_transaction())
                            .unwrap_or(0)
                    }
                    Executable::Batch(items) => {
                        if items
                            .iter()
                            .any(|item| matches!(item, ExecutableBatchItem::ContractCall(_)))
                        {
                            crate::executor::transaction_gas_limit(reveal.signed_transaction())
                                .unwrap_or(0)
                        } else {
                            let instructions = reveal
                                .signed_transaction()
                                .instructions()
                                .explicit_instructions()
                                .cloned()
                                .collect::<Vec<_>>();
                            gas::meter_instructions(&instructions)
                        }
                    }
                    Executable::IvmProved(proved) => {
                        gas::meter_instructions(proved.overlay.as_ref())
                    }
                    Executable::Ivm(bytecode) => Self::compute_ivm_teu_weight(bytecode.as_ref()),
                }
            }
            iroha_data_model::transaction::TransactionEntrypoint::PrivateKaigi(private) => {
                crate::smartcontracts::isi::kaigi::private_instruction_box(private)
                    .map(|instruction| gas::meter_instruction(&instruction))
                    .unwrap_or(0)
            }
            iroha_data_model::transaction::TransactionEntrypoint::Time(_) => 0,
        }
    }

    #[cfg(any(test, feature = "telemetry"))]
    fn compute_ivm_teu_weight(bytecode: &[u8]) -> u64 {
        match ProgramMetadata::parse(bytecode) {
            Ok(parsed) => {
                let max_cycles = parsed.metadata.max_cycles;
                if max_cycles == 0 {
                    IVM_TEU_FALLBACK
                } else {
                    max_cycles
                }
            }
            Err(err) => {
                warn!(
                    ?err,
                    "Failed to parse IVM metadata while deriving TEU weight; using fallback"
                );
                IVM_TEU_FALLBACK
            }
        }
    }

    #[cfg(feature = "telemetry")]
    fn record_teu_enqueue_locked(&self, hash: SignedTxHash, info: TxTeuInfo) {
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
        hash: &SignedTxHash,
        telemetry: Option<&crate::telemetry::StateTelemetry>,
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
            [info.lane_id].into_iter(),
            [(info.lane_id, info.dataspace_id)].into_iter(),
        );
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
        telemetry: Option<&crate::telemetry::StateTelemetry>,
        lanes: impl IntoIterator<Item = LaneId>,
        dataspaces: impl IntoIterator<Item = (LaneId, DataSpaceId)>,
    ) {
        let Some(telemetry) = telemetry else {
            return;
        };

        for lane_id in lanes {
            let aggregate = self
                .lane_teu_pending
                .get(&lane_id)
                .map(|entry| *entry.value())
                .unwrap_or_default();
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

    #[cfg_attr(not(feature = "telemetry"), allow(unused_variables))]
    fn revalidate_pending_transactions(
        &self,
        _router: &Arc<dyn LaneRouter>,
        state_view: &StateView<'_>,
        lane_catalog: &LaneCatalog,
        dataspace_catalog: &DataSpaceCatalog,
        routing_generation_unchanged: bool,
    ) {
        let routing_nexus =
            nexus_with_route_catalogs(state_view.nexus(), lane_catalog, dataspace_catalog);
        let block_height = state_view_height_for_routing(state_view);
        #[cfg(feature = "telemetry")]
        {
            self.tx_teu.clear();
            self.lane_teu_pending.clear();
            self.dataspace_teu_pending.clear();
            for lane in lane_catalog.lanes() {
                self.lane_teu_pending.insert(lane.id, PendingTeu::default());
                for dataspace in dataspace_catalog.entries() {
                    self.dataspace_teu_pending
                        .insert((lane.id, dataspace.id), PendingTeu::default());
                }
            }
        }

        let tracked = self
            .txs
            .iter()
            .map(|entry| *entry.key())
            .collect::<Vec<_>>();
        #[cfg(test)]
        self.wait_for_nexus_revalidation_snapshot_handoff_for_test();
        let mut invalid_lifecycle = Vec::new();
        let mut corrupt_ownership = Vec::new();
        for hash in tracked {
            // Observe the current owner and all of its immutable indexes under the same
            // transition-index lock. A hash can disappear after the outer snapshot when an
            // admission rolls back or a terminal operation completes; absence is then a normal
            // completed transition, not corrupt ownership of the stale transaction snapshot.
            let active_transitions = self.durability_transitions.lock();
            if active_transitions.contains(&hash) {
                continue;
            }
            let Some(tx) = self.txs.get(&hash).map(|entry| Arc::clone(entry.value())) else {
                continue;
            };
            if !self.is_pending(tx.as_ref(), state_view) {
                #[cfg(feature = "telemetry")]
                {
                    self.tx_teu.remove(&hash);
                }
                continue;
            }
            let routing_plan = match self.immutable_queued_routing_plan_in_view(
                hash,
                tx.as_ref(),
                state_view,
                &routing_nexus,
                block_height,
            ) {
                Ok(plan) => plan,
                Err(err) => {
                    iroha_logger::warn!(
                        tx = %hash,
                        reason = %err,
                        reason_label = err.as_label(),
                        "queued transaction failed immutable routing validation during Nexus reconfiguration"
                    );
                    // A route becoming invalid within the same routing generation is internal
                    // ownership corruption, not an administrative lifecycle transition. A
                    // durable claim makes the same distinction across restart/config refresh:
                    // drain must not retire its bound incarnation while accepted work remains.
                    // Retain either case and fail-stop selection so reconfiguration cannot turn
                    // an ambiguous identity fault into transaction loss.
                    if matches!(err, RoutingResolveError::StaleRoutingPlan)
                        || routing_generation_unchanged
                        || self.durable_plan_claims.contains_key(&hash)
                    {
                        corrupt_ownership.push((hash, err));
                    } else {
                        // Catalog/lane lifecycle changes are expected administrative events.
                        // Terminally evict only the now-unroutable transaction instead of
                        // converting one retired lane into a process-lifetime queue outage.
                        invalid_lifecycle.push(hash);
                    }
                    continue;
                }
            };
            let routing = routing_plan.coordinator_route();
            debug_assert_eq!(
                self.routing_decisions
                    .get(&hash)
                    .map(|entry| *entry.value()),
                Some(routing),
                "immutable plan and cached coordinator route must remain aligned"
            );
            self.record_routing_plan_in_ledger(hash, routing_plan);
            #[cfg(feature = "telemetry")]
            {
                let teu = Self::compute_teu_weight(tx.as_accepted());
                let info = TxTeuInfo {
                    lane_id: routing.lane_id,
                    dataspace_id: routing.dataspace_id,
                    teu,
                };
                self.tx_teu.insert(hash, info);
                self.lane_teu_pending
                    .entry(routing.lane_id)
                    .and_modify(|agg| {
                        agg.teu = agg.teu.saturating_add(teu);
                        agg.tx_count += 1;
                    })
                    .or_insert(PendingTeu { teu, tx_count: 1 });
                self.dataspace_teu_pending
                    .entry((routing.lane_id, routing.dataspace_id))
                    .and_modify(|agg| {
                        agg.teu = agg.teu.saturating_add(teu);
                        agg.tx_count += 1;
                    })
                    .or_insert(PendingTeu { teu, tx_count: 1 });
            }
        }

        #[cfg(feature = "telemetry")]
        let validation_telemetry = Some(state_view.telemetry);
        #[cfg(not(feature = "telemetry"))]
        let validation_telemetry = None;
        if !invalid_lifecycle.is_empty() {
            self.remove_committed_hashes(invalid_lifecycle, validation_telemetry);
        }
        if let Some((hash, reason)) = corrupt_ownership.first() {
            self.mark_accepted_work_validation_fault(
                *hash,
                "nexus_reconfiguration",
                reason,
                validation_telemetry,
            );
        }

        #[cfg(feature = "telemetry")]
        self.publish_teu_backlog_metrics(Some(state_view.telemetry));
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
        self.refresh_backpressure_state(self.active_len(), None)
    }

    /// Compute the richer queue pressure snapshot without subscribing to the
    /// watch channel.
    #[must_use]
    pub fn pressure_snapshot(&self) -> QueuePressureSnapshot {
        self.pressure_snapshot_with_tracked_count(self.active_len())
    }

    /// Refresh the queue age budget from the effective block time and return
    /// the latest pressure snapshot.
    #[must_use]
    pub fn refresh_pressure_budget_from_block_time(
        &self,
        block_time: Duration,
    ) -> QueuePressureSnapshot {
        let budget_ms = Self::pressure_age_budget_ms_from_block_time(block_time);
        self.pressure_age_budget_ms
            .store(budget_ms, Ordering::Relaxed);
        self.refresh_backpressure_state(self.active_len(), None);
        self.pressure_snapshot()
    }

    /// Set the age budget used by queue pressure snapshots in tests.
    #[cfg(any(test, feature = "iroha-core-tests"))]
    pub fn set_pressure_age_budget_for_tests(&self, budget: Duration) -> QueuePressureSnapshot {
        self.pressure_age_budget_ms
            .store(Self::duration_to_millis(budget), Ordering::Relaxed);
        self.refresh_backpressure_state(self.active_len(), None);
        self.pressure_snapshot()
    }

    /// Backdate queued transaction residence timestamps in tests.
    #[cfg(any(test, feature = "iroha-core-tests"))]
    pub fn backdate_queued_transactions_for_tests(&self, age: Duration) -> QueuePressureSnapshot {
        let now_ms = Self::duration_to_millis(self.time_source.get_unix_time());
        let enqueued_at_ms = now_ms.saturating_sub(Self::duration_to_millis(age));
        let queued_hashes: Vec<SignedTxHash> = self
            .queued_tx_enqueued_at_ms
            .iter()
            .map(|entry| *entry.key())
            .collect();

        for hash in queued_hashes.iter().copied() {
            self.tx_enqueued_at_ms.insert(hash, enqueued_at_ms);
            self.queued_tx_enqueued_at_ms.insert(hash, enqueued_at_ms);
        }
        self.rebuild_queued_age_index(queued_hashes);

        self.refresh_backpressure_state(self.active_len(), None);
        self.pressure_snapshot()
    }

    fn nexus_uses_config_router(nexus: &Nexus) -> bool {
        nexus.enabled && nexus.uses_multilane_catalogs()
    }

    fn router_for_nexus(
        nexus: &Nexus,
        lane_catalog: &LaneCatalog,
        dataspace_catalog: &DataSpaceCatalog,
    ) -> (Arc<dyn LaneRouter>, bool) {
        if Self::nexus_uses_config_router(nexus) {
            (
                Arc::new(ConfigLaneRouter::new(
                    nexus.routing_policy.clone(),
                    dataspace_catalog.clone(),
                    lane_catalog.clone(),
                )),
                true,
            )
        } else {
            (Arc::new(SingleLaneRouter::new()), false)
        }
    }

    fn nexus_routing_matches(&self, nexus: &Nexus) -> bool {
        let expected_limits = QueueLimits::from_nexus(nexus);
        *self.routing_uses_config_router.read() == Self::nexus_uses_config_router(nexus)
            && *self.routing_policy.read() == nexus.routing_policy
            && self.lane_catalog.read().as_ref() == &nexus.lane_catalog
            && self.dataspace_catalog.read().as_ref() == &nexus.dataspace_catalog
            && *self.nexus_limits.read() == expected_limits
    }

    /// Align cached Nexus metadata around an explicitly supplied test router.
    #[cfg(test)]
    pub(crate) fn install_test_router_metadata_for_nexus(&self, nexus: &Nexus) {
        let lane_catalog = Arc::new(nexus.lane_catalog.clone());
        let dataspace_catalog = Arc::new(nexus.dataspace_catalog.clone());
        *self.nexus_limits.write() = QueueLimits::from_nexus(nexus);
        *self.lane_catalog.write() = Arc::clone(&lane_catalog);
        *self.dataspace_catalog.write() = Arc::clone(&dataspace_catalog);
        *self.routing_policy.write() = nexus.routing_policy.clone();
        *self.routing_uses_config_router.write() = Self::nexus_uses_config_router(nexus);

        let registry = Arc::new(
            self.lane_manifests
                .read()
                .rebind(&lane_catalog, &nexus.governance),
        );
        self.install_lane_manifests(&registry);
    }

    /// Ensure the queue router and cached catalogs match the committed Nexus state.
    ///
    /// Proposal leaders use cached queue routing to build block execution contexts, while
    /// validators recompute those contexts from committed state. This guard keeps those two
    /// surfaces aligned even after startup replay or runtime Nexus updates.
    pub fn reconfigure_nexus_with_state_if_needed(
        &self,
        nexus: &Nexus,
        state: &State,
        lane_compliance: Option<Arc<LaneComplianceEngine>>,
    ) -> bool {
        if self.nexus_routing_matches(nexus) {
            return false;
        }

        self.reconfigure_nexus_with_state(nexus, state, lane_compliance);
        true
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
    /// update while preserving still-valid immutable plans and evicting work whose route retired.
    pub fn reconfigure_nexus(
        &self,
        nexus: &Nexus,
        state_view: &StateView<'_>,
        lane_compliance: Option<Arc<LaneComplianceEngine>>,
    ) {
        let routing_generation_unchanged = self.nexus_routing_matches(nexus);
        let lane_catalog = Arc::new(nexus.lane_catalog.clone());
        let dataspace_catalog = Arc::new(nexus.dataspace_catalog.clone());
        let (router, uses_config_router) =
            Self::router_for_nexus(nexus, &lane_catalog, &dataspace_catalog);
        let registry = Arc::new(
            self.lane_manifests
                .read()
                .rebind(&lane_catalog, &nexus.governance),
        );
        if let Err(err) = registry.validate_active_coverage() {
            iroha_logger::warn!(
                reason = %err,
                "rebound lane-manifest snapshot is incomplete; affected ingress remains fail-closed"
            );
        }
        // Publish fail-closed manifest semantics before exposing new routes.
        self.install_lane_manifests(&registry);
        *self.router.write() = Arc::clone(&router);
        *self.nexus_limits.write() = QueueLimits::from_nexus(nexus);
        *self.lane_catalog.write() = Arc::clone(&lane_catalog);
        *self.dataspace_catalog.write() = Arc::clone(&dataspace_catalog);
        *self.routing_policy.write() = nexus.routing_policy.clone();
        *self.routing_uses_config_router.write() = uses_config_router;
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
    }

    /// Refresh router configuration, limits, manifests, and telemetry after a Nexus catalog
    /// update while preserving still-valid immutable plans and evicting work whose route retired.
    pub fn reconfigure_nexus_with_state(
        &self,
        nexus: &Nexus,
        state: &State,
        lane_compliance: Option<Arc<LaneComplianceEngine>>,
    ) {
        let routing_generation_unchanged = self.nexus_routing_matches(nexus);
        let lane_catalog = Arc::new(nexus.lane_catalog.clone());
        let dataspace_catalog = Arc::new(nexus.dataspace_catalog.clone());
        let (router, uses_config_router) =
            Self::router_for_nexus(nexus, &lane_catalog, &dataspace_catalog);
        let registry = Arc::new(
            self.lane_manifests
                .read()
                .rebind(&lane_catalog, &nexus.governance),
        );
        if let Err(err) = registry.validate_active_coverage() {
            iroha_logger::warn!(
                reason = %err,
                "rebound lane-manifest snapshot is incomplete; affected ingress remains fail-closed"
            );
        }
        // State and queue receive the same Arc while queue manifest admission is
        // write-locked; publish routing only after that shared generation lands.
        self.install_lane_manifests_with_state(&registry, state);
        *self.router.write() = Arc::clone(&router);
        *self.nexus_limits.write() = QueueLimits::from_nexus(nexus);
        *self.lane_catalog.write() = Arc::clone(&lane_catalog);
        *self.dataspace_catalog.write() = Arc::clone(&dataspace_catalog);
        *self.routing_policy.write() = nexus.routing_policy.clone();
        *self.routing_uses_config_router.write() = uses_config_router;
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
        self.reconfigure_nexus_with_state(&nexus, state, lane_compliance);
        Ok(())
    }
}

#[cfg(test)]
/// Test helpers and cases for `Queue` and related logic.
pub mod tests;
