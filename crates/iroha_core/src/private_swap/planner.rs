//! Pure planners of the five private-swap instructions.
//!
//! Each planner reads committed state through point lookups only, validates
//! the complete operation and returns an infallible write set. Nothing is
//! written before every fallible check has passed, so a refused operation
//! leaves no partial row, and the transaction that records the last Commit
//! certificate applies both note deltas, the book transition, the receipt and
//! the lock release together or not at all.
//!
//! The planners refine `formal/private_settlement/PricedSettlementV1.tla`:
//! `Register`, `LpUpdate`, `RecordCommit` with `Complete`, and
//! `ReleaseAfterExpiry`. There is no planner for a pre-expiry abort.

use std::collections::{BTreeMap, BTreeSet};

use iroha_crypto::Hash;
use iroha_data_model::{
    NetworkId,
    account::AccountId,
    isi::private_swap::{RegisterPrivateSwapPoolV1, UpdatePrivateSwapPoolV1},
    nexus::{
        LedgerPositionV1, PRICED_PRIVATE_SETTLEMENT_LEGS_V1, PRICED_PRIVATE_SETTLEMENT_VERSION_V1,
        PRICED_SETTLEMENT_RESOURCE_LOCKS_V1, PricedBundleIdV1, PricedBundleStateV1,
        PricedCommitRecordV1, PricedCompletionCaptureV1, PricedPhaseCertificateV1,
        PricedPrepareBarrierV1, PricedPrivateSettlementV1, PricedRegistrationV1,
        PricedSettlementReceiptV1, PricedSettlementReleaseV1, PrivateSettlementBundleIdMaterialV1,
        PrivateSettlementCommitteeAuthorityV1, PrivateSettlementDeltaV1,
        PrivateSettlementNullifierKeyV1, PrivateSettlementOutputKeyV1,
        PrivateSettlementPoolGovernanceProjectionV1, PrivateSettlementPoolKeyV1,
        PrivateSettlementPoolStateV1, PrivateSettlementRouteV1, PrivateSwapEventV1,
        SwapAssetBindingV1, SwapHeadLockV1, SwapPoolConfigV1, SwapPoolIdV1, SwapPoolRecordV1,
        SwapTransitionCauseV1, SwapTransitionKeyV1, SwapTransitionRecordV1,
        private_settlement_anchor_in_window_v1, private_swap_pool_id_v1,
    },
    privacy::{PrivacyRecipientIdV1, PrivateSettlementValidityLimitsV1},
};
use thiserror::Error;

use super::protocol::{
    Apx1PrivateSwapProofSystemV1, PrivateSwapProofErrorV1, PrivateSwapProofSystemV1,
    check_private_swap_statement_digest_v1, verify_priced_commit_certificate_v1,
    verify_priced_prepare_barrier_v1,
};
use crate::private_settlement::{
    global_state::{
        PRIVATE_SETTLEMENT_REGISTERED_OUTPUT_ROWS_CAP_V1, PrivateSettlementFinalizationReferenceV1,
        PrivateSettlementOutputRecordV1, PrivateSettlementPlannedLegV1,
        PrivateSettlementPoolKeyExtV1 as _, PrivateSettlementRootKeyV1,
        PrivateSettlementStagedLockKeyV1, PrivateSettlementStagedLockRecordV1,
        pool_registration_has_capacity_v1,
    },
    state::PrivateSettlementPoolStateExtV1 as _,
};

/// Redacted failure of a private-swap ledger operation.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Error)]
pub enum PrivateSwapLedgerErrorV1 {
    /// Canonical Norito encoding failed.
    #[error("private-swap canonical encoding failed")]
    Encoding,
    /// The record names another network.
    #[error("private-swap network binding is invalid")]
    Network,
    /// The signer is not the pool owner or the intent sponsor.
    #[error("private-swap authority is invalid")]
    Authority,
    /// The swap pool is missing, already registered, or its configuration is refused.
    #[error("private-swap pool is invalid")]
    Pool,
    /// The pool head differs from the expected predecessor, or a successor exists.
    #[error("private-swap pool head is stale")]
    Head,
    /// A live priced registration holds the swap pool.
    #[error("private-swap pool is held by a registered settlement")]
    PoolLocked,
    /// A note-pool binding, route or governed pool is missing or inactive.
    #[error("private-swap note-pool binding is invalid")]
    NotePool,
    /// A note leg's anchor is not a retained root of its pool, or at
    /// registration is outside the anchor window of the pool's head.
    #[error("priced-settlement note anchor is not a retained root inside the anchor window")]
    Anchor,
    /// A note pool's registered legs would exceed its cap or its tree's capacity.
    #[error("priced-settlement note pool has no capacity for another registered leg")]
    Capacity,
    /// The note pool's governance revision differs from the pinned one.
    #[error("private-swap note-pool governance is invalid")]
    Governance,
    /// The priced Prepare barrier is malformed or misaligned with the pool.
    #[error("priced-settlement Prepare barrier is invalid")]
    Barrier,
    /// The swap-statement digest cannot be recomputed or differs.
    #[error("priced-settlement swap statement is invalid")]
    Statement,
    /// A leg's committee is not the committed authority of its route.
    #[error("priced-settlement committee authority is not authoritative")]
    CommitteeAuthority,
    /// A phase certificate is malformed, misbound or does not verify.
    #[error("priced-settlement phase certificate is invalid")]
    Certificate,
    /// The execution height or position is outside the admitted window.
    #[error("priced-settlement height is invalid")]
    Height,
    /// A root, nullifier, output, recipient or lock conflicts with committed state.
    #[error("priced-settlement state conflict")]
    Conflict,
    /// No live registration exists for the bundle.
    #[error("priced-settlement registration is unknown")]
    Unknown,
    /// The bundle already completed or was released.
    #[error("priced-settlement bundle is terminal")]
    Terminal,
    /// The leg's Commit certificate is already recorded.
    #[error("priced-settlement Commit certificate is already recorded")]
    AlreadyRecorded,
    /// A retry attempted to replace registered evidence.
    #[error("priced-settlement substitution was rejected")]
    Substitution,
    /// The registered locks are not exactly the registration's lock set.
    #[error("priced-settlement registered lock set is inconsistent")]
    LockSet,
    /// The terminal receipt or release record cannot be formed.
    #[error("priced-settlement terminal record is invalid")]
    Receipt,
}

