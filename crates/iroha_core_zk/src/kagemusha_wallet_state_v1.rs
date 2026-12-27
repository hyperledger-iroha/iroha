//! Shared wallet control around the stock-phone `Advance` custody authority.
//!
//! Frozen G1 inputs are durable before Advance. Only its retained completion authorizes a
//! completed operation; an archive, checkpoint or proof never does. Reconciliation follows
//! the provider-selected capsule chain and indexes permanent credit identities. Folding
//! consumes that chain in order, persists every sub-proof, self-verifies Ω including both
//! curve decides through [`NativeProofs`], and records exactly one Ω per head.
//!
//! The native transition/recursive relation implementation is an injected, mandatory
//! dependency. This module does not substitute a structural G1 check for a proof verifier.
//! SDKs should own I/O and call this shared state machine rather than reproduce its rules.
//!
//! Archive storage must share the provider's non-backup custody root and exclusive lifetime.
//! [`ProviderArchive`] and [`AdvanceHandle`] share one exclusive provider. Archive calls between
//! two custody calls share one protected-data bracket (an archive phase: one reconcile, then a
//! storage probe after every call that touches storage); fixed manifests bind index roots in
//! source-selected metadata generations and the existing iOS rollback anchor. The embedder runs
//! each wallet-owner acquisition as one archive call ([`Coordinator::open_archive_call`]): its
//! records are staged and published together, behind one directory sync, at the provider's
//! authority entries and at the call's successful close. The standalone filesystem
//! archive lacks these brackets and is confined to unit tests.
//! No archive record grants monetary authority independently of Advance.
//!
//! Collection records a source-selected intent before deleting historical witness objects.
//! A newer verified Ω supplies coverage; Send additionally needs pending-map nonmembership.
//! Earned-fee Payments have separate custody until their exact finalized payout is verified.
use crate::kagemusha_wallet_archive_bytes_v1::PrivateArchiveBytes;
// TODO(G3/G4): qualify the installed full-catalog native owner through wallet/SDK delivery and
// the complete custody/proof lifetime on stock phones. Run relations remain artifact-dependent.
// Persistent replay metadata and unreachable immutable index nodes remain retained; a future
// compactor must preserve source-selected reachable roots without full-history hot-path scans.

use std::collections::BTreeMap;

use iroha_data_model::kagemusha::*;

use crate::kagemusha_wallet_advance_v1::{
    KagemushaWalletAdvanceOutcomeV1 as AdvanceOutcome,
    KagemushaWalletAdvanceRequestV1 as AdvanceRequest,
    KagemushaWalletExpectedHeadV1 as ExpectedHead, KagemushaWalletLookupV1 as Lookup,
    KagemushaWalletNotPerformedV1 as NotPerformed, KagemushaWalletProviderErrorV1 as ProviderError,
    KagemushaWalletRetainedV1 as Retained, KagemushaWalletSlotStatusV1 as SlotStatus,
};

mod archive;
mod capacity;
mod collection;
mod credit_tree;
mod custody;
mod deferred_archive;
mod fee_claims;
mod fold_custody;
mod fold_metrics;
mod folding;
mod index;
mod lifecycle;
mod maintenance;
mod manifest;
pub(crate) use capacity::{
    blacklist_storage_required, open_request_storage_required, transfer_storage_required,
};
pub(crate) use manifest::{LocalBlacklistV1, authenticate_local_blacklist};
mod map_custody;
mod map_tree;
pub(crate) use map_tree::PersistentMapV1;
mod native_owner;
#[cfg(test)]
pub(crate) use native_owner::settlement_fixture;
pub(crate) use native_owner::signed_unload_relay_original;
mod native_worker;
mod payout_state;
pub use native_owner::{
    LEDGER_INSTRUCTION_MAX_BYTES_V1, LEDGER_PROOF_MAX_BYTES_V1, LedgerAttemptIngestV1,
    LedgerAttemptOutcomeV1, LedgerCommitV1, LedgerProgressV1, NativeEpochProgressV1,
    NativeInstallationConfigV1, NativeOpenErrorV1, NativeOpenFailureV1, NativeOperationReviewV1,
    NativePreparedLedgerLoadV1, NativeReleasedOutputV1, NativeStartupFailureV1,
    NativeWalletCoordinatorV1, NativeWalletMetadataV1, NativeWalletProofsV1, NativeWalletRuntimeV1,
    PAYOUT_RECORD_MAX_BYTES_V1, PendingNativeWalletOpenV1, ReviewDecisionV1, ReviewExpectationV1,
    ReviewMaintenanceWaitV1, ReviewedExecutionFailureV1, ReviewedOperationV1, SpeculativeProofV1,
    SpeculativeSendJobV1, SpeculativeSendV1,
};
mod preparation_custody;
mod scheduling;
mod session_custody;
mod snapshot;
mod suffix_custody;
pub use custody::{NativeCapsuleV1, NativeCompletionV1, NativeProviderV1};
pub use native_owner::{
    ProvedSuffixPreparationV1, ReviewedSuffixFailureV1, ReviewedSuffixUnloadV1,
    SUFFIX_INSTRUCTION_MAX_BYTES_V1, SUFFIX_SIGNED_WIRE_MAX_BYTES_V1, SuffixNotApplicableV1,
    SuffixPreparationCancellationV1, SuffixPreparationJobV1, SuffixStageIngestV1,
    SuffixStageOutcomeV1, SuffixUnloadDecisionV1, SuffixUnloadExecutionV1, SuffixUnloadRequestV1,
};
mod transition_custody;

