//! Explicit future-artifact adapter for the canonical stock-phone Advance provider.
//!
//! The provider retains its existing exclusive custody, A0–A12 transaction,
//! redundant frozen copies, Selected/Released markers, hardware signing and
//! exact-byte retry. These frame owners supply the future proof backend without
//! changing current wallet installation selection or decoding another schema as
//! a fallback. This module is admitted only by its authenticated future artifact.

use iroha_data_model::kagemusha::{
    KagemushaDeviceSignatureV1, KagemushaWalletAnchoredTimeV1, KagemushaWalletMarkerStateV1,
    KagemushaWalletMarkerV1, KagemushaWalletMonotonicReadingV1, KagemushaWalletStateCommitmentV1,
    KagemushaWalletValidationErrorV1,
};
/// Experimental proof engine types used by the native runtime boundary.
pub use zk_spartan::native;
use zk_spartan::native::{
    AuthenticatedParameters, CompletionRecord, Engine, HardwareAdvanceReceipt, RecoveryCapsule,
};

use crate::kagemusha_wallet_advance_v1::{
    KagemushaWalletAdvanceCapsuleV1, KagemushaWalletCapacityClassV1,
    KagemushaWalletCompletionFrameV1, KagemushaWalletFrozenFrameV1, KagemushaWalletFsV1,
    KagemushaWalletPlatformV1, KagemushaWalletProviderErrorV1 as ProviderError,
    KagemushaWalletProviderV1, KagemushaWalletTransitionOwnerV1, KagemushaWalletUnavailableV1,
};
use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
};

mod account;
mod activation;
mod custody_archive;
mod debit_confirmation;
mod debit_gate;
pub use debit_confirmation::DebitConfirmationRetentionV1;
mod direct_time;
mod local_blacklist;
mod open_request;
pub mod pq;
mod settlement;
pub use settlement::UnloadSettlement;
mod balance;
mod transfer_actions;
mod transfer_maps;
mod wallet_actions;

type TimePair = (
    KagemushaWalletAnchoredTimeV1,
    KagemushaWalletMonotonicReadingV1,
);
type TimeChoices = BTreeMap<([u8; 32], [u8; 32]), TimePair>;