impl From<PrivateSwapProofErrorV1> for PrivateSwapLedgerErrorV1 {
    fn from(_: PrivateSwapProofErrorV1) -> Self {
        Self::Statement
    }
}

/// Point reads the live planners need from committed state.
///
/// The note tables are the ordinary private-settlement tables: priced and
/// ordinary settlements share note pools, roots, nullifiers, outputs,
/// recipients and resource locks.
pub trait PrivateSwapLedgerReadV1 {
    /// Governance projection of one note pool.
    fn note_governance(
        &self,
        key: &PrivateSettlementPoolKeyV1,
    ) -> Option<&PrivateSettlementPoolGovernanceProjectionV1>;
    /// Current frontier of one note pool.
    fn note_pool(&self, key: &PrivateSettlementPoolKeyV1) -> Option<&PrivateSettlementPoolStateV1>;
    /// Whether a note root was ever installed.
    fn note_root_exists(&self, key: &PrivateSettlementRootKeyV1) -> bool;
    /// Registered output rows of one note pool, read up to `limit` rows.
    ///
    /// Ordinary and priced registrations share these rows; three per leg.
    fn note_pool_output_rows(&self, key: &PrivateSettlementPoolKeyV1, limit: usize) -> usize;
    /// Whether a nullifier is spent.
    fn nullifier_exists(&self, key: &PrivateSettlementNullifierKeyV1) -> bool;
    /// Whether an output commitment exists.
    fn output_exists(&self, key: &PrivateSettlementOutputKeyV1) -> bool;
    /// Whether a one-time recipient identifier was used.
    fn recipient_exists(&self, recipient: &PrivacyRecipientIdV1) -> bool;
    /// One shared staged-lock row.
    fn staged_lock(
        &self,
        key: &PrivateSettlementStagedLockKeyV1,
    ) -> Option<&PrivateSettlementStagedLockRecordV1>;
    /// Derived number of staged-lock rows owned by one bundle identifier.
    fn lock_count(&self, owner: &Hash) -> Option<usize>;
    /// Whether an ordinary receipt or abort marker exists for the identifier.
    fn ordinary_terminal_exists(&self, bundle_id: &Hash) -> bool;
    /// One swap pool.
    fn swap_pool(&self, pool_id: &SwapPoolIdV1) -> Option<&SwapPoolRecordV1>;
    /// One priced bundle row.
    fn priced_bundle(&self, bundle_id: &PricedBundleIdV1) -> Option<&PricedBundleStateV1>;
    /// The live registration holding a swap pool, if any.
    fn swap_head_lock(&self, pool_id: &SwapPoolIdV1) -> Option<&SwapHeadLockV1>;
    /// Whether a successor of `(pool, old_epoch)` was ever recorded.
    fn swap_transition_exists(&self, key: &SwapTransitionKeyV1) -> bool;
    /// Whether `route` is the committed native route at execution height `height`.
    ///
    /// The implementation applies the node's anchor convention (a block at
    /// height `h` consumes the committed global anchor `h - 1`).
    fn route_is_native(&self, route: PrivateSettlementRouteV1, height: u64) -> bool;
    /// Whether `authority` is the exact committed committee of its route at
    /// `authority_context_height`, with live committee keys.
    fn committee_is_authoritative(
        &self,
        authority: &PrivateSettlementCommitteeAuthorityV1,
        authority_context_height: u64,
    ) -> bool;
}

/// Authenticated facts of the executing transaction.
#[derive(Clone, Copy, Debug)]
pub struct PricedExecutionContextV1 {
    /// Network the node executes for.
    pub network_id: NetworkId,
    /// Block height and entrypoint index of the executing transaction.
    pub position: LedgerPositionV1,
}

/// Committed admission limits a new priced registration must satisfy.
#[derive(Clone, Copy, Debug)]
pub struct PricedAdmissionV1<'a> {
    /// Committed private-settlement validity limits in force.
    pub limits: &'a PrivateSettlementValidityLimitsV1,
    /// Height from which pending policy closes admission, if any.
    pub exclusive_deadline: Option<u64>,
}

/// Write set of one pool registration.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PrivateSwapPoolRegistrationPlanV1 {
    pub(crate) pool_id: SwapPoolIdV1,
    pub(crate) record: SwapPoolRecordV1,
    pub(crate) event: PrivateSwapEventV1,
}

/// Write set of one LP book update.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PrivateSwapPoolUpdatePlanV1 {
    pub(crate) pool_id: SwapPoolIdV1,
    pub(crate) record: SwapPoolRecordV1,
    pub(crate) transition_key: SwapTransitionKeyV1,
    pub(crate) transition: SwapTransitionRecordV1,
    pub(crate) event: PrivateSwapEventV1,
}

/// Write set of one priced Prepare registration.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PricedRegistrationPlanV1 {
    pub(crate) bundle_id: PricedBundleIdV1,
    pub(crate) registration: PricedRegistrationV1,
    pub(crate) resource_locks:
        BTreeMap<PrivateSettlementStagedLockKeyV1, PrivateSettlementStagedLockRecordV1>,
    pub(crate) pool_id: SwapPoolIdV1,
    pub(crate) head_lock: SwapHeadLockV1,
    pub(crate) event: PrivateSwapEventV1,
}

/// Write set of the first recorded Commit certificate: the certificate slot only.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PricedCommitRecordedPlanV1 {
    pub(crate) bundle_id: PricedBundleIdV1,
    pub(crate) registration: PricedRegistrationV1,
    pub(crate) event: PrivateSwapEventV1,
}

/// Complete write set of the transaction that records the last certificate.
pub struct PricedCompletionPlanV1 {
    pub(crate) bundle_id: PricedBundleIdV1,
    pub(crate) receipt: PricedSettlementReceiptV1,
    pub(crate) legs: Vec<PrivateSettlementPlannedLegV1>,
    pub(crate) pool_id: SwapPoolIdV1,
    pub(crate) pool: SwapPoolRecordV1,
    pub(crate) transition_key: SwapTransitionKeyV1,
    pub(crate) transition: SwapTransitionRecordV1,
    pub(crate) released_locks: Vec<PrivateSettlementStagedLockKeyV1>,
    pub(crate) events: [PrivateSwapEventV1; 2],
}

