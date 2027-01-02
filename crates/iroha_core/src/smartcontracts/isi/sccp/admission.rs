//! Admission of fee-exempt SCCP transactions (`specs/sccp.md` §4.2.3, §4.8, §4.11, §4.12.4,
//! §4.13.4, §4.19): native forgery evidence, keeper advances and self-claims.
//!
//! A transaction is SCCP-exempt only when it is eligible ([`super::fees::exempt_class`]): it
//! has one of the [`SccpExemptClassV1`] shapes ([`exempt_shape`], a pure function of its signed
//! payload) and meets that kind's eligibility rule against the committed parent World. A
//! transaction that is not eligible is never refused by SCCP admission: it pays the ordinary
//! fee. [`classify`] pre-verifies an eligible transaction against committed state and returns
//! its [`SccpAdmissionKeysV1`]: the class, the *exclusive* keys that encode the per-kind pending
//! limits (at most one pending transaction may hold each), and the *content* keys used for
//! deduplication (a transaction is rejected when every content key is already queued). Only an
//! eligible transaction that fails pre-verification is rejected. The queue keeps these keys in
//! a [`SccpPendingIndexV1`] and releases them on commit, expiry and eviction.
//!
//! **Per-block cap.** Proposers include at most `max_exempt_transactions_per_block` eligible
//! transactions per block: one keepalive, one forgery evidence, one keeper advance per
//! source chain, and self-claims within what those quotas leave. Block validation enforces the
//! same rule with [`block_exempt_cap_ok`]. Both sides count
//! [`exempt_class_of_entrypoint`] over the external and sealed-reveal entry points against the
//! committed parent World, so the count never depends on admission-time pre-verification, on
//! queue history (restarts), or on writes of the block itself: a block a proposer builds is
//! never rejected by the cap. Execution judges fee exemption with the same predicate against
//! the same parent World ([`super::fees::exempt_class_in_block`]), so every exempt transaction
//! is counted, and a paid transaction of an exempt shape is not.

use super::params::{self, SccpPolicyError};
use crate::state::{StateReadOnly, WorldReadOnly};
use iroha_crypto::{Hash, HashOf};
use iroha_data_model::{
    bridge::SccpNetworkV1,
    isi::{
        InstructionBox,
        sccp::{
            AdvanceSccpLightClientV1, SccpSettleTargetV1, SettleSccpV1,
            SubmitSccpForgeryEvidenceV1, SubmitSccpInboundMessageV1,
        },
    },
    sccp::{
        params::{SCCP_FIXED_EXEMPT_QUOTAS_PER_BLOCK_V1, SccpParametersV1},
        registry::SCCP_SOURCE_CHAINS_V1,
    },
    transaction::{Executable, SignedTransaction, TransactionEntrypoint, TransactionPayload},
};
use iroha_sccp::light_client::{
    SccpVerifierWorkV1, prepared::SccpLcAttemptErrorV1, profile::is_baseline_network,
    state::admitted::SccpLcDeltaAdmissionErrorV1,
};
use norito::codec::Encode;
use std::collections::{BTreeMap, BTreeSet};

/// Kinds of fee-exempt SCCP transactions (§4.19). Pending limits are per kind, never across
/// kinds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Encode)]
pub enum SccpExemptClassV1 {
    /// Shared standalone Ed25519 progress carrier, at most one per block and authority.
    Keepalive,
    /// An advance of one light client that is not a `Backfill`, from any authority, which may
    /// be unregistered (§4.13.4).
    KeeperAdvance {
        /// Advanced source network; at most one exempt advance per network per block.
        network: SccpNetworkV1,
    },
    /// A recipient self-claim of an inbound message (§4.12.4).
    SelfClaim,
    /// Sole native forgery evidence; a completed failure invalidates its block (R-EX).
    ForgeryEvidence,
}

/// Admission keys of one fee-exempt SCCP transaction.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SccpAdmissionKeysV1 {
    /// Exempt kind of the transaction.
    pub class: SccpExemptClassV1,
    /// Keys at most one queued transaction may hold at a time (the per-kind pending limits:
    /// one keeper advance per authority and network, one self-claim per authority and per
    /// message).
    pub exclusive: BTreeSet<[u8; 32]>,
    /// Deduplication keys; a transaction must add at least one key that is not already queued
    /// across the class-specific content identifiers. Empty means
    /// the transaction is deduplicated by its exclusive keys alone.
    pub content: BTreeSet<[u8; 32]>,
}

impl SccpAdmissionKeysV1 {
    /// Build keys of `class` with no keys yet.
    #[must_use]
    pub fn new(class: SccpExemptClassV1) -> Self {
        Self {
            class,
            exclusive: BTreeSet::new(),
            content: BTreeSet::new(),
        }
    }

    /// Derive the domain-separated key of `parts` for `class` and `role`.
    ///
    /// Keys of different classes, roles or parts never collide, so one index serves every
    /// kind.
    #[must_use]
    pub fn derive_key(class: SccpExemptClassV1, role: &str, parts: &impl Encode) -> [u8; 32] {
        let mut preimage = b"iroha:sccp:admission-key:v1".to_vec();
        preimage.extend(class.encode());
        preimage.extend(u32::try_from(role.len()).unwrap_or(u32::MAX).to_be_bytes());
        preimage.extend(role.as_bytes());
        preimage.extend(parts.encode());
        let hash = Hash::new(preimage);
        let mut key = [0_u8; 32];
        key.copy_from_slice(hash.as_ref());
        key
    }

    /// Add an exclusive key over `parts`.
    #[must_use]
    pub fn with_exclusive(mut self, parts: &impl Encode) -> Self {
        let key = Self::derive_key(self.class, "exclusive", parts);
        self.exclusive.insert(key);
        self
    }

    /// Add a content key over `parts`.
    #[must_use]
    pub fn with_content(mut self, parts: &impl Encode) -> Self {
        let key = Self::derive_key(self.class, "content", parts);
        self.content.insert(key);
        self
    }
}

/// Admission rejection of a transaction that claims an SCCP exemption but fails
/// pre-verification against committed state.
/// The original unfinished attempt has one owner and is neither cloned nor compared.
#[derive(Debug)]
pub struct SccpAdmissionRejectV1 {
    /// Human-readable reason.
    pub reason: String,
    /// Original unfinished local attempt, distinct from a completed rejection.
    pub deferred: Option<crate::execution_attempt::ExecutionDeferred>,
    /// The native verifier completed and identified invalid external proof bytes.
    /// Missing original state, profile/time policy and local refusal remain false.
    pub source_data_rejected: bool,
}

impl core::fmt::Display for SccpAdmissionRejectV1 {
    fn fmt(&self, formatter: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match &self.deferred {
            Some(original) => write!(formatter, "SCCP admission deferred: {original}"),
            None => write!(formatter, "SCCP exempt admission rejected: {}", self.reason),
        }
    }
}
impl std::error::Error for SccpAdmissionRejectV1 {}

impl SccpAdmissionRejectV1 {
    /// Build a rejection with `reason`.
    #[must_use]
    pub fn new(reason: impl Into<String>) -> Self {
        Self {
            reason: reason.into(),
            deferred: None,
            source_data_rejected: false,
        }
    }

