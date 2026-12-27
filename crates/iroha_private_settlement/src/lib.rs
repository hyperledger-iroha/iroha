//! The current full-World context transport requires all-ledger read authority; selected
//! bank permissions are insufficient. Scoped authenticated context reads remain unsupported.
//! One-call wallet preparation followed by the existing prepared settlement operation.
//! The existing workflow owns round identity and retries; immutable encrypted artifacts own
//! proof recovery. No plaintext witness is serialized by this operation.
use iroha::client::{
    AccountClient, AccountWorkflowContext, FilePrivateSettlementFinality,
    MAX_PRIVATE_SETTLEMENT_FINALITY_BYTES, NativeWorkerError,
    PRIVATE_SETTLEMENT_RESPONSE_MAX_BYTES_V1, PrivateSettlementError, PrivateSettlementLegEvidence,
    PrivateSettlementOperation, PrivateSettlementRecovery, PrivateSettlementRequest,
    PrivateSettlementResult, PrivateSettlementRunOptions, VerifiedPrivateSettlementOutcome,
    run_native_worker, validate_private_settlement_committee_endpoints_v1,
};
use iroha::workflow::{
    CommittedOutcome, Digest32, DispatchOutcome, DriverIdentityV1, RoundContext, RoundRecovery,
    RoundReport, RoundStatusReport, StepDescriptorV1, StepFailure, SystemWorkflowClock,
    TransactionIdentityV1, WorkflowAccount, WorkflowBindingV1, WorkflowDriver, WorkflowEngine,
    WorkflowError, WorkflowErrorCode, WorkflowFuture, WorkflowHandle, WorkflowId,
    WorkflowJournalV1, WorkflowLedger, WorkflowPlanV1, WorkflowProgressV1, WorkflowStorage,
    WorkflowStorageDurability, domain_digest, round_identity,
};
use iroha_core_privacy::privacy_engines::atomic_private_settlement::{
    AtomicPrivateSettlementAuthorizedWalletLegV1, AtomicPrivateSettlementPreparationErrorV1,
    AtomicPrivateSettlementPreparedLegV1, AtomicPrivateSettlementProvisionalLegInputV1,
    AtomicPrivateSettlementReservationInspectionV1, check_atomic_private_settlement_capsule_fit_v1,
    finalize_atomic_private_settlement_provisional_bundle_v1,
    inspect_atomic_private_settlement_authorized_leg_v1, prepare_atomic_private_settlement_leg_v1,
    verify_atomic_private_settlement_intent_v1,
};
use iroha_crypto::Hash;
use iroha_data_model::{
    asset::AssetDefinitionId,
    block::consensus::SumeragiRootScope,
    nexus::{
        PRIVATE_SETTLEMENT_MAX_RECEIPT_BYTES_V1, PrivateSettlementAbortReasonV1,
        PrivateSettlementAuditPolicyV1, PrivateSettlementCapsulePaddingV1,
        PrivateSettlementContextRequestV1, PrivateSettlementContextsProofV1,
        PrivateSettlementPoolGovernanceV1, PrivateSettlementPoolKeyV1,
        PrivateSettlementProofIntentV1,
    },
    sumeragi_finality::{
        FinalityError, FinalityReadError, SumeragiFinalityVerifier, VerifiedSumeragiBlock,
    },
};
use std::{
    num::NonZeroU64,
    sync::{Arc, Mutex},
};
use url::Url;

mod artifacts;
mod errors;
mod native_session;
pub use native_session::{
    NATIVE_PRIVATE_SETTLEMENT_DESCRIPTOR_MAX_BYTES, NATIVE_PRIVATE_SETTLEMENT_TERMINAL_ALLOWANCE,
    NativePrivateSettlementAdmission, NativePrivateSettlementCommand,
    NativePrivateSettlementCommandError, NativePrivateSettlementExportLease,
    NativePrivateSettlementHost, NativePrivateSettlementLimits, NativePrivateSettlementOriginals,
    NativePrivateSettlementOutcome, NativePrivateSettlementSessionError,
    NativePrivateSettlementSessionId, NativePrivateSettlementStatus, NativePrivateSettlementStores,
    NativePrivateSettlementTicket,
};
mod preparation;
mod wallet_reconciliation;
mod wallet_store;
pub use artifacts::FilePrivateSettlementArtifacts;
use artifacts::{Artifact, ArtifactKey};
use preparation::{NoPreparationEffects, PreparationDriver};
pub use wallet_reconciliation::PrivateSettlementReconciliationPending;
pub use wallet_store::{
    FilePrivateSettlementWallet, MAX_PRIVATE_SETTLEMENT_WALLET_BYTES, PrivateSettlementReceiveKey,
    PrivateSettlementWalletCursor, PrivateSettlementWalletStorageError,
};