/// Outcome of planning one Commit record.
pub enum PricedCommitRecordPlanV1 {
    /// The other leg's certificate is still missing.
    Recorded(Box<PricedCommitRecordedPlanV1>),
    /// Both certificates are present: the settlement completes.
    Completed(Box<PricedCompletionPlanV1>),
}

/// Write set of one release after expiry.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PricedReleasePlanV1 {
    pub(crate) bundle_id: PricedBundleIdV1,
    pub(crate) release: PricedSettlementReleaseV1,
    pub(crate) released_locks: Vec<PrivateSettlementStagedLockKeyV1>,
    pub(crate) pool_id: SwapPoolIdV1,
    pub(crate) event: PrivateSwapEventV1,
}

/// Whether the reference arithmetic admits `config`.
///
/// `SwapPoolConfigV1::validate` checks the shape bounds of the first profile
/// (the data model does not depend on the arithmetic crate). This adds the
/// bound only the arithmetic defines: the geometric price of both endpoints of
/// the bin array (bounded powers with floor-28 rounding) must stay at or below
/// `20_000 * 10^28` (`LadderConfigV1::validate`). Registration and every
/// restore path apply this same predicate.
pub(crate) fn ladder_config_is_admitted_v1(config: &SwapPoolConfigV1) -> bool {
    config.bin_count().is_some_and(|bin_count| {
        iroha_private_swap_math::LadderConfigV1 {
            first_bin_id: config.first_bin_id,
            bin_count,
            fee_pips: config.fee_pips,
            bin_step: config.bin_step,
            base_scale: config.base_scale,
            quote_scale: config.quote_scale,
            max_visits: u32::from(config.max_visits),
        }
        .validate()
        .is_ok()
    })
}

/// Whether a priced bundle that completed at `height` applied a leg to note pool `pool`.
///
/// A note-pool governance rotation activates at the height of the block that
/// admits it. The ordinary rotation planner refuses it when an ordinary receipt
/// on the pool finalized at that height; the State rotation applies the same
/// rule to priced completions. A completed priced leg therefore always applied
/// under the lineage revision in force at its finalization height, and restore
/// requires exactly that.
pub(crate) fn priced_completion_on_note_pool_at_v1<'a>(
    bundles: impl IntoIterator<Item = &'a PricedBundleStateV1>,
    pool: PrivateSettlementPoolKeyV1,
    height: u64,
) -> bool {
    bundles.into_iter().any(|state| {
        matches!(
            state,
            PricedBundleStateV1::Completed(receipt)
                if receipt.finalized_at.height == height
                    && receipt.barrier.deltas.iter().any(|delta| {
                        delta.route == pool.route && delta.pool_id == pool.pool_id
                    })
        )
    })
}

fn note_binding_is_governed_v1(
    ledger: &impl PrivateSwapLedgerReadV1,
    binding: &SwapAssetBindingV1,
    height: u64,
) -> bool {
    let Ok(key) = PrivateSettlementPoolKeyV1::new(binding.route, binding.note_pool_id) else {
        return false;
    };
    ledger.route_is_native(binding.route, height)
        && ledger.note_pool(&key).is_some()
        && ledger.note_governance(&key).is_some_and(|governance| {
            governance.asset_binding_commitment == binding.asset_binding_commitment
                && governance.lifecycle.is_active_at(height)
        })
}

/// Validate and plan one swap-pool registration.
///
/// The pool identifier is derived from the network, the authenticated owner
/// and the nonce; the configuration is the first selected profile and is
/// admitted by the reference arithmetic; the initial head is at epoch zero;
/// and both sides name an active route and a governed note pool with the
/// configured asset binding at the execution height.
///
/// # Errors
///
/// Returns [`PrivateSwapLedgerErrorV1`] for the first refusal.
pub fn plan_private_swap_pool_registration_v1(
    ledger: &impl PrivateSwapLedgerReadV1,
    context: &PricedExecutionContextV1,
    owner: &AccountId,
    instruction: &RegisterPrivateSwapPoolV1,
) -> Result<PrivateSwapPoolRegistrationPlanV1, PrivateSwapLedgerErrorV1> {
    instruction
        .validate()
        .map_err(|_| PrivateSwapLedgerErrorV1::Pool)?;
    let config = *instruction.config();
    let pool_id = private_swap_pool_id_v1(&context.network_id, owner, instruction.creation_nonce())
        .map_err(|_| PrivateSwapLedgerErrorV1::Encoding)?;
    if config.pool_id != pool_id || !ladder_config_is_admitted_v1(&config) {
        return Err(PrivateSwapLedgerErrorV1::Pool);
    }
    if ledger.swap_pool(&pool_id).is_some()
        || ledger.swap_head_lock(&pool_id).is_some()
        || ledger.swap_transition_exists(&SwapTransitionKeyV1 {
            pool_id,
            old_epoch: 0,
        })
    {
        return Err(PrivateSwapLedgerErrorV1::Pool);
    }
    let height = context.position.height;
    if height == 0
        || !note_binding_is_governed_v1(ledger, &config.base, height)
        || !note_binding_is_governed_v1(ledger, &config.quote, height)
    {
        return Err(PrivateSwapLedgerErrorV1::NotePool);
    }
    let head = instruction.initial_head();
    let record = SwapPoolRecordV1 {
        owner: owner.clone(),
        creation_nonce: *instruction.creation_nonce(),
        config,
        config_digest: config.digest(),
        initial_head: head,
        head,
    };
    record
        .validate(&context.network_id)
        .map_err(|_| PrivateSwapLedgerErrorV1::Pool)?;
    Ok(PrivateSwapPoolRegistrationPlanV1 {
        pool_id,
        event: PrivateSwapEventV1::PoolRegistered {
            pool_id,
            config_digest: record.config_digest,
            head,
        },
        record,
    })
}