    /// Preserve a native verifier's original local refusal through queue admission.
    pub(crate) fn from_attempt(
        error: iroha_sccp::light_client::prepared::SccpLcAttemptErrorV1,
    ) -> Self {
        use iroha_allocation::{ChargedBufferError, PrepaidSharedError};
        use iroha_sccp::light_client::{
            prepared::SccpLcAttemptErrorV1 as Attempt,
            state::admitted::SccpLcDeltaAdmissionErrorV1 as Output,
        };
        if cfg!(all(test, sumeragi_core_mutation = "HC307")) {
            return Self::new(error.to_string());
        }
        let deferred = match error {
            Attempt::Protocol(error) => {
                let mut rejected = Self::new(error.to_string());
                rejected.source_data_rejected = error.is_invalid_source_data();
                return rejected;
            }
            Attempt::Admission(original)
            | Attempt::Buffer(ChargedBufferError::Admission(original))
            | Attempt::Output(
                Output::Admission(original)
                | Output::Buffer(ChargedBufferError::Admission(original)),
            ) => original.into(),
            Attempt::Decode(original) => match original.into_local_refusal() {
                Ok(original) => original.into(),
                Err(error) => {
                    let mut rejected = Self::new(error.to_string());
                    rejected.source_data_rejected = true;
                    return rejected;
                }
            },
            Attempt::Buffer(original @ ChargedBufferError::Allocator { .. })
            | Attempt::Output(Output::Buffer(original @ ChargedBufferError::Allocator { .. })) => {
                iroha_allocation::AllocatorRefusal::try_from(original)
                    .expect("matched allocator failure")
                    .into()
            }
            Attempt::Control(original @ PrepaidSharedError::Allocator { .. }) => {
                iroha_allocation::AllocatorRefusal::try_from(original)
                    .expect("matched allocator failure")
                    .into()
            }
            Attempt::Output(Output::Capacity(reason) | Output::Conflict(reason)) => {
                return Self::new(reason);
            }
            Attempt::Output(Output::Codec(error)) => return Self::new(error.to_string()),
            Attempt::Control(PrepaidSharedError::Reservation(_)) | Attempt::Invariant(_) => {
                ivm::error::ExecutionDeferral::VerifierArtifactsUnavailable.into()
            }
        };
        Self {
            reason: String::new(),
            deferred: Some(deferred),
            source_data_rejected: false,
        }
    }
}

fn downcast<T: 'static>(instruction: &InstructionBox) -> Option<&T> {
    instruction.as_any().downcast_ref::<T>()
}

/// Return the exempt class `payload` has the shape of, or `None` when no SCCP exemption can
/// apply to it (§4.19). The rule is a pure function of the signed payload, and the first gate
/// of eligibility ([`super::fees::exempt_class`]):
///
/// * [`SccpExemptClassV1::ForgeryEvidence`]: exactly one `SubmitSccpForgeryEvidenceV1`;
/// * [`SccpExemptClassV1::KeeperAdvance`]: exactly one `AdvanceSccpLightClientV1` (§4.13.4);
/// * [`SccpExemptClassV1::SelfClaim`][]: `[Register<Account>(authority)?,
///   AdvanceSccpLightClientV1*, SubmitSccpInboundMessageV1]` or `[SettleSccpV1::Inbound]`
///   (§4.12.4).
///
/// A shaped transaction that is not eligible pays the ordinary fee and does not count toward
/// the per-block cap.
#[must_use]
pub fn exempt_shape(payload: &TransactionPayload) -> Option<SccpExemptClassV1> {
    if super::keepalive::valid_shape(payload) {
        return Some(SccpExemptClassV1::Keepalive);
    }
    let Executable::Instructions(instructions) = &payload.instructions else {
        return None;
    };
    let instructions: &[InstructionBox] = instructions;
    if let [only] = instructions {
        if downcast::<SubmitSccpForgeryEvidenceV1>(only).is_some() {
            return Some(SccpExemptClassV1::ForgeryEvidence);
        }
        if let Some(advance) = downcast::<AdvanceSccpLightClientV1>(only) {
            return Some(SccpExemptClassV1::KeeperAdvance {
                network: advance.network,
            });
        }
        if downcast::<SettleSccpV1>(only)
            .is_some_and(|settle| matches!(settle.target, SccpSettleTargetV1::Inbound(_)))
        {
            return Some(SccpExemptClassV1::SelfClaim);
        }
    }
    let rest = if crate::tx::executable_self_registers_authority(
        &payload.instructions,
        &payload.authority,
    ) {
        &instructions[1..]
    } else {
        instructions
    };
    let (last, advances) = rest.split_last()?;
    (downcast::<SubmitSccpInboundMessageV1>(last).is_some()
        && advances
            .iter()
            .all(|instruction| downcast::<AdvanceSccpLightClientV1>(instruction).is_some()))
    .then_some(SccpExemptClassV1::SelfClaim)
}

/// Return the exempt class of a block or queue entry point against the committed parent World
/// `world` for the candidate block at `next_height`: the [`super::fees::exempt_class`] of the
/// signed transaction of an external or sealed-reveal entry point, and `None` for a sealed
/// commitment, which executes nothing.
#[must_use]
pub fn exempt_class_of_entrypoint(
    world: &impl WorldReadOnly,
    entrypoint: &TransactionEntrypoint,
    committed_time_ms: Option<u64>,
    next_height: u64,
) -> Option<SccpExemptClassV1> {
    exempt_class_of_entrypoint_from(
        &super::eligibility::Current(world),
        entrypoint,
        committed_time_ms,
        |time_ms| {
            super::parliament_iface::governance_due(world, committed_time_ms, next_height, time_ms)
        },
    )
}

/// [`exempt_class_of_entrypoint`] over exact borrowed facts, with Parliament's terms of a
/// keepalive supplied by `governance` ([`super::fees::exempt_class_from`]).
pub(crate) fn exempt_class_of_entrypoint_from(
    source: &(impl super::eligibility::EligibilityRead + ?Sized),
    entrypoint: &TransactionEntrypoint,
    committed_time_ms: Option<u64>,
    governance: impl FnOnce(u64) -> Result<bool, super::keepalive::DueWorkUnavailable>,
) -> Option<SccpExemptClassV1> {
    match entrypoint {
        TransactionEntrypoint::External(transaction) => super::fees::exempt_class_from(
            source,
            transaction.payload(),
            committed_time_ms,
            governance,
        ),
        TransactionEntrypoint::SealedReveal(reveal) => super::fees::exempt_class_from(
            source,
            reveal.signed_transaction().payload(),
            committed_time_ms,
            governance,
        ),
        TransactionEntrypoint::SealedCommitment(_) | TransactionEntrypoint::AnonymousBallot(_) => {
            None
        }
    }
}

/// The earliest Taira time of a block that can carry a transaction created at `creation_time_ms`:
/// after the committed tip and strictly after the creation time (the block-time rule,
/// `crate::block::creation_time_after_inputs`). Acceptance bounds the creation time by the local
/// clock. On an idle chain the committed tip's time lags behind the source chain, and an
/// advance checked against it was refused ("source time ahead of the Taira block time") until
/// another transaction made a block, although the advance's own block would accept it.
#[must_use]
pub fn carrier_time_ms(committed_time_ms: u64, creation_time_ms: u64) -> u64 {
    committed_time_ms.max(creation_time_ms.saturating_add(1))
}

/// The committed state that exempt pre-verification reads beyond World: every committed state
/// view provides it.
pub trait SccpAdmissionView {
    /// Original finite State execution pool, shared without granting replacement capacity.
    fn sccp_execution_budget(&self) -> iroha_allocation::AllocationBudget;
    /// Configured closed verifier-work ceilings for the original admission attempt.
    fn sccp_verifier_limits(&self) -> &iroha_config::parameters::actual::Sccp;
    /// Return the live Taira `NetworkId`, which message ids bind.
    fn taira_network_id(&self) -> iroha_data_model::NetworkId;
    /// Return the Taira time of the latest committed block (admission-time freshness checks).
    fn committed_time_ms(&self) -> u64;
    /// Exact original executed time for pause expiry, distinct from fee observation time.
    ///
    /// # Errors
    /// Returns a source failure if the original tip and captured prefix disagree.
    fn sccp_committed_time_ms(&self) -> Result<Option<u64>, super::hold::SccpCommittedTimeError>;
}