#[cfg(test)]
use archive::FsArchive;
pub use archive::{ArchiveKey, ArchiveStore};
pub use collection::CollectionStatus;
pub(crate) use custody::NativeObservationsV1;
pub use custody::{
    AdvanceHandle, ArchiveCheckpointV1, Custody, CustodyDeletionProgressV1,
    CustodyDeletionReviewV1, ProviderArchive, ReviewedCustodyDeletionV1, TransitionOwner,
};
pub use deferred_archive::{
    DeferredArchiveAgeV1, DeferredArchiveDrainV1, DeferredArchiveEntryV1, DeferredArchiveReceiptV1,
    DeferredArchiveSummaryV1, DeferredArchiveWaitV1, DeferredArchiveWakeHintV1,
};
pub use fee_claims::{FEE_CLAIM_MAX_BYTES_V1, FinalizedPayoutEvidence, RetainedFeeClaim};
pub use fold_custody::FoldCustodyV1;
pub use fold_metrics::{
    FOLD_METRICS_MAX_BYTES_V1, FOLD_METRICS_RECORDS_V1, FOLD_METRICS_SCHEMA_V1, FoldCallClassV1,
    FoldCancelCauseV1, FoldCountsV1, FoldMetricsV1, FoldObserverV1, FoldOutcomeV1, FoldPhaseV1,
    FoldRunningV1, FoldStageV1, FoldSubProofV1, NATIVE_ADMISSION_RECORDS_V1,
    NativeAdmissionPhaseV1, NativeAdmissionResultV1, NativeAdmissionV1, NativeAdmissionsV1,
    NativeBridgeMetricsV1, NativeBridgePhaseV1, NativeBridgeTimerV1, NativeWorkKindV1,
    NativeWorkRecordV1, NativeWorkTurnV1,
};
pub use folding::{FoldJobV1, FoldStatus, FoldTurnStatusV1, LineageCache, ProvedFoldV1};
pub use index::{IndexRoot, ObjectStore, ObjectWorkspace};
pub use payout_state::{
    FinalizedPayoutStateV1, PAYOUT_SELECTION_MAX_BYTES_V1, fee_payout_state_keys_v1,
};
mod object_workspace;
pub(crate) use lifecycle::ArchiveIntentV1;
pub use lifecycle::{
    BoundRequestStatusV1, ChargeOriginalsV1, CreditProjectionV1, NativeIntentV1, NativePreparation,
    OperationActionV1, OperationRequestV1, PREPARATION_MAX_BYTES, PreparationSourceV1,
    REQUEST_MAX_BYTES, RequestStatusV1, ReviewedExecutionV1,
};
pub use maintenance::MaintenanceViewV1;
pub use map_custody::{PreparationMapV1, PreparationMapsV1};
#[cfg(test)]
pub(crate) use native_worker::{FoldRetentionCountsV1, perturb_retained_key_for_test};
pub(crate) use native_worker::{NativeFoldWorkerV1, suffix_receive_burns};
pub(crate) use object_workspace::with_transfer_draft;
pub use preparation_custody::{PreparationCustodyV1, PreparationOriginalV1};
#[cfg(any(test, feature = "test-utils"))]
pub use scheduling::PublicationForTest;
pub use scheduling::{
    ArchiveAdmissionErrorV1, ArchiveTurnV1, Cancellation, ExchangeCallV1, ExchangeEndV1,
    ExchangeErrorV1, ExchangeLeaseV1, FOLD_FAIRNESS_CANCELLATIONS, FoldRetentionV1, PaymentGuard,
    Scheduler, Speculation, SpeculationJob, SpeculationRun,
};
pub use session_custody::DirectTimeExchangeV1;
pub(crate) use session_custody::{read_direct_anchor, retain_anchor};
pub use snapshot::{Snapshot, SnapshotFold};
pub use transition_custody::TransitionCustodyV1;