/// Validate and plan one LP book update: a compare-and-set on the exact head.
///
/// Only the registered owner may update, only against the full expected
/// head, and only while no priced registration holds the pool. The exclusion
/// key is the one registration takes, so an update and a registration cannot
/// both succeed from the same head.
///
/// # Errors
///
/// Returns [`PrivateSwapLedgerErrorV1`] for the first refusal.
pub fn plan_private_swap_pool_update_v1(
    ledger: &impl PrivateSwapLedgerReadV1,
    context: &PricedExecutionContextV1,
    owner: &AccountId,
    transaction: Hash,
    instruction: &UpdatePrivateSwapPoolV1,
) -> Result<PrivateSwapPoolUpdatePlanV1, PrivateSwapLedgerErrorV1> {
    instruction
        .validate()
        .map_err(|_| PrivateSwapLedgerErrorV1::Head)?;
    let pool_id = *instruction.pool_id();
    let record = ledger
        .swap_pool(&pool_id)
        .ok_or(PrivateSwapLedgerErrorV1::Pool)?;
    if &record.owner != owner {
        return Err(PrivateSwapLedgerErrorV1::Authority);
    }
    if record.config_digest != *instruction.config_digest() {
        return Err(PrivateSwapLedgerErrorV1::Pool);
    }
    if record.head != *instruction.expected() {
        return Err(PrivateSwapLedgerErrorV1::Head);
    }
    if ledger.swap_head_lock(&pool_id).is_some() {
        return Err(PrivateSwapLedgerErrorV1::PoolLocked);
    }
    let successor = instruction
        .successor()
        .ok_or(PrivateSwapLedgerErrorV1::Head)?;
    successor
        .validate_for(&record.config)
        .map_err(|_| PrivateSwapLedgerErrorV1::Head)?;
    let transition_key = SwapTransitionKeyV1 {
        pool_id,
        old_epoch: record.head.epoch,
    };
    if ledger.swap_transition_exists(&transition_key) {
        return Err(PrivateSwapLedgerErrorV1::Head);
    }
    let old = record.head;
    let mut record = record.clone();
    record.head = successor;
    Ok(PrivateSwapPoolUpdatePlanV1 {
        pool_id,
        record,
        transition_key,
        transition: SwapTransitionRecordV1 {
            old,
            new: successor,
            position: context.position,
            cause: SwapTransitionCauseV1::LpUpdate { transaction },
        },
        event: PrivateSwapEventV1::PoolUpdated {
            pool_id,
            old,
            new: successor,
        },
    })
}

/// Derive the exact shared resource-lock rows of one priced barrier.
///
/// For each leg: two nullifiers, three outputs and three recipients, sixteen
/// rows in all, each owned by the priced bundle identifier with the
/// prepared-bundle digest and the leg ordinal. A leg never locks its note
/// pool's head: completion appends its outputs to whatever head is current.
/// A priced bundle never has an ordinary `Bundle` row.
///
/// # Errors
///
/// Returns [`PrivateSwapLedgerErrorV1::Conflict`] when two rows collide and
/// [`PrivateSwapLedgerErrorV1::Barrier`] when the row count is not sixteen.
pub fn priced_staged_lock_records_v1(
    barrier: &PricedPrepareBarrierV1,
) -> Result<
    BTreeMap<PrivateSettlementStagedLockKeyV1, PrivateSettlementStagedLockRecordV1>,
    PrivateSwapLedgerErrorV1,
> {
    let mut records = BTreeMap::new();
    for (index, delta) in barrier.deltas.iter().enumerate() {
        let leg_ordinal = u8::try_from(index).map_err(|_| PrivateSwapLedgerErrorV1::Barrier)?;
        let pool = PrivateSettlementPoolKeyV1::new(delta.route, delta.pool_id)
            .map_err(|_| PrivateSwapLedgerErrorV1::NotePool)?;
        let resource = PrivateSettlementStagedLockRecordV1::Resource {
            bundle_id: barrier.manifest.intent.bundle_id.0,
            prepared_bundle_digest: barrier.prepared_bundle_digest,
            leg_ordinal,
        };
        let keys = delta
            .nullifiers
            .iter()
            .copied()
            .map(|nullifier| {
                PrivateSettlementStagedLockKeyV1::Nullifier(PrivateSettlementNullifierKeyV1 {
                    pool,
                    nullifier,
                })
            })
            .chain(delta.output_commitments.iter().copied().map(|commitment| {
                PrivateSettlementStagedLockKeyV1::Output(PrivateSettlementOutputKeyV1 {
                    pool,
                    commitment,
                })
            }))
            .chain(
                delta
                    .encrypted_outputs
                    .iter()
                    .map(|output| PrivateSettlementStagedLockKeyV1::Recipient(output.recipient)),
            );
        for key in keys {
            if records.insert(key, resource.clone()).is_some() {
                return Err(PrivateSwapLedgerErrorV1::Conflict);
            }
        }
    }
    if records.len() != PRICED_SETTLEMENT_RESOURCE_LOCKS_V1 {
        return Err(PrivateSwapLedgerErrorV1::Barrier);
    }
    Ok(records)
}

fn expected_head_lock_v1(barrier: &PricedPrepareBarrierV1) -> SwapHeadLockV1 {
    SwapHeadLockV1 {
        predecessor: barrier.manifest.intent.swap.predecessor,
        bundle_id: barrier.manifest.intent.bundle_id,
        prepared_digest: barrier.prepared_bundle_digest,
    }
}

/// Verify that a registration owns exactly its lock set and return its keys.
///
/// Every expected resource row exists with its exact value, the owner's
/// derived row count equals the expected count (which rules out an extra
/// row), no ordinary `Bundle` row exists for the identifier, and the swap
/// pool's lock is this registration's.
pub(crate) fn exact_priced_lock_keys_v1(
    ledger: &impl PrivateSwapLedgerReadV1,
    barrier: &PricedPrepareBarrierV1,
) -> Result<Vec<PrivateSettlementStagedLockKeyV1>, PrivateSwapLedgerErrorV1> {
    let bundle_id = barrier.manifest.intent.bundle_id;
    let expected = priced_staged_lock_records_v1(barrier)?;
    if ledger.lock_count(&bundle_id.0) != Some(expected.len())
        || expected
            .iter()
            .any(|(key, record)| ledger.staged_lock(key) != Some(record))
        || ledger
            .staged_lock(&PrivateSettlementStagedLockKeyV1::Bundle(bundle_id.0))
            .is_some()
        || ledger.swap_head_lock(&barrier.manifest.intent.swap.pool_id)
            != Some(&expected_head_lock_v1(barrier))
    {
        return Err(PrivateSwapLedgerErrorV1::LockSet);
    }
    Ok(expected.into_keys().collect())
}