impl<T: StateReadOnly + ?Sized> SccpAdmissionView for T {
    fn sccp_execution_budget(&self) -> iroha_allocation::AllocationBudget {
        self.execution_budget()
    }
    fn sccp_verifier_limits(&self) -> &iroha_config::parameters::actual::Sccp {
        &self.zk().sccp
    }
    fn taira_network_id(&self) -> iroha_data_model::NetworkId {
        *self.network_id()
    }
    fn committed_time_ms(&self) -> u64 {
        self.query_ledger_time_ms()
    }
    fn sccp_committed_time_ms(&self) -> Result<Option<u64>, super::hold::SccpCommittedTimeError> {
        super::hold::committed_time_ms(self)
    }
}

/// What a node limits while it pre-verifies the light-client frames of one transaction.
///
/// Verification of these frames costs signature checks before anyone has paid for them. The
/// queue decides here whether this node runs them for this submission (§4.19). Block execution
/// and block validation verify advances and proofs without pre-verification, so no limit of
/// this kind can change which blocks are valid.
pub(crate) trait LightClientIngress {
    /// The transaction would claim `keys`. Called before any frame is decoded.
    ///
    /// # Errors
    ///
    /// Ends pre-verification.
    fn claim(&mut self, keys: &SccpAdmissionKeysV1) -> Result<(), SccpAdmissionRejectV1>;

    /// The verification of the next frame costs `work`. Called before that verification.
    ///
    /// # Errors
    ///
    /// Ends pre-verification.
    fn verify(&mut self, work: &SccpVerifierWorkV1) -> Result<(), SccpAdmissionRejectV1>;

    /// None of the work of the last [`Self::verify`] was done, because this node had no memory
    /// for it.
    fn unused(&mut self);
}

/// Turn the `error` of a verification that `ingress` let through into a rejection.
///
/// The verifier reserves the rows of its result before its first key or signature check, and
/// only that step refuses with `Output(Admission)`. Every later refusal can follow such checks,
/// so their cost stays charged. A sender could otherwise repeat them for nothing while this node
/// is short of memory.
pub(crate) fn verification_refused(
    error: SccpLcAttemptErrorV1,
    ingress: &mut dyn LightClientIngress,
) -> SccpAdmissionRejectV1 {
    if matches!(
        error,
        SccpLcAttemptErrorV1::Output(SccpLcDeltaAdmissionErrorV1::Admission(_))
    ) {
        ingress.unused();
    }
    SccpAdmissionRejectV1::from_attempt(error)
}

/// Pre-verification that no remote submission caused.
pub(crate) struct Unlimited;

impl LightClientIngress for Unlimited {
    fn claim(&mut self, _: &SccpAdmissionKeysV1) -> Result<(), SccpAdmissionRejectV1> {
        Ok(())
    }
    fn verify(&mut self, _: &SccpVerifierWorkV1) -> Result<(), SccpAdmissionRejectV1> {
        Ok(())
    }
    fn unused(&mut self) {}
}

/// Classify `transaction` against committed state (`world` at the next block height
/// `next_block_height`, the parent World of the next block).
///
/// Returns `Ok(None)` for a transaction that is not eligible for an SCCP exemption
/// ([`super::fees::exempt_class`]): it pays the ordinary fee and needs no SCCP admission step,
/// whatever its shape. Returns `Ok(Some(keys))` for an eligible transaction that passes
/// pre-verification, and `Err` only for an eligible transaction that fails it. The keys always
/// carry the eligible class.
///
/// # Errors
///
/// Returns [`SccpAdmissionRejectV1`] when an eligible transaction fails pre-verification.
#[expect(
    clippy::result_large_err,
    reason = "SCCP refusal retains the original execution or validation owner without allocating during rejection"
)]
pub fn classify(
    world: &impl WorldReadOnly,
    view: &(impl SccpAdmissionView + ?Sized),
    next_block_height: u64,
    transaction: &SignedTransaction,
) -> Result<Option<SccpAdmissionKeysV1>, SccpAdmissionRejectV1> {
    classify_from(world, view, next_block_height, transaction, &mut Unlimited)
}

/// [`classify`] for a submission whose light-client verification `ingress` limits.
///
/// # Errors
///
/// As [`classify`], and what `ingress` refuses.
pub(crate) fn classify_from(
    world: &impl WorldReadOnly,
    view: &(impl SccpAdmissionView + ?Sized),
    next_block_height: u64,
    transaction: &SignedTransaction,
    ingress: &mut dyn LightClientIngress,
) -> Result<Option<SccpAdmissionKeysV1>, SccpAdmissionRejectV1> {
    let payload = transaction.payload();
    if super::store::parameters::get(world).is_none() || exempt_shape(payload).is_none() {
        return Ok(None);
    }
    let committed_time_ms = view
        .sccp_committed_time_ms()
        .map_err(|error| SccpAdmissionRejectV1::new(error.to_string()))?;
    let Some(class) =
        super::fees::exempt_class(world, payload, committed_time_ms, next_block_height)
    else {
        return Ok(None);
    };
    match class {
        SccpExemptClassV1::Keepalive => Ok(Some(
            SccpAdmissionKeysV1::new(class).with_exclusive(&payload.authority),
        )),
        SccpExemptClassV1::ForgeryEvidence => Err(SccpAdmissionRejectV1::new(
            "native forgery admission requires the original queue ingress owner",
        )),
        SccpExemptClassV1::KeeperAdvance { .. } => {
            let instruction = match &payload.instructions {
                Executable::Instructions(instructions) => match instructions.as_ref() {
                    [only] => downcast::<AdvanceSccpLightClientV1>(only),
                    _ => None,
                },
                _ => None,
            }
            .ok_or_else(|| SccpAdmissionRejectV1::new("malformed keeper-advance shape"))?;
            super::light_clients::preverify_keeper_advance_from(
                world,
                view,
                next_block_height,
                carrier_time_ms(view.committed_time_ms(), payload.creation_time_ms),
                instruction,
                &payload.authority,
                ingress,
            )
            .map(Some)
        }
        SccpExemptClassV1::SelfClaim => super::self_claim::preverify(
            world,
            view,
            next_block_height,
            &payload.authority,
            transaction,
            ingress,
        )
        .map(Some),
    }
}

/// Return whether the authority may be absent from state for `executable` because of an SCCP
/// rule (§4.19):
///
/// * exactly one native forgery instruction, subject to shared ingress verification and R-EX;
/// * a keeper advance: exactly one `AdvanceSccpLightClientV1` that
///   [`super::light_clients::keeper_advance_eligible`] accepts, from any authority. This is the
///   eligibility predicate of [`super::fees::exempt_class`] without its "SCCP exists" gate,
///   which needs state: where SCCP is absent the advance is not exempt, owes the ordinary fee
///   and fails closed at execution.
#[must_use]
pub fn allows_unregistered_authority(executable: &Executable) -> bool {
    let Executable::Instructions(instructions) = executable else {
        return false;
    };
    let [only] = instructions.as_ref() else {
        return false;
    };
    if let Some(advance) = downcast::<AdvanceSccpLightClientV1>(only) {
        return super::light_clients::keeper_advance_eligible(advance);
    }
    downcast::<SubmitSccpForgeryEvidenceV1>(only).is_some()
}

/// Return the per-block cap on fee-exempt SCCP transactions, or `None` when SCCP does not
/// exist.
#[must_use]
pub fn exempt_cap(world: &(impl WorldReadOnly + ?Sized)) -> Option<u32> {
    params::parameters(world).map(|parameters| parameters.max_exempt_transactions_per_block)
}

/// Return whether a block whose eligible SCCP transactions have `classes`
/// ([`exempt_class_of_entrypoint`]), in block order, respects the per-block caps of the parent
/// state `world` (§4.19): at most one keepalive, one forgery evidence and one keeper advance
/// per source chain that `world` serves, and at most `max_exempt_transactions_per_block` less those fixed quotas of
/// self-claims.
///
/// This is the rule [`SccpExemptBlockBudgetV1`] applies during proposal selection, so a block
/// its proposer built always passes.
#[must_use]
pub fn block_exempt_cap_ok(
    world: &(impl WorldReadOnly + ?Sized),
    classes: &[SccpExemptClassV1],
) -> bool {
    let mut budget = SccpExemptBlockBudgetV1::new(world);
    classes.iter().all(|class| budget.admit(Some(*class)))
}