/// Protected Native choices backed by the same real platform as Advance.
/// The coordinator supplies its retained signed anchor; callers never supply a
/// clock reading or an acceptance decision. Preparations are bounded independently of
/// network activity and no mutex is held while reading the platform clock.
struct NativeTimeSource<P> {
    platform: Arc<P>,
    choices: Mutex<TimeChoices>,
}
impl<P: KagemushaWalletPlatformV1> NativeTimeSource<P> {
    /// Use the existing app-owned platform, including its native boot/clock adapter.
    #[must_use]
    pub fn new(platform: Arc<P>) -> Self {
        Self {
            platform,
            choices: Mutex::new(TimeChoices::default()),
        }
    }
    fn now(&self) -> native::Result<KagemushaWalletMonotonicReadingV1> {
        let boot_id = self
            .platform
            .boot_id()
            .map_err(|_| native::Error::Unavailable("native boot identity"))?;
        let monotonic_ms = self
            .platform
            .monotonic_ms()
            .map_err(|_| native::Error::Unavailable("native monotonic clock"))?;
        if boot_id == [0; 32] || self.platform.boot_id().ok() != Some(boot_id) {
            return Err(native::Error::Unavailable("stable native boot identity"));
        }
        Ok(KagemushaWalletMonotonicReadingV1 {
            boot_id,
            monotonic_ms,
        })
    }
    /// Capture choices from the exclusively held source's protected anchor.
    /// The engine subsequently binds its digest to the proven current state.
    ///
    /// # Errors
    /// Rejects foreign bindings, an unavailable clock or exhausted choice capacity.
    fn capture(
        &self,
        wallet: [u8; 32],
        operation_id: [u8; 32],
        protected_anchor: KagemushaWalletAnchoredTimeV1,
        response_limit_ms: u64,
    ) -> native::Result<KagemushaWalletMonotonicReadingV1> {
        if wallet == [0; 32]
            || operation_id == [0; 32]
            || protected_anchor.anchor.body.wallet_id != wallet
        {
            return Err(native::Error::AuthorityMismatch("protected anchor wallet"));
        }
        let now = self.now()?;
        protected_anchor
            .interval_at(&now, response_limit_ms)
            .map_err(|e| native::Error::Rejected(e.to_string()))?;
        let mut choices = self
            .choices
            .lock()
            .map_err(|_| native::Error::Unavailable("native time choices"))?;
        let key = (wallet, operation_id);
        if let Some((anchor, prior)) = choices.get(&key) {
            if *anchor != protected_anchor {
                return Err(native::Error::AuthorityMismatch(
                    "frozen native anchor choices",
                ));
            }
            if now.boot_id != prior.boot_id || now.monotonic_ms < prior.monotonic_ms {
                return Err(native::Error::Unavailable(
                    "native preparation clock regressed",
                ));
            }
            return Ok(*prior);
        }
        if choices.len() >= 256 {
            return Err(native::Error::ResourceLimit);
        }
        choices.insert(key, (protected_anchor, now));
        Ok(now)
    }
    // Cleanup must preserve the provider's answer after an irreversible debit.
    fn release(&self, wallet: &[u8; 32], operation_id: &[u8; 32]) {
        self.choices
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(&(*wallet, *operation_id));
    }
}
impl<P: KagemushaWalletPlatformV1> native::TimeSource for NativeTimeSource<P> {
    fn available_memory_bytes(&self) -> native::Result<u64> {
        self.platform
            .available_memory()
            .ok_or(native::Error::Unavailable("native available memory"))
    }
    fn prepared(&self, wallet: &[u8; 32], operation_id: &[u8; 32]) -> native::Result<TimePair> {
        self.choices
            .lock()
            .map_err(|_| native::Error::Unavailable("native time choices"))?
            .get(&(*wallet, *operation_id))
            .copied()
            .ok_or(native::Error::Unavailable("retained native time choices"))
    }
    fn observe(&self, wallet: &[u8; 32], operation_id: &[u8; 32]) -> native::Result<TimePair> {
        let (anchor, prepared) = self.prepared(wallet, operation_id)?;
        let now = self.now()?;
        if now.boot_id != prepared.boot_id || now.monotonic_ms < prepared.monotonic_ms {
            return Err(native::Error::Unavailable(
                "native preparation clock regressed",
            ));
        }
        Ok((anchor, now))
    }
}

/// The existing provider with explicit future frame owners. Its journal,
/// hardware signer and marker sequence are unchanged.
pub type FutureProvider<F, P> = KagemushaWalletProviderV1<F, P, RecoveryCapsule, CompletionRecord>;

/// Transfer an already exclusive provider to authenticated future frame types.
/// This changes no persistent file, key, marker or authority. Installation must
/// have authenticated the future artifact before calling this adapter.
#[must_use]
pub fn into_future_frames<F: KagemushaWalletFsV1, P, C, R>(
    provider: KagemushaWalletProviderV1<F, P, C, R>,
    _parameters: &AuthenticatedParameters,
) -> FutureProvider<F, P> {
    provider.into_frame_types()
}