/// Keys already taken by the legs planned so far in one settlement.
#[derive(Default)]
pub(crate) struct PricedLegKeysSeenV1 {
    pools: BTreeSet<PrivateSettlementPoolKeyV1>,
    nullifiers: BTreeSet<PrivateSettlementNullifierKeyV1>,
    outputs: BTreeSet<PrivateSettlementOutputKeyV1>,
    recipients: BTreeSet<PrivacyRecipientIdV1>,
}

/// Derive one leg's successor note frontier and every financial write of it.
///
/// The successor is the leg's outputs appended to the current note pool; the
/// delta names no successor. The anchor must be a retained root of the pool
/// no later than its head (retention only: the window is a registration
/// gate). Every replay key and every recipient are checked against `ledger`
/// and against the legs already in `seen`. Returns the planned leg and the
/// note pool's governance digest.
#[allow(clippy::too_many_arguments)]
pub(crate) fn plan_note_leg_v1(
    ledger: &impl PrivateSwapLedgerReadV1,
    material: &PrivateSettlementBundleIdMaterialV1,
    bundle_id: Hash,
    leg_ordinal: u8,
    delta: &PrivateSettlementDeltaV1,
    applied_at_height: u64,
    receipt_digest: Hash,
    seen: &mut PricedLegKeysSeenV1,
) -> Result<(PrivateSettlementPlannedLegV1, Hash), PrivateSwapLedgerErrorV1> {
    let key = PrivateSettlementPoolKeyV1::new(delta.route, delta.pool_id)
        .map_err(|_| PrivateSwapLedgerErrorV1::NotePool)?;
    if !seen.pools.insert(key) {
        return Err(PrivateSwapLedgerErrorV1::Conflict);
    }
    let governance = ledger
        .note_governance(&key)
        .ok_or(PrivateSwapLedgerErrorV1::Governance)?;
    let pool = ledger
        .note_pool(&key)
        .ok_or(PrivateSwapLedgerErrorV1::NotePool)?;
    let next_pool = pool
        .apply_certified_delta(
            delta,
            governance,
            material.authority_context_height,
            material.expiry_height,
            applied_at_height,
        )
        .map_err(|error| match error {
            crate::private_settlement::state::PrivateSettlementStateErrorV1::Anchor => {
                PrivateSwapLedgerErrorV1::Anchor
            }
            _ => PrivateSwapLedgerErrorV1::NotePool,
        })?;
    if !ledger.note_root_exists(&PrivateSettlementRootKeyV1 {
        pool: key,
        epoch: delta.anchor_epoch,
        root: delta.anchor_root,
    }) {
        return Err(PrivateSwapLedgerErrorV1::Anchor);
    }
    let root_key = PrivateSettlementRootKeyV1 {
        pool: key,
        epoch: next_pool.epoch(),
        root: next_pool.root(),
    };
    if ledger.note_root_exists(&root_key) {
        return Err(PrivateSwapLedgerErrorV1::Conflict);
    }
    let reference = PrivateSettlementFinalizationReferenceV1 {
        bundle_id,
        receipt_digest,
        leg_ordinal,
        finalized_height: applied_at_height,
    };
    let mut nullifiers = Vec::with_capacity(delta.nullifiers.len());
    for nullifier in &delta.nullifiers {
        let nullifier_key = PrivateSettlementNullifierKeyV1 {
            pool: key,
            nullifier: *nullifier,
        };
        if !seen.nullifiers.insert(nullifier_key) || ledger.nullifier_exists(&nullifier_key) {
            return Err(PrivateSwapLedgerErrorV1::Conflict);
        }
        nullifiers.push(nullifier_key);
    }
    let mut outputs = Vec::with_capacity(delta.output_commitments.len());
    let mut recipients = Vec::with_capacity(delta.output_commitments.len());
    for (commitment, encrypted_output) in delta
        .output_commitments
        .iter()
        .zip(&delta.encrypted_outputs)
    {
        let output_key = PrivateSettlementOutputKeyV1 {
            pool: key,
            commitment: *commitment,
        };
        if !seen.outputs.insert(output_key)
            || ledger.output_exists(&output_key)
            || !seen.recipients.insert(encrypted_output.recipient)
            || ledger.recipient_exists(&encrypted_output.recipient)
        {
            return Err(PrivateSwapLedgerErrorV1::Conflict);
        }
        recipients.push(encrypted_output.recipient);
        outputs.push((
            output_key,
            PrivateSettlementOutputRecordV1 {
                reference,
                encrypted_output: encrypted_output.clone(),
            },
        ));
    }
    Ok((
        PrivateSettlementPlannedLegV1 {
            key,
            next_pool,
            root_key,
            reference,
            nullifiers,
            outputs,
            recipients,
        },
        governance.governance_digest,
    ))
}

/// Derive both successor note frontiers and every financial write of a barrier.
///
/// Used as a dry run at registration (with the registration height) and for
/// the real plan at completion (with the completion height and the receipt
/// digest).
fn plan_note_legs_v1(
    ledger: &impl PrivateSwapLedgerReadV1,
    barrier: &PricedPrepareBarrierV1,
    applied_at_height: u64,
    receipt_digest: Hash,
) -> Result<(Vec<PrivateSettlementPlannedLegV1>, [Hash; 2]), PrivateSwapLedgerErrorV1> {
    let material = &barrier.manifest.intent.material;
    let bundle_id = barrier.manifest.intent.bundle_id.0;
    let mut seen = PricedLegKeysSeenV1::default();
    let mut legs = Vec::with_capacity(PRICED_PRIVATE_SETTLEMENT_LEGS_V1);
    let mut revisions = [Hash::prehashed([0; Hash::LENGTH]); 2];
    for (index, delta) in barrier.deltas.iter().enumerate() {
        let leg_ordinal = u8::try_from(index).map_err(|_| PrivateSwapLedgerErrorV1::Barrier)?;
        let (leg, revision) = plan_note_leg_v1(
            ledger,
            material,
            bundle_id,
            leg_ordinal,
            delta,
            applied_at_height,
            receipt_digest,
            &mut seen,
        )?;
        revisions[index] = revision;
        legs.push(leg);
    }
    Ok((legs, revisions))
}