/// Errors distinguish uncertain custody from invalid input and missing retained witnesses.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// A local Archive turn or maintenance obligation refused admission; no monetary verdict.
    #[error(transparent)]
    ArchiveAdmission(#[from] ArchiveAdmissionErrorV1),
    /// The source custody authority could not complete the request.
    #[error(transparent)]
    Provider(#[from] ProviderError),
    /// A G1 object failed its canonical or native validation.
    #[error("invalid wallet object: {0}")]
    Invalid(&'static str),
    /// An I/O failure gives no evidence of absence or failure to commit.
    #[error("wallet archive unavailable: {0}")]
    Storage(#[from] std::io::Error),
    /// The original canonical read stopped at an enclosing budget or allocator refusal.
    /// This is an unfinished local attempt, not invalid evidence or lost custody.
    #[error("wallet canonical read resource: {0}")]
    DecodeResource(#[source] norito::core::DecodeLocalRefusal),
    /// A typed trust-root read failure outside the compact binary reader's contract.
    /// Retain its original cause; callers must not infer invalidity from an unfinished read.
    #[error("wallet finality source read: {0}")]
    FinalityRead(#[source] iroha_data_model::sumeragi_finality::FinalityReadError),
    /// Required source-bound input is absent or corrupt; never wait silently for it.
    #[error("wallet fold witness custody lost: {0}")]
    WitnessLost(&'static str),
    /// Requested historical witnesses were intentionally collected after a covering fold.
    #[error("historical witnesses were collected")]
    Collected,
    /// A previously used credit identity names different canonical Payment bytes.
    #[error("conflicting Payment for an already consumed credit")]
    CreditConflict,
    /// A lifecycle operation identity already retains different exact user input.
    #[error("conflicting lifecycle request for an already retained operation")]
    OperationConflict,
    /// The operation needs Ω of the current head.
    #[error("current head is not folded")]
    FoldRequired,
    /// The selected operation has not durably completed yet.
    #[error("selected operation is pending")]
    Pending,
    /// No active or released head is available.
    #[error("wallet has no usable head")]
    NoHead,
    /// Payment work cancelled the current sub-proof.
    #[error("fold cancelled at a cooperative boundary")]
    Cancelled,
    /// Reinstallable original proving material is unavailable; monetary custody is retained.
    #[error("native proof artifacts unavailable: {0}")]
    ArtifactsUnavailable(&'static str),
    /// A required native proof, source or key failed verification.
    #[error("native proof rejected: {0}")]
    Proof(&'static str),
    /// Original local verifier, kernel or installed-context failure; never a receipt verdict.
    #[error("native verification did not complete: {0}")]
    NativeVerification(#[source] crate::kagemusha_wallet_proofs_v1::Error),
    /// Completed receipt-specific rejection after authenticating its selected Send context.
    #[error("Credited receipt rejected: {0}")]
    ReceiptRejected(&'static str),
    /// Design §5.3: free custody storage does not cover this operation's reservation and fold
    /// witnesses. Refused before commit; nothing was debited or credited, and the retained
    /// Request, receipt or Payment stays deliverable. Retry after freeing storage.
    #[error("not enough storage for this operation")]
    NotEnoughStorage,
    /// Design §5.3: memory available to the app does not cover the peak proving memory of the
    /// installed relations. Refused before commit; nothing was debited or credited. Retry after
    /// freeing memory. Never a device verdict.
    #[error("not enough memory for this operation")]
    NotEnoughMemory,
    /// The wallet's local blacklist lists the counterparty account in this field. Refused
    /// before any mutation: nothing was debited, issued or credited, and no Request was issued.
    #[error("`{0}` is on the local blacklist")]
    Blocked(&'static str),
}

/// Preserve the original attempt classification before projecting completed invalid input.
pub(crate) fn decode_attempt_error(
    error: norito::core::DecodeAttemptError,
    invalid: Error,
) -> Error {
    error
        .into_local_refusal()
        .map_or(invalid, Error::DecodeResource)
}

/// Observe an actual model original decoder before projecting its completed shape errors.
pub(crate) fn read_model_original<T>(
    read: impl FnOnce() -> Result<T, KagemushaWalletValidationErrorV1>,
    invalid: Error,
) -> Result<T, Error> {
    let completed = norito::core::classify_decode_attempt(|| match read() {
        Err(KagemushaWalletValidationErrorV1::Codec(error)) => Err(error),
        result => Ok(result),
    });
    match completed {
        Err(error) => Err(decode_attempt_error(error, invalid)),
        Ok(result) => result.map_err(|_| invalid),
    }
}

/// Keep typed unfinished reads out of proof and authenticated-witness verdicts.
pub(crate) fn finality_read_error(
    error: iroha_data_model::sumeragi_finality::FinalityReadError,
    invalid: Error,
) -> Error {
    use iroha_data_model::sumeragi_finality::FinalityReadError;
    match error {
        FinalityReadError::Invalid(_) => invalid,
        FinalityReadError::DecodeResource(error) => decode_attempt_error(error, invalid),
        original @ (FinalityReadError::Genesis(_)
        | FinalityReadError::ScratchLimit(_)
        | FinalityReadError::Allocator(_)) => Error::FinalityRead(original),
    }
}

fn valid<T>(result: Result<T, KagemushaWalletValidationErrorV1>) -> Result<T, Error> {
    result.map_err(|error| match error {
        KagemushaWalletValidationErrorV1::BlockedAccount { field } => Error::Blocked(field),
        _ => Error::Invalid("G1 validation"),
    })
}

/// Immutable pre-signing inputs, including the credential needed to resume assembly.
#[derive(Debug, Clone, PartialEq, Eq, norito::Encode, norito::Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_core_zk::kagemusha_wallet_state_v1::FrozenTransition")]
pub struct FrozenTransition {
    /// Credential of this successor head; issuer authentication belongs to `NativeProofs`.
    pub credential: KagemushaWalletCredentialV1,
    /// Marker-bound actual state, σ, map openings and retained canonical input bytes.
    pub capsule: KagemushaWalletRecoveryCapsuleV1,
}

impl FrozenTransition {
    /// Check canonical bindings; this is additional to the mandatory native verifier.
    ///
    /// # Errors
    /// Rejects malformed objects, another wallet/credential, a mismatching statement, or
    /// successor regulatory policy/lease fields that differ from the credential.
    pub fn validate(&self) -> Result<(), Error> {
        read_model_original(
            || self.capsule.body().validate(),
            Error::Invalid("G1 validation"),
        )?;
        valid(self.credential.validate())?;
        valid(
            self.capsule
                .body()
                .successor_state
                .validate_for_credential(&self.credential),
        )?;
        valid(
            self.capsule
                .body()
                .statement
                .validate_for_credential(&self.credential),
        )?;
        if self.credential.body.wallet_id != self.capsule.body().wallet_id {
            return Err(Error::Invalid("frozen wallet"));
        }
        Ok(())
    }

    fn expected(&self) -> Result<ExpectedHead, Error> {
        let c = &self.capsule;
        if let KagemushaWalletEffectV1::Bootstrap {
            enrollment_marker, ..
        } = c.body().statement.effect
        {
            Ok(ExpectedHead::Enrollment {
                marker_digest: enrollment_marker,
            })
        } else {
            Ok(ExpectedHead::Released {
                sequence: c
                    .body()
                    .statement
                    .sequence
                    .checked_sub(1)
                    .ok_or(Error::Invalid("sequence"))?,
                head: c.body().statement.predecessor,
                capsule_digest: c.body().predecessor_capsule_digest,
            })
        }
    }

    fn request(&self) -> Result<AdvanceRequest<KagemushaWalletRecoveryCapsuleV1>, Error> {
        Ok(AdvanceRequest {
            expected: self.expected()?,
            operation_id: self.capsule.body().operation_id,
            new_head: self.capsule.body().statement.successor,
            proof_digest: valid(self.capsule.proof_digest())?,
            capsule: self.capsule.clone(),
            // The archive has already made its growth durable. G2 reserves its own copies.
            growth_bytes: 0,
        })
    }
}

/// Mandatory native relation boundary. Implementations use the frozen artifact allowlist.
///
/// There is deliberately no default implementation. G1 structural validation is insufficient
/// for any method. A production implementation must verify σ, all consumed objects and map
/// roots before Advance, and both Pasta accumulator decides when verifying Ω.
pub trait NativeProofs {
    /// Opaque, verified inputs for the final check after durable publication.
    /// Production tokens retain no advice/proof workspace or caller-supplied verdict.
    type AdvanceCheck;

    /// Exact admitted enrollment certificate set for this generation-zero credential.
    /// Later credentials use their source-selected snapshot instead.
    ///
    /// # Errors
    /// The owner has no matching admitted credential or its retained originals are unavailable.
    fn enrollment_certificates(
        &self,
        credential: &KagemushaWalletCredentialV1,
    ) -> Result<Vec<u8>, Error>;
    /// Trusted scheme and Global chain label selected when the authenticated artifacts were
    /// loaded. Witnesses and payout evidence must never supply or override these identities.
    ///
    /// # Errors
    /// Artifacts or their independently configured scheme/chain binding are unavailable.
    fn ledger_scope(&self) -> Result<(KagemushaWalletSchemeV1, String), Error>;

    /// Verify exact delivery evidence against the original Request and Payment, including
    /// every native signature/binding check and the installed package or lineage proof.
    /// This read-only verdict cannot authorize Archive or replace its step and fold proofs.
    /// # Errors
    /// Invalid evidence, unavailable artifacts or cancelled verification yield no verdict.
    fn verify_credited(
        &self,
        credited: &KagemushaWalletCreditedV1,
        request: &KagemushaWalletRequestV1,
        payment: &KagemushaWalletPaymentV1,
    ) -> Result<(), Error>;

    /// Design §5.3 bounds derived from the installed, authenticated relations: the largest
    /// peak proving memory of any relation that proves a step or folds it, and the largest
    /// fold-witness storage one step adds until a durable Ω covers it. The coordinator adds
    /// the operation's own custody reservation. No phone model, class or roster is consulted.
    ///
    /// # Errors
    /// Unavailable artifacts or a descriptor whose bound cannot be computed.
    fn runtime_capacity(
        &self,
    ) -> Result<crate::kagemusha_wallet_capacity_v1::KagemushaWalletRuntimeCapacityV1, Error>;

    /// Ordered intermediate proof layouts from the authenticated artifact schedule for this
    /// operation. The final Ω follows these checkpoints and keeps its separate wire bound.
    ///
    /// # Errors
    /// Reject unavailable artifacts or a schedule not bound to this transition's relation.
    fn fold_schedule(
        &self,
        witness: &ReleasedStep,
        predecessor: Option<&KagemushaWalletFoldRecordV1>,
        custody: Option<&mut FoldCustodyV1<'_>>,
    ) -> Result<Vec<CheckpointLayout>, Error>;
    /// Verify the transition, inputs and σ against the actual selected predecessor state.
    /// `folded` is the exact Ω already verified and recorded for that predecessor.
    /// `custody` holds the exact retained preparation and source-selected originals.
    ///
    /// # Errors
    /// Reject invalid/missing proofs, credentials, historical controls, amounts or map roots.
    fn verify_transition(
        &self,
        next: &FrozenTransition,
        predecessor: Option<&ReleasedStep>,
        folded: Option<&KagemushaWalletFoldRecordV1>,
        custody: &mut TransitionCustodyV1<'_>,
    ) -> Result<Self::AdvanceCheck, Error>;

    /// Consume the verified token immediately before the sole irreversible Advance.
    /// Enabled Send controls use a fresh native observation here, after archive writes.
    /// Already selected Pending/Complete retries bypass this new-operation check.
    ///
    /// # Errors
    /// Expired controls, a changed quota window charge or unavailable native clock.
    fn check_advance(&self, check: Self::AdvanceCheck) -> Result<(), Error>;

    /// Verify Ω in full, including its deferred values and both curve accumulator decides.
    ///
    /// # Errors
    /// Reject any invalid proof, binding, artifact or decide. Background callers supply
    /// their operation signal; cancellation yields no proof verdict.
    fn verify_lineage(
        &self,
        lineage: &KagemushaWalletLineageV1,
        cancellation: Option<&Cancellation>,
    ) -> Result<(), Error>;

    /// Prepare exactly the next sub-proof of one released transition under the wallet owner:
    /// owner replay and input assembly from `custody`, and revalidation of the selected
    /// stage's proving originals. `checkpoints` holds every prior original checkpoint in
    /// authenticated schedule order, after the coordinator checked its exact layout and
    /// durable source chain. The returned job owns every input and holds no custody, archive
    /// or original-store handle, so it proves after the wallet owner is released.
    ///
    /// `retained` is what the previous sub-proof of this owner's scheduler left after its
    /// checkpoint publication. An implementation may resume it only when it belongs to the
    /// same durable inputs, which this call reads from `witness`, `predecessor` and `custody`,
    /// and only when the payloads it restored are a byte-exact prefix of `checkpoints`. Any
    /// other value, or none, is dropped and this same call prepares cold; a mismatch is never
    /// an error. It grants nothing: every key import and native check still runs.
    ///
    /// # Errors
    /// Return `Cancelled` on preemption; reject unavailable/invalid relation inputs.
    fn fold_prepare(
        &self,
        witness: &ReleasedStep,
        predecessor: Option<&KagemushaWalletFoldRecordV1>,
        checkpoints: Vec<PrivateArchiveBytes>,
        custody: Option<&mut FoldCustodyV1<'_>>,
        retained: Option<FoldRetentionV1>,
        cancellation: &Cancellation,
    ) -> Result<Box<dyn NativeFoldJobV1>, Error>;
}

/// The owned native work of one prepared sub-proof, proved without the wallet owner.
pub trait NativeFoldJobV1 {
    /// Compute the sub-proof. Genuine native restoration must rederive each prior A/W source
    /// in order; the latest proof alone cannot supply that source. Poll cancellation at every
    /// task boundary and release proof workspaces before returning.
    ///
    /// With a checkpoint, the job may also return what the next sub-proof of the same step
    /// can resume: only state restored strictly from durable bytes and inputs derived from
    /// the same originals, never anything this proof produced. The scheduler keeps it only if
    /// that checkpoint is published and no payment, inactivity or close intervened.
    ///
    /// # Errors
    /// Return `Cancelled` on preemption; reject unavailable/invalid relation inputs.
    fn prove(
        self: Box<Self>,
        cancellation: &Cancellation,
    ) -> Result<(FoldProgress, Option<FoldRetentionV1>), Error>;
}

mod released;
pub use released::{
    ReleasedBodyRefV1, ReleasedCapsuleRefV1, ReleasedStep, SelectedSuffixReleaseV1,
    SuffixFrozenTransitionV1,
};

/// Exact intermediate output layout from the authenticated native proof schedule.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, norito::Encode, norito::Decode, norito::NoritoSchema,
)]
#[norito_schema(name = "iroha_core_zk::kagemusha_wallet_state_v1::CheckpointLayout")]
pub struct CheckpointLayout {
    /// Digest binding the proof type, curve, stage and exact circuit/descriptor.
    pub artifact_digest: [u8; 32],
    /// Exact checkpoint payload length, derived from that descriptor's proof layout.
    pub payload_bytes: u32,
}

impl CheckpointLayout {
    fn record_limit(self) -> Result<usize, Error> {
        if self.artifact_digest == [0; 32] || self.payload_bytes == 0 {
            return Err(Error::Proof("checkpoint layout"));
        }
        usize::try_from(self.payload_bytes)
            .ok()
            .and_then(|n| n.checked_add(archive::METADATA_BOUND))
            .ok_or(Error::Proof("checkpoint layout size"))
    }
}

/// One sub-proof result, checked against the authenticated native stage's exact layout.
#[derive(Debug)]
#[expect(
    clippy::large_enum_variant,
    reason = "fold completion transfers inline lineage while checkpoint bytes retain their original private owner"
)]
pub enum FoldProgress {
    /// Persist this result before asking for the next sub-proof.
    Checkpoint(PrivateArchiveBytes),
    /// Final Ω. A Receive's burn result determines its first credit-digest leaf.
    Complete {
        /// Candidate lineage, verified natively before it becomes folded.
        lineage: KagemushaWalletLineageV1,
        /// Must be false for a non-Receive operation.
        burned: bool,
    },
}

/// What the caller may display after a serialized transition attempt.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Completion {
    /// Original released output bytes. This is the only successful completion result.
    Complete(Vec<u8>),
    /// Fresh `CreditStatus` for an identical duplicate Receive whose old evidence was collected.
    CreditStatus(Vec<u8>),
    /// A selected or uncertain operation needs reconciliation, never a new debit.
    Pending,
    /// The custody authority definitively did not select the operation.
    NotPerformed(NotPerformed),
    /// A retained result was pruned after its permanent tombstone.
    Archived,
    /// Released bytes were lost; the debit remains committed.
    DeliveryDataLoss,
}

/// Permanent native replay entry. Payment digest is outside the monetary σ state leaf.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, norito::Encode, norito::Decode, norito::NoritoSchema,
)]
#[norito_schema(name = "iroha_core_zk::kagemusha_wallet_state_v1::ConsumedCredit")]
pub struct ConsumedCredit {
    /// First canonical Payment digest, never replaced on duplicate delivery.
    pub payment_digest: [u8; 32],
    /// Amount of the first credit.
    pub amount: u128,
    /// Sequence of the crediting Receive.
    pub sequence: u128,
}

#[derive(Debug, norito::Encode, norito::Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_core_zk::kagemusha_wallet_state_v1::Checkpoint")]
struct Checkpoint {
    layout: CheckpointLayout,
    capsule_digest: [u8; 32],
    predecessor_fold: [u8; 32],
    previous: [u8; 32],
    ordinal: u32,
    proof: PrivateArchiveBytes,
}

#[derive(Debug, Clone, norito::Encode, norito::Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_core_zk::kagemusha_wallet_state_v1::RecordedFold")]
struct RecordedFold {
    record: KagemushaWalletFoldRecordV1,
    burned: bool,
}

/// Shared Rust coordinator. The owned custody handle serializes all monetary transitions.
///
/// Permanent replay/step/fold indexes and the credit-digest tree have source-selected roots.
/// Normal operations traverse bounded paths; interrupted indexing streams one tail capsule
/// at a time. Collection removes covered historical witness objects in bounded turns, while
/// unresolved Sends and unpaid fee-claim Payments retain separate durable custody.
pub struct Coordinator<C, A, N> {
    custody: C,
    archive: A,
    proofs: N,
    scheme_id: [u8; 32],
    wallet_id: [u8; 32],
    scheduler: Scheduler,
    verified_folds: BTreeMap<u128, Vec<u8>>,
}

impl<C: Custody, A: ArchiveStore, N: NativeProofs> Coordinator<C, A, N> {
    #[cfg(test)]
    fn new(
        custody: C,
        archive: A,
        proofs: N,
        scheme_id: [u8; 32],
        wallet_id: [u8; 32],
    ) -> Result<Self, Error> {
        let mut this = Self {
            custody,
            archive,
            proofs,
            scheme_id,
            wallet_id,
            scheduler: Scheduler::new(),
            verified_folds: BTreeMap::new(),
        };
        this.initialize()?;
        Ok(this)
    }

    // The sole production caller retains this draft until initialization succeeds.
    // A failed read never consumes the provider or its original proving store.
    fn initialize(&mut self) -> Result<(), Error> {
        let (scheme, chain) = self.proofs.ledger_scope()?;
        valid(scheme.validate())?;
        if scheme.scheme_id() != self.scheme_id
            || chain.is_empty()
            || chain.len() > 1024
            || chain.chars().any(char::is_control)
        {
            return Err(Error::Invalid("native artifact ledger scope"));
        }
        if self.archive.binding() != (self.scheme_id, self.wallet_id) {
            return Err(Error::Invalid("archive incarnation"));
        }
        if !matches!(self.status()?, SlotStatus::Pending(_)) {
            let (_, manifest) = self.sync_manifest()?;
            if let Some(sequence) = manifest.folded {
                let step = self.indexed_step(&manifest, sequence)?;
                self.read_fold(&step)?;
            }
        }
        Ok(())
    }

    /// Share the scheduler with the UI/transport so payment arrival can preempt proving.
    #[must_use]
    pub fn scheduler(&self) -> Scheduler {
        self.scheduler.clone()
    }

    /// Open one archive call for an externally visible call made while the embedder holds
    /// exclusive access to this wallet: until [`Self::close_archive_call`] the archive may stage
    /// its records and publish them together ([`ArchiveStore::open_call`]).
    pub fn open_archive_call(&mut self) {
        self.archive.open_call();
    }

    /// Close the call opened by [`Self::open_archive_call`] before releasing exclusive access.
    /// A successful call publishes its staged records durably first; a failed one discards them.
    ///
    /// # Errors
    /// When `succeeded`, the failed publication of the staged records, which replaces the call's
    /// answer.
    pub fn close_archive_call(&mut self, succeeded: bool) -> Result<(), Error> {
        self.archive.close_call(succeeded)
    }

    fn status(&mut self) -> Result<SlotStatus, Error> {
        let status = self.custody.status()?;
        if let Some(record) = status.marker() {
            let marker = record.marker();
            if marker.scheme_id != self.scheme_id || marker.wallet_id != self.wallet_id {
                return Err(Error::Invalid("provider incarnation"));
            }
        }
        Ok(status)
    }

    fn frozen(&mut self, digest: [u8; 32]) -> Result<FrozenTransition, Error> {
        match self.frozen_any(digest)? {
            released::RecordedTransitionV1::Ordinary(frozen) => Ok(frozen),
            released::RecordedTransitionV1::Suffix(_) => {
                Err(Error::WitnessLost("ordinary frozen schema required"))
            }
        }
    }
    fn frozen_any(&mut self, digest: [u8; 32]) -> Result<released::RecordedTransitionV1, Error> {
        use released::RecordedTransitionV1;
        let bytes = self
            .archive
            .get(
                ArchiveKey::Capsule(digest),
                KAGEMUSHA_WALLET_CAPSULE_MAX_BYTES_V1
                    + KAGEMUSHA_WALLET_MESSAGE_MAX_BYTES_V1
                    + KAGEMUSHA_WALLET_CREDENTIAL_MAX_BYTES_V1
                    + archive::METADATA_BOUND,
            )?
            .ok_or(Error::WitnessLost("selected capsule"))?;
        let schema = norito::core::Header::read(bytes.as_slice())
            .map_err(|_| Error::WitnessLost("frozen frame schema"))?
            .schema;
        let frozen = if schema == norito::schema::identity::frame_hash::<FrozenTransition>() {
            RecordedTransitionV1::Ordinary(archive::decode(&bytes)?)
        } else if schema == SuffixFrozenTransitionV1::frame_schema() {
            RecordedTransitionV1::Suffix(SuffixFrozenTransitionV1::decode_canonical(
                &bytes,
                &self.scheme_id,
            )?)
        } else {
            return Err(Error::WitnessLost("unknown frozen frame schema"));
        };
        frozen.validate()?;
        let capsule = frozen.capsule();
        if capsule.body().scheme_id != self.scheme_id
            || capsule.body().wallet_id != self.wallet_id
            || capsule.custody_digest() != digest
        {
            return Err(Error::WitnessLost("capsule binding"));
        }
        Ok(frozen)
    }

    /// Explicit diagnostic export of the released chain, never inferred from filenames.
    /// This opt-in export allocates the full history; no normal coordinator operation uses it.
    ///
    /// # Errors
    /// Pending custody is `Pending`; intentional witness collection is `Collected`, while
    /// missing/corrupt retained witnesses outside a selected collection are custody loss.
    pub fn released_steps(&mut self) -> Result<Vec<ReleasedStep>, Error> {
        let (_, manifest) = self.sync_manifest()?;
        let Some(last) = manifest.indexed else {
            return Ok(Vec::new());
        };
        let mut steps = Vec::new();
        let mut predecessor = KagemushaWalletStateCommitmentV1 { value: [0; 32] };
        let mut previous_capsule = [0; 32];
        for sequence in 0..=last {
            // Intentional collection has its own error; it must not be relabelled custody loss.
            let step = self.indexed_step(&manifest, sequence)?;
            let capsule = &step.capsule();
            if matches!(
                capsule.body().kind,
                KagemushaWalletOperationKindV1::Send | KagemushaWalletOperationKindV1::ArchiveSent
            ) {
                self.custody.require_payment_authority()?;
            }
            if capsule.body().statement.predecessor != predecessor
                || capsule.body().predecessor_capsule_digest != previous_capsule
            {
                return Err(Error::WitnessLost("capsule chain"));
            }
            predecessor = capsule.body().statement.successor;
            previous_capsule = capsule.custody_digest();
            steps.push(step);
        }
        self.status()?;
        Ok(steps)
    }

    /// Find a permanent Receive, including after unrelated operations or a restart.
    ///
    /// # Errors
    /// Reject conflicting Payment bytes and propagate custody/reconciliation failures.
    pub fn consumed_credit(
        &mut self,
        credit_id: &[u8; 32],
        payment_digest: &[u8; 32],
    ) -> Result<Option<ConsumedCredit>, Error> {
        let (_, manifest) = self.sync_manifest()?;
        let credit = self.indexed_credit(&manifest, credit_id)?;
        if credit.is_some_and(|entry| entry.payment_digest != *payment_digest) {
            return Err(Error::CreditConflict);
        }
        Ok(credit)
    }

    /// Return an operation's exact source-bound output; never construct another Payment.
    ///
    /// # Errors
    /// Provider unavailability is retriable and does not imply an unknown operation.
    pub fn retry(&mut self, operation_id: &[u8; 32]) -> Result<Option<Completion>, Error> {
        // Lookup owns reconciliation and both storage probes, including delivery-loss
        // classification. A separate status call could hide that authoritative classification.
        Ok(match self.custody.lookup(operation_id)? {
            Lookup::Retained(retained) => {
                self.require_retained_output(operation_id, &retained)?;
                Some(Completion::Complete(retained.record.output))
            }
            Lookup::SelectedUnsigned { .. } => Some(Completion::Pending),
            Lookup::Archived(_) => Some(Completion::Archived),
            Lookup::DeliveryDataLoss => Some(Completion::DeliveryDataLoss),
            Lookup::Unknown => self.missing_retained_output(operation_id, None)?,
        })
    }

    // Resolve existing outcomes first. For fresh Send, refuse before a speculative
    // review, preparation binding, proof or frozen capsule can consume resources.
    fn require_operation_authority(
        &mut self,
        kind: KagemushaWalletOperationKindV1,
    ) -> Result<(), Error> {
        if kind == KagemushaWalletOperationKindV1::Send {
            self.custody.require_payment_authority()?;
        }
        Ok(())
    }

    // Only for an authenticated matching selection. Preserve the debit when its
    // platform loses qualification. All other errors escape unchanged.
    fn selected_must_wait(&mut self, kind: KagemushaWalletOperationKindV1) -> Result<bool, Error> {
        match self.require_operation_authority(kind) {
            Ok(()) => Ok(false),
            Err(Error::Provider(ProviderError::UNQUALIFIED_PAYMENT)) => Ok(true),
            Err(error) => Err(error),
        }
    }

    /// Validate and durably freeze a transition before dispatching it to Advance.
    ///
    /// # Errors
    /// Invalid proofs/inputs, conflicting replay, missing fold or unavailable custody reject
    /// before mutation. Once Advance selects a head its own Pending/Released rule applies.
    fn commit(&mut self, frozen: FrozenTransition) -> Result<Completion, Error> {
        self.commit_with_archive(frozen, None)
    }

    fn commit_with_archive(
        &mut self,
        frozen: FrozenTransition,
        archive_permit: Option<&scheduling::ArchiveDispatchPermit>,
    ) -> Result<Completion, Error> {
        let _timer = iroha_plonk::work_metrics::WorkTimer::start(
            iroha_plonk::work_metrics::WorkPhase::Commit,
        );
        frozen.validate()?;
        let c = &frozen.capsule;
        if c.body().scheme_id != self.scheme_id || c.body().wallet_id != self.wallet_id {
            return Err(Error::Invalid("transition incarnation"));
        }
        let request = frozen.request()?;
        let owner = TransitionOwner::new(&frozen.credential);
        let lookup = self.custody.lookup(&c.body().operation_id)?;
        if lookup == Lookup::Unknown
            && let Some(loss) =
                self.missing_retained_output(&c.body().operation_id, Some(&c.custody_digest()))?
        {
            return Ok(loss);
        }
        // A released Receive is recognized by its permanent credit identity even after its
        // completion was collected. Validate the original Payment below before returning its
        // first evidence or a fresh CreditStatus. Pending and delivery-loss answers retain
        // Advance's source authority and cannot be turned into a new Receive.
        let released_receive = matches!(
            c.body().statement.effect,
            KagemushaWalletEffectV1::Receive { .. }
        ) && matches!(&lookup, Lookup::Retained(_) | Lookup::Archived(_));
        if lookup != Lookup::Unknown && !released_receive {
            if let Lookup::SelectedUnsigned { capsule_digest } = &lookup
                && *capsule_digest == c.custody_digest()
                && self.selected_must_wait(c.body().kind)?
            {
                return Ok(Completion::Pending);
            }
            // Exact selected recovery keeps priority. Retained observations need not
            // interrupt the fold required by an already completed Archive.
            let _recovery =
                matches!(lookup, Lookup::SelectedUnsigned { .. }).then(|| self.scheduler.payment());
            let outcome = self.custody.advance(&owner, &request)?;
            if let AdvanceOutcome::Released { retained, .. } = &outcome {
                self.require_retained_output(&c.body().operation_id, retained)?;
            }
            return Ok(map_outcome(outcome));
        }
        let (_, manifest) = self.sync_manifest()?;
        if let KagemushaWalletEffectV1::Receive { credit_id, .. } = c.body().statement.effect
            && let Some(credit) = self.indexed_credit(&manifest, &credit_id)?
        {
            let original = c
                .body()
                .retained_inputs
                .iter()
                .find(|input| input.role == KagemushaWalletRetainedInputRoleV1::Payment)
                .ok_or(Error::Invalid("duplicate Payment original"))?;
            let payment = read_model_original(
                || KagemushaWalletPaymentV1::decode_canonical(&original.bytes, &self.scheme_id),
                Error::Invalid("G1 validation"),
            )?;
            let identity = valid(payment.digests())?;
            if credit.payment_digest != c.body().payment_digest
                || identity.payment != credit.payment_digest
                || identity.credit_id != credit_id
                || valid(payment.signed_request())?.body.amount != credit.amount
            {
                return Err(Error::CreditConflict);
            }
            let entry = self.step_entry(&manifest, credit.sequence)?;
            if entry.collected {
                let status = self.credit_status(&credit_id, &credit.payment_digest)?;
                return Ok(Completion::CreditStatus(archive::encode(&status)?));
            }
            return Ok(Completion::Complete(
                self.indexed_step(&manifest, credit.sequence)?
                    .output()
                    .clone(),
            ));
        }
        if released_receive {
            return Err(Error::WitnessLost("released Receive index"));
        }
        let _payment = if c.body().kind == KagemushaWalletOperationKindV1::ArchiveSent {
            let permit = archive_permit.ok_or(Error::Invalid(
                "Archive dispatch requires Native reservation",
            ))?;
            let target = permit.target();
            let (source, _, _) = self.selected_archive_head()?;
            permit.validate_for(&self.scheduler, &target.request_id, source)?;
            let (operation, capsule, kind) = self.prepared_output_mapping(&target.request_id)?;
            if operation != c.body().operation_id
                || capsule != c.custody_digest()
                || kind != KagemushaWalletOperationKindV1::ArchiveSent
                || c.body().predecessor_capsule_digest != source.capsule
                || c.body().statement.predecessor.value != source.head
            {
                return Err(ArchiveAdmissionErrorV1::InvalidResolution.into());
            }
            None
        } else {
            if archive_permit.is_some() {
                return Err(Error::Invalid("Archive permit operation"));
            }
            if c.body().kind == KagemushaWalletOperationKindV1::Bootstrap
                && matches!(self.status()?, SlotStatus::Enrollment(_))
            {
                self.scheduler.require_archive_clear()?;
            } else {
                self.require_fresh_work()?;
            }
            self.require_operation_authority(c.body().kind)?;
            Some(self.scheduler.payment())
        };
        // Design §5.3: a fresh transition checks this phone again before it commits. Retained
        // and duplicate outcomes above never depend on current capacity.
        self.require_runtime_capacity(NativeAdmissionPhaseV1::BeforeCommit)?;
        let predecessor = manifest
            .indexed
            .map(|sequence| self.indexed_step(&manifest, sequence))
            .transpose()?;
        let folded = match predecessor.as_ref() {
            Some(step) => self.read_fold(step)?.map(|fold| fold.record),
            None => None,
        };
        if send_class(c.body().kind) {
            let fold = folded.as_ref().ok_or(Error::FoldRequired)?;
            if c.body().predecessor_lineage() != Some(&fold.lineage) {
                return Err(Error::Invalid("recorded predecessor Ω"));
            }
        }
        let prepared = self.transition_preparation(&manifest, &frozen)?;
        let selected_source = if let Some(prepared) = &prepared {
            let previous = predecessor
                .as_ref()
                .ok_or(Error::WitnessLost("prepared predecessor"))?;
            if prepared.source != previous.capsule().custody_digest() {
                return Err(Error::WitnessLost("prepared transition source"));
            }
            Some(self.preparation_source_custody(
                &manifest,
                previous,
                c.body().kind,
                folded.as_ref(),
            )?)
        } else {
            None
        };
        let refresh = match c.body().statement.effect {
            KagemushaWalletEffectV1::RefreshPolicy { update_kind, .. } => Some(update_kind),
            _ => None,
        };
        let view = selected_source
            .as_ref()
            .map(|(source, state)| {
                PreparationCustodyV1::new(
                    &mut self.archive,
                    source,
                    state,
                    c.body().kind,
                    refresh,
                    crate::kagemusha_wallet_state_v1::preparation_custody::PreparationSelectionV1 {
                        issued: manifest.issued_requests,
                        anchors: manifest.direct_anchors,
                        epochs: manifest.finality_epochs,
                        blacklist: manifest.blacklist.clone(),
                    },
                )
            })
            .transpose()?;
        let mut context = TransitionCustodyV1::new(prepared, view)?;
        let advance_check = self.proofs.verify_transition(
            &frozen,
            predecessor.as_ref(),
            folded.as_ref(),
            &mut context,
        )?;
        let finished_custody = context.finish(&c.body().successor_state)?;
        let next_custody = if c.body().kind == KagemushaWalletOperationKindV1::Bootstrap {
            if predecessor.is_some() {
                return Err(Error::Invalid("bootstrap predecessor"));
            }
            let certificates = self.proofs.enrollment_certificates(&frozen.credential)?;
            Some(preparation_custody::SourceCustodyV1::bootstrap(
                &mut self.archive,
                &c.body().successor_state,
                &valid(frozen.credential.to_canonical_bytes())?,
                &certificates,
            )?)
        } else {
            finished_custody
        };
        let digest = c.custody_digest();
        if let Some(source) = next_custody {
            self.retain_source_custody(digest, &source)?;
        }
        self.archive
            .put(ArchiveKey::Capsule(digest), &archive::encode(&frozen)?)?;
        self.status()?;
        self.proofs.check_advance(advance_check)?;
        let outcome = map_outcome(self.custody.advance(&owner, &request)?);
        if matches!(outcome, Completion::Complete(_)) {
            self.sync_manifest()?;
        }
        drop(frozen);
        Ok(outcome)
    }

    /// Inspect source-selected Pending custody without taking payment priority.
    ///
    /// This is a current observation, not permission to recover a previously observed head.
    /// A caller must use [`Self::resume`], which rechecks custody after taking priority.
    ///
    /// # Errors
    /// Custody reconciliation, unavailable storage or an inconsistent wallet incarnation.
    pub fn has_pending_operation(&mut self) -> Result<bool, Error> {
        Ok(matches!(self.status()?, SlotStatus::Pending(_)))
    }

    /// Resume the source-selected operation using its frozen capsule; no new proof or inputs.
    /// A poll with no selected Pending operation leaves active and retained fold work alone.
    ///
    /// # Errors
    /// Missing frozen inputs are custody loss. Provider failures retain pending semantics.
    pub fn resume(&mut self) -> Result<Option<Completion>, Error> {
        if !self.has_pending_operation()? {
            return Ok(None);
        }
        let _payment = self.scheduler.payment();
        let status = self.status()?;
        let SlotStatus::Pending(marker) = &status else {
            return Ok(None);
        };
        let (sequence, operation, digest) = marker.head().ok_or(Error::NoHead)?;
        let frozen = self.frozen_any(digest)?;
        let body = frozen.capsule().body();
        if body.statement.sequence != sequence || body.operation_id != operation {
            return Err(Error::WitnessLost("selected recovery binding"));
        }
        // Reading the frozen original must not turn a stale selection into a fresh
        // Advance. The provider rechecks its own source under the exclusive lock.
        if self.status()? != status {
            return Err(Error::OperationConflict);
        }
        if self.selected_must_wait(body.kind)? {
            return Ok(Some(Completion::Pending));
        }
        let outcome = match frozen {
            released::RecordedTransitionV1::Ordinary(frozen) => {
                let owner = TransitionOwner::new(&frozen.credential);
                map_outcome(self.custody.advance(&owner, &frozen.request()?)?)
            }
            released::RecordedTransitionV1::Suffix(frozen) => {
                match self.custody.resume_suffix_selected(&frozen)? {
                    AdvanceOutcome::Released { .. } => {
                        self.sync_manifest()?;
                        // The named suffix flow must verify finish and publish its exact stages.
                        // Never transport a suffix Finalize frame through ordinary completion ABI.
                        Completion::Pending
                    }
                    AdvanceOutcome::Pending { .. } => Completion::Pending,
                    AdvanceOutcome::NotPerformed(reason) => Completion::NotPerformed(reason),
                    AdvanceOutcome::Archived(_) => Completion::Archived,
                    AdvanceOutcome::DeliveryDataLoss { .. } => Completion::DeliveryDataLoss,
                }
            }
        };
        if matches!(outcome, Completion::Complete(_)) {
            self.sync_manifest()?;
        }
        self.reconcile_archive_admission()?;
        Ok(Some(outcome))
    }
}

fn send_class(kind: KagemushaWalletOperationKindV1) -> bool {
    matches!(
        kind,
        KagemushaWalletOperationKindV1::Send
            | KagemushaWalletOperationKindV1::Unload
            | KagemushaWalletOperationKindV1::Retiring
    )
}

fn map_outcome(outcome: AdvanceOutcome<KagemushaWalletCompletionRecordV1>) -> Completion {
    match outcome {
        AdvanceOutcome::Released { retained, .. } => Completion::Complete(retained.record.output),
        AdvanceOutcome::Pending { .. } => Completion::Pending,
        AdvanceOutcome::NotPerformed(reason) => Completion::NotPerformed(reason),
        AdvanceOutcome::Archived(_) => Completion::Archived,
        AdvanceOutcome::DeliveryDataLoss { .. } => Completion::DeliveryDataLoss,
    }
}

#[cfg(test)]
mod tests;