fn invalid_frame(_: native::Error) -> KagemushaWalletValidationErrorV1 {
    KagemushaWalletValidationErrorV1::InvalidField {
        field: "future wallet custody frame",
    }
}
fn provider_error(error: native::Error) -> ProviderError {
    match error {
        native::Error::NotEnoughMemory { .. } => ProviderError::NoMemory,
        native::Error::Unavailable(_) | native::Error::ResourceLimit => {
            ProviderError::Unavailable(KagemushaWalletUnavailableV1::Platform(0))
        }
        native::Error::AuthorityMismatch(
            field @ "signed generation has no ArchiveSent program",
        ) => ProviderError::Invalid { field },
        _ => ProviderError::Invalid {
            field: "future wallet proof authority",
        },
    }
}
impl KagemushaWalletFrozenFrameV1 for RecoveryCapsule {
    const OBJECT: &'static str = "future recovery capsule";
    const MAX_FRAME_BYTES: usize = native::MAX_CUSTODY_FRAME_BYTES;
    type Binding = [u8; 32];
    fn encode_frame(&self) -> Result<Vec<u8>, KagemushaWalletValidationErrorV1> {
        self.encode().map_err(invalid_frame)
    }
    fn decode_frame(
        bytes: &[u8],
        scheme: &[u8; 32],
    ) -> Result<Self, KagemushaWalletValidationErrorV1> {
        Self::decode(bytes, scheme).map_err(invalid_frame)
    }
    fn frame_digest(bytes: &[u8]) -> [u8; 32] {
        Self::frame_digest(bytes)
    }
}
impl KagemushaWalletAdvanceCapsuleV1 for RecoveryCapsule {
    fn marker_binding(marker: &KagemushaWalletMarkerV1) -> [u8; 32] {
        marker.scheme_id
    }
    fn operation_id(&self) -> [u8; 32] {
        *self.operation_id()
    }
    fn head_marker_state(&self) -> Result<KagemushaWalletMarkerStateV1, ProviderError> {
        let bytes = self.encode().map_err(provider_error)?;
        Ok(KagemushaWalletMarkerStateV1::Head {
            sequence: self.sequence(),
            operation_id: *self.operation_id(),
            head: KagemushaWalletStateCommitmentV1 {
                value: *self.successor(),
            },
            capsule_digest: Self::frame_digest(&bytes),
            predecessor_capsule_digest: *self.predecessor_capsule_digest(),
        })
    }
    fn predecessor_commitment(&self) -> KagemushaWalletStateCommitmentV1 {
        KagemushaWalletStateCommitmentV1 {
            value: *self.predecessor(),
        }
    }
    fn bound_proof_digest(&self) -> Result<[u8; 32], ProviderError> {
        self.encode().map_err(provider_error)?;
        Ok(*self.proof_digest())
    }
    fn bootstrap_enrollment_marker(&self) -> Option<[u8; 32]> {
        self.enrollment_marker()
    }
    fn issues_payment(&self) -> bool {
        self.kind() == 3
    }
    fn capacity_class(&self) -> KagemushaWalletCapacityClassV1 {
        KagemushaWalletCapacityClassV1::Growth
    }
    fn require_marker(&self, selected: &KagemushaWalletMarkerV1) -> Result<(), ProviderError> {
        selected.validate().map_err(|_| ProviderError::Invalid {
            field: "future marker",
        })?;
        if selected.scheme_id != *self.scheme()
            || selected.asset_digest != *self.asset()
            || selected.wallet_id != *self.wallet()
            || selected.payment_key.as_ref() != self.payment_key()
            || selected.state != self.head_marker_state()?
        {
            return Err(ProviderError::Invalid {
                field: "future capsule marker",
            });
        }
        Ok(())
    }
}
impl KagemushaWalletFrozenFrameV1 for CompletionRecord {
    const OBJECT: &'static str = "future completion";
    const MAX_FRAME_BYTES: usize = native::MAX_CUSTODY_FRAME_BYTES;
    type Binding = [u8; 32];
    fn encode_frame(&self) -> Result<Vec<u8>, KagemushaWalletValidationErrorV1> {
        self.encode().map_err(invalid_frame)
    }
    fn decode_frame(
        bytes: &[u8],
        wallet: &[u8; 32],
    ) -> Result<Self, KagemushaWalletValidationErrorV1> {
        Self::decode(bytes, wallet).map_err(invalid_frame)
    }
    fn frame_digest(bytes: &[u8]) -> [u8; 32] {
        Self::frame_digest(bytes)
    }
}
impl KagemushaWalletCompletionFrameV1 for CompletionRecord {
    fn marker_binding(marker: &KagemushaWalletMarkerV1) -> [u8; 32] {
        marker.wallet_id
    }
    fn operation_id(&self) -> [u8; 32] {
        *self.operation_id()
    }
    fn capsule_digest(&self) -> [u8; 32] {
        *self.capsule_digest()
    }
}

/// Adapter owning the exact authenticated parameter set and cryptographic
/// engine used both before selection and during restart reconciliation.
pub struct TransitionOwner<'a, E: Engine> {
    engine: &'a E,
    parameters: &'a AuthenticatedParameters,
    prepared: std::cell::RefCell<Option<native::PreparedOperation>>,
}
impl<'a, E: Engine> TransitionOwner<'a, E> {
    /// Bind the provider's transition owner to already authenticated parameters.
    #[must_use]
    pub fn new(engine: &'a E, parameters: &'a AuthenticatedParameters) -> Self {
        Self {
            engine,
            parameters,
            prepared: std::cell::RefCell::new(None),
        }
    }