/// Registration-only gates of both note legs, after the dry-run plan.
///
/// Each anchor must be inside the anchor window of its pool's current head,
/// and each pool must have capacity for one more registered leg. Completion
/// rechecks neither: a registered leg is not refused because the head moved.
fn check_priced_note_registration_v1(
    ledger: &impl PrivateSwapLedgerReadV1,
    barrier: &PricedPrepareBarrierV1,
) -> Result<(), PrivateSwapLedgerErrorV1> {
    for delta in &barrier.deltas {
        let key = PrivateSettlementPoolKeyV1::new(delta.route, delta.pool_id)
            .map_err(|_| PrivateSwapLedgerErrorV1::NotePool)?;
        let pool = ledger
            .note_pool(&key)
            .ok_or(PrivateSwapLedgerErrorV1::NotePool)?;
        if !private_settlement_anchor_in_window_v1(pool.epoch(), delta.anchor_epoch) {
            return Err(PrivateSwapLedgerErrorV1::Anchor);
        }
        let rows =
            ledger.note_pool_output_rows(&key, PRIVATE_SETTLEMENT_REGISTERED_OUTPUT_ROWS_CAP_V1);
        if !pool_registration_has_capacity_v1(rows, pool, 1) {
            return Err(PrivateSwapLedgerErrorV1::Capacity);
        }
    }
    Ok(())
}

/// Gates of a priced registration that need no Prepare certificate.
///
/// In order: network; sponsor; the committed admission window
/// `context <= H <= expiry` and span; the swap pool, its immutable
/// configuration and role alignment; the recomputed swap-statement digest.
/// A committee runs them before its Prepare vote, and registration runs them
/// again in its own overlay. Returns the swap pool.
///
/// # Errors
///
/// Returns [`PrivateSwapLedgerErrorV1`] for the first refusal.
pub(crate) fn check_priced_manifest_gates_v1<'ledger, P: PrivateSwapProofSystemV1>(
    ledger: &'ledger impl PrivateSwapLedgerReadV1,
    context: &PricedExecutionContextV1,
    admission: &PricedAdmissionV1<'_>,
    proof_system: &P,
    sponsor: &AccountId,
    manifest: &PricedPrivateSettlementV1,
) -> Result<&'ledger SwapPoolRecordV1, PrivateSwapLedgerErrorV1> {
    let intent = &manifest.intent;
    let material = &intent.material;
    let height = context.position.height;
    if material.network_id != context.network_id {
        return Err(PrivateSwapLedgerErrorV1::Network);
    }
    if material.sponsor() != sponsor || material.validate_sponsor().is_err() {
        return Err(PrivateSwapLedgerErrorV1::Authority);
    }
    admission
        .limits
        .validate_admission(
            PRICED_PRIVATE_SETTLEMENT_LEGS_V1,
            material.authority_context_height,
            material.expiry_height,
            height,
            admission.exclusive_deadline,
        )
        .map_err(|_| PrivateSwapLedgerErrorV1::Height)?;

    let swap = &intent.swap;
    let pool = ledger
        .swap_pool(&swap.pool_id)
        .ok_or(PrivateSwapLedgerErrorV1::Pool)?;
    if pool.config_digest != swap.config_digest {
        return Err(PrivateSwapLedgerErrorV1::Pool);
    }
    manifest
        .validate_against_config(&pool.config)
        .map_err(|_| PrivateSwapLedgerErrorV1::Barrier)?;
    check_private_swap_statement_digest_v1(
        proof_system,
        &manifest.swap_statement,
        &pool.config,
        &manifest.swap_statement_digest,
    )?;
    Ok(pool)
}

/// The swap pool's head gates: no lock, the exact predecessor with a free
/// successor slot, and a successor the configuration admits.
///
/// # Errors
///
/// Returns [`PrivateSwapLedgerErrorV1::PoolLocked`] or
/// [`PrivateSwapLedgerErrorV1::Head`].
pub(crate) fn check_priced_head_gates_v1(
    ledger: &impl PrivateSwapLedgerReadV1,
    manifest: &PricedPrivateSettlementV1,
    pool: &SwapPoolRecordV1,
) -> Result<(), PrivateSwapLedgerErrorV1> {
    let swap = &manifest.intent.swap;
    if ledger.swap_head_lock(&swap.pool_id).is_some() {
        return Err(PrivateSwapLedgerErrorV1::PoolLocked);
    }
    if pool.head != swap.predecessor
        || ledger.swap_transition_exists(&SwapTransitionKeyV1 {
            pool_id: swap.pool_id,
            old_epoch: swap.predecessor.epoch,
        })
    {
        return Err(PrivateSwapLedgerErrorV1::Head);
    }
    manifest
        .swap_statement
        .successor()
        .ok_or(PrivateSwapLedgerErrorV1::Head)?
        .validate_for(&pool.config)
        .map_err(|_| PrivateSwapLedgerErrorV1::Head)?;
    Ok(())
}