/// Why the pending index refused a claim.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SccpPendingClaimErrorV1 {
    /// The entry point already holds a claim.
    EntrypointClaimed,
    /// Another queued transaction holds an exclusive key (a pending limit).
    ExclusiveHeld {
        /// Queued transaction holding the key.
        holder: HashOf<TransactionEntrypoint>,
    },
    /// Every content key is already queued, so the transaction adds nothing.
    NothingNew,
}

impl core::fmt::Display for SccpPendingClaimErrorV1 {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::EntrypointClaimed => f.write_str("the transaction already holds an SCCP claim"),
            Self::ExclusiveHeld { holder } => write!(
                f,
                "an SCCP pending limit is held by queued transaction {holder}"
            ),
            Self::NothingNew => {
                f.write_str("every SCCP entry of the transaction is already queued")
            }
        }
    }
}

/// Queue index of the admission keys of every queued fee-exempt SCCP transaction.
///
/// The queue mutates it only under its admission/removal lock, together with its transaction
/// map, so keys live exactly as long as their transaction is queued.
#[derive(Debug, Default)]
pub struct SccpPendingIndexV1 {
    by_entrypoint: BTreeMap<HashOf<TransactionEntrypoint>, SccpAdmissionKeysV1>,
    exclusive: BTreeMap<[u8; 32], HashOf<TransactionEntrypoint>>,
    content: BTreeMap<[u8; 32], usize>,
}

impl SccpPendingIndexV1 {
    /// Borrow shared carriers in key order, resuming after a previously removed key.
    pub(crate) fn keepalive_holders(
        &self,
        after: Option<HashOf<TransactionEntrypoint>>,
    ) -> impl Iterator<Item = HashOf<TransactionEntrypoint>> + '_ {
        use std::ops::Bound::{Excluded, Unbounded};
        self.by_entrypoint
            .range((after.map_or(Unbounded, Excluded), Unbounded))
            .filter_map(|(hash, keys)| {
                (keys.class == SccpExemptClassV1::Keepalive).then_some(*hash)
            })
    }
    /// Borrow the current holder of one authority's standalone Keepalive pending slot.
    #[must_use]
    pub fn keepalive_holder(
        &self,
        authority: &iroha_data_model::account::AccountId,
    ) -> Option<HashOf<TransactionEntrypoint>> {
        let key =
            SccpAdmissionKeysV1::derive_key(SccpExemptClassV1::Keepalive, "exclusive", authority);
        self.exclusive.get(&key).copied()
    }
    /// Borrow the queued holder of the exclusive key that `class` derives from `parts`
    /// ([`SccpAdmissionKeysV1::with_exclusive`]).
    #[must_use]
    pub fn exclusive_holder(
        &self,
        class: SccpExemptClassV1,
        parts: &impl Encode,
    ) -> Option<HashOf<TransactionEntrypoint>> {
        let key = SccpAdmissionKeysV1::derive_key(class, "exclusive", parts);
        self.exclusive.get(&key).copied()
    }
    /// Check whether `hash` may claim `keys` without mutating the index.
    ///
    /// # Errors
    ///
    /// Returns why the claim is refused.
    pub fn validate_claim(
        &self,
        hash: &HashOf<TransactionEntrypoint>,
        keys: &SccpAdmissionKeysV1,
    ) -> Result<(), SccpPendingClaimErrorV1> {
        if self.by_entrypoint.contains_key(hash) {
            return Err(SccpPendingClaimErrorV1::EntrypointClaimed);
        }
        self.validate_keys(keys)
    }

    /// Check whether a transaction without a claim may claim `keys`.
    ///
    /// # Errors
    ///
    /// Returns why the claim is refused.
    pub(crate) fn validate_keys(
        &self,
        keys: &SccpAdmissionKeysV1,
    ) -> Result<(), SccpPendingClaimErrorV1> {
        if let Some(holder) = keys
            .exclusive
            .iter()
            .find_map(|key| self.exclusive.get(key))
        {
            return Err(SccpPendingClaimErrorV1::ExclusiveHeld { holder: *holder });
        }
        if !keys.content.is_empty()
            && keys
                .content
                .iter()
                .all(|key| self.content.contains_key(key))
        {
            return Err(SccpPendingClaimErrorV1::NothingNew);
        }
        Ok(())
    }

    /// Record the claim of `hash` over `keys`.
    ///
    /// # Errors
    ///
    /// Returns why the claim is refused; the index is unchanged on refusal.
    pub fn claim(
        &mut self,
        hash: HashOf<TransactionEntrypoint>,
        keys: SccpAdmissionKeysV1,
    ) -> Result<(), SccpPendingClaimErrorV1> {
        self.validate_claim(&hash, &keys)?;
        for key in &keys.exclusive {
            self.exclusive.insert(*key, hash);
        }
        for key in &keys.content {
            *self.content.entry(*key).or_insert(0) += 1;
        }
        self.by_entrypoint.insert(hash, keys);
        Ok(())
    }

    /// Release the claim of `hash`, returning its keys. Releasing an unclaimed hash is a no-op.
    pub fn release(&mut self, hash: &HashOf<TransactionEntrypoint>) -> Option<SccpAdmissionKeysV1> {
        let keys = self.by_entrypoint.remove(hash)?;
        for key in &keys.exclusive {
            if self.exclusive.get(key) == Some(hash) {
                self.exclusive.remove(key);
            }
        }
        for key in &keys.content {
            if let Some(count) = self.content.get_mut(key) {
                *count = count.saturating_sub(1);
                if *count == 0 {
                    self.content.remove(key);
                }
            }
        }
        Some(keys)
    }

    /// Return the exempt class of the queued transaction `hash`, if it holds a claim.
    #[must_use]
    pub fn class_of(&self, hash: &HashOf<TransactionEntrypoint>) -> Option<SccpExemptClassV1> {
        self.by_entrypoint.get(hash).map(|keys| keys.class)
    }

    /// Forget every claim.
    pub fn clear(&mut self) {
        self.by_entrypoint.clear();
        self.exclusive.clear();
        self.content.clear();
    }

    /// Return the number of claiming transactions.
    #[must_use]
    pub fn len(&self) -> usize {
        self.by_entrypoint.len()
    }

    /// Return whether no transaction holds a claim.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.by_entrypoint.is_empty()
    }
}

/// Selects eligible SCCP transactions for one block within the per-block caps.
///
/// The proposer feeds candidate transactions in queue order with their
/// [`exempt_class_of_entrypoint`] against the committed parent World; [`Self::admit`] returns
/// whether a candidate of `class` still fits. Transactions that are not eligible (`None`)
/// always fit. [`block_exempt_cap_ok`] applies the same budget to
/// a whole block, so validation accepts exactly what selection admits.
#[derive(Debug, Clone)]
pub struct SccpExemptBlockBudgetV1 {
    /// Self-claims that still fit: the cap less the quotas reserved for the other classes, so
    /// that no backlog of claims can keep evidence, a due keepalive or an advance out.
    self_claims: Option<u32>,
    /// Chains of later releases that this network serves. Each has a quota of its own.
    later_networks: BTreeSet<SccpNetworkV1>,
    advanced_networks: BTreeSet<SccpNetworkV1>,
    forgery_included: bool,
    keepalive_included: bool,
}

/// The source chains of later releases whose routes the genesis of this network provisioned.
fn later_networks(
    parent: &(impl super::eligibility::EligibilityRead + ?Sized),
) -> BTreeSet<SccpNetworkV1> {
    SCCP_SOURCE_CHAINS_V1
        .into_iter()
        .filter(|network| !is_baseline_network(*network) && parent.route(*network).is_some())
        .collect()
}