    // One provider dispatch can reconcile one pending capsule and then process
    // a different candidate. The complete capsule and this owner's immutable
    // parameters determine whether its private static witness can be reused.
    fn take_prepared(
        &self,
        capsule: &RecoveryCapsule,
    ) -> Result<native::PreparedOperation, ProviderError> {
        if let Some(prepared) = self.prepared.take()
            && prepared.capsule() == capsule
        {
            return Ok(prepared);
        }
        self.engine
            .resume(capsule, self.parameters)
            .map_err(provider_error)
    }
}
impl<E: Engine> KagemushaWalletTransitionOwnerV1<RecoveryCapsule, CompletionRecord>
    for TransitionOwner<'_, E>
{
    fn before_selection(&self, capsule: &RecoveryCapsule) -> Result<(), ProviderError> {
        let prepared = match self.prepared.take() {
            Some(prepared) if prepared.capsule() == capsule => {
                self.engine
                    .recheck_selection(&prepared, self.parameters)
                    .map_err(provider_error)?;
                prepared
            }
            _ => self
                .engine
                .prepare_selection(capsule, self.parameters)
                .map_err(provider_error)?,
        };
        self.prepared.replace(Some(prepared));
        Ok(())
    }
    fn require_selected(
        &self,
        capsule: &RecoveryCapsule,
        marker: &crate::kagemusha_wallet_advance_v1::KagemushaWalletMarkerRecordV1,
    ) -> Result<(), ProviderError> {
        capsule.require_marker(marker.marker())?;
        if matches!(capsule.kind(), 3 | 6) {
            let prepared = self.take_prepared(capsule)?;
            self.engine
                .require_selected_debit(&prepared, marker.archive_checkpoint(), self.parameters)
                .map_err(provider_error)?;
            self.prepared.replace(Some(prepared));
        }
        Ok(())
    }
    fn receipt_body(
        &self,
        capsule: &RecoveryCapsule,
        digest: &[u8; 32],
    ) -> Result<Vec<u8>, ProviderError> {
        if RecoveryCapsule::frame_digest(&capsule.encode().map_err(provider_error)?) != *digest {
            return Err(ProviderError::Invalid {
                field: "future private capsule digest",
            });
        }
        let prepared = self.take_prepared(capsule)?;
        let body = prepared.receipt_body().to_vec();
        self.prepared.replace(Some(prepared));
        Ok(body)
    }
    fn require_completion(
        &self,
        capsule: &RecoveryCapsule,
        record: &CompletionRecord,
    ) -> Result<(), ProviderError> {
        if let Some(prepared) = self.prepared.take()
            && prepared.capsule() == capsule
        {
            self.engine
                .verify_staged_completion(&prepared, record, self.parameters)
                .map_err(provider_error)?;
            self.prepared.replace(Some(prepared));
            return Ok(());
        }
        self.engine
            .verify_completion(capsule, record, self.parameters)
            .map(drop)
            .map_err(provider_error)
    }
    fn assemble(
        &self,
        capsule: &RecoveryCapsule,
        digest: &[u8; 32],
        signature: &KagemushaDeviceSignatureV1,
    ) -> Result<CompletionRecord, ProviderError> {
        if RecoveryCapsule::frame_digest(&capsule.encode().map_err(provider_error)?) != *digest {
            return Err(ProviderError::Invalid {
                field: "future private capsule digest",
            });
        }
        let prepared = self.take_prepared(capsule)?;
        let raw: [u8; 64] = signature
            .as_ref()
            .try_into()
            .map_err(|_| ProviderError::Invalid {
                field: "future receipt signature",
            })?;
        let receipt =
            HardwareAdvanceReceipt::verify_selected(&prepared, prepared.receipt_body(), raw)
                .map_err(provider_error)?;
        let (prepared, completed) = self
            .engine
            .finalize_selected(prepared, &receipt, self.parameters)
            .map_err(provider_error)?;
        if completed.completion().capsule_digest() != digest {
            return Err(ProviderError::Invalid {
                field: "future completed capsule",
            });
        }
        self.prepared.replace(Some(prepared));
        Ok(completed.completion().clone())
    }
}