/// Independently chosen private business terms; never copied to the workflow journal.
/// These are checked against the wallet's original signed authorization before proving.
#[derive(Clone)]
pub struct PrivateSettlementBusinessTerms {
    /// Exact governed asset selected by the customer.
    pub asset: AssetDefinitionId,
    /// Authorized input owner.
    pub payer: iroha_data_model::account::AccountId,
    /// Authorized settlement recipient.
    pub recipient: iroha_data_model::account::AccountId,
    /// Positive exact atomic amount.
    pub amount: u128,
    /// Exact private sponsor reimbursement (zero on non-designated legs).
    pub reimbursement: u128,
    /// Exact bounded business reference/memo, retained only by the caller.
    pub memo: Vec<u8>,
}
impl std::fmt::Debug for PrivateSettlementBusinessTerms {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("PrivateSettlementBusinessTerms(<restricted>)")
    }
}
/// Original governed restricted openings. Secret-bearing Model values keep their existing
/// redacted Debug and zeroizing discard behavior.
pub struct PrivateSettlementRestrictedOpening {
    /// Exact governed pool-to-asset opening.
    pub governance: PrivateSettlementPoolGovernanceV1,
    /// Exact active governed auditor policy.
    pub policy: PrivateSettlementAuditPolicyV1,
}
/// Cause of a deterministic one-call preflight refusal before any round binding.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PrivateSettlementPreflightRefusalCause {
    /// The original selected cut's governed mask excludes the capsule class that the leg's
    /// authenticated audit policy fixes.
    ExcludedClass,
    /// The leg's exact original authorization does not fit the capsule class that its
    /// authenticated audit policy fixes.
    CapsuleFit,
}
impl PrivateSettlementPreflightRefusalCause {
    const fn tag(self) -> u8 {
        match self {
            Self::ExcludedClass => 0,
            Self::CapsuleFit => 1,
        }
    }
}
/// The deterministic preflight refusal that a wallet re-established on its own reopened
/// originals with [`PrivateSettlementWithdrawal::decide`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PrivateSettlementWithdrawalDecision {
    cause: PrivateSettlementPreflightRefusalCause,
    failing_ordinal: u8,
    class: PrivateSettlementCapsulePaddingV1,
}
impl PrivateSettlementWithdrawalDecision {
    /// Why the first pass refuses.
    #[must_use]
    pub const fn cause(&self) -> PrivateSettlementPreflightRefusalCause {
        self.cause
    }
    /// The first leg, in the first pass's order, that refuses.
    #[must_use]
    pub const fn failing_ordinal(&self) -> u8 {
        self.failing_ordinal
    }
    /// The capsule class that the failing leg's authenticated policy fixes.
    #[must_use]
    pub const fn class(&self) -> PrivateSettlementCapsulePaddingV1 {
        self.class
    }
}
/// Receipt of a completed withdrawal of never-bound staged originals.
///
/// It records the decision and a disposition digest binding the request digest, the round,
/// the original selected contexts, the decision and the ordered identities of the withdrawn
/// originals. It carries no terms, opening or byte count, cannot be constructed by a caller
/// and authorizes nothing: no API accepts it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PrivateSettlementWithdrawalReceipt {
    round: Digest32,
    decision: PrivateSettlementWithdrawalDecision,
    disposition: Digest32,
}
impl PrivateSettlementWithdrawalReceipt {
    /// The journaled round of the refused request; no wallet reservation was bound to it.
    #[must_use]
    pub const fn round(&self) -> Digest32 {
        self.round
    }
    /// The re-established refusal.
    #[must_use]
    pub const fn decision(&self) -> PrivateSettlementWithdrawalDecision {
        self.decision
    }
    /// Digest of the whole disposition, recorded with every withdrawn original.
    #[must_use]
    pub const fn disposition(&self) -> Digest32 {
        self.disposition
    }
}
/// One live withdrawal invocation of [`OneCallPrivateSettlementOperation::withdraw_refused`].
///
/// It exists only inside the original native worker that holds the round's proof lease,
/// after the journal, the original selected cut, the durable selected context and every empty
/// prepared-artifact slot were checked, and it borrows that worker's verified contexts: a
/// caller can neither construct, clone nor keep one. It grants no release by itself. A wallet
/// obtains a fresh receipt only from [`Self::decide`] over its own complete reopened
/// originals, and recognizes its own earlier complete withdrawal only with [`Self::replay`].
pub struct PrivateSettlementWithdrawal<'a> {
    request_digest: Digest32,
    intent: &'a PrivateSettlementProofIntentV1,
    terms: &'a [PrivateSettlementBusinessTerms],
    round: Digest32,
    context_digest: Digest32,
    contexts: &'a [iroha_data_model::nexus::VerifiedPrivateSettlementContextV1<'a>],
}
impl<'a> PrivateSettlementWithdrawal<'a> {
    pub(crate) fn new(
        request: &'a OneCallPrivateSettlementRequest,
        round: Digest32,
        context_digest: Digest32,
        contexts: &'a [iroha_data_model::nexus::VerifiedPrivateSettlementContextV1<'a>],
    ) -> Self {
        Self {
            request_digest: request.0.digest,
            intent: request.intent(),
            terms: &request.0.terms,
            round,
            context_digest,
            contexts,
        }
    }
    // Wallet-store tests: an invocation without verified contexts, so `decide` refuses. Only
    // whole-intent checks that come before the decision and `replay` are reachable with it.
    #[cfg(test)]
    pub(crate) fn for_store_tests(
        request_digest: Digest32,
        intent: &'a PrivateSettlementProofIntentV1,
        terms: &'a [PrivateSettlementBusinessTerms],
        round: Digest32,
        context_digest: Digest32,
    ) -> Self {
        Self {
            request_digest,
            intent,
            terms,
            round,
            context_digest,
            contexts: &[],
        }
    }
    /// The refused request's public intent.
    #[must_use]
    pub const fn intent(&self) -> &PrivateSettlementProofIntentV1 {
        self.intent
    }
    /// The refused request's business terms, one per leg in leg order.
    #[must_use]
    pub const fn terms(&self) -> &[PrivateSettlementBusinessTerms] {
        self.terms
    }
    /// The journaled round of the refused request.
    #[must_use]
    pub const fn round(&self) -> Digest32 {
        self.round
    }
    /// Re-establish the first pass's deterministic refusal on the caller's own complete
    /// reopened originals and issue the receipt of their withdrawal.
    ///
    /// `originals` holds one `(opening, authorization, identity)` per leg in leg order; the
    /// identity is the store's stable digest of that original, which the receipt binds. Every
    /// leg's governed opening is authenticated against that leg's verified selected context, its
    /// authorization against the business terms, the intent and the ordinal, and its exact
    /// audit-plaintext length is recomputed from the authorization itself. Every leg's mask is
    /// checked before any fit: the decision is the first leg whose authenticated class the cut's
    /// mask excludes; if none is excluded, the first leg whose recomputed length does not fit
    /// its class. The caller may publish the release only after this returns, and returns the
    /// receipt only after that publication.
    /// # Errors
    /// A wrong leg count, any failed authentication, or `Binding` when every leg is admitted
    /// and fits: then nothing may be released.
    pub fn decide(
        &self,
        originals: &[(
            &PrivateSettlementRestrictedOpening,
            &AtomicPrivateSettlementAuthorizedWalletLegV1,
            Digest32,
        )],
    ) -> std::result::Result<PrivateSettlementWithdrawalReceipt, OneCallPrivateSettlementError>
    {
        let count = self.intent.legs.len();
        if originals.len() != count || self.terms.len() != count || self.contexts.len() != count {
            return Err(OneCallPrivateSettlementError::Binding);
        }
        let mut excluded = None;
        let mut sized = Vec::with_capacity(count);
        for (index, (opening, authorized, _)) in originals.iter().enumerate() {
            let ordinal = self.intent.legs[index].ordinal;
            let terms = &self.terms[index];
            let context = &self.contexts[index];
            context.verify_openings(
                &opening.governance,
                &opening.policy,
                &terms.asset,
                opening.governance.body.asset_binding_salt,
                self.intent.expiry_height,
            )?;
            wallet_store::check_terms(terms, authorized.plaintext())?;
            let inspection = inspect_atomic_private_settlement_authorized_leg_v1(
                self.intent,
                ordinal,
                authorized,
            )?;
            let class = opening.policy.body.capsule_padding;
            if excluded.is_none() && !context.admission_limits().permits_padding(class) {
                excluded = Some((ordinal, class));
            }
            sized.push((ordinal, class, inspection.plaintext_bytes));
        }
        let identities = originals
            .iter()
            .map(|(_, _, identity)| *identity)
            .collect::<Vec<_>>();
        if let Some((failing_ordinal, class)) = excluded {
            return self.issue(
                PrivateSettlementWithdrawalDecision {
                    cause: PrivateSettlementPreflightRefusalCause::ExcludedClass,
                    failing_ordinal,
                    class,
                },
                &identities,
            );
        }
        for (failing_ordinal, class, bytes) in sized {
            if check_atomic_private_settlement_capsule_fit_v1(failing_ordinal, class, bytes)
                .is_err()
            {
                return self.issue(
                    PrivateSettlementWithdrawalDecision {
                        cause: PrivateSettlementPreflightRefusalCause::CapsuleFit,
                        failing_ordinal,
                        class,
                    },
                    &identities,
                );
            }
        }
        Err(OneCallPrivateSettlementError::Binding)
    }
    // The receipt of `decision` over the ordered identities of the withdrawn originals.
    fn issue(
        &self,
        decision: PrivateSettlementWithdrawalDecision,
        originals: &[Digest32],
    ) -> std::result::Result<PrivateSettlementWithdrawalReceipt, OneCallPrivateSettlementError>
    {
        if originals.len() != self.intent.legs.len()
            || !self
                .intent
                .legs
                .iter()
                .any(|leg| leg.ordinal == decision.failing_ordinal)
        {
            return Err(OneCallPrivateSettlementError::Binding);
        }
        let ordered = originals.concat();
        let disposition = domain_digest(
            b"iroha:private-settlement:withdrawal-disposition:v1\0",
            &[
                &self.request_digest,
                &self.round,
                &self.context_digest,
                &[decision.cause.tag(), decision.failing_ordinal],
                &norito::encode_canonical(&decision.class)?,
                &ordered,
            ],
        );
        Ok(PrivateSettlementWithdrawalReceipt {
            round: self.round,
            decision,
            disposition,
        })
    }
    /// Recognize a complete earlier withdrawal of exactly this invocation from the redacted
    /// parts of its receipt, as recorded identically with every withdrawn original, and the
    /// ordered identities of those originals, one per leg in leg order; return the same receipt.
    ///
    /// A store calls it only with parts read from its own authenticated custody under its
    /// exclusive lock, before reopening anything and without publishing.
    /// # Errors
    /// `Binding` when the identities are not one per leg, the failing ordinal is not a leg of
    /// the intent, or the recorded disposition is not this invocation's, such as another
    /// request's, another round's or another cut's withdrawal of the same intent.
    pub fn replay(
        &self,
        cause: PrivateSettlementPreflightRefusalCause,
        failing_ordinal: u8,
        class: PrivateSettlementCapsulePaddingV1,
        disposition: Digest32,
        originals: &[Digest32],
    ) -> std::result::Result<PrivateSettlementWithdrawalReceipt, OneCallPrivateSettlementError>
    {
        let receipt = self.issue(
            PrivateSettlementWithdrawalDecision {
                cause,
                failing_ordinal,
                class,
            },
            originals,
        )?;
        if receipt.disposition != disposition {
            return Err(OneCallPrivateSettlementError::Binding);
        }
        Ok(receipt)
    }
}
/// Untrusted context transport. Implementations enforce the existing bounded canonical
/// context-response decoder; neither endpoint identity nor status grants state authority.
pub trait PrivateSettlementContextSource: Send + Sync {
    /// Fetch all selected public originals atomically from one current cut, without wallet material.
    /// # Errors
    /// Invalid height or selectors, unavailable source, or a response that fails bounded decoding.
    fn fetch(
        &self,
        height: u64,
        selectors: PrivateSettlementContextRequestV1,
    ) -> WorkflowFuture<
        '_,
        std::result::Result<PrivateSettlementContextsProofV1, OneCallPrivateSettlementError>,
    >;
}
impl PrivateSettlementContextSource for AccountClient {
    fn fetch(
        &self,
        height: u64,
        selectors: PrivateSettlementContextRequestV1,
    ) -> WorkflowFuture<
        '_,
        std::result::Result<PrivateSettlementContextsProofV1, OneCallPrivateSettlementError>,
    > {
        Box::pin(async move {
            self.get_private_settlement_context_async(
                NonZeroU64::new(height).ok_or(OneCallPrivateSettlementError::Binding)?,
                selectors,
            )
            .await
            .map_err(OneCallPrivateSettlementError::Provider)
        })
    }
}
/// Public context originals that this wallet has already read, for the same cut and pools.
///
/// A wallet reads the selected cut to scan its pools and choose notes. Its authorizations then
/// name that height. Torii serves only the current cut, so an operation that reads the same cut
/// again is refused as soon as any other block commits. This source returns the first read
/// instead and makes no request.
///
/// It grants no authority. The operation verifies these originals against its own certified
/// block, exactly as it verifies a response, before it opens the wallet or stores them.
pub struct RetainedPrivateSettlementContexts {
    height: u64,
    selectors: PrivateSettlementContextRequestV1,
    originals: PrivateSettlementContextsProofV1,
}
impl RetainedPrivateSettlementContexts {
    /// Keep `originals` as the response to `selectors` at `height`.
    #[must_use]
    pub fn new(
        height: u64,
        selectors: PrivateSettlementContextRequestV1,
        originals: PrivateSettlementContextsProofV1,
    ) -> Self {
        Self {
            height,
            selectors,
            originals,
        }
    }
}
impl PrivateSettlementContextSource for RetainedPrivateSettlementContexts {
    /// Return the retained originals.
    /// # Errors
    /// `Binding` for another height, other pools or another pool order.
    fn fetch(
        &self,
        height: u64,
        selectors: PrivateSettlementContextRequestV1,
    ) -> WorkflowFuture<
        '_,
        std::result::Result<PrivateSettlementContextsProofV1, OneCallPrivateSettlementError>,
    > {
        Box::pin(async move {
            if height != self.height || selectors != self.selectors {
                return Err(OneCallPrivateSettlementError::Binding);
            }
            Ok(self.originals.clone())
        })
    }
}
/// Wallet-owned durable reservation, secret custody and verified terminal reconciliation.
///
/// `round` and `leg` identify one original reservation. A resumed call must reopen the same
/// reserved notes and authorizations, never silently choose different inputs. Implementations
/// may use their existing wallet storage; this operation never encodes these returned witnesses.
/// Prepare and Run open policies, size the original authorizations and reserve inputs. Run,
/// Abort and Recover reconcile an independently verified terminal outcome of the original
/// payment, without granting new reservation or signing authority.
pub trait PrivateSettlementWallet: Send + Sync {
    /// Reopen exact restricted governed openings for the independent asset selection.
    /// # Errors
    /// Unavailable original custody, denied access, or no opening for the selected intent leg
    /// and independently chosen business terms.
    fn open_policy(
        &self,
        intent: &PrivateSettlementProofIntentV1,
        leg: u8,
        terms: &PrivateSettlementBusinessTerms,
    ) -> std::result::Result<PrivateSettlementRestrictedOpening, OneCallPrivateSettlementError>;
    /// Size the original authorization that [`Self::reserve_or_reopen`] would return, exactly
    /// and without effects.
    ///
    /// Sizing reads the wallet. Return the native non-witness inspection
    /// (`inspect_atomic_private_settlement_authorized_leg_v1`) of the original authorized
    /// selection for this round, intent leg and business terms; its `plaintext_bytes` is the
    /// exact canonical length the leg seals. Reserve nothing, bind no round, publish nothing and
    /// prove nothing. Prepare and Run call this for every leg that still needs preparation
    /// before the first reservation, once every leg's authenticated policy class has passed the
    /// governed mask, and refuse the whole call if any leg does not fit its governed capsule
    /// class. Under the same round lease they recompute the inspection from the
    /// authorization actually reserved and refuse any difference before proving.
    /// # Errors
    /// Missing authorization, an original bound to another round or already completed,
    /// unavailable custody, or changed terms.
    fn preflight_authorized(
        &self,
        round: Digest32,
        intent: &PrivateSettlementProofIntentV1,
        leg: u8,
        terms: &PrivateSettlementBusinessTerms,
    ) -> std::result::Result<
        AtomicPrivateSettlementReservationInspectionV1,
        OneCallPrivateSettlementError,
    >;
    /// Reserve or reopen the original explicitly authorized wallet inputs and output views.
    /// Called under a durable original round lease retained until native proof work exits.
    /// # Errors
    /// Missing authorization, unavailable durable custody, or a conflict with the original
    /// reservation bound to this round, intent leg and business terms.
    fn reserve_or_reopen(
        &self,
        round: Digest32,
        intent: &PrivateSettlementProofIntentV1,
        leg: u8,
        terms: &PrivateSettlementBusinessTerms,
    ) -> std::result::Result<
        AtomicPrivateSettlementAuthorizedWalletLegV1,
        OneCallPrivateSettlementError,
    >;
    /// Reconcile every original leg only after settlement or Abort execution has been independently verified.
    /// The original prepared statements and outcome bind every reservation. Settlement consumes inputs;
    /// a successful Abort releases them and permanently closes that original intent.
    /// Called on the original bounded native worker with its durable round lease. An exact
    /// repeat must be safe after an uncertain local publication; no new inputs may be chosen.
    /// # Errors
    /// Original custody/binding/publication failure. The operation preserves the successful
    /// outcome and carrier progress in [`PrivateSettlementReconciliationPending`].
    fn reconcile_verified(
        &self,
        round: Digest32,
        prepared: &PrivateSettlementRequest,
        outcome: &VerifiedPrivateSettlementOutcome,
    ) -> std::result::Result<(), OneCallPrivateSettlementError>;
    /// Withdraw the never-bound staged originals of exactly the refused intent, or recognize
    /// this invocation's own complete earlier withdrawal.
    ///
    /// Only [`OneCallPrivateSettlementOperation::withdraw_refused`] supplies `withdrawal`, on
    /// the original bounded native worker under the round's proof lease. There is no default
    /// implementation; a store that cannot withdraw must refuse. Under the wallet's own
    /// exclusive custody lock, and without releasing it in between, an implementation must:
    /// find a record for every ordinal of the intent; if every record is a matching marker of an
    /// earlier withdrawal, return [`PrivateSettlementWithdrawal::replay`]'s receipt without
    /// publishing; otherwise require every record to be a staged original never bound to a
    /// round nor handed out, reopen all of them from its own authenticated material, obtain the
    /// decision only from [`PrivateSettlementWithdrawal::decide`] over that material, and
    /// atomically publish the release of exactly those input exclusions together with markers
    /// that retain the receipt's redacted parts and forbid staging, opening, sizing or reserving
    /// the intent again. Any other state (missing, mixed, bound, consumed, aborted, differently
    /// withdrawn or unreadable records) releases nothing. A retry after an uncertain local
    /// publication must end in the same disposition.
    /// # Errors
    /// Any state other than the two above, failed reauthentication, a first pass that does
    /// not refuse, unavailable custody or publication failure.
    fn withdraw_refused(
        &self,
        withdrawal: &PrivateSettlementWithdrawal<'_>,
    ) -> std::result::Result<PrivateSettlementWithdrawalReceipt, OneCallPrivateSettlementError>;
}
/// Immutable caller request. Private terms are held in memory; only its domain-separated
/// digest and public round/certificate metadata enter the existing journal.
#[derive(Clone)]
pub struct OneCallPrivateSettlementRequest(Arc<Request>);
struct Request {
    account_batch: Option<iroha_data_model::nexus::account_bridge::PrivateSettlementAccountBatchV1>,
    intent: PrivateSettlementProofIntentV1,
    terms: Vec<PrivateSettlementBusinessTerms>,
    schema: Hash,
    schemas: Vec<Hash>,
    minimum_context_time_ms: u64,
    endpoints: Vec<Vec<Url>>,
    retention_height: u64,
    max_carrier_bytes: u64,
    max_artifact_bytes: usize,
    max_total_artifact_bytes: usize,
    // Immutable pre-family request identity, retained so an exact pin resumes old journals.
    exact_schema_digest: Digest32,
    digest: Digest32,
}
impl OneCallPrivateSettlementRequest {
    /// Bind selected intent, independently chosen private terms and trust schema.
    /// Local byte limits may change when reopening the same original pending operation.
    ///
    /// The original context height is part of `intent`; Prepare and Run fetch and authenticate it.
    /// `minimum_context_time_ms` is an explicit caller freshness floor, not a latest-status
    /// assertion. Local byte limits do not replace the protocol's fixed proof/carrier limits.
    /// The request names no audit capsule class: each leg's governed audit policy revision fixes
    /// it, and the selected cut commits that policy's digest. Before opening the wallet for any
    /// leg, preparation checks the signed retention height against expiry plus the authenticated
    /// sidecar retention window. Checking the padding class reads the authorized policy; exact
    /// sizing may also read the staged wallet authorization.
    /// # Errors
    /// Invalid intent, shape, zero/oversized local budgets or mismatched reimbursement scope.
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        intent: PrivateSettlementProofIntentV1,
        terms: Vec<PrivateSettlementBusinessTerms>,
        schema: Hash,
        minimum_context_time_ms: u64,
        endpoints: Vec<Vec<Url>>,
        retention_height: u64,
        max_carrier_bytes: u64,
        max_artifact_bytes: usize,
        max_total_artifact_bytes: usize,
    ) -> std::result::Result<Self, OneCallPrivateSettlementError> {
        intent
            .validate()
            .map_err(|_| OneCallPrivateSettlementError::Binding)?;
        if retention_height < intent.expiry_height {
            return Err(OneCallPrivateSettlementError::RetentionPolicy);
        }
        if intent.authority_context_height < 2
            || terms.len() != intent.legs.len()
            || endpoints.len() != terms.len()
            || max_carrier_bytes == 0
            || max_carrier_bytes > PRIVATE_SETTLEMENT_MAX_RECEIPT_BYTES_V1 as u64
            || max_artifact_bytes == 0
            || max_artifact_bytes > PRIVATE_SETTLEMENT_RESPONSE_MAX_BYTES_V1
            || max_total_artifact_bytes < max_artifact_bytes
            || terms.iter().enumerate().any(|(i, t)| {
                t.amount == 0
                    || t.memo.len()
                        > iroha_data_model::nexus::PRIVATE_SETTLEMENT_MAX_AUDIT_MEMO_BYTES_V1
                    || (t.reimbursement != 0)
                        != (i == usize::from(intent.reimbursement_leg_ordinal))
            })
        {
            return Err(OneCallPrivateSettlementError::Binding);
        }
        for row in &endpoints {
            validate_private_settlement_committee_endpoints_v1(row)
                .map_err(OneCallPrivateSettlementError::Provider)?;
        }
        // Canonical restricted terms are hashed in memory and wiped, never persisted as a journal.
        let business = terms
            .iter()
            .map(|t| {
                (
                    t.asset.clone(),
                    t.payer.clone(),
                    t.recipient.clone(),
                    t.amount,
                    t.reimbursement,
                    domain_digest(b"iroha:private-settlement:business-memo:v1\0", &[&t.memo]),
                )
            })
            .collect::<Vec<_>>();
        let encoded = zeroize::Zeroizing::new(norito::encode_canonical(&(
            intent.clone(),
            business,
            schema,
            minimum_context_time_ms,
            retention_height,
        ))?);
        let digest = domain_digest(
            b"iroha:private-settlement:one-call-request:v1\0",
            &[&encoded],
        );
        Self(Arc::new(Request {
            account_batch: None,
            intent,
            terms,
            schema,
            schemas: vec![schema],
            minimum_context_time_ms,
            endpoints,
            retention_height,
            max_carrier_bytes,
            max_artifact_bytes,
            max_total_artifact_bytes,
            exact_schema_digest: digest,
            digest,
        }))
        .with_world_schemas(
            iroha_data_model::sumeragi_finality::native_world_schemas_for_anchor_v1(schema),
        )
    }
    /// Attach the independently ordered ordinary-account debits and credits before preparing the payment.
    /// The request and the durable workflow bind the complete signed plan.
    ///
    /// # Errors
    /// Rejects a repeated selection, a shared request, a different network or an invalid plan.
    pub fn with_account_batch(
        mut self,
        batch: iroha_data_model::nexus::account_bridge::PrivateSettlementAccountBatchV1,
    ) -> std::result::Result<Self, OneCallPrivateSettlementError> {
        let request = Arc::get_mut(&mut self.0).ok_or(OneCallPrivateSettlementError::Binding)?;
        if request.account_batch.is_some() || batch.network_id != request.intent.network_id {
            return Err(OneCallPrivateSettlementError::Binding);
        }
        let authorized = batch
            .authorization_for_pools(
                request
                    .intent
                    .legs
                    .iter()
                    .map(|leg| (leg.route, leg.pool_id)),
            )
            .map_err(|_| OneCallPrivateSettlementError::Binding)?;
        request.exact_schema_digest = domain_digest(
            b"iroha:private-settlement:one-call-account-request:v1\0",
            &[&request.exact_schema_digest, &authorized],
        );
        let schemas = std::mem::take(&mut request.schemas);
        request.account_batch = Some(batch);
        self.with_world_schemas(schemas)
    }
    /// Bind an independently qualified schema family before sharing the request.
    /// The constructor expands known native anchors by default; pass `vec![anchor]` here
    /// to opt into an exact schema pin. Foreign anchors remain exact by default.
    /// Each proof still authenticates its selected schema against its certified height.
    /// An exact single-schema pin retains the original SDK digest. An expanded policy binds
    /// the sorted, deduplicated family to that original digest under its own schema-set
    /// domain, independently of setter order/history.
    /// # Errors
    /// Empty/oversized family, missing original anchor, or an already shared request.
    pub fn with_world_schemas(
        mut self,
        mut schemas: Vec<Hash>,
    ) -> std::result::Result<Self, OneCallPrivateSettlementError> {
        schemas.sort_unstable();
        schemas.dedup();
        if schemas.is_empty() || schemas.len() > 64 || !schemas.contains(&self.0.schema) {
            return Err(OneCallPrivateSettlementError::Binding);
        }
        if schemas == self.0.schemas {
            return Ok(self);
        }
        let request = Arc::get_mut(&mut self.0).ok_or(OneCallPrivateSettlementError::Binding)?;
        request.digest = if schemas == [request.schema] {
            request.exact_schema_digest
        } else {
            let encoded =
                norito::encode_canonical(&(request.exact_schema_digest, schemas.clone()))?;
            // The expanded form has its own domain (CX1az Q2): the exact request and the
            // schema-set binding are distinct identities independently of tuple schema hashes.
            domain_digest(
                b"iroha:private-settlement:one-call-request-schema-set:v1\0",
                &[&encoded],
            )
        };
        request.schemas = schemas;
        Ok(self)
    }
    /// Exact public intent available for review before invoking the wallet.
    pub fn intent(&self) -> &PrivateSettlementProofIntentV1 {
        &self.0.intent
    }
    fn plan(&self) -> WorkflowPlanV1 {
        WorkflowPlanV1 {
            kind: iroha::workflow::WorkflowKindV1::PrivateSettlement,
            instance: hex::encode(self.intent().bundle_id.as_ref()),
            driver: preparation::driver_identity(),
            request_context_digest: self.0.digest,
            steps: vec![
                StepDescriptorV1::offchain_round("native_prepare", self.0.digest, true, 0, 1)
                    .with_max_transcript_bytes(16 * 1024),
            ],
        }
    }
}
impl std::fmt::Debug for OneCallPrivateSettlementRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OneCallPrivateSettlementRequest")
            .field("bundle_id", &self.intent().bundle_id)
            .finish_non_exhaustive()
    }
}
/// Closed local failures. Provider diagnostics and secret inputs are never written to journals.
#[derive(Debug, thiserror::Error)]
pub enum OneCallPrivateSettlementError {
    /// Original user intent, source, opening or persisted artifact was substituted.
    #[error("private one-call binding differs")]
    Binding,
    /// The requested sidecar retention height cannot equal expiry plus the governed window.
    #[error("private one-call retention height differs from the governed window")]
    RetentionPolicy,
    /// Local proof/custody capacity is unavailable; no ledger verdict is inferred.
    #[error("private one-call local capacity unavailable")]
    Capacity,
    /// Original admitted native worker lifecycle failure, retaining its typed local cause.
    #[error(transparent)]
    Worker(#[from] NativeWorkerError),
    /// Preparation remains incomplete; Prepare or Run may continue the original round.
    #[error("private one-call preparation pending")]
    Pending,
    /// Exact original journal/custody failure.
    #[error(transparent)]
    Workflow(#[from] WorkflowError),
    /// Original file/custody owner failure; no file is deleted or repaired automatically.
    #[error("private one-call artifact custody unavailable")]
    Storage(#[source] std::io::Error),
    /// Existing finality verifier refused the untrusted evidence.
    #[error(transparent)]
    Finality(#[from] FinalityError),
    /// Original resource or authentication refusal from the finality evidence reader.
    #[error(transparent)]
    FinalityRead(#[from] FinalityReadError),
    /// Existing native proof preparation failure.
    #[error(transparent)]
    Preparation(#[from] AtomicPrivateSettlementPreparationErrorV1),
    /// Original untrusted-source/wallet provider error, kept outside durable diagnostics.
    #[error("private one-call source or wallet unavailable")]
    Provider(#[source] eyre::Report),
    /// Original built-in software wallet custody refusal.
    #[error(transparent)]
    WalletCustody(#[from] PrivateSettlementWalletStorageError),
    /// Settlement or Abort is verified; only original local wallet reconciliation remains.
    #[error(transparent)]
    ReconciliationPending(Box<PrivateSettlementReconciliationPending>),
    /// Canonical artifact/intent encoding failed.
    #[error(transparent)]
    Encoding(#[from] norito::Error),
    /// Existing prepared operation returned its original typed error.
    #[error(transparent)]
    Settlement(#[from] PrivateSettlementError),
}
/// Async one-call operation: acquire/authenticate context, reserve/prove/self-verify, persist
/// encrypted prepared artifacts, then use the existing certify/upload/Register/Finalize owner.
///
/// Reopen with the same request, durable stores and independently pinned verifier. Recovery
/// reauthenticates the original selected cut and verifies stored proofs; decoded completion
/// never creates a verified settlement receipt. Each public call that reaches a prepared
/// settlement phase (`run`, `abort`, and a `recover` past preparation) opens the prepared
/// operation anew; all of them share this operation's [`PrivateSettlementLegEvidence`], so such
/// a call reuses the leg certificates an earlier one of this live operation accepted as
/// complete for a current round. `id`, `prepare` and `prepared_request` open none.
pub struct OneCallPrivateSettlementOperation {
    account: AccountClient,
    storage: Arc<dyn WorkflowStorage>,
    handle: WorkflowHandle,
    driver: Arc<PreparationDriver>,
    evidence: PrivateSettlementLegEvidence,
    call: tokio::sync::Mutex<()>,
}
impl OneCallPrivateSettlementOperation {
    /// Construct one-call preparation using this account's bounded native context transport.
    /// Restricted policy openings and original witness custody remain with the supplied wallet.
    /// # Errors
    /// Wrong original trust/intent binding, volatile journal storage or invalid local bounds.
    pub fn new(
        account: AccountClient,
        request: OneCallPrivateSettlementRequest,
        storage: Arc<dyn WorkflowStorage>,
        artifacts: Arc<FilePrivateSettlementArtifacts>,
        wallet: Arc<dyn PrivateSettlementWallet>,
        verifier: SumeragiFinalityVerifier,
    ) -> std::result::Result<OneCallPrivateSettlementOperation, OneCallPrivateSettlementError> {
        Self::with_source(
            account.clone(),
            request,
            storage,
            artifacts,
            Arc::new(account),
            wallet,
            verifier,
        )
    }
    /// Construct a durable one-call confidential settlement with explicit wallet and source custody.
    /// # Errors
    /// Volatile storage, foreign sponsor/network/root/schema or malformed bound workflow.
    pub fn with_source(
        account: AccountClient,
        request: OneCallPrivateSettlementRequest,
        storage: Arc<dyn WorkflowStorage>,
        artifacts: Arc<FilePrivateSettlementArtifacts>,
        source: Arc<dyn PrivateSettlementContextSource>,
        wallet: Arc<dyn PrivateSettlementWallet>,
        verifier: SumeragiFinalityVerifier,
    ) -> std::result::Result<OneCallPrivateSettlementOperation, OneCallPrivateSettlementError> {
        if storage.durability() != WorkflowStorageDurability::Durable
            || account.authority() != request.intent().sponsor()
            || account.network_id() != &request.intent().network_id
            || verifier.initial_epoch().network_id != request.intent().network_id
            || verifier.root_scope() != SumeragiRootScope::Global
            || verifier.chain_id() != account.chain_id().as_ref()
        {
            return Err(OneCallPrivateSettlementError::Binding);
        }
        let context = Arc::new(
            AccountWorkflowContext::new(account.clone()).map_err(PrivateSettlementError::from)?,
        );
        let no_effects = Arc::new(NoPreparationEffects(context.binding()));
        let handle = WorkflowEngine::new(
            storage.clone(),
            no_effects.clone(),
            no_effects,
            Arc::new(SystemWorkflowClock::new()),
        )
        .workflow(request.plan())?;
        let driver = Arc::new(PreparationDriver::new(
            account.clone(),
            request,
            storage.clone(),
            artifacts,
            source,
            wallet,
            verifier,
        ));
        Ok(OneCallPrivateSettlementOperation {
            account,
            storage,
            handle,
            driver,
            evidence: PrivateSettlementLegEvidence::default(),
            call: tokio::sync::Mutex::new(()),
        })
    }
}
impl OneCallPrivateSettlementOperation {
    /// Existing workflow identity of the original preparation round.
    pub fn id(&self) -> WorkflowId {
        self.handle.id()
    }
    /// Prepare or resume the original confidential payment without submitting transactions.
    ///
    /// This explicitly authorizes original context acquisition, wallet reservation and native
    /// proving. It durably retains the same encrypted originals used by [`Self::run`], then
    /// returns their validated prepared form. It does not upload material, request committee
    /// certification, sign or dispatch a settlement carrier, or release reserved inputs.
    /// A prepared request is not a successful settlement receipt.
    /// # Errors
    /// Original capacity, custody, wallet, proof or authenticated-context failure.
    pub async fn prepare(
        &self,
        options: &PrivateSettlementRunOptions,
    ) -> std::result::Result<PrivateSettlementRequest, OneCallPrivateSettlementError> {
        let _call = self.call.lock().await;
        let (request, _) = self.prepare_original_locked(options).await?;
        Ok(request)
    }

    // The caller holds the existing operation mutex. Both public actions use this sole
    // original preparation workflow and one read allowance; run does not renew it at handoff.
    async fn prepare_original_locked(
        &self,
        options: &PrivateSettlementRunOptions,
    ) -> std::result::Result<
        (PrivateSettlementRequest, Option<WorkflowJournalV1>),
        OneCallPrivateSettlementError,
    > {
        self.driver
            .begin_call(usize::from(options.max_finality_proof_reads))?;
        let result = self
            .handle
            .run(self.driver.as_ref(), &options.workflow)
            .await;
        if let Some(error) = self.driver.take_error()? {
            return Err(error);
        }
        result?;
        let journal = self.handle.journal_snapshot()?;
        let request = self.driver.recovered_request(journal.as_ref()).await?;
        Ok((request, journal))
    }

    /// Release the never-bound staged inputs of an original that preparation refused
    /// deterministically before any round binding, or return the receipt of that release if it
    /// already completed.
    ///
    /// Use it after [`Self::prepare`] or [`Self::run`] refused because the original selected
    /// cut's governed mask excludes a leg's capsule class or a leg does not fit its class. It is
    /// never invoked by preparation, run, recovery or Abort, and nothing infers it from an error.
    /// After this operation's call lock and call budget it takes the round's proof lease and
    /// keeps it until the native worker exits, also if the caller stops waiting; it then
    /// requires a workflow in progress or cancelling and this request's journaled round with no
    /// transaction, participant, transcript, custody handle or failure,
    /// authenticates the original selected cut, reverifies the durable selected context, which
    /// it never fetches or writes, and requires every prepared-artifact slot to be empty and
    /// readable. The wallet then decides on its own reopened originals under its custody lock
    /// (see [`PrivateSettlementWallet::withdraw_refused`]). Withdrawal leaves the workflow
    /// journal unchanged. An active preparation that reaches a withdrawn original returns the
    /// wallet's Withdrawn error. A cancelling workflow can remain pending under read-only
    /// recovery. Withdrawal retires this intent across requests in this wallet. Its legs cannot
    /// be staged, opened, sized or reserved again. Reusing a released input requires a new
    /// intent, explicit authorization and independent context validation. Local withdrawal does
    /// not certify that an input is unspent on chain.
    /// # Errors
    /// A held proof lease, no matching journaled round, an unavailable or unverifiable selected
    /// context, a present or unreadable prepared artifact, unavailable finality evidence, or the
    /// wallet's refusal. A failed eligibility check preserves custody. If publication or its
    /// acknowledgement is uncertain, reopen the same wallet and retry this invocation to
    /// establish its disposition.
    pub async fn withdraw_refused(
        &self,
        options: &PrivateSettlementRunOptions,
    ) -> std::result::Result<PrivateSettlementWithdrawalReceipt, OneCallPrivateSettlementError>
    {
        let _call = self.call.lock().await;
        self.driver
            .begin_call(usize::from(options.max_finality_proof_reads))?;
        let handle = &self.handle;
        self.driver
            .withdraw_refused(round_identity(&handle.id(), 0), || {
                handle.journal_snapshot()
            })
            .await
    }

    /// Complete or resume original local preparation and return independently verified settlement.
    /// # Errors
    /// Original capacity, custody, wallet, proof, finality or prepared-operation error.
    pub async fn run(
        &self,
        options: &PrivateSettlementRunOptions,
    ) -> std::result::Result<PrivateSettlementResult, OneCallPrivateSettlementError> {
        let _call = self.call.lock().await;
        let (request, journal) = self.prepare_original_locked(options).await?;
        let (operation, options) = self.prepared_operation(&request, options)?;
        let mut result = operation.run(&options).await?;
        result.outcome = self
            .reconcile_outcome(
                journal.as_ref(),
                request,
                result.outcome,
                Some(&result.progress),
            )
            .await?;
        Ok(result)
    }

    /// Request a paid sponsor Abort and reconcile the original wallet with the verified outcome.
    ///
    /// Requires completed original preparation. The prepared operation owns the carrier choice,
    /// signing and exact-byte retransmission. Use `Expired` at authenticated expiry for a registered
    /// bundle, or strictly past expiry with its complete manifest and an unsigned or verifiably
    /// rejected Register. Failed submission or a pending observation leaves every input
    /// reserved. Reopening and calling [`Self::recover`] retries verified local cleanup.
    /// # Errors
    /// Incomplete preparation, conflicting carrier, unavailable finality or local wallet custody.
    pub async fn abort(
        &self,
        reason: PrivateSettlementAbortReasonV1,
        options: &PrivateSettlementRunOptions,
    ) -> Result<PrivateSettlementResult, OneCallPrivateSettlementError> {
        let _call = self.call.lock().await;
        let journal = self.recover_preparation_locked(options).await?;
        if journal.as_ref().is_none_or(|j| !j.steps[0].is_done()) {
            return Err(OneCallPrivateSettlementError::Pending);
        }
        let request = self.driver.recovered_request(journal.as_ref()).await?;
        let (operation, options) = self.prepared_operation(&request, options)?;
        let mut result = operation.abort(reason, &options).await?;
        result.outcome = self
            .reconcile_outcome(
                journal.as_ref(),
                request,
                result.outcome,
                Some(&result.progress),
            )
            .await?;
        Ok(result)
    }
    /// Reopen the exact prepared form without wallet work, proving, signing or submission.
    ///
    /// A never-started original returns `None` without creating a journal or calling a provider.
    /// Every stored artifact and its original selected cut are reverified using the supplied
    /// independent finality pins. `None` means preparation is incomplete, never absent effects.
    /// Returned material contains only public/proved fields and encrypted capsules; retaining
    /// it is caller custody, so a cold-process recovery test must drop this value as well.
    /// # Errors
    /// Original authentication, bounded-read or durable custody failure.
    pub async fn prepared_request(
        &self,
        options: &PrivateSettlementRunOptions,
    ) -> std::result::Result<Option<PrivateSettlementRequest>, OneCallPrivateSettlementError> {
        let _call = self.call.lock().await;
        let journal = self.recover_preparation_locked(options).await?;
        if journal.as_ref().is_none_or(|j| !j.steps[0].is_done()) {
            return Ok(None);
        }
        Ok(Some(self.driver.recovered_request(journal.as_ref()).await?))
    }

    /// Recover original preparation and settlement without reserving, proving, signing or sending.
    /// A never-started original returns empty progress without creating a journal.
    /// A verified terminal outcome reconciles only the original local wallet reservation.
    /// # Errors
    /// Exact original authentication, custody or bounded read failure.
    pub async fn recover(
        &self,
        options: &PrivateSettlementRunOptions,
    ) -> std::result::Result<PrivateSettlementRecovery, OneCallPrivateSettlementError> {
        let _call = self.call.lock().await;
        let journal = self.recover_preparation_locked(options).await?;
        if journal.as_ref().is_none_or(|j| !j.steps[0].is_done()) {
            return Ok(PrivateSettlementRecovery {
                progress: journal.map(|j| j.progress()),
                outcome: None,
            });
        }
        let request = self.driver.recovered_request(journal.as_ref()).await?;
        let (operation, options) = self.prepared_operation(&request, options)?;
        let mut recovered = operation.recover(&options).await?;
        if let Some(outcome) = recovered.outcome.take() {
            recovered.outcome = Some(
                self.reconcile_outcome(
                    journal.as_ref(),
                    request,
                    outcome,
                    recovered.progress.as_ref(),
                )
                .await?,
            );
        }
        Ok(recovered)
    }

    async fn recover_preparation_locked(
        &self,
        options: &PrivateSettlementRunOptions,
    ) -> Result<Option<WorkflowJournalV1>, OneCallPrivateSettlementError> {
        if self.handle.journal_snapshot()?.is_none() {
            return Ok(None);
        }
        self.driver
            .begin_call(usize::from(options.max_finality_proof_reads))?;
        let recovered = self
            .handle
            .recover(Some(self.driver.as_ref()), &options.workflow)
            .await;
        if let Some(error) = self.driver.take_error()? {
            return Err(error);
        }
        recovered?;
        Ok(self.handle.journal_snapshot()?)
    }

    fn prepared_operation(
        &self,
        request: &PrivateSettlementRequest,
        options: &PrivateSettlementRunOptions,
    ) -> Result<
        (PrivateSettlementOperation, PrivateSettlementRunOptions),
        OneCallPrivateSettlementError,
    > {
        let (verifier, options) = self.driver.settlement_handoff(options)?;
        let operation = self.account.settlement_with_evidence(
            request.clone(),
            self.storage.clone(),
            self.driver.settlement_finality_custody()?,
            verifier,
            &self.evidence,
        )?;
        Ok((operation, options))
    }

    async fn reconcile_outcome(
        &self,
        journal: Option<&WorkflowJournalV1>,
        request: PrivateSettlementRequest,
        outcome: VerifiedPrivateSettlementOutcome,
        progress: Option<&WorkflowProgressV1>,
    ) -> Result<VerifiedPrivateSettlementOutcome, OneCallPrivateSettlementError> {
        let outcome = Arc::new(outcome);
        let local = self
            .driver
            .reconcile_verified(journal, request, outcome.clone())
            .await;
        let outcome = Arc::unwrap_or_clone(outcome);
        match local {
            Ok(()) => Ok(outcome),
            Err(cause) => Err(OneCallPrivateSettlementError::ReconciliationPending(
                Box::new(PrivateSettlementReconciliationPending::new(
                    outcome,
                    progress.cloned(),
                    cause,
                )),
            )),
        }
    }
}

#[cfg(test)]
mod cold_context_tests;

#[cfg(test)]
mod test_support;