/// The exempt transactions of one block that are not self-claims (§4.19).
fn fixed_exempt_quotas(later_networks: &BTreeSet<SccpNetworkV1>) -> u32 {
    SCCP_FIXED_EXEMPT_QUOTAS_PER_BLOCK_V1
        + u32::try_from(later_networks.len()).expect("few source chains")
}

/// Refuse a cap that leaves no self-claim beside the fixed quotas of the chains that this
/// network serves. The parameter table alone checks the baseline chains only (§4.1).
///
/// # Errors
///
/// Returns [`SccpPolicyError::ExemptCapTooSmall`] with both numbers.
pub(super) fn check_exempt_cap(
    world: &(impl WorldReadOnly + ?Sized),
    parameters: &SccpParametersV1,
) -> Result<(), SccpPolicyError> {
    let quotas = fixed_exempt_quotas(&later_networks(&super::eligibility::Current(world)));
    let cap = parameters.max_exempt_transactions_per_block;
    if cap <= quotas {
        return Err(SccpPolicyError::ExemptCapTooSmall { cap, quotas });
    }
    Ok(())
}

impl SccpExemptBlockBudgetV1 {
    /// Start a block budget from committed parameters (unbounded when SCCP is absent, since no
    /// transaction is then exempt).
    #[must_use]
    pub fn new(world: &(impl WorldReadOnly + ?Sized)) -> Self {
        Self::from_parent(&super::eligibility::Current(world))
    }

    /// Build the cap from the exact captured predecessor.
    ///
    /// The advance quota of a chain that a later release adds comes out of the self-claims, but
    /// only on a network whose genesis provisioned its route. Every other network keeps the
    /// split it was founded with.
    #[must_use]
    pub(crate) fn from_parent(
        parent: &(impl super::eligibility::EligibilityRead + ?Sized),
    ) -> Self {
        let later_networks = later_networks(parent);
        let quotas = fixed_exempt_quotas(&later_networks);
        Self {
            self_claims: parent.parameters().map(|parameters| {
                parameters
                    .max_exempt_transactions_per_block
                    .saturating_sub(quotas)
            }),
            later_networks,
            advanced_networks: BTreeSet::new(),
            forgery_included: false,
            keepalive_included: false,
        }
    }