/// A checked operation held by the installed runtime for review or execution.
///
/// An ArchiveSent recovery witness embeds the original Send completion. Exposing
/// the engine's preparation would let a caller encode that private Payment without
/// passing the retained-output check. Only the fixed review and digest can leave.
///
/// ```
/// use iroha_core_zk::kagemusha_spartan_native::{PreparedReview, ReviewCapsule, native};
/// fn display(prepared: PreparedReview) -> native::Result<(Vec<u8>, ReviewCapsule)> {
///     let bytes = prepared.review_bytes()?;
///     let _: [u8; 32] = *prepared.capsule_digest();
///     let review = prepared.into_review_capsule();
///     let _: (u8, &[u8; 32], &[u8; 32]) =
///         (review.kind(), review.asset(), review.operation_id());
///     Ok((bytes, review))
/// }
/// ```
///
/// ```compile_fail,E0599
/// use iroha_core_zk::kagemusha_spartan_native::PreparedReview;
/// fn extract(prepared: PreparedReview) {
///     let _ = prepared.capsule().encode();
/// }
/// ```
///
/// ```compile_fail,E0616
/// use iroha_core_zk::kagemusha_spartan_native::PreparedReview;
/// fn extract(prepared: PreparedReview) {
///     let _ = prepared.0.capsule().encode();
/// }
/// ```
pub struct PreparedReview(native::PreparedOperation);

impl PreparedReview {
    /// Identity for exact review deduplication, including after a cold resume.
    #[must_use]
    pub fn capsule_digest(&self) -> &[u8; 32] {
        self.0.capsule_digest()
    }

    /// Return the engine's public review projection without recovery inputs.
    ///
    /// # Errors
    /// Propagates the engine's original validation or encoding failure.
    pub fn review_bytes(&self) -> native::Result<Vec<u8>> {
        self.0.review_bytes()
    }

    /// Keep the exact frozen operation for a later confirmation or resume.
    #[must_use]
    pub fn into_review_capsule(self) -> ReviewCapsule {
        ReviewCapsule(self.0.capsule().clone())
    }
}

/// Private custody retained across the presentation of one review. There is no
/// public encoding or conversion back to the underlying recovery capsule.
///
/// ```compile_fail,E0599
/// use iroha_core_zk::kagemusha_spartan_native::ReviewCapsule;
/// fn extract(review: ReviewCapsule) {
///     let _ = review.encode();
/// }
/// ```
///
/// ```compile_fail,E0616
/// use iroha_core_zk::kagemusha_spartan_native::ReviewCapsule;
/// fn extract(review: ReviewCapsule) {
///     let _ = review.0.encode();
/// }
/// ```
pub struct ReviewCapsule(RecoveryCapsule);

impl ReviewCapsule {
    /// Operation family for the protected confirmation flow.
    #[must_use]
    pub fn kind(&self) -> u8 {
        self.0.kind()
    }

    /// Authenticated asset used for the debit display.
    #[must_use]
    pub fn asset(&self) -> &[u8; 32] {
        self.0.asset()
    }

    /// Stable operation identity for prompt cancellation and clock cleanup.
    #[must_use]
    pub fn operation_id(&self) -> &[u8; 32] {
        self.0.operation_id()
    }
}