/// Validate and plan one priced Prepare registration with an explicit proof system.
///
/// Checks, in order: barrier structure and both Prepare certificates
/// (signatures included); network; sponsor; the committed admission window
/// `context <= H <= expiry` and span; the swap pool, its immutable
/// configuration, role alignment and exact predecessor; the recomputed
/// swap-statement digest; both routes and both committees against committed
/// state; terminal absence and identifier separation from the ordinary
/// family; the swap pool's lock and successor slot; both note parents with
/// independently derived successors and every replay and recipient key; and
/// every resource lock.
///
/// Returns `Ok(None)` for a fully reverified retry of the live registration:
/// its stored certificates, position and recorded slots are never replaced.
///
/// # Errors
///
/// Returns [`PrivateSwapLedgerErrorV1`] for the first refusal.
pub fn plan_priced_prepare_registration_with_proof_system_v1<P: PrivateSwapProofSystemV1>(
    ledger: &impl PrivateSwapLedgerReadV1,
    context: &PricedExecutionContextV1,
    admission: &PricedAdmissionV1<'_>,
    proof_system: &P,
    sponsor: &AccountId,
    barrier: &PricedPrepareBarrierV1,
) -> Result<Option<PricedRegistrationPlanV1>, PrivateSwapLedgerErrorV1> {
    verify_priced_prepare_barrier_v1(barrier).map_err(|error| match error {
        super::protocol::PricedProtocolErrorV1::Barrier => PrivateSwapLedgerErrorV1::Barrier,
        _ => PrivateSwapLedgerErrorV1::Certificate,
    })?;
    let manifest = &barrier.manifest;
    let intent = &manifest.intent;
    let material = &intent.material;
    let bundle_id = intent.bundle_id;
    let height = context.position.height;
    let swap = &intent.swap;
    let pool = check_priced_manifest_gates_v1(
        ledger,
        context,
        admission,
        proof_system,
        sponsor,
        manifest,
    )?;
    for (index, leg) in manifest.legs.iter().enumerate() {
        let authority = barrier
            .authority_for_leg(index)
            .map_err(|_| PrivateSwapLedgerErrorV1::Barrier)?;
        if !ledger.route_is_native(leg.route, height) {
            return Err(PrivateSwapLedgerErrorV1::NotePool);
        }
        if !ledger.committee_is_authoritative(&authority, material.authority_context_height) {
            return Err(PrivateSwapLedgerErrorV1::CommitteeAuthority);
        }
    }

    match ledger.priced_bundle(&bundle_id) {
        Some(PricedBundleStateV1::Registered(existing)) => {
            if !existing.barrier.quorum_equivalent_to(barrier) {
                return Err(PrivateSwapLedgerErrorV1::Substitution);
            }
            exact_priced_lock_keys_v1(ledger, &existing.barrier)?;
            return Ok(None);
        }
        Some(_) => return Err(PrivateSwapLedgerErrorV1::Terminal),
        None => {}
    }
    if ledger.ordinary_terminal_exists(&bundle_id.0)
        || ledger.lock_count(&bundle_id.0).is_some()
        || ledger
            .staged_lock(&PrivateSettlementStagedLockKeyV1::Bundle(bundle_id.0))
            .is_some()
    {
        return Err(PrivateSwapLedgerErrorV1::Substitution);
    }

    check_priced_head_gates_v1(ledger, manifest, pool)?;

    let (_, note_policy_revisions) =
        plan_note_legs_v1(ledger, barrier, height, Hash::prehashed([0; Hash::LENGTH]))?;
    check_priced_note_registration_v1(ledger, barrier)?;
    let resource_locks = priced_staged_lock_records_v1(barrier)?;
    if resource_locks
        .keys()
        .any(|key| ledger.staged_lock(key).is_some())
    {
        return Err(PrivateSwapLedgerErrorV1::Conflict);
    }

    let registration = PricedRegistrationV1 {
        barrier: barrier.clone(),
        registered_at: context.position,
        recorded: [None, None],
        completion_capture: PricedCompletionCaptureV1::protocol_default(),
        note_policy_revisions,
    };
    registration
        .validate_shape()
        .map_err(|_| PrivateSwapLedgerErrorV1::Barrier)?;
    Ok(Some(PricedRegistrationPlanV1 {
        bundle_id,
        registration,
        resource_locks,
        pool_id: swap.pool_id,
        head_lock: expected_head_lock_v1(barrier),
        event: PrivateSwapEventV1::PrepareRegistered {
            bundle_id,
            prepared_bundle_digest: barrier.prepared_bundle_digest,
            pool_id: swap.pool_id,
            expiry_height: material.expiry_height,
        },
    }))
}

/// Validate and plan one priced Prepare registration with the linked proof system.
///
/// The linked proof system is the APX1 STARK ([`Apx1PrivateSwapProofSystemV1`]):
/// the certified swap-statement digest must be the APX1 public-input digest of
/// the statement resolved under the pool's authenticated configuration.
///
/// # Errors
///
/// Returns [`PrivateSwapLedgerErrorV1`] for the first refusal.
pub fn plan_priced_prepare_registration_v1(
    ledger: &impl PrivateSwapLedgerReadV1,
    context: &PricedExecutionContextV1,
    admission: &PricedAdmissionV1<'_>,
    sponsor: &AccountId,
    barrier: &PricedPrepareBarrierV1,
) -> Result<Option<PricedRegistrationPlanV1>, PrivateSwapLedgerErrorV1> {
    plan_priced_prepare_registration_with_proof_system_v1(
        ledger,
        context,
        admission,
        &Apx1PrivateSwapProofSystemV1,
        sponsor,
        barrier,
    )
}