    /// Return whether a transaction of `class` fits, consuming its share of the budget when it
    /// does.
    pub fn admit(&mut self, class: Option<SccpExemptClassV1>) -> bool {
        let Some(class) = class else {
            return true;
        };
        match class {
            SccpExemptClassV1::Keepalive => !std::mem::replace(&mut self.keepalive_included, true),
            SccpExemptClassV1::ForgeryEvidence => {
                !std::mem::replace(&mut self.forgery_included, true)
            }
            SccpExemptClassV1::KeeperAdvance { network } => {
                (is_baseline_network(network) || self.later_networks.contains(&network))
                    && self.advanced_networks.insert(network)
            }
            SccpExemptClassV1::SelfClaim => match self.self_claims.as_mut() {
                None => true,
                Some(0) => false,
                Some(remaining) => {
                    *remaining -= 1;
                    true
                }
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::smartcontracts::isi::sccp::{
        store,
        test_support::{blank_state, header, sample_signed_transaction},
    };
    use iroha_data_model::{account::AccountId, sccp::params::SccpParametersV1};
    use ivm_abi::error::VmDeferral;

    #[test]
    fn an_advance_is_checked_at_the_time_of_the_block_that_carries_it() {
        // Idle chain: the last block is old, the advance's own block comes after its creation.
        assert_eq!(carrier_time_ms(1_000, 500_000), 500_001);
        // Busy chain: the committed tip is already later than the creation time.
        assert_eq!(carrier_time_ms(600_000, 500_000), 600_000);
        assert_eq!(carrier_time_ms(7, u64::MAX), u64::MAX);
    }

    #[test]
    fn source_rejection_preserves_typed_protocol_blame_and_original_local_refusal() {
        use iroha_sccp::light_client::{SccpLcError, prepared::SccpLcAttemptErrorV1 as Attempt};
        let malformed = SccpAdmissionRejectV1::from_attempt(Attempt::Protocol(
            SccpLcError::MalformedFrame("bad frame"),
        ));
        assert!(malformed.source_data_rejected && malformed.deferred.is_none());
        for error in [
            SccpLcError::UnknownSigningSet { set_id: 9 },
            SccpLcError::UnknownCheckpoint { source_height: 9 },
            SccpLcError::SourceTimeInFuture {
                source_ms: 10,
                taira_now_ms: 9,
            },
        ] {
            let refusal = SccpAdmissionRejectV1::from_attempt(Attempt::Protocol(error));
            assert!(!refusal.source_data_rejected && refusal.deferred.is_none());
        }
        let local = SccpAdmissionRejectV1::from_attempt(Attempt::Invariant(
            "original output control unavailable",
        ));
        assert!(!local.source_data_rejected && local.deferred.is_some());
        assert!(!SccpAdmissionRejectV1::new("unclassified admission refusal").source_data_rejected);
    }

    #[test]
    fn only_a_refusal_of_the_result_rows_takes_a_charge_back() {
        use iroha_allocation::{AllocationBudget, AllocationRefusal, ChargedBufferError};
        use iroha_sccp::light_client::{SccpLcError, prepared::SccpLcAttemptErrorV1 as Attempt};

        struct Refunds(u32);
        impl LightClientIngress for Refunds {
            fn claim(&mut self, _: &SccpAdmissionKeysV1) -> Result<(), SccpAdmissionRejectV1> {
                Ok(())
            }
            fn verify(&mut self, _: &SccpVerifierWorkV1) -> Result<(), SccpAdmissionRejectV1> {
                Ok(())
            }
            fn unused(&mut self) {
                self.0 += 1;
            }
        }
        let refusal = || -> AllocationRefusal {
            AllocationBudget::new(8)
                .try_reserve_bytes(9)
                .expect_err("the pool is too small")
        };
        let refunds = |error| {
            let mut ingress = Refunds(0);
            let rejection = verification_refused(error, &mut ingress);
            (ingress.0, rejection.deferred.is_some())
        };
        assert_eq!(
            refunds(Attempt::Output(SccpLcDeltaAdmissionErrorV1::Admission(
                refusal()
            ))),
            (1, true)
        );
        // The verifier also asks for memory between and after its checks.
        for later in [
            Attempt::Admission(refusal()),
            Attempt::Buffer(ChargedBufferError::Admission(refusal())),
            Attempt::Output(SccpLcDeltaAdmissionErrorV1::Buffer(
                ChargedBufferError::Admission(refusal()),
            )),
        ] {
            assert_eq!(refunds(later), (0, true));
        }
        let invalid = Attempt::Protocol(SccpLcError::MalformedFrame("bad frame"));
        assert_eq!(refunds(invalid), (0, false));
    }

    #[test]
    fn admission_moves_each_original_allocator_cause_through_the_vm_boundary() {
        use iroha_allocation::{ChargedBufferError, PrepaidSharedError};
        use iroha_sccp::light_client::{
            prepared::SccpLcAttemptErrorV1 as Attempt,
            state::admitted::SccpLcDeltaAdmissionErrorV1 as Output,
        };

        for (shared, error) in [
            (
                false,
                Attempt::Buffer(ChargedBufferError::Allocator {
                    requested_bytes: 31,
                }),
            ),
            (
                false,
                Attempt::Output(Output::Buffer(ChargedBufferError::Allocator {
                    requested_bytes: 31,
                })),
            ),
            (
                true,
                Attempt::Control(PrepaidSharedError::Allocator {
                    requested_bytes: 31,
                }),
            ),
        ] {
            let rejection = SccpAdmissionRejectV1::from_attempt(error);
            assert!(!rejection.source_data_rejected);
            let deferred = rejection.deferred.expect("original physical refusal");
            assert!(deferred.allocation_refusal().is_none());
            let ivm::VMError::Deferred(VmDeferral::AllocatorDeferred(original)) =
                deferred.into_vm_error()
            else {
                panic!("original physical allocator error must survive admission");
            };
            if shared {
                assert_eq!(
                    original.into_shared_error().unwrap(),
                    PrepaidSharedError::Allocator {
                        requested_bytes: 31
                    }
                );
            } else {
                assert!(matches!(
                    original.into_buffer_error().unwrap(),
                    ChargedBufferError::Allocator {
                        requested_bytes: 31
                    }
                ));
            }
        }
    }

    fn entry(seed: u8) -> HashOf<TransactionEntrypoint> {
        HashOf::from_untyped_unchecked(Hash::prehashed([seed; 32]))
    }

    // Synthetic keys exercise generic index rules, independently of a real self-claim
    // classifier's authority/message projection.
    fn sample_claim(authority: u8, entries: &[(u64, u8)]) -> SccpAdmissionKeysV1 {
        entries.iter().fold(
            SccpAdmissionKeysV1::new(SccpExemptClassV1::SelfClaim).with_exclusive(&authority),
            super::SccpAdmissionKeysV1::with_content,
        )
    }

    #[test]
    fn derived_keys_are_domain_separated_by_class_and_role() {
        let a = SccpAdmissionKeysV1::derive_key(SccpExemptClassV1::SelfClaim, "content", &7_u64);
        let b = SccpAdmissionKeysV1::derive_key(
            SccpExemptClassV1::KeeperAdvance {
                network: SccpNetworkV1::EthereumMainnet,
            },
            "content",
            &7_u64,
        );
        let c = SccpAdmissionKeysV1::derive_key(SccpExemptClassV1::SelfClaim, "exclusive", &7_u64);
        let d = SccpAdmissionKeysV1::derive_key(SccpExemptClassV1::SelfClaim, "content", &8_u64);
        assert_eq!(
            a,
            SccpAdmissionKeysV1::derive_key(SccpExemptClassV1::SelfClaim, "content", &7_u64)
        );
        assert_ne!(a, b);
        assert_ne!(a, c);
        assert_ne!(a, d);
        let advance = |network| SccpExemptClassV1::KeeperAdvance { network };
        assert_ne!(
            SccpAdmissionKeysV1::derive_key(advance(SccpNetworkV1::BscMainnet), "e", &1_u8),
            SccpAdmissionKeysV1::derive_key(advance(SccpNetworkV1::TonMainnet), "e", &1_u8)
        );
    }

    #[test]
    fn pending_index_enforces_exclusive_limits_and_content_dedupe() {
        let mut index = SccpPendingIndexV1::default();
        assert!(index.is_empty());
        index
            .claim(entry(1), sample_claim(1, &[(10, 0), (11, 0)]))
            .expect("first batch");
        assert_eq!(
            index.class_of(&entry(1)),
            Some(SccpExemptClassV1::SelfClaim)
        );
        // Same authority: the per-kind pending limit is held.
        assert_eq!(
            index.claim(entry(2), sample_claim(1, &[(12, 0)])),
            Err(SccpPendingClaimErrorV1::ExclusiveHeld { holder: entry(1) })
        );
        // Another authority whose entries are all queued adds nothing.
        assert_eq!(
            index.claim(entry(3), sample_claim(2, &[(10, 0), (11, 0)])),
            Err(SccpPendingClaimErrorV1::NothingNew)
        );
        // One new entry is enough.
        index
            .claim(entry(3), sample_claim(2, &[(10, 0), (12, 1)]))
            .expect("adds a new entry");
        assert_eq!(
            index.claim(entry(3), sample_claim(3, &[(13, 0)])),
            Err(SccpPendingClaimErrorV1::EntrypointClaimed)
        );
        // A different kind never competes with the same synthetic exclusive key.
        let advance = SccpAdmissionKeysV1::new(SccpExemptClassV1::KeeperAdvance {
            network: SccpNetworkV1::EthereumMainnet,
        })
        .with_exclusive(&1_u8);
        index.claim(entry(4), advance).expect("per-kind limits");
        assert_eq!(index.len(), 3);
    }

    #[test]
    fn released_claims_free_their_keys() {
        let mut index = SccpPendingIndexV1::default();
        index
            .claim(entry(1), sample_claim(1, &[(10, 0)]))
            .expect("claim");
        index
            .claim(entry(2), sample_claim(2, &[(10, 0), (11, 0)]))
            .expect("claim");
        assert!(index.release(&entry(1)).is_some());
        assert!(index.release(&entry(1)).is_none(), "release is idempotent");
        // (10, 0) is still queued by entry 2.
        assert_eq!(
            index.validate_claim(&entry(5), &sample_claim(5, &[(10, 0)])),
            Err(SccpPendingClaimErrorV1::NothingNew)
        );
        // The authority-1 limit is free again.
        index
            .validate_claim(&entry(6), &sample_claim(1, &[(20, 0)]))
            .expect("limit released");
        index.release(&entry(2));
        index
            .validate_claim(&entry(5), &sample_claim(5, &[(10, 0)]))
            .expect("content released");
        index
            .claim(entry(7), sample_claim(7, &[(1, 0)]))
            .expect("claim");
        index.clear();
        assert!(index.is_empty());
        assert_eq!(index.class_of(&entry(7)), None);
    }

    #[test]
    fn exclusive_holder_names_the_queued_claimant_until_release() {
        let mut index = SccpPendingIndexV1::default();
        let triple = (1_u64, [7_u8; 32], 0b111_u32);
        let forgery = SccpAdmissionKeysV1::new(SccpExemptClassV1::ForgeryEvidence)
            .with_exclusive(&triple)
            .with_content(&triple);
        assert_eq!(
            index.exclusive_holder(SccpExemptClassV1::ForgeryEvidence, &triple),
            None
        );
        index.claim(entry(1), forgery).expect("claim");
        assert_eq!(
            index.exclusive_holder(SccpExemptClassV1::ForgeryEvidence, &triple),
            Some(entry(1))
        );
        // Class, parts and role all bind the key.
        assert_eq!(
            index.exclusive_holder(SccpExemptClassV1::SelfClaim, &triple),
            None
        );
        assert_eq!(
            index.exclusive_holder(
                SccpExemptClassV1::ForgeryEvidence,
                &(1_u64, [7_u8; 32], 0b1011_u32)
            ),
            None
        );
        index
            .claim(
                entry(2),
                SccpAdmissionKeysV1::new(SccpExemptClassV1::ForgeryEvidence)
                    .with_content(&(2_u64, [7_u8; 32], 0b111_u32)),
            )
            .expect("content-only claim");
        assert_eq!(
            index.exclusive_holder(
                SccpExemptClassV1::ForgeryEvidence,
                &(2_u64, [7_u8; 32], 0b111_u32)
            ),
            None
        );
        index.release(&entry(1));
        assert_eq!(
            index.exclusive_holder(SccpExemptClassV1::ForgeryEvidence, &triple),
            None
        );
    }

    #[test]
    fn block_budget_caps_exempt_transactions_and_advances_per_network() {
        let state = blank_state();
        let mut block = state.block(header(2));
        let mut stx = block.transaction();
        let mut unbounded = SccpExemptBlockBudgetV1::new(&*stx.world);
        assert!(unbounded.admit(Some(SccpExemptClassV1::SelfClaim)));
        assert!(unbounded.admit(None));
        let mut parameters = SccpParametersV1::taira_default();
        let cap = SCCP_FIXED_EXEMPT_QUOTAS_PER_BLOCK_V1 + 2;
        parameters.max_exempt_transactions_per_block = cap;
        store::parameters::set(&mut stx, Some(parameters));
        assert_eq!(exempt_cap(&*stx.world), Some(cap));
        let mut budget = SccpExemptBlockBudgetV1::new(&*stx.world);
        let advance = SccpExemptClassV1::KeeperAdvance {
            network: SccpNetworkV1::EthereumMainnet,
        };
        assert!(budget.admit(Some(advance)));
        assert!(
            !budget.admit(Some(advance)),
            "one exempt advance per network"
        );
        assert!(budget.admit(None), "ordinary transactions are not capped");
        assert!(budget.admit(Some(SccpExemptClassV1::SelfClaim)));
        assert!(budget.admit(Some(SccpExemptClassV1::SelfClaim)));
        assert!(
            !budget.admit(Some(SccpExemptClassV1::SelfClaim)),
            "cap reached"
        );
        assert!(budget.admit(None));
    }

    /// Every network founded before the later chains existed keeps its split of the cap. One
    /// that serves a later chain takes that advance out of the self-claims.
    #[test]
    fn a_backlog_of_self_claims_leaves_every_other_quota_free() {
        let state = blank_state();
        let mut block = state.block(header(1));
        let mut stx = block.transaction();
        let parameters = SccpParametersV1::taira_default();
        store::parameters::set(&mut stx, Some(parameters));
        let later = [SccpNetworkV1::SolanaTestnet, SccpNetworkV1::EthereumSepolia];
        for quotas in [6, 7, 8] {
            let (served, unserved) = later.split_at(quotas - 6);
            if let Some(network) = served.last() {
                super::super::escrow::create_escrows_for(&mut stx, &[*network]).expect("route");
            }
            let mut budget = SccpExemptBlockBudgetV1::new(&*stx.world);
            let claims = (0..100)
                .take_while(|_| budget.admit(Some(SccpExemptClassV1::SelfClaim)))
                .count();
            assert_eq!(
                claims + quotas,
                parameters.max_exempt_transactions_per_block as usize
            );
            let others = [
                SccpExemptClassV1::ForgeryEvidence,
                SccpExemptClassV1::Keepalive,
            ]
            .into_iter()
            .chain(
                SCCP_SOURCE_CHAINS_V1
                    .into_iter()
                    .filter(|network| !unserved.contains(network))
                    .map(|network| SccpExemptClassV1::KeeperAdvance { network }),
            )
            .collect::<Vec<_>>();
            assert_eq!(others.len(), quotas, "the quotas fill the cap exactly");
            for network in later {
                assert_eq!(
                    budget
                        .clone()
                        .admit(Some(SccpExemptClassV1::KeeperAdvance { network })),
                    served.contains(&network)
                );
            }
            for class in others {
                assert!(budget.admit(Some(class)), "{class:?} behind the claims");
                assert!(!budget.admit(Some(class)), "{class:?} once");
            }
            assert!(!budget.admit(Some(SccpExemptClassV1::SelfClaim)));
            // The cap must keep one self-claim beside the quotas of the served chains.
            let quotas = u32::try_from(quotas).expect("few quotas");
            let mut capped = parameters;
            capped.max_exempt_transactions_per_block = quotas + 1;
            assert_eq!(check_exempt_cap(&*stx.world, &capped), Ok(()));
            capped.max_exempt_transactions_per_block = quotas;
            assert_eq!(
                check_exempt_cap(&*stx.world, &capped),
                Err(SccpPolicyError::ExemptCapTooSmall {
                    cap: quotas,
                    quotas
                })
            );
        }
    }

    fn signed(seed: u8, instructions: Vec<InstructionBox>) -> SignedTransaction {
        use iroha_data_model::transaction::{FeePaymentIntent, TransactionBuilder};
        let key_pair =
            iroha_crypto::KeyPair::try_from_seed(vec![seed; 32], iroha_crypto::Algorithm::Ed25519)
                .expect("deterministic seed");
        TransactionBuilder::new(
            iroha_data_model::NetworkId::from_genesis_hash(HashOf::from_untyped_unchecked(
                Hash::new([seed; 32]),
            )),
            AccountId::new(key_pair.public_key().clone()),
            FeePaymentIntent::authority(Vec::new(), None),
        )
        .with_instructions(instructions)
        .sign(key_pair.private_key())
    }

    fn keeper_advance(backfill: bool) -> AdvanceSccpLightClientV1 {
        use iroha_sccp::light_client::{
            ethereum::{EthereumHeaderSegmentV1, EthereumLcAdvanceV1},
            proof::{SccpLcAdvanceV1, SccpLcSegmentV1},
        };
        let advance = if backfill {
            SccpLcAdvanceV1::Backfill {
                segment: SccpLcSegmentV1::Ethereum(EthereumHeaderSegmentV1 {
                    headers: Vec::new(),
                }),
            }
        } else {
            SccpLcAdvanceV1::Ethereum(EthereumLcAdvanceV1 {
                updates: Vec::new(),
            })
        };
        AdvanceSccpLightClientV1 {
            network: SccpNetworkV1::EthereumMainnet,
            expected_state_hash: None,
            advance: advance.to_bytes().expect("bounded advance"),
        }
    }

    fn shape(instructions: Vec<InstructionBox>) -> Option<SccpExemptClassV1> {
        exempt_shape(signed(0x61, instructions).payload())
    }

    fn self_registration(seed: u8) -> InstructionBox {
        let authority = signed(seed, Vec::new()).authority().clone();
        iroha_data_model::isi::Register::account(iroha_data_model::account::Account::new(authority))
            .into()
    }

    #[test]
    fn forgery_shape_eligibility_and_unregistered_authority_are_exact() {
        let data = SubmitSccpForgeryEvidenceV1 {
            qc: [1; 116],
            header: [2; 221],
            aggregate_signature: [3; 96],
            anchor: None,
        };
        let tx = signed(0x61, vec![data.clone().into()]);
        assert_eq!(
            exempt_shape(tx.payload()),
            Some(SccpExemptClassV1::ForgeryEvidence)
        );
        assert!(allows_unregistered_authority(tx.instructions()));
        let state = blank_state();
        let mut block = state.block(header(2));
        let mut stx = block.transaction();
        assert_eq!(
            super::super::fees::exempt_class(&*stx.world, tx.payload(), None, 0),
            None
        );
        store::parameters::set(&mut stx, Some(SccpParametersV1::taira_default()));
        // This is shape eligibility only; malformed DATA still needs ingress and execution.
        assert_eq!(
            super::super::fees::exempt_class(&*stx.world, tx.payload(), None, 0),
            Some(SccpExemptClassV1::ForgeryEvidence)
        );
        for instructions in [
            vec![data.clone().into(), data.clone().into()],
            vec![self_registration(0x61), data.into()],
        ] {
            let mixed = signed(0x61, instructions);
            assert_eq!(exempt_shape(mixed.payload()), None);
            assert!(!allows_unregistered_authority(mixed.instructions()));
        }
    }

    #[test]
    fn one_forgery_per_block_preserves_other_class_budget() {
        let state = blank_state();
        let mut block = state.block(header(2));
        let mut stx = block.transaction();
        let mut parameters = SccpParametersV1::taira_default();
        parameters.max_exempt_transactions_per_block = SCCP_FIXED_EXEMPT_QUOTAS_PER_BLOCK_V1 + 1;
        store::parameters::set(&mut stx, Some(parameters));
        let mut budget = SccpExemptBlockBudgetV1::new(&*stx.world);
        assert!(budget.admit(Some(SccpExemptClassV1::ForgeryEvidence)));
        assert!(!budget.admit(Some(SccpExemptClassV1::ForgeryEvidence)));
        assert!(
            budget.admit(Some(SccpExemptClassV1::SelfClaim)),
            "evidence consumes no self-claim slot"
        );
        assert!(!budget.admit(Some(SccpExemptClassV1::SelfClaim)));
        assert!(budget.admit(None));
        assert!(!block_exempt_cap_ok(
            &*stx.world,
            &[SccpExemptClassV1::ForgeryEvidence; 2]
        ));
    }

    #[test]
    fn exempt_shapes_are_exact_instruction_layouts() {
        use crate::smartcontracts::isi::sccp::test_support::SampleInstructions as I;
        let one = |instruction: InstructionBox| shape(vec![instruction]);
        assert_eq!(
            one(I::register_token().into()),
            None,
            "registration also pays the ordinary transaction fee"
        );
        assert_eq!(
            one(I::advance().into()),
            Some(SccpExemptClassV1::KeeperAdvance {
                network: I::advance().network
            })
        );
        assert_eq!(one(I::settle().into()), Some(SccpExemptClassV1::SelfClaim));
        assert_eq!(
            one(SettleSccpV1::refund(SccpNetworkV1::BscMainnet, 1, 0).into()),
            None,
            "only an inbound settle is a self-claim"
        );
        assert_eq!(one(I::inbound().into()), Some(SccpExemptClassV1::SelfClaim));
        assert_eq!(
            shape(vec![
                self_registration(0x61),
                I::advance().into(),
                I::advance().into(),
                I::inbound().into(),
            ]),
            Some(SccpExemptClassV1::SelfClaim)
        );
        for not_exempt in [
            vec![self_registration(0x62), I::inbound().into()],
            vec![I::inbound().into(), I::advance().into()],
            vec![I::advance().into(), I::advance().into()],
            vec![I::settle().into(), I::settle().into()],
            vec![I::record().into()],
            vec![I::void().into()],
            vec![I::equivocation().into()],
            vec![self_registration(0x61)],
            Vec::new(),
        ] {
            assert_eq!(shape(not_exempt), None);
        }
    }

    #[test]
    fn entrypoint_classes_cover_external_and_sealed_reveal_transactions() {
        use iroha_data_model::transaction::signed::SealedTransactionReveal;
        let state = blank_state();
        let mut block = state.block(header(2));
        let mut stx = block.transaction();
        let advance = signed(0x63, vec![keeper_advance(false).into()]);
        let external = TransactionEntrypoint::External(advance.clone());
        assert_eq!(
            exempt_class_of_entrypoint(&*stx.world, &external, None, 0),
            None,
            "nothing is eligible without SCCP"
        );
        store::parameters::set(&mut stx, Some(SccpParametersV1::taira_default()));
        assert_eq!(
            exempt_class_of_entrypoint(&*stx.world, &external, None, 0),
            Some(SccpExemptClassV1::KeeperAdvance {
                network: SccpNetworkV1::EthereumMainnet
            })
        );
        let reveal = SealedTransactionReveal::new(Hash::new(b"commitment"), advance, [7; 32]);
        assert_eq!(
            exempt_class_of_entrypoint(
                &*stx.world,
                &TransactionEntrypoint::SealedReveal(reveal),
                None,
                0
            ),
            Some(SccpExemptClassV1::KeeperAdvance {
                network: SccpNetworkV1::EthereumMainnet
            }),
            "a sealed reveal counts like the transaction it reveals"
        );
        assert_eq!(
            exempt_class_of_entrypoint(
                &*stx.world,
                &TransactionEntrypoint::External(sample_signed_transaction()),
                None,
                0
            ),
            None
        );
        let backfill = signed(0x63, vec![keeper_advance(true).into()]);
        assert_eq!(
            exempt_class_of_entrypoint(
                &*stx.world,
                &TransactionEntrypoint::External(backfill),
                None,
                0
            ),
            None,
            "a Backfill pays and is not counted"
        );
    }

    #[test]
    fn block_cap_counts_shapes_against_the_parent_parameters() {
        let state = blank_state();
        let mut block = state.block(header(2));
        let mut stx = block.transaction();
        let advance = |network| SccpExemptClassV1::KeeperAdvance { network };
        let classes = [SccpExemptClassV1::SelfClaim; 3];
        assert!(
            block_exempt_cap_ok(&*stx.world, &classes),
            "no cap without SCCP"
        );
        let mut parameters = SccpParametersV1::taira_default();
        parameters.max_exempt_transactions_per_block = SCCP_FIXED_EXEMPT_QUOTAS_PER_BLOCK_V1 + 2;
        store::parameters::set(&mut stx, Some(parameters));
        assert!(block_exempt_cap_ok(&*stx.world, &classes[..2]));
        assert!(!block_exempt_cap_ok(&*stx.world, &classes));
        assert!(block_exempt_cap_ok(
            &*stx.world,
            &[
                advance(SccpNetworkV1::EthereumMainnet),
                advance(SccpNetworkV1::TonMainnet)
            ]
        ));
        assert!(!block_exempt_cap_ok(
            &*stx.world,
            &[advance(SccpNetworkV1::TonMainnet); 2]
        ));
    }

    #[test]
    fn classification_is_gated_by_eligibility_and_rejects_only_invalid_eligible_transactions() {
        let state = blank_state();
        let mut block = state.block(header(2));
        let mut stx = block.transaction();
        let backfill = signed(0x64, vec![keeper_advance(true).into()]);
        let advance = signed(0x64, vec![keeper_advance(false).into()]);
        let ordinary = sample_signed_transaction();
        assert_eq!(
            classify(&*stx.world, &stx, 3, &advance).unwrap(),
            None,
            "nothing is exempt without SCCP"
        );
        store::parameters::set(&mut stx, Some(SccpParametersV1::taira_default()));
        assert_eq!(
            classify(&*stx.world, &stx, 3, &backfill).unwrap(),
            None,
            "a Backfill pays the ordinary fee"
        );
        assert_eq!(
            classify(&*stx.world, &stx, 3, &ordinary).unwrap(),
            None,
            "an unshaped transaction is never pre-verified"
        );
        assert!(
            classify(&*stx.world, &stx, 3, &advance).is_err(),
            "an eligible advance without a verified installed light client is rejected"
        );
    }

    #[test]
    fn classification_without_sccp_is_neutral() {
        let state = blank_state();
        let view = state.world_view();
        let transaction = sample_signed_transaction();
        assert_eq!(
            classify(&view, &state.view(), 1, &transaction).unwrap(),
            None
        );
        assert!(!allows_unregistered_authority(transaction.instructions()));
        assert!(block_exempt_cap_ok(&view, &[SccpExemptClassV1::SelfClaim]));
        assert_eq!(exempt_cap(&view), None);
    }

    #[test]
    fn an_eligible_keeper_advance_admits_an_absent_authority() {
        use crate::smartcontracts::isi::sccp::test_support::SampleInstructions as I;
        use iroha_sccp::light_client::{
            ethereum::{EthereumHeaderSegmentV1, EthereumLcAdvanceV1},
            proof::{SccpLcAdvanceV1, SccpLcSegmentV1},
        };
        let frame = |advance: SccpLcAdvanceV1| AdvanceSccpLightClientV1 {
            network: SccpNetworkV1::EthereumMainnet,
            expected_state_hash: None,
            advance: advance.to_bytes().expect("bounded advance"),
        };
        let advance = frame(SccpLcAdvanceV1::Ethereum(EthereumLcAdvanceV1 {
            updates: Vec::new(),
        }));
        let backfill = frame(SccpLcAdvanceV1::Backfill {
            segment: SccpLcSegmentV1::Ethereum(EthereumHeaderSegmentV1 {
                headers: Vec::new(),
            }),
        });
        let admits = |seed: u8, instructions: Vec<InstructionBox>| {
            let transaction = signed(seed, instructions);
            allows_unregistered_authority(transaction.instructions())
        };
        // The rule does not look at the authority: any key may advance.
        for seed in [0x65, 0x66] {
            assert!(admits(seed, vec![advance.clone().into()]));
        }
        assert!(
            !admits(0x65, vec![backfill.into()]),
            "a Backfill pays the ordinary fee"
        );
        assert!(
            !admits(0x65, vec![I::advance().into()]),
            "an undecodable frame pays the ordinary fee"
        );
        assert!(
            !admits(0x65, vec![advance.clone().into(), advance.clone().into()]),
            "only a single advance has the keeper-advance shape"
        );
        assert!(
            !admits(0x65, vec![advance.into(), I::inbound().into()]),
            "a self-claim with advances uses the generic self-registration rule"
        );
        for other in [
            InstructionBox::from(I::settle()),
            I::record().into(),
            I::equivocation().into(),
        ] {
            assert!(!admits(0x65, vec![other]));
        }
    }
}