/// Future experimental owner of the same exclusive journal and actual hardware
/// platform. Its parameter trust comes from consuming the installed Native
/// runtime; no foreign input can select a root or ledger reader.
pub struct FutureRuntime<F: KagemushaWalletFsV1, P, S> {
    provider: FutureProvider<F, Arc<P>>,
    parameters: Arc<AuthenticatedParameters>,
    engine: native::NativeEngine,
    time: Arc<NativeTimeSource<P>>,
    platform: Arc<P>,
    debit: Arc<debit_gate::DebitGate>,
    pending_debit_confirmation: Option<debit_confirmation::DebitConfirmationChallengeV1>,
    scheme: iroha_data_model::kagemusha::KagemushaWalletSchemeV1,
    account: Option<account::AccountAdmission>,
    verified_release: Option<balance::VerifiedRelease>,
    // Keep the sole original source alive throughout the provider's lifetime.
    _originals: S,
}
impl<F: KagemushaWalletFsV1, P: KagemushaWalletPlatformV1 + 'static, S> FutureRuntime<F, P, S> {
    /// Construct a future owner from independently authenticated parameters and
    /// the actual exclusive native provider. This Rust boundary is for native
    /// installations and isolated device fixtures; foreign C/JNI callers cannot
    /// supply scheme roots, genesis readers or replacement providers.
    ///
    /// `parameters` may be the owned admitted set or the shared one an installed owner
    /// already lent to its enrollment credential profile; neither form copies or rebuilds it.
    #[must_use]
    pub fn from_installed(
        provider: crate::kagemusha_wallet_state_v1::NativeProviderV1<F, P>,
        parameters: impl Into<Arc<AuthenticatedParameters>>,
        scheme: iroha_data_model::kagemusha::KagemushaWalletSchemeV1,
        originals: S,
    ) -> Self {
        let parameters: Arc<AuthenticatedParameters> = parameters.into();
        let (provider, platform) = provider.into_shared_platform();
        let time = Arc::new(NativeTimeSource::new(platform.clone()));
        let debit = Arc::new(debit_gate::DebitGate::default());
        #[cfg(any(target_os = "ios", target_os = "android", test))]
        let engine = native::NativeEngine::with_protected_custody(time.clone(), debit.clone());
        #[cfg(not(any(target_os = "ios", target_os = "android", test)))]
        let engine = native::NativeEngine::with_time_source(time.clone());
        let provider = into_future_frames(provider, &parameters);
        Self {
            provider,
            parameters,
            scheme,
            engine,
            time,
            platform,
            debit,
            pending_debit_confirmation: None,
            account: None,
            verified_release: None,
            _originals: originals,
        }
    }
    /// Exact authenticated parameter identity of this installed runtime.
    #[must_use]
    pub fn parameter_id(&self) -> &[u8; 32] {
        self.parameters.id()
    }

    /// Share the already authenticated public verifier parameters with a Native
    /// proof reader without copying the program bundle or transferring custody.
    #[must_use]
    pub fn authenticated_parameters(&self) -> Arc<native::AuthenticatedParameters> {
        Arc::clone(&self.parameters)
    }

    /// Verify complete Payment bytes under the installed program and both curve
    /// accumulators. This does not credit a receiver or select any journal head.
    ///
    /// # Errors
    /// Rejects malformed originals, signatures, program scope or any proof check.
    pub fn verify_payment(&self, bytes: &[u8]) -> native::Result<native::VerifiedIncomingPayment> {
        self.engine.verify_payment(bytes, &self.parameters)
    }

    /// Reconcile exact current custody, verify its complete recursive head and
    /// freeze a fully checked operation. A legacy funded head cannot decode as a
    /// future head and cannot be replaced by an enrollment-origin substitute.
    ///
    /// # Errors
    /// Refuses unknown/pending/terminal custody, foreign heads or invalid operations.
    pub fn prepare(
        &mut self,
        slot: &crate::kagemusha_wallet_advance_v1::KagemushaWalletSlotIdV1,
        witness_original: &[u8],
        exact_head: &[u8],
    ) -> Result<PreparedReview, ProviderError> {
        self.prepare_operation(slot, witness_original, exact_head)
            .map(PreparedReview)
    }

    fn prepare_operation(
        &mut self,
        slot: &crate::kagemusha_wallet_advance_v1::KagemushaWalletSlotIdV1,
        witness_original: &[u8],
        exact_head: &[u8],
    ) -> Result<native::PreparedOperation, ProviderError> {
        if let Some(action) = witness_original.strip_prefix(b"KSO1") {
            if !exact_head.is_empty() {
                return Err(ProviderError::Invalid {
                    field: "wallet-owned action with supplied head",
                });
            }
            return self.prepare_wallet_action(slot, action);
        }
        let witness =
            native::ExactOperationWitness::decode(witness_original).map_err(provider_error)?;
        let prepared = self.prepare_private_witness(slot, &witness, exact_head)?;
        if let Some(key) = witness.transfer_replay_key().map_err(provider_error)? {
            let peer = match &witness {
                native::ExactOperationWitness::ArchiveSent { credit_status, .. } => {
                    Some(credit_status.as_ref())
                }
                _ => None,
            };
            if let Some(recovered) = self.recover_transfer_action(
                slot,
                prepared.capsule().kind(),
                &key,
                peer,
                Some(witness_original),
            )? {
                if recovered.capsule_digest() != prepared.capsule_digest() {
                    return Err(ProviderError::Invalid {
                        field: "transfer action already bound to another source",
                    });
                }
                return Ok(recovered);
            }
            self.retain_transfer_action(slot, key, &prepared, peer, witness_original)?;
        }
        Ok(prepared)
    }

    fn prepare_private_witness(
        &mut self,
        slot: &crate::kagemusha_wallet_advance_v1::KagemushaWalletSlotIdV1,
        witness: &native::ExactOperationWitness,
        exact_head: &[u8],
    ) -> Result<native::PreparedOperation, ProviderError> {
        use crate::kagemusha_wallet_advance_v1::KagemushaWalletSlotStatusV1 as Status;
        self.require_account(slot, Some(witness.credential()))?;
        let _debit_window = self.debit_window(slot, None)?;
        let incumbent = self.current_reconciliation_engine(slot)?;
        let owner = TransitionOwner::new(&incumbent, &self.parameters);
        let status = self.provider.reconcile(slot, &owner)?;
        let head = match status {
            Status::Enrollment(record) => {
                if !exact_head.is_empty() {
                    return Err(ProviderError::Invalid {
                        field: "future enrollment head",
                    });
                }
                let native::ExactOperationWitness::Bootstrap(input) = witness else {
                    return Err(ProviderError::Invalid {
                        field: "future Bootstrap required",
                    });
                };
                self.engine
                    .enrollment_origin(input, *record.marker_digest(), &self.parameters)
                    .map_err(provider_error)?
            }
            Status::Released(record) => {
                let head = self
                    .engine
                    .verify_head(exact_head, witness.credential(), &self.parameters)
                    .map_err(provider_error)?;
                self.engine
                    .bind_released_custody(head, record.marker())
                    .map_err(provider_error)?
            }
            _ => {
                return Err(ProviderError::Invalid {
                    field: "future current released custody",
                });
            }
        };
        let wallet = self.authorized_wallet_id(slot)?;
        local_blacklist::check_accounts(
            &mut self.provider,
            slot,
            *self.parameters.manifest_digest(),
            wallet,
            witness.policy_counterparties(),
        )?;
        let engine = self.engine_for_epoch(
            slot,
            wallet,
            witness.load_epoch_selector().map_err(provider_error)?,
        )?;
        engine
            .prepare(witness, &head, &self.parameters)
            .map_err(provider_error)
    }

    /// Advance one exact retained capsule through the canonical A0–A12 provider.
    /// Installed Send and Unload require protected confirmation at selection and
    /// finalization. The separate hardware payment signer acts only after Selected.
    ///
    /// # Errors
    /// Preserves the canonical provider's exact NotPerformed/Pending/Released semantics.
    pub fn advance(
        &mut self,
        slot: &crate::kagemusha_wallet_advance_v1::KagemushaWalletSlotIdV1,
        PreparedReview(prepared): PreparedReview,
    ) -> Result<
        crate::kagemusha_wallet_advance_v1::KagemushaWalletAdvanceOutcomeV1<CompletionRecord>,
        ProviderError,
    > {
        use crate::kagemusha_wallet_advance_v1::{
            KagemushaWalletAdvanceRequestV1, KagemushaWalletExpectedHeadV1,
        };
        let capsule = prepared.capsule().clone();
        self.require_account(slot, Some(prepared.credential()))?;
        self.check_fresh_transfer_advance(slot, &prepared)?;
        let _debit_window = self.debit_window(slot, Some(&capsule))?;
        let engine = self.engine_for_capsule(slot, &capsule)?;
        // A0 completes the incumbent with its own protected Load committee.
        // Historical output and fresh selection still use the request's engine.
        let incumbent_engine = self.current_reconciliation_engine(slot)?;
        let incumbent = TransitionOwner::new(&incumbent_engine, &self.parameters);
        let owner = TransitionOwner::new(&engine, &self.parameters);
        let counterparties = prepared.policy_counterparties();
        owner
            .prepared
            .replace(engine.retain_reconstruction(prepared, &self.parameters));
        let expected = if let Some(marker_digest) = capsule.enrollment_marker() {
            KagemushaWalletExpectedHeadV1::Enrollment { marker_digest }
        } else {
            KagemushaWalletExpectedHeadV1::Released {
                sequence: capsule
                    .sequence()
                    .checked_sub(1)
                    .ok_or(ProviderError::Invalid {
                        field: "future predecessor sequence",
                    })?,
                head: KagemushaWalletStateCommitmentV1 {
                    value: *capsule.predecessor(),
                },
                capsule_digest: *capsule.predecessor_capsule_digest(),
            }
        };
        let request = KagemushaWalletAdvanceRequestV1 {
            expected,
            operation_id: *capsule.operation_id(),
            new_head: KagemushaWalletStateCommitmentV1 {
                value: *capsule.successor(),
            },
            proof_digest: *capsule.proof_digest(),
            capsule,
            growth_bytes: 0,
        };
        let result = self.provider.advance_with_local_policy(
            slot,
            &incumbent,
            &owner,
            &request,
            |provider| {
                local_blacklist::check_accounts(
                    provider,
                    slot,
                    *self.parameters.manifest_digest(),
                    *request.capsule.wallet(),
                    counterparties,
                )
            },
        )?;
        if !matches!(
            result,
            crate::kagemusha_wallet_advance_v1::KagemushaWalletAdvanceOutcomeV1::Pending { .. }
        ) {
            self.time
                .release(request.capsule.wallet(), &request.operation_id);
        }
        Ok(result)
    }

    /// Resume an already retained exact capsule without selecting new inputs or
    /// obtaining another approval. After selection, expiry cannot refund a Send.
    ///
    /// # Errors
    /// Refuses malformed recovery or incomplete cryptographic authority.
    pub fn resume(
        &mut self,
        ReviewCapsule(capsule): &ReviewCapsule,
    ) -> native::Result<PreparedReview> {
        let slot = self
            .admitted_wallet_slot(capsule.wallet())
            .map_err(|_| native::Error::Unavailable("future account authorization required"))?;
        let epoch = capsule.load_epoch_selector()?;
        let engine = self
            .engine_for_epoch(&slot, *capsule.wallet(), epoch)
            .map_err(|error| match error {
                ProviderError::NoMemory | ProviderError::DecodeResource(_) => {
                    native::Error::ResourceLimit
                }
                ProviderError::Invalid { field } => native::Error::AuthorityMismatch(field),
                _ => native::Error::Unavailable("future Load epoch unavailable"),
            })?;
        engine.resume(capsule, &self.parameters).map(PreparedReview)
    }

    /// Read the exact retained output by operation identity without re-signing.
    ///
    /// # Errors
    /// Preserves unavailable, pending and delivery-data-loss outcomes.
    pub fn lookup(
        &mut self,
        slot: &crate::kagemusha_wallet_advance_v1::KagemushaWalletSlotIdV1,
        operation: &[u8; 32],
    ) -> Result<
        crate::kagemusha_wallet_advance_v1::KagemushaWalletLookupV1<CompletionRecord>,
        ProviderError,
    > {
        use crate::kagemusha_wallet_advance_v1::KagemushaWalletLookupV1 as Lookup;
        let wallet = self.authorized_wallet_id(slot)?;
        let result = if let Some(marker) = self.lookup_marker(slot)? {
            self.provider
                .lookup_after_completion_loss(slot, &marker, operation)?
        } else {
            let _debit_window = self.debit_window(slot, None)?;
            let engine = self.current_reconciliation_engine(slot)?;
            let owner = TransitionOwner::new(&engine, &self.parameters);
            self.provider
                .lookup_reconciling(slot, operation, Some(&owner))?
        };
        // A complete retained frame also contains the Payment. Check before
        // selecting any part for the public lookup, including restricted recovery.
        if let Lookup::Retained(retained) = &result
            && !retained
                .record
                .output_part(1)
                .map_err(provider_error)?
                .is_empty()
        {
            self.provider.require_payment_authority()?;
        }
        if matches!(
            result,
            Lookup::Retained(_) | Lookup::Archived(_) | Lookup::DeliveryDataLoss
        ) {
            self.time.release(&wallet, operation);
        }
        Ok(result)
    }
}

#[cfg(test)]
mod time_tests;