/// Validate and plan the recording of one Commit certificate.
///
/// The registration must be live and `H <= expiry`. The certificate's body
/// must be the one reconstructed from the registration, and its aggregate
/// must verify under the pinned authority. The registered lock set must be
/// exact. A leg that already has a certificate is refused, even for another
/// valid signer subset.
///
/// For the first certificate the plan writes that certificate and its
/// position only. For the last, the plan holds every write of the
/// settlement: both successor note frontiers, every root, nullifier, output
/// and recipient reference, the book transition, the terminal receipt and the
/// release of exactly the registered locks.
///
/// # Errors
///
/// Returns [`PrivateSwapLedgerErrorV1`] for the first refusal. A refusal
/// while planning the completion leaves the earlier record untouched.
pub fn plan_priced_commit_record_v1(
    ledger: &impl PrivateSwapLedgerReadV1,
    context: &PricedExecutionContextV1,
    certificate: &PricedPhaseCertificateV1,
) -> Result<PricedCommitRecordPlanV1, PrivateSwapLedgerErrorV1> {
    certificate
        .validate_shape()
        .map_err(|_| PrivateSwapLedgerErrorV1::Certificate)?;
    let bundle_id = certificate.body.bundle_id;
    let registration = match ledger.priced_bundle(&bundle_id) {
        Some(PricedBundleStateV1::Registered(registration)) => registration,
        Some(_) => return Err(PrivateSwapLedgerErrorV1::Terminal),
        None => return Err(PrivateSwapLedgerErrorV1::Unknown),
    };
    let barrier = &registration.barrier;
    let material = &barrier.manifest.intent.material;
    let position = context.position;
    if position.height > material.expiry_height || position <= registration.registered_at {
        return Err(PrivateSwapLedgerErrorV1::Height);
    }
    if certificate.body.network_id != context.network_id
        || material.network_id != context.network_id
    {
        return Err(PrivateSwapLedgerErrorV1::Network);
    }
    let ordinal = verify_priced_commit_certificate_v1(barrier, certificate)
        .map_err(|_| PrivateSwapLedgerErrorV1::Certificate)?;
    let released_locks = exact_priced_lock_keys_v1(ledger, barrier)?;
    let slot = usize::from(ordinal);
    if registration
        .recorded
        .get(slot)
        .ok_or(PrivateSwapLedgerErrorV1::Certificate)?
        .is_some()
    {
        return Err(PrivateSwapLedgerErrorV1::AlreadyRecorded);
    }
    let record = PricedCommitRecordV1 {
        certificate: certificate.clone(),
        recorded_at: position,
    };
    let body_digest = certificate
        .body
        .digest()
        .map_err(|_| PrivateSwapLedgerErrorV1::Encoding)?;
    let recorded_event = PrivateSwapEventV1::CommitRecorded {
        bundle_id,
        leg_ordinal: ordinal,
        body_digest,
    };
    let other = registration.recorded[1 - slot].clone();
    let Some(other) = other else {
        let mut registration = registration.clone();
        registration.recorded[slot] = Some(record);
        registration
            .validate_shape()
            .map_err(|_| PrivateSwapLedgerErrorV1::Certificate)?;
        return Ok(PricedCommitRecordPlanV1::Recorded(Box::new(
            PricedCommitRecordedPlanV1 {
                bundle_id,
                registration,
                event: recorded_event,
            },
        )));
    };

    // Last certificate: plan the whole settlement before any write.
    let swap = &barrier.manifest.intent.swap;
    let successor = barrier
        .manifest
        .swap_statement
        .successor()
        .ok_or(PrivateSwapLedgerErrorV1::Head)?;
    let commits = if slot == 0 {
        [record, other]
    } else {
        [other, record]
    };
    let receipt = PricedSettlementReceiptV1 {
        version: PRICED_PRIVATE_SETTLEMENT_VERSION_V1,
        barrier: barrier.clone(),
        registered_at: registration.registered_at,
        commits,
        finalized_at: position,
        successor,
        note_policy_revisions: registration.note_policy_revisions,
    };
    receipt
        .validate_shape()
        .map_err(|_| PrivateSwapLedgerErrorV1::Receipt)?;
    let receipt_digest = receipt
        .digest()
        .map_err(|_| PrivateSwapLedgerErrorV1::Encoding)?;
    let (legs, revisions) = plan_note_legs_v1(ledger, barrier, position.height, receipt_digest)?;
    if revisions != registration.note_policy_revisions {
        return Err(PrivateSwapLedgerErrorV1::Governance);
    }
    let pool = ledger
        .swap_pool(&swap.pool_id)
        .ok_or(PrivateSwapLedgerErrorV1::Pool)?;
    if pool.config_digest != swap.config_digest {
        return Err(PrivateSwapLedgerErrorV1::Pool);
    }
    let transition_key = SwapTransitionKeyV1 {
        pool_id: swap.pool_id,
        old_epoch: swap.predecessor.epoch,
    };
    if pool.head != swap.predecessor || ledger.swap_transition_exists(&transition_key) {
        return Err(PrivateSwapLedgerErrorV1::Head);
    }
    successor
        .validate_for(&pool.config)
        .map_err(|_| PrivateSwapLedgerErrorV1::Head)?;
    let mut pool = pool.clone();
    pool.head = successor;
    Ok(PricedCommitRecordPlanV1::Completed(Box::new(
        PricedCompletionPlanV1 {
            bundle_id,
            legs,
            pool_id: swap.pool_id,
            pool,
            transition_key,
            transition: SwapTransitionRecordV1 {
                old: swap.predecessor,
                new: successor,
                position,
                cause: SwapTransitionCauseV1::Settlement {
                    bundle_id,
                    receipt_digest,
                },
            },
            released_locks,
            events: [
                recorded_event,
                PrivateSwapEventV1::Completed {
                    bundle_id,
                    receipt_digest,
                    pool_id: swap.pool_id,
                    successor,
                },
            ],
            receipt,
        },
    )))
}

/// Validate and plan the release of a registration after its expiry.
///
/// The registration must be live, the presented prepared-bundle digest must
/// be the registered one and `H > expiry`. The release set is derived from
/// the stored barrier and verified row by row. A certificate recorded before
/// expiry is retained in the terminal record. No note, receipt or pool
/// transition is created.
///
/// # Errors
///
/// Returns [`PrivateSwapLedgerErrorV1`] for the first refusal.
pub fn plan_priced_release_v1(
    ledger: &impl PrivateSwapLedgerReadV1,
    context: &PricedExecutionContextV1,
    bundle_id: &PricedBundleIdV1,
    prepared_bundle_digest: &Hash,
) -> Result<PricedReleasePlanV1, PrivateSwapLedgerErrorV1> {
    let registration = match ledger.priced_bundle(bundle_id) {
        Some(PricedBundleStateV1::Registered(registration)) => registration,
        Some(_) => return Err(PrivateSwapLedgerErrorV1::Terminal),
        None => return Err(PrivateSwapLedgerErrorV1::Unknown),
    };
    let barrier = &registration.barrier;
    if barrier.manifest.intent.bundle_id != *bundle_id
        || barrier.prepared_bundle_digest != *prepared_bundle_digest
    {
        return Err(PrivateSwapLedgerErrorV1::Substitution);
    }
    let material = &barrier.manifest.intent.material;
    if material.network_id != context.network_id {
        return Err(PrivateSwapLedgerErrorV1::Network);
    }
    if context.position.height <= material.expiry_height {
        return Err(PrivateSwapLedgerErrorV1::Height);
    }
    let released_locks = exact_priced_lock_keys_v1(ledger, barrier)?;
    let release = PricedSettlementReleaseV1 {
        version: PRICED_PRIVATE_SETTLEMENT_VERSION_V1,
        barrier: barrier.clone(),
        registered_at: registration.registered_at,
        recorded: registration.recorded.clone(),
        released_at: context.position,
        note_policy_revisions: registration.note_policy_revisions,
    };
    release
        .validate_shape()
        .map_err(|_| PrivateSwapLedgerErrorV1::Receipt)?;
    Ok(PricedReleasePlanV1 {
        bundle_id: *bundle_id,
        release,
        released_locks,
        pool_id: barrier.manifest.intent.swap.pool_id,
        event: PrivateSwapEventV1::Released {
            bundle_id: *bundle_id,
            prepared_bundle_digest: *prepared_bundle_digest,
        },
    })
}
