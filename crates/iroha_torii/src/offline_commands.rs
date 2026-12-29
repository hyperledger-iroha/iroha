use std::{
    collections::BTreeMap,
    num::NonZeroUsize,
    sync::Arc,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use axum::{http::HeaderMap, response::Response as AxResponse};
use iroha_config::parameters::actual;
use iroha_core::state::{StateReadOnly, WorldReadOnly};
use iroha_crypto::{Hash, HashOf, KeyPair};
use iroha_data_model::{
    ValidationFail,
    account::AccountId,
    asset::AssetId,
    isi::{
        InstructionBox,
        offline::{RedeemKagemushaRecursiveV4, TopUpKagemushaRecursiveV4},
    },
    offline::KagemushaRecursiveSpendTopUpAnchorV4,
    state_path::StatePath,
    transaction::{
        SignedTransaction, TransactionBuilder, TransactionEntrypoint,
        error::TransactionRejectionReason, signed::TransactionResult,
    },
};
use iroha_primitives::numeric::Quantity;
use iroha_torii_shared::offline_api::{
    OfflineOperationKind, OfflineOperationReference, OfflineOperationResult, OfflineOperationState,
    OfflineOperationStatus, OfflineRedeemRequest, OfflineRedeemResult, OfflineTopUpFinalityProof,
    OfflineTopUpRequest, OfflineTopUpResult,
};
use mv::storage::StorageReadOnly;
use parking_lot::Mutex;
use tokio::sync::watch;

use crate::{AppState, Error, SharedAppState, app_auth, routing};

const PATH_OFFLINE_TOP_UP: &str = iroha_torii_shared::uri::OFFLINE_TOP_UP;
const PATH_OFFLINE_REDEEM: &str = iroha_torii_shared::uri::OFFLINE_REDEEM;
const OFFLINE_OPERATION_RETENTION_AFTER_EXPIRY_MS: u64 = 24 * 60 * 60 * 1_000;
// Canonical logical accounting is intentionally independent of allocator and
// architecture details: operation id + kind + request digest + transaction
// hash + submission/expiry timestamps. The count budget separately bounds the
// map-node/key duplication and in-flight coordination objects.
const ADMITTED_OPERATION_ACCOUNTED_BYTES: usize =
    iroha_config::parameters::defaults::torii::kagemusha_commands::OPERATION_REGISTRY_ACCOUNTED_BYTES_PER_ENTRY;

#[derive(Debug, Clone)]
pub(crate) struct OfflineCommandRuntime {
    authority: AccountId,
    key_pair: KeyPair,
    minimum_xor_balance: Quantity,
    max_tx_value: Quantity,
    admission: Arc<Mutex<OfflineOperationRegistry>>,
}

impl OfflineCommandRuntime {
    pub(crate) fn from_config(config: actual::ToriiKagemushaCommands) -> Self {
        Self {
            authority: config.authority,
            key_pair: config.key_pair,
            minimum_xor_balance: config.minimum_xor_balance,
            max_tx_value: config.max_tx_value,
            admission: Arc::new(Mutex::new(OfflineOperationRegistry::new(
                config.operation_registry_max_entries,
                config.operation_registry_max_bytes,
            ))),
        }
    }

    pub(super) fn startup_config(&self) -> actual::ToriiKagemushaCommands {
        let admission = self.admission.lock();
        actual::ToriiKagemushaCommands {
            authority: self.authority.clone(),
            key_pair: self.key_pair.clone(),
            minimum_xor_balance: self.minimum_xor_balance.clone(),
            max_tx_value: self.max_tx_value.clone(),
            operation_registry_max_entries: admission.max_entries,
            operation_registry_max_bytes: admission.max_accounted_bytes,
        }
    }

    fn quote_and_sign_transaction(
        &self,
        app: &AppState,
        transaction: TransactionBuilder,
        context: &'static str,
    ) -> Result<SignedTransaction, Error> {
        let mut payload = transaction
            .into_payload()
            .map_err(|source| offline_transaction_signing_error(context, source))?;
        payload.fee_payment = crate::quote_internal_fee_payment(app, &payload)?;
        TransactionBuilder::from_payload(payload)
            .map_err(|source| offline_transaction_signing_error(context, source))?
            .try_sign(self.key_pair.private_key())
            .map_err(|source| offline_transaction_signing_error(context, source))
    }
}

#[derive(Debug)]
struct InFlightSubmission {
    binding: OfflineOperationRequestBinding,
    token: Arc<()>,
    updates: watch::Sender<SubmissionOutcome>,
}

#[derive(Debug, Clone)]
enum SubmissionOutcome {
    Pending,
    Accepted(AdmittedOfflineOperationRecord),
    Retry,
}

enum SubmissionClaim {
    Accepted(AdmittedOfflineOperationRecord),
    Leader(SubmissionLeader),
    Follower(watch::Receiver<SubmissionOutcome>),
}

struct SubmissionLeader {
    issuer: Arc<OfflineCommandRuntime>,
    operation_id: [u8; 32],
    token: Arc<()>,
    binding: OfflineOperationRequestBinding,
    updates: watch::Sender<SubmissionOutcome>,
    active: bool,
}

pub(crate) async fn handle_top_up(
    app: SharedAppState,
    headers: &HeaderMap,
    topup_request: OfflineTopUpRequest,
) -> Result<AxResponse, Error> {
    reject_x_iroha_auth_headers(headers)?;
    require_idempotency_key(headers, topup_request.authorization.operation_id)?;
    topup_request.validate_public_binding().map_err(|source| {
        validation_owned(
            "offline_top_up_invalid",
            format!("Offline top-up request is invalid: {source}"),
        )
    })?;
    let requested = OfflineOperationRequest::TopUp(&topup_request);
    let requested_binding = OfflineOperationRequestBinding::from_request(requested)?;
    let issuer = require_issuer(&app)?;
    let submission = loop {
        if let Some(response) =
            find_existing_offline_operation(&app, &issuer, requested, &requested_binding)?
        {
            return Ok(response);
        }
        match issuer.claim_submission(requested_binding)? {
            SubmissionClaim::Accepted(record) => {
                return offline_operation_reference_for_admitted_record(&record);
            }
            SubmissionClaim::Leader(submission) => break submission,
            SubmissionClaim::Follower(receiver) => {
                match wait_for_submission_outcome(receiver).await {
                    SubmissionOutcome::Accepted(record) => {
                        return offline_operation_reference_for_admitted_record(&record);
                    }
                    SubmissionOutcome::Retry | SubmissionOutcome::Pending => continue,
                }
            }
        }
    };
    // Retention pruning can remove an expired admitted binding after this
    // caller's first recovery pass but before it acquires the in-flight claim.
    // Once the claim is ours, repeat the authoritative queue/Kura lookup before
    // signing; any earlier leader is either still represented in-flight or
    // recoverable from one of those durable transaction sources.
    if let Some(response) =
        find_existing_offline_operation(&app, &issuer, requested, &requested_binding)?
    {
        drop(submission);
        return Ok(response);
    }
    validate_kagemusha_v4_topup_snapshot(&app, &topup_request)?;
    if topup_request.amount.public_quantity() > issuer.max_tx_value.clone() {
        return Err(validation(
            "offline_amount_exceeds_limit",
            "Offline top-up amount exceeds issuer policy.",
        ));
    }
    let instruction = TopUpKagemushaRecursiveV4::new(topup_request.clone());
    let mut transaction = TransactionBuilder::new(
        (*app.chain_id).clone(),
        issuer.authority.clone().into(),
        iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
    )
    .with_instructions([InstructionBox::from(instruction)]);
    transaction.set_creation_time(Duration::from_millis(
        topup_request.authorization.issued_at_ms,
    ));
    transaction.set_ttl(Duration::from_millis(
        topup_request
            .authorization
            .expires_at_ms
            .saturating_sub(topup_request.authorization.issued_at_ms),
    ));
    let tx = issuer.quote_and_sign_transaction(&app, transaction, "offline_top_up_transaction")?;
    let tx_hash = tx.hash();
    let admission = routing::handle_transaction_with_metrics(
        app.chain_id.clone(),
        app.queue.clone(),
        app.state.clone(),
        tx,
        app.telemetry.clone(),
        PATH_OFFLINE_TOP_UP,
    )
    .await;
    if let Err(error) = admission {
        return reconcile_duplicate_queue_admission(
            &app,
            &issuer,
            requested,
            &requested_binding,
            error,
        );
    }
    let record = submission.accept(tx_hash)?;
    offline_operation_reference_for_admitted_record(&record)
}

pub(crate) async fn handle_redeem(
    app: SharedAppState,
    headers: &HeaderMap,
    redeem_request: OfflineRedeemRequest,
) -> Result<AxResponse, Error> {
    reject_x_iroha_auth_headers(headers)?;
    require_idempotency_key(headers, redeem_request.authorization.operation_id)?;
    redeem_request.validate_public_binding().map_err(|source| {
        validation_owned(
            "offline_redeem_invalid",
            format!("Offline redemption request is invalid: {source}"),
        )
    })?;
    let requested = OfflineOperationRequest::Redeem(&redeem_request);
    let requested_binding = OfflineOperationRequestBinding::from_request(requested)?;
    let issuer = require_issuer(&app)?;
    let submission = loop {
        if let Some(response) =
            find_existing_offline_operation(&app, &issuer, requested, &requested_binding)?
        {
            return Ok(response);
        }
        match issuer.claim_submission(requested_binding)? {
            SubmissionClaim::Accepted(record) => {
                return offline_operation_reference_for_admitted_record(&record);
            }
            SubmissionClaim::Leader(submission) => break submission,
            SubmissionClaim::Follower(receiver) => {
                match wait_for_submission_outcome(receiver).await {
                    SubmissionOutcome::Accepted(record) => {
                        return offline_operation_reference_for_admitted_record(&record);
                    }
                    SubmissionOutcome::Retry | SubmissionOutcome::Pending => continue,
                }
            }
        }
    };
    // See the top-up path: this second authoritative read closes the retention
    // pruning window before a replacement transaction can be signed.
    if let Some(response) =
        find_existing_offline_operation(&app, &issuer, requested, &requested_binding)?
    {
        drop(submission);
        return Ok(response);
    }
    validate_kagemusha_v4_redeem_snapshot(&app, &redeem_request)?;
    if redeem_request.amount.public_quantity() > issuer.max_tx_value.clone() {
        return Err(validation(
            "offline_amount_exceeds_limit",
            "Offline redemption amount exceeds issuer policy.",
        ));
    }
    let authorization = redeem_request.authorization.clone();
    let instruction = RedeemKagemushaRecursiveV4::new(redeem_request.clone());
    let mut transaction = TransactionBuilder::new(
        (*app.chain_id).clone(),
        issuer.authority.clone().into(),
        iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
    )
    .with_instructions([InstructionBox::from(instruction)]);
    transaction.set_creation_time(Duration::from_millis(authorization.issued_at_ms));
    transaction.set_ttl(Duration::from_millis(
        authorization
            .expires_at_ms
            .saturating_sub(authorization.issued_at_ms),
    ));
    let tx = issuer.quote_and_sign_transaction(&app, transaction, "offline_redeem_transaction")?;
    let tx_hash = tx.hash();
    let admission = routing::handle_transaction_with_metrics(
        app.chain_id.clone(),
        app.queue.clone(),
        app.state.clone(),
        tx,
        app.telemetry.clone(),
        PATH_OFFLINE_REDEEM,
    )
    .await;
    if let Err(error) = admission {
        return reconcile_duplicate_queue_admission(
            &app,
            &issuer,
            requested,
            &requested_binding,
            error,
        );
    }
    let record = submission.accept(tx_hash)?;
    offline_operation_reference_for_admitted_record(&record)
}

fn kagemusha_v4_snapshot_time_ms(state: &impl StateReadOnly) -> u64 {
    state.latest_block().map_or(0, |block| {
        u64::try_from(block.header().creation_time().as_millis()).unwrap_or(u64::MAX)
    })
}

fn validate_kagemusha_v4_topup_snapshot(
    app: &SharedAppState,
    request: &OfflineTopUpRequest,
) -> Result<(), Error> {
    if request.current_note.chain_id != *app.chain_id {
        return Err(validation(
            "offline_wrong_chain",
            "Offline top-up request targets a different chain.",
        ));
    }
    let state = app.state.view();
    let world = state.world();
    let definition = world
        .asset_definition(request.asset.definition())
        .map_err(|_| {
            validation(
                "offline_asset_not_found",
                "Offline top-up asset definition is not registered.",
            )
        })?;
    let live_scale = definition.spec().scale().ok_or_else(|| {
        validation(
            "offline_asset_scale_invalid",
            "Offline payments require a fixed live asset scale.",
        )
    })?;
    if request.amount.scale != live_scale {
        return Err(validation(
            "offline_asset_scale_mismatch",
            "Offline top-up amount scale differs from the live asset scale.",
        ));
    }
    let block_height = u64::try_from(state.height()).unwrap_or(u64::MAX);
    ensure_kagemusha_v4_transaction_release(
        iroha_core::smartcontracts::isi::offline::resolve_kagemusha_recursive_transaction_release_v4(
            world,
            &state.kagemusha_release_catalog,
            &request.artifact_binding,
            block_height,
            block_height,
            app.chain_id.as_ref(),
            request.asset.definition(),
            live_scale,
        ),
        true,
    )?;
    let zk_state = world
        .zk_assets()
        .get(request.asset.definition())
        .ok_or_else(|| {
            validation(
                "offline_confidential_state_unavailable",
                "Offline top-up asset has no confidential tree state.",
            )
        })?;
    let shield_binding = zk_state.vk_shield.as_ref().ok_or_else(|| {
        validation(
            "offline_topup_shield_verifier_unavailable",
            "Offline top-up asset has no bound shield verifier.",
        )
    })?;
    if request.shield_evidence.proof.vk_ref != shield_binding.id
        || request.shield_evidence.proof.vk_commitment != Some(shield_binding.commitment)
    {
        return Err(validation(
            "offline_topup_shield_verifier_mismatch",
            "Offline top-up proof does not use the asset-bound shield verifier.",
        ));
    }
    let authoritative_initial_root =
        iroha_core::zk::confidential_v2::compute_confidential_root_v2(&zk_state.commitments)
            .map_err(|error| {
                validation_owned(
                    "offline_confidential_state_invalid",
                    format!("Offline confidential tree is invalid: {error}"),
                )
            })?;
    let authoritative_leaf_index = u32::try_from(zk_state.commitments.len()).map_err(|_| {
        validation(
            "offline_topup_tree_full",
            "Offline confidential tree position exceeds the protocol index.",
        )
    })?;
    if authoritative_leaf_index
        >= iroha_data_model::offline::KAGEMUSHA_TOPUP_SHIELD_TREE_CAPACITY_V2
        || zk_state
            .commitments
            .contains(&request.current_note.note_commitment)
        || zk_state
            .nullifiers
            .contains(&request.current_note.spend_nullifier)
    {
        return Err(validation(
            "offline_topup_state_conflict",
            "Offline top-up note conflicts with existing confidential state.",
        ));
    }
    let mut commitments_after = zk_state.commitments.clone();
    commitments_after.push(request.current_note.note_commitment);
    let authoritative_finalized_root =
        iroha_core::zk::confidential_v2::compute_confidential_root_v2(&commitments_after).map_err(
            |error| {
                validation_owned(
                    "offline_confidential_state_invalid",
                    format!("Offline confidential tree is invalid after append: {error}"),
                )
            },
        )?;
    if request.shield_evidence.initial_root != authoritative_initial_root
        || request.shield_evidence.finalized_root != authoritative_finalized_root
        || request.shield_evidence.leaf_index != authoritative_leaf_index
    {
        return Err(validation(
            "offline_topup_snapshot_stale",
            "Offline top-up root or leaf index is stale at the evaluated snapshot.",
        ));
    }
    request
        .validate_authorization_at(kagemusha_v4_snapshot_time_ms(&state))
        .map_err(|err| {
            validation_owned(
                "offline_authorization_invalid",
                format!("Offline top-up authorization is not live at chain time: {err}"),
            )
        })
}

fn validate_kagemusha_v4_redeem_snapshot(
    app: &SharedAppState,
    request: &OfflineRedeemRequest,
) -> Result<(), Error> {
    if request.bundle.statement.chain_id != *app.chain_id {
        return Err(validation(
            "offline_wrong_chain",
            "Offline redemption request targets a different chain.",
        ));
    }
    let state = app.state.view();
    let world = state.world();
    let definition = world
        .asset_definition(&request.bundle.statement.asset)
        .map_err(|_| {
            validation(
                "offline_asset_not_found",
                "Offline redemption asset definition is not registered.",
            )
        })?;
    let live_scale = definition.spec().scale().ok_or_else(|| {
        validation(
            "offline_asset_scale_invalid",
            "Offline payments require a fixed live asset scale.",
        )
    })?;
    if request.amount.scale != live_scale || request.bundle.statement.asset_scale != live_scale {
        return Err(validation(
            "offline_asset_scale_mismatch",
            "Offline redemption scale differs from the live asset scale.",
        ));
    }
    let block_height = u64::try_from(state.height()).unwrap_or(u64::MAX);
    ensure_kagemusha_v4_transaction_release(
        iroha_core::smartcontracts::isi::offline::resolve_kagemusha_recursive_transaction_release_v4(
            world,
            &state.kagemusha_release_catalog,
            &request.bundle.statement.artifact_binding,
            request.block_height,
            block_height,
            app.chain_id.as_ref(),
            &request.bundle.statement.asset,
            live_scale,
        ),
        false,
    )?;
    if let Some(change) = request.offline_change.as_ref() {
        ensure_kagemusha_v4_transaction_release(
            iroha_core::smartcontracts::isi::offline::resolve_kagemusha_recursive_transaction_release_v4(
                world,
                &state.kagemusha_release_catalog,
                &change.bundle.statement.artifact_binding,
                request.block_height,
                block_height,
                &change.bundle.statement.chain_id,
                &change.bundle.statement.asset,
                change.bundle.statement.asset_scale,
            ),
            true,
        )?;
    }
    request
        .validate_authorization_at(kagemusha_v4_snapshot_time_ms(&state))
        .map_err(|err| {
            validation_owned(
                "offline_authorization_invalid",
                format!("Offline redemption authorization is not live at chain time: {err}"),
            )
        })
}

fn ensure_kagemusha_v4_transaction_release(
    resolution: Result<
        iroha_core::smartcontracts::isi::offline::KagemushaRecursiveTransactionReleaseV4,
        String,
    >,
    issuance_required: bool,
) -> Result<(), Error> {
    let resolved = resolution.map_err(|error| Error::AppServiceUnavailable {
        code: "offline_recursive_release_invalid",
        message: format!("The authenticated ABI-21 V4 release could not be resolved: {error}"),
    })?;
    ensure_kagemusha_v4_issuance_window(resolved.issuance_active, issuance_required)
}

fn ensure_kagemusha_v4_issuance_window(
    issuance_active: bool,
    issuance_required: bool,
) -> Result<(), Error> {
    if issuance_required && !issuance_active {
        return Err(Error::AppServiceUnavailable {
            code: "offline_recursive_release_outside_issuance_window",
            message: "The selected authenticated ABI-21 V4 release is outside its issuance window."
                .to_owned(),
        });
    }
    Ok(())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum KagemushaV2OperationKind {
    TopUp,
    Redeem,
}

impl From<KagemushaV2OperationKind> for OfflineOperationKind {
    fn from(value: KagemushaV2OperationKind) -> Self {
        match value {
            KagemushaV2OperationKind::TopUp => Self::TopUp,
            KagemushaV2OperationKind::Redeem => Self::Redeem,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum OfflineOperationRequest<TopUp, Redeem> {
    TopUp(TopUp),
    Redeem(Redeem),
}

type OfflineOperationRequestOwned =
    OfflineOperationRequest<Box<OfflineTopUpRequest>, Box<OfflineRedeemRequest>>;
type OfflineOperationRequestRef<'a> =
    OfflineOperationRequest<&'a OfflineTopUpRequest, &'a OfflineRedeemRequest>;

impl<TopUp, Redeem> OfflineOperationRequest<TopUp, Redeem> {
    const fn kind(&self) -> KagemushaV2OperationKind {
        match self {
            Self::TopUp(_) => KagemushaV2OperationKind::TopUp,
            Self::Redeem(_) => KagemushaV2OperationKind::Redeem,
        }
    }
}

impl<'a> OfflineOperationRequestRef<'a> {
    fn authorization(self) -> &'a iroha_data_model::offline::KagemushaRequestAuthorizationV2 {
        match self {
            Self::TopUp(request) => &request.authorization,
            Self::Redeem(request) => &request.authorization,
        }
    }

    fn into_owned(self) -> OfflineOperationRequestOwned {
        match self {
            Self::TopUp(request) => OfflineOperationRequest::TopUp(Box::new(request.clone())),
            Self::Redeem(request) => OfflineOperationRequest::Redeem(Box::new(request.clone())),
        }
    }
}

impl OfflineOperationRequestOwned {
    fn as_ref(&self) -> OfflineOperationRequestRef<'_> {
        match self {
            Self::TopUp(request) => OfflineOperationRequest::TopUp(request.as_ref()),
            Self::Redeem(request) => OfflineOperationRequest::Redeem(request.as_ref()),
        }
    }

    fn authorization(&self) -> &iroha_data_model::offline::KagemushaRequestAuthorizationV2 {
        match self {
            Self::TopUp(request) => &request.authorization,
            Self::Redeem(request) => &request.authorization,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct OfflineOperationRequestBinding {
    operation_id: [u8; 32],
    kind: KagemushaV2OperationKind,
    canonical_request_digest: [u8; 32],
    submitted_at_ms: u64,
    expires_at_ms: u64,
}

impl OfflineOperationRequestBinding {
    fn from_request(request: OfflineOperationRequestRef<'_>) -> Result<Self, Error> {
        let authorization = request.authorization();
        Ok(Self {
            operation_id: authorization.operation_id,
            kind: request.kind(),
            canonical_request_digest: canonical_offline_request_digest(request)?,
            submitted_at_ms: authorization.issued_at_ms,
            expires_at_ms: authorization.expires_at_ms,
        })
    }
}

fn canonical_offline_request_digest(
    request: OfflineOperationRequestRef<'_>,
) -> Result<[u8; 32], Error> {
    let canonical = match request {
        OfflineOperationRequest::TopUp(request) => norito::to_bytes(request),
        OfflineOperationRequest::Redeem(request) => norito::to_bytes(request),
    }
    .map_err(|source| Error::SerializationFailure {
        context: "offline_request_binding",
        source: Box::new(source),
    })?;
    Ok(Hash::new(canonical).into())
}

fn ensure_same_offline_request_binding(
    existing: &OfflineOperationRequestBinding,
    requested: &OfflineOperationRequestBinding,
) -> Result<(), Error> {
    if existing == requested {
        return Ok(());
    }
    Err(operation_id_conflict())
}

fn ensure_same_offline_request<TopUp: PartialEq, Redeem: PartialEq>(
    existing: &OfflineOperationRequest<TopUp, Redeem>,
    requested: &OfflineOperationRequest<TopUp, Redeem>,
) -> Result<(), Error> {
    if existing == requested {
        return Ok(());
    }
    Err(operation_id_conflict())
}

fn operation_id_conflict() -> Error {
    Error::AppConflict {
        code: "operation_id_conflict",
        message: "Offline operation id is already bound to a different request.".to_owned(),
    }
}

#[derive(Debug, Clone)]
struct OfflineOperationRecord {
    request: OfflineOperationRequestOwned,
    transaction_hash: HashOf<SignedTransaction>,
    submitted_at_ms: u64,
}

impl OfflineOperationRecord {
    fn binding(&self) -> Result<OfflineOperationRequestBinding, Error> {
        OfflineOperationRequestBinding::from_request(self.request.as_ref())
    }
}

#[derive(Debug, Clone)]
struct AdmittedOfflineOperationRecord {
    binding: OfflineOperationRequestBinding,
    transaction_hash: HashOf<SignedTransaction>,
}

#[derive(Debug)]
struct OfflineOperationRegistry {
    records: BTreeMap<[u8; 32], AdmittedOfflineOperationRecord>,
    in_flight: BTreeMap<[u8; 32], InFlightSubmission>,
    max_entries: NonZeroUsize,
    max_accounted_bytes: NonZeroUsize,
}

impl OfflineOperationRegistry {
    fn new(max_entries: NonZeroUsize, max_accounted_bytes: NonZeroUsize) -> Self {
        Self {
            records: BTreeMap::new(),
            in_flight: BTreeMap::new(),
            max_entries,
            max_accounted_bytes,
        }
    }

    fn accounted_bytes(&self) -> usize {
        self.tracked_entries()
            .saturating_mul(ADMITTED_OPERATION_ACCOUNTED_BYTES)
    }

    fn tracked_entries(&self) -> usize {
        self.records.len().saturating_add(self.in_flight.len())
    }

    fn has_capacity_for_new_operation(&self) -> bool {
        self.tracked_entries().saturating_add(1) <= self.max_entries.get()
            && self
                .accounted_bytes()
                .saturating_add(ADMITTED_OPERATION_ACCOUNTED_BYTES)
                <= self.max_accounted_bytes.get()
    }

    fn prune_expired(&mut self, now_ms: u64) {
        self.records.retain(|_, record| {
            offline_operation_is_retained(record.binding.expires_at_ms, now_ms)
        });
    }

    fn get(&self, operation_id: &[u8; 32]) -> Option<&AdmittedOfflineOperationRecord> {
        self.records.get(operation_id)
    }

    fn insert_reserved(&mut self, record: AdmittedOfflineOperationRecord) {
        self.records.insert(record.binding.operation_id, record);
        debug_assert!(self.tracked_entries() <= self.max_entries.get());
        debug_assert!(self.accounted_bytes() <= self.max_accounted_bytes.get());
    }
}

fn require_idempotency_key(headers: &HeaderMap, operation_id: [u8; 32]) -> Result<(), Error> {
    if operation_id == [0; 32] {
        return Err(Error::AppQueryValidation {
            code: "operation_id_invalid",
            message: "The signed offline operation id must be non-zero.".to_owned(),
        });
    }
    let expected = hex::encode(operation_id);
    let actual = validated_idempotency_key(headers)?;
    if actual != expected {
        return Err(Error::AppConflict {
            code: "idempotency_key_conflict",
            message: "Idempotency-Key does not match the signed operation id.".to_owned(),
        });
    }
    Ok(())
}

fn validated_idempotency_key(headers: &HeaderMap) -> Result<&str, Error> {
    let mut values = headers.get_all("idempotency-key").iter();
    let Some(raw) = values.next() else {
        return Err(Error::AppQueryValidation {
            code: "idempotency_key_missing",
            message: "Offline commands require Idempotency-Key equal to the signed operation id."
                .to_owned(),
        });
    };
    if values.next().is_some() {
        return Err(Error::AppQueryValidation {
            code: "idempotency_key_invalid",
            message: "Offline commands require exactly one Idempotency-Key header.".to_owned(),
        });
    }
    let actual = raw.to_str().map_err(|_| Error::AppQueryValidation {
        code: "idempotency_key_invalid",
        message: "Idempotency-Key must be lowercase hexadecimal ASCII.".to_owned(),
    })?;
    if actual.len() != 64
        || actual.bytes().any(|byte| !byte.is_ascii_hexdigit())
        || actual.bytes().any(|byte| byte.is_ascii_uppercase())
    {
        return Err(Error::AppQueryValidation {
            code: "idempotency_key_invalid",
            message: "Idempotency-Key must be exactly 64 lowercase hexadecimal characters."
                .to_owned(),
        });
    }
    Ok(actual)
}

impl OfflineCommandRuntime {
    fn claim_submission(
        self: &Arc<Self>,
        binding: OfflineOperationRequestBinding,
    ) -> Result<SubmissionClaim, Error> {
        let operation_id = binding.operation_id;

        // Accepted bindings and in-flight reservations share one capacity and
        // one mutex. The transition from reservation to admitted binding is
        // therefore atomic: no request can observe an absent operation between
        // the two states or overbook memory while submissions are stalled.
        let mut admission = self.admission.lock();
        let now_ms = now_ms();
        admission.prune_expired(now_ms);
        if let Some(existing) = admission.get(&operation_id) {
            ensure_same_offline_request_binding(&existing.binding, &binding)?;
            return Ok(SubmissionClaim::Accepted(existing.clone()));
        }
        if let Some(existing) = admission.in_flight.get(&operation_id) {
            ensure_same_offline_request_binding(&existing.binding, &binding)?;
            return Ok(SubmissionClaim::Follower(existing.updates.subscribe()));
        }
        if !admission.has_capacity_for_new_operation() {
            return Err(Error::AppServiceUnavailable {
                code: "offline_operation_capacity_exhausted",
                message: "Offline operation admission capacity is exhausted; retry after an in-flight submission completes or an admitted binding expires.".to_owned(),
            });
        }

        let token = Arc::new(());
        let (updates, _) = watch::channel(SubmissionOutcome::Pending);
        admission.in_flight.insert(
            operation_id,
            InFlightSubmission {
                binding,
                token: Arc::clone(&token),
                updates: updates.clone(),
            },
        );
        Ok(SubmissionClaim::Leader(SubmissionLeader {
            issuer: Arc::clone(self),
            operation_id,
            token,
            binding,
            updates,
            active: true,
        }))
    }

    fn record_admitted_operation(
        &self,
        record: AdmittedOfflineOperationRecord,
        token: &Arc<()>,
    ) -> Result<AdmittedOfflineOperationRecord, Error> {
        let operation_id = record.binding.operation_id;
        let mut admission = self.admission.lock();
        admission.prune_expired(now_ms());
        if let Some(existing) = admission.get(&operation_id).cloned() {
            ensure_same_offline_request_binding(&existing.binding, &record.binding)?;
            if admission
                .in_flight
                .get(&operation_id)
                .is_some_and(|entry| Arc::ptr_eq(&entry.token, token))
            {
                admission.in_flight.remove(&operation_id);
            }
            return Ok(existing);
        }
        let owns_reservation = admission
            .in_flight
            .get(&operation_id)
            .is_some_and(|entry| Arc::ptr_eq(&entry.token, token));
        if !owns_reservation {
            return Err(Error::AppServiceUnavailable {
                code: "offline_operation_admission_inconsistent",
                message: "The accepted offline operation lost its admission reservation."
                    .to_owned(),
            });
        }
        admission.in_flight.remove(&operation_id);
        admission.insert_reserved(record.clone());
        Ok(record)
    }
}

impl SubmissionLeader {
    fn accept(
        mut self,
        transaction_hash: HashOf<SignedTransaction>,
    ) -> Result<AdmittedOfflineOperationRecord, Error> {
        let record = AdmittedOfflineOperationRecord {
            binding: self.binding,
            transaction_hash,
        };
        match self
            .issuer
            .record_admitted_operation(record.clone(), &self.token)
        {
            Ok(admitted) => {
                self.finish(SubmissionOutcome::Accepted(admitted.clone()));
                Ok(admitted)
            }
            Err(error) => {
                iroha_logger::error!(
                    ?error,
                    operation_id = %hex::encode(self.operation_id),
                    "accepted offline operation could not transition its admission reservation"
                );
                self.finish(SubmissionOutcome::Retry);
                Err(error)
            }
        }
    }

    fn finish(&mut self, outcome: SubmissionOutcome) {
        if !self.active {
            return;
        }
        let mut admission = self.issuer.admission.lock();
        if admission
            .in_flight
            .get(&self.operation_id)
            .is_some_and(|entry| Arc::ptr_eq(&entry.token, &self.token))
        {
            admission.in_flight.remove(&self.operation_id);
        }
        let _ = self.updates.send_replace(outcome);
        self.active = false;
    }
}

impl Drop for SubmissionLeader {
    fn drop(&mut self) {
        self.finish(SubmissionOutcome::Retry);
    }
}

async fn wait_for_submission_outcome(
    mut receiver: watch::Receiver<SubmissionOutcome>,
) -> SubmissionOutcome {
    loop {
        let outcome = receiver.borrow().clone();
        if !matches!(outcome, SubmissionOutcome::Pending) {
            return outcome;
        }
        if receiver.changed().await.is_err() {
            return SubmissionOutcome::Retry;
        }
    }
}

fn offline_operation_is_retained(expires_at_ms: u64, now_ms: u64) -> bool {
    expires_at_ms.saturating_add(OFFLINE_OPERATION_RETENTION_AFTER_EXPIRY_MS) >= now_ms
}

fn find_admitted_offline_operation(
    issuer: &OfflineCommandRuntime,
    requested_binding: &OfflineOperationRequestBinding,
) -> Result<Option<AdmittedOfflineOperationRecord>, Error> {
    let mut admission = issuer.admission.lock();
    let now_ms = now_ms();
    admission.prune_expired(now_ms);
    let operation_id = requested_binding.operation_id;
    let Some(existing) = admission.get(&operation_id) else {
        return Ok(None);
    };
    ensure_same_offline_request_binding(&existing.binding, requested_binding)?;
    Ok(Some(existing.clone()))
}

fn offline_operation_status_uri(operation_id: [u8; 32]) -> String {
    format!("/v1/offline/operations/{}", hex::encode(operation_id))
}

fn offline_operation_reference_response(
    operation_id: [u8; 32],
    kind: OfflineOperationKind,
    transaction_hash: String,
    submitted_at_ms: u64,
) -> Result<AxResponse, Error> {
    let status_uri = offline_operation_status_uri(operation_id);
    let payload = OfflineOperationReference {
        operation_id: hex::encode(operation_id),
        kind,
        state: OfflineOperationState::Pending,
        transaction_hash,
        status_uri: status_uri.clone(),
        submitted_at_ms,
    };
    let mut response = crate::utils::respond_with_status_and_format(
        axum::http::StatusCode::ACCEPTED,
        payload,
        crate::utils::current_response_format(),
    );
    if let Ok(location) = axum::http::HeaderValue::from_str(&status_uri) {
        response
            .headers_mut()
            .insert(axum::http::header::LOCATION, location);
    }
    response.headers_mut().insert(
        axum::http::header::RETRY_AFTER,
        axum::http::HeaderValue::from_static("1"),
    );
    response.headers_mut().insert(
        axum::http::header::CACHE_CONTROL,
        axum::http::HeaderValue::from_static("no-store"),
    );
    Ok(response)
}

fn offline_operation_reference_for_admitted_record(
    record: &AdmittedOfflineOperationRecord,
) -> Result<AxResponse, Error> {
    offline_operation_reference_response(
        record.binding.operation_id,
        record.binding.kind.into(),
        record.transaction_hash.to_string(),
        record.binding.submitted_at_ms,
    )
}

fn parse_operation_id(raw: &str) -> Result<[u8; 32], Error> {
    if raw.len() != 64
        || raw.bytes().any(|byte| !byte.is_ascii_hexdigit())
        || raw.bytes().any(|byte| byte.is_ascii_uppercase())
    {
        return Err(Error::AppQueryValidation {
            code: "operation_id_invalid",
            message: "Offline operation id must be exactly 64 lowercase hexadecimal characters."
                .to_owned(),
        });
    }
    let bytes = hex::decode(raw).map_err(|_| Error::AppQueryValidation {
        code: "operation_id_invalid",
        message: "Offline operation id is not valid hexadecimal.".to_owned(),
    })?;
    let operation_id: [u8; 32] = bytes.try_into().map_err(|_| Error::AppQueryValidation {
        code: "operation_id_invalid",
        message: "Offline operation id must decode to 32 bytes.".to_owned(),
    })?;
    if operation_id == [0; 32] {
        return Err(Error::AppQueryValidation {
            code: "operation_id_invalid",
            message: "Offline operation id must be non-zero.".to_owned(),
        });
    }
    Ok(operation_id)
}

fn offline_operation_record_in_transaction(
    transaction: &SignedTransaction,
    issuer_authority: &AccountId,
    operation_id: [u8; 32],
) -> Option<OfflineOperationRecord> {
    if operation_id == [0; 32] || transaction.authority() != issuer_authority {
        return None;
    }
    for instruction in transaction.instructions().explicit_instructions() {
        let any = instruction.as_any();
        let candidate = if let Some(top_up) = any.downcast_ref::<TopUpKagemushaRecursiveV4>() {
            Some(OfflineOperationRequest::TopUp(&top_up.request))
        } else if let Some(redeem) = any.downcast_ref::<RedeemKagemushaRecursiveV4>() {
            Some(OfflineOperationRequest::Redeem(&redeem.request))
        } else {
            None
        };
        let Some(request) = candidate else {
            continue;
        };
        let authorization = request.authorization();
        if authorization.operation_id == operation_id {
            return Some(OfflineOperationRecord {
                request: request.into_owned(),
                transaction_hash: transaction.hash(),
                submitted_at_ms: authorization.issued_at_ms,
            });
        }
    }
    None
}

fn signed_transaction_for_entrypoint(
    entrypoint: &TransactionEntrypoint,
) -> Option<&SignedTransaction> {
    match entrypoint {
        TransactionEntrypoint::External(transaction) => Some(transaction),
        TransactionEntrypoint::SealedReveal(reveal) => Some(reveal.signed_transaction()),
        TransactionEntrypoint::SealedCommitment(_)
        | TransactionEntrypoint::PrivateKaigi(_)
        | TransactionEntrypoint::Time(_) => None,
    }
}

fn terminal_offline_operation_in_transaction(
    transaction: &SignedTransaction,
    result: &TransactionResult,
    issuer_authority: &AccountId,
    operation_id: [u8; 32],
    finalized_block_height: u64,
    server_time_ms: u64,
) -> Option<(OfflineOperationRecord, KagemushaV2CommittedFinality)> {
    let record =
        offline_operation_record_in_transaction(transaction, issuer_authority, operation_id)?;
    let transaction_hash = record.transaction_hash.to_string();
    Some((
        record,
        kagemusha_v4_committed_finality(
            operation_id,
            transaction_hash,
            finalized_block_height,
            server_time_ms,
            result
                .0
                .as_ref()
                .err()
                .map(|reason| kagemusha_v4_rejection_detail(Some(reason))),
        ),
    ))
}

fn find_pending_offline_operation_by_id(
    app: &SharedAppState,
    issuer_authority: &AccountId,
    operation_id: [u8; 32],
) -> Option<OfflineOperationRecord> {
    let state = app.state.view();
    for accepted in app.queue.all_transactions(&state) {
        let Some(transaction) = accepted.external() else {
            continue;
        };
        if let Some(record) =
            offline_operation_record_in_transaction(transaction, issuer_authority, operation_id)
        {
            return Some(record);
        }
    }
    None
}

fn find_existing_offline_operation(
    app: &SharedAppState,
    issuer: &OfflineCommandRuntime,
    requested: OfflineOperationRequestRef<'_>,
    requested_binding: &OfflineOperationRequestBinding,
) -> Result<Option<AxResponse>, Error> {
    if let Some(existing) = find_admitted_offline_operation(issuer, requested_binding)? {
        return offline_operation_reference_for_admitted_record(&existing).map(Some);
    }

    let authorization = requested.authorization();
    if let Some(existing) =
        find_pending_offline_operation_by_id(app, &issuer.authority, authorization.operation_id)
    {
        ensure_same_offline_request(&existing.request.as_ref(), &requested)?;
        return offline_operation_reference_response(
            authorization.operation_id,
            existing.request.kind().into(),
            existing.transaction_hash.to_string(),
            existing.submitted_at_ms,
        )
        .map(Some);
    }

    let Some(finality) = find_committed_kagemusha_v4_operation(app, issuer, requested)? else {
        return Ok(None);
    };
    offline_operation_reference_response(
        authorization.operation_id,
        requested.kind().into(),
        finality.transaction_hash,
        authorization.issued_at_ms,
    )
    .map(Some)
}

fn is_duplicate_queue_admission_error(error: &Error) -> bool {
    matches!(
        error,
        Error::PushIntoQueue { source, .. }
            if matches!(
                source.as_ref(),
                iroha_core::queue::Error::InBlockchain | iroha_core::queue::Error::IsInQueue
            )
    )
}

fn reconcile_duplicate_queue_admission(
    app: &SharedAppState,
    issuer: &OfflineCommandRuntime,
    requested: OfflineOperationRequestRef<'_>,
    requested_binding: &OfflineOperationRequestBinding,
    admission_error: Error,
) -> Result<AxResponse, Error> {
    if !is_duplicate_queue_admission_error(&admission_error) {
        return Err(admission_error);
    }

    match find_existing_offline_operation(app, issuer, requested, requested_binding)? {
        Some(response) => Ok(response),
        None => Err(admission_error),
    }
}

fn find_terminal_offline_operation_by_id(
    app: &SharedAppState,
    issuer_authority: &AccountId,
    operation_id: [u8; 32],
) -> Result<Option<(OfflineOperationRecord, KagemushaV2CommittedFinality)>, Error> {
    let indexed_height = app
        .kura
        .get_earliest_block_height_by_offline_operation_id(issuer_authority, operation_id)
        .ok_or_else(|| Error::AppServiceUnavailable {
            code: "offline_operation_index_unavailable",
            message: "The offline operation index is still being reconstructed.".to_owned(),
        })?;
    let Some(height) = indexed_height else {
        return Ok(None);
    };
    let block = app
        .kura
        .get_block(height)
        .ok_or_else(|| Error::AppServiceUnavailable {
            code: "offline_operation_history_unavailable",
            message: "The indexed offline operation block body is not locally available."
                .to_owned(),
        })?;
    let block_ref = block.as_ref();
    let finalized_block_height = u64::try_from(height.get()).unwrap_or(u64::MAX);
    let server_time_ms =
        u64::try_from(block_ref.header().creation_time().as_millis()).unwrap_or(u64::MAX);
    for (_, entrypoint, result) in block_ref.entrypoint_results() {
        let Some(transaction) = signed_transaction_for_entrypoint(&entrypoint) else {
            continue;
        };
        if let Some(terminal) = terminal_offline_operation_in_transaction(
            transaction,
            result,
            issuer_authority,
            operation_id,
            finalized_block_height,
            server_time_ms,
        ) {
            return Ok(Some(terminal));
        }
    }

    let merge_entry = app
        .kura
        .get_merge_entry_by_carrier_height(height)
        .map_err(|error| {
            iroha_logger::warn!(
                ?error,
                operation_id = %hex::encode(operation_id),
                indexed_height = height.get(),
                "failed to resolve indexed offline operation merge carrier"
            );
            Error::AppServiceUnavailable {
                code: "offline_operation_history_unavailable",
                message: "The indexed offline operation merge entry is not locally available."
                    .to_owned(),
            }
        })?;
    if let Some(batch) = merge_entry.and_then(|entry| entry.execution_batch) {
        for execution in batch.lanes {
            if execution.entrypoints.len() != execution.results.len() {
                return Err(Error::AppServiceUnavailable {
                    code: "offline_operation_index_inconsistent",
                    message: "The indexed offline merge execution has misaligned results."
                        .to_owned(),
                });
            }
            for (entrypoint, result) in execution.entrypoints.iter().zip(&execution.results) {
                let Some(transaction) = signed_transaction_for_entrypoint(entrypoint) else {
                    continue;
                };
                if let Some(terminal) = terminal_offline_operation_in_transaction(
                    transaction,
                    result,
                    issuer_authority,
                    operation_id,
                    finalized_block_height,
                    server_time_ms,
                ) {
                    return Ok(Some(terminal));
                }
            }
        }
    }
    Err(Error::AppServiceUnavailable {
        code: "offline_operation_index_inconsistent",
        message: "The offline operation index does not match its canonical block body.".to_owned(),
    })
}

fn ensure_admitted_operation_matches_recovered_record(
    admitted: &AdmittedOfflineOperationRecord,
    recovered: &OfflineOperationRecord,
) -> Result<(), Error> {
    let recovered_binding = recovered.binding()?;
    if admitted.binding != recovered_binding
        || admitted.transaction_hash != recovered.transaction_hash
    {
        return Err(offline_operation_index_inconsistent(
            "The authoritative offline operation differs from its admitted request binding.",
        ));
    }
    Ok(())
}

fn pending_offline_operation_status(
    operation_id: [u8; 32],
    kind: KagemushaV2OperationKind,
    transaction_hash: &HashOf<SignedTransaction>,
    submitted_at_ms: u64,
) -> OfflineOperationStatus {
    OfflineOperationStatus::Pending {
        operation_id: hex::encode(operation_id),
        kind: kind.into(),
        transaction_hash: transaction_hash.to_string(),
        submitted_at_ms,
    }
}

fn rejected_offline_operation_status(
    operation_id: [u8; 32],
    kind: KagemushaV2OperationKind,
    transaction_hash: &HashOf<SignedTransaction>,
    message: String,
) -> OfflineOperationStatus {
    OfflineOperationStatus::Rejected {
        operation_id: hex::encode(operation_id),
        kind: kind.into(),
        transaction_hash: transaction_hash.to_string(),
        error: iroha_torii_shared::ErrorEnvelope::new(
            "offline_operation_rejected",
            canonical_offline_rejection_message(message),
        ),
    }
}

fn terminal_rejected_or_expired_offline_operation_status(
    entry: &crate::PipelineStatusEntry,
    operation_id: [u8; 32],
    kind: KagemushaV2OperationKind,
    transaction_hash: &HashOf<SignedTransaction>,
) -> Option<OfflineOperationStatus> {
    matches!(
        entry.kind,
        crate::PipelineStatusKind::Rejected | crate::PipelineStatusKind::Expired
    )
    .then(|| {
        rejected_offline_operation_status(
            operation_id,
            kind,
            transaction_hash,
            kagemusha_v4_rejection_detail(entry.rejection.as_ref()),
        )
    })
}

fn respond_with_offline_operation_status(status: OfflineOperationStatus) -> AxResponse {
    let pending = matches!(status, OfflineOperationStatus::Pending { .. });
    let mut response =
        crate::utils::respond_with_format(status, crate::utils::current_response_format());
    response.headers_mut().insert(
        axum::http::header::CACHE_CONTROL,
        axum::http::HeaderValue::from_static("no-store"),
    );
    if pending {
        response.headers_mut().insert(
            axum::http::header::RETRY_AFTER,
            axum::http::HeaderValue::from_static("1"),
        );
    }
    response
}

fn offline_operation_status_response(
    app: &SharedAppState,
    issuer: &OfflineCommandRuntime,
    record: &OfflineOperationRecord,
    committed: Option<&KagemushaV2CommittedFinality>,
    known_pending_in_queue: bool,
) -> Result<AxResponse, Error> {
    let operation_id = record.request.authorization().operation_id;
    let kind = record.request.kind();
    let operation_id_hex = hex::encode(operation_id);
    let applied = |finalized_block_height: u64, server_time_ms: u64| {
        if finalized_block_height == 0 || server_time_ms == 0 {
            return Err(offline_operation_index_inconsistent(
                "An applied offline operation requires a committed height and block timestamp.",
            ));
        }
        let result = match kind {
            KagemushaV2OperationKind::TopUp => {
                let anchor = load_finalized_kagemusha_v4_anchor(app, operation_id)?;
                let OfflineOperationRequest::TopUp(request) = &record.request else {
                    unreachable!("the operation kind was derived from the same typed request")
                };
                ensure_kagemusha_v4_topup_anchor_matches_request(&anchor, request)?;
                ensure_kagemusha_v4_anchor_finality_binding(
                    anchor.topup_operation_id,
                    anchor.finalized_tx_hash,
                    anchor.finalized_height,
                    operation_id,
                    &record.transaction_hash,
                    finalized_block_height,
                )?;
                let finality_proof = load_finalized_kagemusha_v4_topup_proof(
                    app,
                    finalized_block_height,
                    operation_id,
                    &anchor,
                )?;
                OfflineOperationResult::TopUp(OfflineTopUpResult {
                    transaction_hash: record.transaction_hash.to_string(),
                    finalized_block_height,
                    server_time_ms,
                    anchor,
                    finality_proof,
                })
            }
            KagemushaV2OperationKind::Redeem => {
                OfflineOperationResult::Redeem(OfflineRedeemResult {
                    transaction_hash: record.transaction_hash.to_string(),
                    finalized_block_height,
                    server_time_ms,
                })
            }
        };
        Ok::<_, Error>(OfflineOperationStatus::Applied {
            operation_id: operation_id_hex.clone(),
            result,
        })
    };
    let rejected = |message: String| {
        rejected_offline_operation_status(operation_id, kind, &record.transaction_hash, message)
    };
    let status = if let Some(finality) = committed {
        ensure_kagemusha_v4_terminal_finality_matches_record(record, finality)?;
        match &finality.outcome {
            KagemushaV2TerminalOutcome::Applied => {
                applied(finality.finalized_block_height, finality.server_time_ms)?
            }
            KagemushaV2TerminalOutcome::Rejected(message) => rejected(message.clone()),
        }
    } else if let Some((entry, _)) =
        crate::pipeline_status_local_entry(app, &record.transaction_hash)
    {
        if let Some(status) = terminal_rejected_or_expired_offline_operation_status(
            &entry,
            operation_id,
            kind,
            &record.transaction_hash,
        ) {
            status
        } else {
            match entry.kind {
                crate::PipelineStatusKind::Applied => {
                    let Some((committed_record, finality)) = find_terminal_offline_operation_by_id(
                        app,
                        &issuer.authority,
                        operation_id,
                    )?
                    else {
                        return Err(offline_operation_index_inconsistent(
                            "The applied offline operation is absent from the canonical operation index.",
                        ));
                    };
                    ensure_same_offline_request(
                        &committed_record.request.as_ref(),
                        &record.request.as_ref(),
                    )?;
                    return offline_operation_status_response(
                        app,
                        issuer,
                        &committed_record,
                        Some(&finality),
                        false,
                    );
                }
                _ => pending_offline_operation_status(
                    operation_id,
                    kind,
                    &record.transaction_hash,
                    record.submitted_at_ms,
                ),
            }
        }
    } else if known_pending_in_queue {
        // The queue scan is authoritative pending provenance for this poll.
        // Do not consult a temporarily incomplete Kura operation index and
        // turn a known pending operation into a spurious 503 during rebuild.
        pending_offline_operation_status(
            operation_id,
            kind,
            &record.transaction_hash,
            record.submitted_at_ms,
        )
    } else if let Some((committed_record, finality)) =
        find_terminal_offline_operation_by_id(app, &issuer.authority, operation_id)?
    {
        ensure_same_offline_request(&committed_record.request.as_ref(), &record.request.as_ref())?;
        return offline_operation_status_response(
            app,
            issuer,
            &committed_record,
            Some(&finality),
            false,
        );
    } else {
        let state = app.state.view();
        ensure_unproven_pending_window_is_live(
            kagemusha_v4_snapshot_time_ms(&state),
            record.request.authorization().expires_at_ms,
        )?;
        pending_offline_operation_status(
            operation_id,
            kind,
            &record.transaction_hash,
            record.submitted_at_ms,
        )
    };
    Ok(respond_with_offline_operation_status(status))
}

fn admitted_offline_operation_status_response(
    app: &SharedAppState,
    issuer: &OfflineCommandRuntime,
    admitted: &AdmittedOfflineOperationRecord,
) -> Result<AxResponse, Error> {
    let operation_id = admitted.binding.operation_id;
    if let Some((entry, _)) = crate::pipeline_status_local_entry(app, &admitted.transaction_hash) {
        if let Some(status) = terminal_rejected_or_expired_offline_operation_status(
            &entry,
            operation_id,
            admitted.binding.kind,
            &admitted.transaction_hash,
        ) {
            return Ok(respond_with_offline_operation_status(status));
        }
        match entry.kind {
            crate::PipelineStatusKind::Applied => {
                let Some((record, finality)) =
                    find_terminal_offline_operation_by_id(app, &issuer.authority, operation_id)?
                else {
                    return Err(offline_operation_index_inconsistent(
                        "The applied offline operation is absent from the canonical operation index.",
                    ));
                };
                ensure_admitted_operation_matches_recovered_record(admitted, &record)?;
                return offline_operation_status_response(
                    app,
                    issuer,
                    &record,
                    Some(&finality),
                    false,
                );
            }
            _ => {
                let status = pending_offline_operation_status(
                    operation_id,
                    admitted.binding.kind,
                    &admitted.transaction_hash,
                    admitted.binding.submitted_at_ms,
                );
                return Ok(respond_with_offline_operation_status(status));
            }
        }
    }

    if let Some((record, finality)) =
        find_terminal_offline_operation_by_id(app, &issuer.authority, operation_id)?
    {
        ensure_admitted_operation_matches_recovered_record(admitted, &record)?;
        return offline_operation_status_response(app, issuer, &record, Some(&finality), false);
    }

    let state = app.state.view();
    ensure_unproven_pending_window_is_live(
        kagemusha_v4_snapshot_time_ms(&state),
        admitted.binding.expires_at_ms,
    )?;
    let status = pending_offline_operation_status(
        operation_id,
        admitted.binding.kind,
        &admitted.transaction_hash,
        admitted.binding.submitted_at_ms,
    );
    Ok(respond_with_offline_operation_status(status))
}

pub(crate) fn handle_operation_status(
    app: &SharedAppState,
    operation_id: &str,
) -> Result<AxResponse, Error> {
    let operation_id = parse_operation_id(operation_id)?;
    let issuer = require_issuer(app)?;
    let admitted = {
        let mut admission = issuer.admission.lock();
        admission.prune_expired(now_ms());
        admission.get(&operation_id).cloned()
    };
    if let Some(admitted) = admitted {
        if let Some(pending) =
            find_pending_offline_operation_by_id(app, &issuer.authority, operation_id)
        {
            ensure_admitted_operation_matches_recovered_record(&admitted, &pending)?;
            return offline_operation_status_response(app, &issuer, &pending, None, true);
        }
        return admitted_offline_operation_status_response(app, &issuer, &admitted);
    }
    if let Some(record) = find_pending_offline_operation_by_id(app, &issuer.authority, operation_id)
    {
        return offline_operation_status_response(app, &issuer, &record, None, true);
    }
    if let Some((record, finality)) =
        find_terminal_offline_operation_by_id(app, &issuer.authority, operation_id)?
    {
        return offline_operation_status_response(app, &issuer, &record, Some(&finality), false);
    }
    Err(Error::AppNotFound {
        code: "offline_operation_not_found",
        message: "Offline operation is unknown on this Torii node.".to_owned(),
    })
}

#[derive(Debug, Clone)]
struct KagemushaV2CommittedFinality {
    operation_id: [u8; 32],
    transaction_hash: String,
    finalized_block_height: u64,
    outcome: KagemushaV2TerminalOutcome,
    server_time_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum KagemushaV2TerminalOutcome {
    Applied,
    Rejected(String),
}

fn kagemusha_v4_applied_finality(
    operation_id: [u8; 32],
    transaction_hash: String,
    finalized_block_height: u64,
    server_time_ms: u64,
) -> KagemushaV2CommittedFinality {
    kagemusha_v4_committed_finality(
        operation_id,
        transaction_hash,
        finalized_block_height,
        server_time_ms,
        None,
    )
}

fn kagemusha_v4_committed_finality(
    operation_id: [u8; 32],
    transaction_hash: String,
    finalized_block_height: u64,
    server_time_ms: u64,
    rejection: Option<String>,
) -> KagemushaV2CommittedFinality {
    KagemushaV2CommittedFinality {
        operation_id,
        transaction_hash,
        finalized_block_height,
        outcome: rejection.map_or(KagemushaV2TerminalOutcome::Applied, |message| {
            KagemushaV2TerminalOutcome::Rejected(canonical_offline_rejection_message(message))
        }),
        server_time_ms,
    }
}

fn kagemusha_v4_rejection_detail(rejection: Option<&TransactionRejectionReason>) -> String {
    canonical_offline_rejection_message(
        rejection.map_or_else(|| "no rejection reason".to_owned(), ToString::to_string),
    )
}

fn canonical_offline_rejection_message(message: String) -> String {
    if crate::utils::is_valid_error_message(&message) {
        message
    } else {
        "The offline operation was rejected.".to_owned()
    }
}

fn offline_operation_index_inconsistent(message: impl Into<String>) -> Error {
    Error::AppServiceUnavailable {
        code: "offline_operation_index_inconsistent",
        message: message.into(),
    }
}

fn ensure_unproven_pending_window_is_live(
    snapshot_time_ms: u64,
    expires_at_ms: u64,
) -> Result<(), Error> {
    if snapshot_time_ms <= expires_at_ms {
        return Ok(());
    }
    Err(offline_operation_index_inconsistent(
        "The accepted offline operation expired without queue, pipeline, or canonical terminal provenance.",
    ))
}

fn ensure_kagemusha_v4_terminal_finality_matches_record(
    record: &OfflineOperationRecord,
    finality: &KagemushaV2CommittedFinality,
) -> Result<(), Error> {
    if finality.operation_id == [0; 32]
        || finality.operation_id != record.request.authorization().operation_id
        || finality.transaction_hash != record.transaction_hash.to_string()
        || finality.finalized_block_height == 0
        || finality.server_time_ms == 0
    {
        return Err(offline_operation_index_inconsistent(
            "The terminal offline operation identity, transaction, height, or timestamp is incomplete.",
        ));
    }
    Ok(())
}

fn find_committed_kagemusha_v4_operation(
    app: &SharedAppState,
    issuer: &OfflineCommandRuntime,
    requested: OfflineOperationRequestRef<'_>,
) -> Result<Option<KagemushaV2CommittedFinality>, Error> {
    let authorization = requested.authorization();
    let Some((record, finality)) =
        find_terminal_offline_operation_by_id(app, &issuer.authority, authorization.operation_id)?
    else {
        return Ok(None);
    };
    ensure_same_offline_request(&record.request.as_ref(), &requested)?;
    Ok(Some(finality))
}

fn kagemusha_v4_anchor_state_key(operation_id: [u8; 32]) -> Result<StatePath, Error> {
    if operation_id == [0; 32] {
        return Err(offline_operation_index_inconsistent(
            "A finalized top-up anchor requires a non-zero operation id.",
        ));
    }
    format!("kagemusha_v4_topup_anchor_{}", hex::encode(operation_id))
        .parse()
        .map_err(|err| {
            offline_operation_index_inconsistent(format!(
                "Failed to derive the finalized top-up anchor key: {err}"
            ))
        })
}

fn ensure_kagemusha_v4_topup_anchor_matches_request(
    anchor: &KagemushaRecursiveSpendTopUpAnchorV4,
    request: &OfflineTopUpRequest,
) -> Result<(), Error> {
    if anchor.chain_id != request.current_note.chain_id
        || anchor.payer != request.authorization.authority
        || anchor.asset != request.asset
        || anchor.asset_scale != request.amount.scale
        || anchor.amount != request.amount
        || anchor.current_note != request.current_note
        || anchor.topup_operation_id != request.authorization.operation_id
        || anchor.topup_operation_id != request.operation_id
        || anchor.artifact_binding != request.artifact_binding
    {
        return Err(offline_operation_index_inconsistent(
            "The finalized top-up anchor does not match the admitted signed request.",
        ));
    }
    Ok(())
}

fn ensure_kagemusha_v4_anchor_finality_binding(
    anchor_operation_id: [u8; 32],
    anchor_transaction_hash: [u8; 32],
    anchor_height: u64,
    operation_id: [u8; 32],
    transaction_hash: &HashOf<SignedTransaction>,
    finalized_block_height: u64,
) -> Result<(), Error> {
    if anchor_operation_id == [0; 32]
        || operation_id == [0; 32]
        || anchor_operation_id != operation_id
        || anchor_transaction_hash == [0; 32]
        || anchor_transaction_hash.as_slice() != transaction_hash.as_ref()
        || anchor_height != finalized_block_height
        || finalized_block_height == 0
    {
        return Err(offline_operation_index_inconsistent(
            "The top-up anchor operation, transaction, or height differs from terminal finality.",
        ));
    }
    Ok(())
}

fn load_finalized_kagemusha_v4_anchor(
    app: &SharedAppState,
    operation_id: [u8; 32],
) -> Result<KagemushaRecursiveSpendTopUpAnchorV4, Error> {
    let key = kagemusha_v4_anchor_state_key(operation_id)?;
    let world = app.state.world_view();
    let archive = world.smart_contract_state().get(&key).ok_or_else(|| {
        offline_operation_index_inconsistent(
            "The finalized top-up anchor is missing from canonical chain state.",
        )
    })?;
    let anchor: KagemushaRecursiveSpendTopUpAnchorV4 =
        norito::decode_from_bytes(archive).map_err(|err| {
            offline_operation_index_inconsistent(format!(
                "The finalized top-up anchor is invalid: {err}"
            ))
        })?;
    anchor.validate_public_binding().map_err(|err| {
        offline_operation_index_inconsistent(format!(
            "The finalized top-up anchor failed validation: {err}"
        ))
    })?;
    let canonical = norito::to_bytes(&anchor).map_err(|err| {
        offline_operation_index_inconsistent(format!(
            "The finalized top-up anchor could not be canonically re-encoded: {err}"
        ))
    })?;
    if anchor.topup_operation_id != operation_id || canonical.as_slice() != archive.as_slice() {
        return Err(offline_operation_index_inconsistent(
            "The finalized top-up anchor has a mismatched operation id or non-canonical encoding.",
        ));
    }
    Ok(anchor)
}

fn load_finalized_kagemusha_v4_topup_proof(
    app: &SharedAppState,
    finalized_block_height: u64,
    operation_id: [u8; 32],
    anchor: &KagemushaRecursiveSpendTopUpAnchorV4,
) -> Result<OfflineTopUpFinalityProof, Error> {
    let proof = app
        .kura
        .kagemusha_topup_finality_proof_v2(finalized_block_height, operation_id)
        .map_err(|_| offline_topup_finality_proof_unavailable())?
        .ok_or_else(offline_topup_finality_proof_unavailable)?;
    let anchor_ref = anchor
        .compact_ref()
        .map_err(|_| offline_topup_finality_proof_unavailable())?;
    if proof.anchor != anchor_ref || proof.validate_structure().is_err() {
        return Err(offline_topup_finality_proof_unavailable());
    }
    Ok(proof)
}

fn offline_topup_finality_proof_unavailable() -> Error {
    Error::AppServiceUnavailable {
        code: "offline_topup_finality_proof_unavailable",
        message: "The finalized top-up proof is not available yet.".to_owned(),
    }
}

fn require_issuer(app: &AppState) -> Result<Arc<OfflineCommandRuntime>, Error> {
    let issuer = app
        .offline_commands
        .clone()
        .ok_or_else(|| Error::AppServiceUnavailable {
            code: "offline_service_unavailable",
            message: "Offline operation signing is not configured on this Torii node.".to_owned(),
        })?;
    ensure_offline_command_authority_ready(app, &issuer)?;
    Ok(issuer)
}

pub(crate) fn ensure_offline_command_authority_ready(
    app: &AppState,
    issuer: &OfflineCommandRuntime,
) -> Result<(), Error> {
    let state = app.state.view();
    let fee_asset_selector = app.state.nexus_snapshot().fees.fee_asset_id;
    ensure_offline_command_authority_ready_in_world(
        state.world(),
        issuer,
        &fee_asset_selector,
        kagemusha_v4_snapshot_time_ms(&state),
    )
}

pub(super) fn ensure_offline_command_authority_ready_in_world(
    world: &impl WorldReadOnly,
    issuer: &OfflineCommandRuntime,
    fee_asset_selector: &str,
    snapshot_time_ms: u64,
) -> Result<(), Error> {
    if world.account(&issuer.authority).is_err()
        || !iroha_core::smartcontracts::isi::offline::isi::world_has_offline_escrow_manager_permission(
            world,
            &issuer.authority,
        )
    {
        return Err(Error::AppServiceUnavailable {
            code: "offline_command_authority_not_ready",
            message: "Offline command authority is not registered with the exact CanManageOfflineEscrow permission."
                .to_owned(),
        });
    }

    let fee_asset_definition =
        routing::resolve_asset_definition_selector(world, fee_asset_selector, snapshot_time_ms)
            .map_err(|error| {
                iroha_logger::error!(
                    ?error,
                    %fee_asset_selector,
                    "offline command authority XOR fee asset could not be resolved"
                );
                Error::AppServiceUnavailable {
                    code: "offline_command_fee_asset_not_ready",
                    message: "Offline command authority XOR fee asset is not available.".to_owned(),
                }
            })?;
    let fee_asset = AssetId::new(fee_asset_definition, issuer.authority.clone());
    let balance = world
        .asset(&fee_asset)
        .map(|entry| entry.value().as_ref().clone())
        .unwrap_or_else(|_| Quantity::zero());
    if balance < issuer.minimum_xor_balance {
        return Err(Error::AppServiceUnavailable {
            code: "offline_command_authority_unfunded",
            message: "Offline command authority does not meet its configured minimum XOR balance."
                .to_owned(),
        });
    }
    Ok(())
}

fn offline_transaction_signing_error(
    context: &'static str,
    source: impl std::fmt::Display,
) -> Error {
    iroha_logger::error!(%context, error = %source, "offline operation signer failed");
    Error::Query(ValidationFail::InternalError(
        "Offline operation signer failed to sign the transaction.".to_owned(),
    ))
}

fn reject_x_iroha_auth_headers(headers: &HeaderMap) -> Result<(), Error> {
    for name in [
        app_auth::HEADER_ACCOUNT,
        app_auth::HEADER_SIGNATURE,
        app_auth::HEADER_TIMESTAMP_MS,
        app_auth::HEADER_NONCE,
        app_auth::HEADER_WITNESS,
    ] {
        if headers.contains_key(name) {
            return Err(Error::AppForbidden {
                code: "offline_auth_header_unsupported",
                message: "Offline commands authenticate through their signed request body; X-Iroha canonical auth headers are not accepted.".to_owned(),
            });
        }
    }
    Ok(())
}

/// Validate body-independent Offline command headers before payload decoding.
pub(crate) fn validate_command_headers_before_body(headers: &HeaderMap) -> Result<(), Error> {
    reject_x_iroha_auth_headers(headers)?;
    validated_idempotency_key(headers).map(|_| ())
}

fn now_ms() -> u64 {
    let duration = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    u64::try_from(duration.as_millis()).unwrap_or(u64::MAX)
}

fn validation(code: &'static str, message: &'static str) -> Error {
    validation_owned(code, message.to_owned())
}

fn validation_owned(code: &'static str, message: String) -> Error {
    Error::AppQueryValidation { code, message }
}

#[cfg(test)]
mod tests;
