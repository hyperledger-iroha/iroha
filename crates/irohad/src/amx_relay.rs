//! Supervised native AMX delivery from authenticated local history through durable workflows.
//!
//! Source files never supply authority. Core's opaque intent binds the original certified
//! carrier, record and destination; explicit route configuration owns signing and fee custody.
//! Restart selects that source again and resumes the existing exact-byte workflow journal.
//!
//! Each route sweeps its source root's history again and again. A sweep first offers the
//! epoch-boundary handoffs it has not seen applied, found by walking the authenticated epoch
//! chain forward with a constant-space cursor, and then scans every height from H2.
//! A destination follows the
//! source only through those handoffs, so a restarted relay must not make a new one wait
//! behind the whole ordinary history. The order of heights is the only difference: both
//! passes use the same discovery, admission, handoff order and authentication.

use std::{
    collections::{BTreeMap, BTreeSet},
    fs::File,
    io::Read as _,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::Duration,
};

use eyre::{Result, eyre};
use iroha::{
    client::{AccountClient, AccountTransactionDraft, AccountWorkflowContext, Client},
    workflow::{
        AttemptEvidenceKindV1, BuiltStepPayload, CommittedOutcome, DriverIdentityV1,
        FileWorkflowStorage, StepContext, StepDescriptorV1, StepFailure, SystemWorkflowClock,
        TransactionIdentityV1, TransactionStateV1, WorkflowClock, WorkflowDriver, WorkflowEngine,
        WorkflowError, WorkflowErrorCode, WorkflowFuture, WorkflowHandle, WorkflowKindV1,
        WorkflowLedger, WorkflowPlanV1, WorkflowProgressV1, WorkflowRunOptions, WorkflowStage,
        WorkflowStatusV1, WorkflowStorage, contract::MAX_DISPATCHES_PER_IDENTITY_V1, domain_digest,
    },
};
use iroha_config::parameters::actual::{AmxRelay, AmxRelayRoute};
use iroha_core::{
    query::native_receipts::{
        NativeAmxRelayDescriptorV1, NativeAmxRelayIntentV1, NativeAmxRelaySourceV1, amx_relays_to,
    },
    state::State,
};
use iroha_data_model::{
    NetworkId,
    block::consensus::SumeragiRootScope,
    isi::{
        InstructionBox,
        sumeragi_amx::{RelayGlobalAmxHandoffV1, SettleAmxV1},
    },
    sumeragi_finality::{
        MAX_SIGNED_GENESIS_BYTES_V1, SignedGenesisPinsV1, SumeragiFinalityVerifier,
        authenticate_signed_genesis_v1, authenticated_genesis,
    },
    transaction::FeePaymentIntent,
};
use iroha_futures::supervisor::{Child, OnShutdown, ShutdownSignal};
use iroha_model_base::metadata::Metadata;
use sha2::{Digest as _, Sha256};

mod admission;
mod boundaries;
#[cfg(any(test, feature = "test-network-disposable-broker"))]
pub(crate) mod crash;
mod expiry;
mod funding;
#[cfg(test)]
mod handoff_ack_tests;
mod ledger;
mod pending_custody;
use admission::{AdmissionPosition, FreshAdmissions};
use boundaries::{BoundaryScan, BoundaryStep};
use expiry::{ExpiryProgress, ExpiryRecovery};
use ledger::{Observation, RelayAccount, RelayLedger};
use pending_custody::{CustodyError, PendingCustody, PendingObservationLease};

const ID_DOMAIN: &[u8] = b"iroha:native-amx-relay:v1\0";
// Service policy: authenticated rejections permit bounded fee-funded replacement.
const MAX_CARRIER_IDENTITIES: u8 = 3;

// At most one cursor per configured route, scoped to the immutable source and
// destination roots. This is in-memory scheduling, never durable delivery evidence.
#[derive(Clone, Copy)]
struct ScanPosition {
    target: NetworkId,
    context: [u8; 32],
    identity: [u8; 32],
    height: u64,
    boundary: bool,
}
impl ScanPosition {
    fn from_descriptor(
        value: &NativeAmxRelayDescriptorV1,
        instruction: iroha_crypto::Hash,
    ) -> Result<Self> {
        let context = norito::encode_canonical(&(
            value.source_network(),
            value.source_scope(),
            value.target_network(),
            value.target_scope(),
            value.target_instance(),
        ))?;
        Ok(Self {
            target: value.target_network(),
            context: domain_digest(ID_DOMAIN, &[b"scan-context", &context]),
            identity: plan(value, instruction)?.request_context_digest,
            height: value.source_height(),
            boundary: matches!(value.source(), NativeAmxRelaySourceV1::EpochBoundary { .. }),
        })
    }
}
enum HandoffBarrier {
    Unresolved,
    // A cold sweep reached an older boundary before the handoff occupying the sole pair.
    AwaitingResident,
}

#[derive(Default)]
struct HandoffOrder {
    pending: BTreeMap<NetworkId, ScanPosition>,
    completed: BTreeMap<NetworkId, ScanPosition>,
    blocked: BTreeMap<NetworkId, HandoffBarrier>,
}
impl HandoffOrder {
    fn permits(&mut self, position: ScanPosition) -> bool {
        if [
            self.pending.get(&position.target),
            self.completed.get(&position.target),
        ]
        .into_iter()
        .flatten()
        .any(|saved| {
            saved.context != position.context
                || (saved.height == position.height
                    && position.boundary
                    && saved.identity != position.identity)
        }) {
            // A changed original history or root binding cannot inherit a cursor.
            self.pending.remove(&position.target);
            self.completed.remove(&position.target);
            self.blocked.remove(&position.target);
        }
        if self.blocked.contains_key(&position.target) {
            return false;
        }
        // A successful later adjacent handoff already required the original earlier authority
        // chain. Skip old business work in this process, never its unresolved exact carriers.
        // Restart discards these scheduling hints and reauthenticates from H2.
        if let Some(pending) = self.pending.get(&position.target) {
            // Restarting the scan clears its per-pass block, not the unresolved
            // source. Only earlier business and that exact boundary can proceed.
            return if position.boundary {
                position.height == pending.height
            } else {
                position.height < pending.height
            };
        }
        !position.boundary
            || self
                .completed
                .get(&position.target)
                .is_none_or(|completed| position.height > completed.height)
    }
    fn awaiting_resident(&self, position: ScanPosition) -> bool {
        position.boundary
            && matches!(
                self.blocked.get(&position.target),
                Some(HandoffBarrier::AwaitingResident)
            )
            && self.pending.get(&position.target).is_some_and(|older| {
                older.context == position.context && older.height < position.height
            })
    }

    // Only the signed pending pair matching this freshly reconstructed handoff may
    // resume normal recovery. Admission still takes the original lease and checks both
    // slots. No scheduling result authorizes a signature, dispatch or cursor advance.
    fn permits_visit(&mut self, position: ScanPosition, pending: bool) -> bool {
        self.permits(position)
            || (pending
                && !cfg!(all(test, sumeragi_daemon_mutation = "HC866"))
                && self.awaiting_resident(position))
    }

    fn refused(&mut self, position: ScanPosition, pending: bool, error: &eyre::Report) {
        self.observed(position, false);
        if position.boundary
            && !pending
            && matches!(
                error.downcast_ref::<CustodyError>(),
                Some(CustodyError::Capacity)
            )
        {
            self.blocked
                .insert(position.target, HandoffBarrier::AwaitingResident);
        }
    }

    fn observed(&mut self, position: ScanPosition, applied: bool) {
        if !position.boundary {
            return;
        }
        if applied {
            if self
                .completed
                .get(&position.target)
                .is_none_or(|completed| {
                    completed.context == position.context && position.height >= completed.height
                })
            {
                self.completed.insert(position.target, position);
            }
            if self.awaiting_resident(position)
                || self.pending.get(&position.target).is_some_and(|pending| {
                    pending.context == position.context && pending.identity == position.identity
                })
            {
                self.pending.remove(&position.target);
                self.blocked.remove(&position.target);
            }
        } else if self.awaiting_resident(position) {
            // Keep the older barrier in place until an authenticated success proves
            // the earlier handoff chain. Retry the same pair on the next sweep.
            self.blocked
                .insert(position.target, HandoffBarrier::Unresolved);
        } else {
            if self
                .completed
                .get(&position.target)
                .is_some_and(|completed| {
                    completed.context == position.context && position.height <= completed.height
                })
            {
                return;
            }
            // The original pending inventory must still be read on a blocked route.
            // Its refusal at a later boundary cannot move the earlier retry cursor.
            if cfg!(all(test, sumeragi_daemon_mutation = "DAMX101"))
                || self.pending.get(&position.target).is_none_or(|pending| {
                    pending.context != position.context || position.height <= pending.height
                })
            {
                self.pending.insert(position.target, position);
            }
            self.blocked
                .insert(position.target, HandoffBarrier::Unresolved);
        }
    }
    fn restart_scan(&mut self) {
        self.blocked.clear();
    }
    // The source height of the latest handoff this process has seen applied for `target`.
    fn completed_height(&self, target: NetworkId) -> Option<u64> {
        self.completed
            .get(&target)
            .map(|completed| completed.height)
    }
}

struct Route {
    config: AmxRelayRoute,
    account: AccountClient,
    ledger: Arc<RelayLedger>,
    engine: WorkflowEngine,
    instance: [u8; 32],
}

// Both accounts share one authenticated source scan and handoff order. Every
// private destination has a recovery signer, balance and separate pending quota.
struct Destination {
    primary: Route,
    recovery: Option<Route>,
}

fn recovery_instruction(instruction: &InstructionBox) -> bool {
    instruction.as_any().is::<SettleAmxV1>() || instruction.as_any().is::<RelayGlobalAmxHandoffV1>()
}

fn driver_identity() -> DriverIdentityV1 {
    DriverIdentityV1 {
        id: "native_amx_relay".into(),
        schema_version: 1,
    }
}

fn plan(
    descriptor: &NativeAmxRelayDescriptorV1,
    instruction: iroha_crypto::Hash,
) -> Result<WorkflowPlanV1> {
    // Local cadence, fee caps and endpoint addresses do not mint a replacement journal.
    // Both source scopes and original destination instance are authenticated coordinates.
    let bytes = norito::encode_canonical(&(
        descriptor.source_network(),
        descriptor.source_scope(),
        descriptor.source_height(),
        descriptor.source_carrier(),
        descriptor.source(),
        descriptor.target_network(),
        descriptor.target_scope(),
        descriptor.target_instance(),
        descriptor.ready_at_ms(),
        instruction,
    ))?;
    let digest = domain_digest(ID_DOMAIN, &[&bytes]);
    Ok(WorkflowPlanV1 {
        kind: WorkflowKindV1::AmxRelay,
        instance: hex::encode(digest),
        driver: driver_identity(),
        request_context_digest: digest,
        steps: vec![
            StepDescriptorV1::transaction("relay", digest)
                .with_max_transaction_identities(MAX_CARRIER_IDENTITIES),
        ],
    })
}

struct RelayDriver {
    account: AccountClient,
    instruction: Mutex<Option<InstructionBox>>,
    fee_payment: FeePaymentIntent,
    digest: [u8; 32],
}
impl WorkflowDriver for RelayDriver {
    fn identity(&self) -> DriverIdentityV1 {
        driver_identity()
    }
    fn build_transaction<'a>(
        &'a self,
        context: StepContext<'a>,
    ) -> WorkflowFuture<'a, Result<BuiltStepPayload, StepFailure>> {
        Box::pin(async move {
            if context.descriptor.intent_digest != self.digest
                || !(1..=MAX_CARRIER_IDENTITIES).contains(&context.identity_ordinal)
            {
                return Err(StepFailure::new(
                    WorkflowErrorCode::BindingMismatch,
                    "AMX original source or identity ordinal changed",
                ));
            }
            let instruction = self
                .instruction
                .lock()
                .map_err(|_| {
                    StepFailure::new(
                        WorkflowErrorCode::LocalResourceUnavailable,
                        "AMX original instruction owner poisoned",
                    )
                })?
                .take()
                .ok_or_else(|| {
                    StepFailure::new(
                        WorkflowErrorCode::LocalResourceUnavailable,
                        "AMX original instruction already moved into its payload",
                    )
                })?;
            let payload = self
                .account
                .prepare_transaction(AccountTransactionDraft::new(
                    vec![instruction],
                    self.fee_payment.clone(),
                    Metadata::default(),
                ))
                .map_err(|error| {
                    StepFailure::new(WorkflowErrorCode::InvalidInput, error.to_string())
                })?;
            let unsigned_payload = norito::encode_canonical(&payload).map_err(|error| {
                StepFailure::new(
                    WorkflowErrorCode::LocalResourceUnavailable,
                    error.to_string(),
                )
            })?;
            Ok(BuiltStepPayload {
                intent_digest: self.digest,
                unsigned_payload,
            })
        })
    }
}

fn trust(
    config: &AmxRelayRoute,
    destination_discriminant: u16,
) -> Result<SumeragiFinalityVerifier> {
    let file = File::open(&config.signed_genesis)?;
    if !file.metadata()?.is_file() || file.metadata()?.len() > MAX_SIGNED_GENESIS_BYTES_V1 as u64 {
        return Err(eyre!(
            "AMX trust file is not a bounded regular signed genesis"
        ));
    }
    let mut wire = Vec::new();
    file.take(MAX_SIGNED_GENESIS_BYTES_V1 as u64 + 1)
        .read_to_end(&mut wire)?;
    if wire.len() > MAX_SIGNED_GENESIS_BYTES_V1
        || <[u8; 32]>::from(Sha256::digest(&wire)) != config.signed_genesis_sha256
    {
        return Err(eyre!(
            "AMX signed genesis differs from its independently configured digest"
        ));
    }
    // Signed fee-policy account literals belong to the destination. Keep the
    // caller's profile intact outside this synchronous genesis verification.
    let _profile =
        iroha_data_model::account::address::ChainDiscriminantGuard::enter(destination_discriminant);
    let block = iroha_data_model::block::decode_framed_signed_block(&wire)?;
    // Roster and mode are obtained only after the independently pinned exact file digest.
    let (epoch, scope) = authenticated_genesis(&block)?.into_parts();
    if scope != config.scope {
        return Err(eyre!(
            "AMX destination root scope differs from configured trust"
        ));
    }
    let pins = SignedGenesisPinsV1 {
        chain_id: config.chain_id.to_string(),
        network_id: config.network_id,
        genesis_hash: block.hash(),
        signed_genesis_sha256: config.signed_genesis_sha256,
        genesis_public_key: config.genesis_public_key.clone(),
        mode: epoch.mode,
        roster: epoch
            .committee
            .iter()
            .map(|member| member.validator.clone())
            .collect(),
    };
    let authenticated = authenticate_signed_genesis_v1(&wire, &pins)?;
    if matches!(scope, SumeragiRootScope::Dataspace { .. }) {
        let policy = iroha_genesis::signed_genesis_root_fee_policy(authenticated.block())?;
        funding::check_private_policy(config, &policy)?;
    }
    Ok(SumeragiFinalityVerifier::new(
        authenticated.block(),
        &pins.chain_id,
        authenticated.validators().to_vec(),
    )?)
}

fn build_route(
    config: AmxRelayRoute,
    account_config: iroha::config::Config,
    storage: Arc<dyn WorkflowStorage>,
    reads: usize,
    custody_path: PathBuf,
    pending_walks: usize,
    verifier: SumeragiFinalityVerifier,
) -> Result<Route> {
    let authority_matches = account_config.account == config.authority;
    if !authority_matches
        || account_config.network_id != config.network_id
        || account_config.chain != config.chain_id
    {
        return Err(eyre!(
            "AMX account file differs from explicit authority, network or chain pins"
        ));
    }
    let custody = Arc::new(PendingCustody::open(
        custody_path,
        account_config.key_pair.clone(),
        config.authority.clone(),
        verifier.clone(),
        pending_walks,
    )?);
    #[cfg(any(test, feature = "test-network-disposable-broker"))]
    let storage = crash::scoped_storage(storage, &config.network_id.to_string(), custody.clone())?;
    let client = Arc::new(Client::builder(account_config).build()?);
    let account = client.account_client()?;
    let context = Arc::new(AccountWorkflowContext::new(account.clone())?);
    let instance = verifier.instance().0;
    let ledger = Arc::new(RelayLedger::new(
        client,
        &account,
        context.clone(),
        verifier,
        config.scope,
        config.fee_payment.clone(),
        reads,
        custody,
    ));
    let engine = WorkflowEngine::new(
        storage,
        Arc::new(RelayAccount {
            account: context,
            ledger: ledger.clone(),
        }),
        ledger.clone(),
        Arc::new(SystemWorkflowClock::new()),
    );
    Ok(Route {
        config,
        account,
        ledger,
        engine,
        instance,
    })
}

// Keep authenticated progress outside the workflow directory's closed file inventory.
// Appending to the complete basename preserves distinct custom journal names and extensions.
fn finality_directory(journal_dir: &Path, network: NetworkId) -> Result<PathBuf> {
    let mut name = journal_dir
        .file_name()
        .ok_or_else(|| eyre!("AMX journal directory must have a final path component"))?
        .to_os_string();
    name.push(".finality");
    Ok(journal_dir
        .with_file_name(name)
        .join(hex::encode(network.as_bytes())))
}

// The opaque source authenticates the original X; its registered target and exact local
// leg select the independently owner-issued permission. Source proof is never that permission.
fn debit_approval(
    descriptor: &NativeAmxRelayDescriptorV1,
    instruction: &InstructionBox,
) -> Result<Option<iroha_data_model::sumeragi_amx::AmxDebitApprovalV1>> {
    use iroha_data_model::{
        block::consensus::SumeragiRootScope,
        isi::sumeragi_amx::PrepareAmxV1,
        sumeragi_amx::{AmxDebitApprovalV1, AmxTransferLegV1},
    };
    let Some(prepare) = instruction.as_any().downcast_ref::<PrepareAmxV1>() else {
        return Ok(None);
    };
    let SumeragiRootScope::Dataspace {
        parent_network_id,
        dataspace_id,
    } = descriptor.target_scope()
    else {
        return Err(eyre!("AMX Prepare cannot target a Global root"));
    };
    if parent_network_id != descriptor.source_network()
        || descriptor.source_scope() != SumeragiRootScope::Global
        || dataspace_id != prepare.dataspace
    {
        return Err(eyre!(
            "AMX Prepare approval differs from its original registered roots"
        ));
    }
    let leg = prepare
        .transaction
        .leg(dataspace_id)
        .ok_or_else(|| eyre!("AMX Prepare lacks exact local terms"))?;
    let transfer: AmxTransferLegV1 = norito::decode_canonical_with_limits(
        &leg.payload,
        norito::canonical_decode_limits(leg.payload.len()),
    )?;
    let approval = AmxDebitApprovalV1 {
        global_network: parent_network_id,
        participant_network: descriptor.target_network(),
        participant_instance: descriptor.target_instance(),
        dataspace: dataspace_id,
        transaction_id: prepare.transaction.id()?,
        debited_asset: transfer.source,
    };
    approval.validate_root(
        descriptor.target_network(),
        descriptor.target_scope(),
        descriptor.target_instance(),
    )?;
    Ok(Some(approval))
}

impl Route {
    fn original_plan(
        &self,
        intent: &NativeAmxRelayIntentV1,
    ) -> Result<(
        WorkflowPlanV1,
        iroha_crypto::Hash,
        Option<iroha_crypto::Hash>,
    )> {
        let descriptor = intent.descriptor();
        if descriptor.target_network() != self.config.network_id
            || descriptor.target_scope() != self.config.scope
            || descriptor.target_instance() != self.instance
        {
            return Err(eyre!(
                "AMX source differs from the independently pinned destination"
            ));
        }
        let instruction = ledger::instruction_digest(intent.instruction())?;
        let handoff = if matches!(
            descriptor.source(),
            NativeAmxRelaySourceV1::EpochBoundary { .. }
        ) {
            Some(
                ledger::handoff_effect(intent.instruction())?.ok_or_else(|| {
                    eyre!("original epoch boundary does not contain a handoff effect")
                })?,
            )
        } else {
            None
        };
        Ok((plan(descriptor, instruction)?, instruction, handoff))
    }

    fn has_pending(&self, intent: &NativeAmxRelayIntentV1) -> Result<bool> {
        let (plan, instruction, handoff) = self.original_plan(intent)?;
        self.ledger
            .has_pending(plan.request_context_digest, instruction, handoff)
    }

    // Reserve before expiry observation, retaining this exact lease through the attempt.
    fn admit(
        &self,
        intent: &NativeAmxRelayIntentV1,
        observation: Observation,
    ) -> Result<PendingObservationLease> {
        let (plan, instruction, handoff) = self.original_plan(intent)?;
        let approval = debit_approval(intent.descriptor(), intent.instruction())?;
        self.ledger.begin_observation(
            plan.request_context_digest,
            instruction,
            approval,
            handoff,
            observation,
        )
    }

    fn admitted_plan(
        &self,
        intent: &NativeAmxRelayIntentV1,
        lease: &PendingObservationLease,
    ) -> Result<(WorkflowPlanV1, bool)> {
        let (plan, instruction, handoff) = self.original_plan(intent)?;
        self.ledger
            .check_observation(lease, plan.request_context_digest, instruction, handoff)?;
        Ok((plan, handoff.is_some()))
    }

    // A verified business Decision ends new expiry work but cannot close unknown carrier fees.
    async fn recover_decided_expiry(
        &self,
        intent: &NativeAmxRelayIntentV1,
        cadence: Duration,
        lease: &PendingObservationLease,
    ) -> Result<()> {
        let (plan, _) = self.admitted_plan(intent, lease)?;
        expiry::recover_carrier(&self.engine, self.ledger.as_ref(), plan, cadence).await?;
        self.ledger.finish_observation(lease).await
    }

    // An authority barrier blocks signing and dispatch, never original carrier observation.
    // This path does not convert a later authenticated handoff into an older carrier outcome.
    async fn recover_pending(
        &self,
        intent: &NativeAmxRelayIntentV1,
        cadence: Duration,
        lease: &PendingObservationLease,
    ) -> Result<()> {
        let (plan, boundary) = self.admitted_plan(intent, lease)?;
        if boundary && self.ledger.recover_handoff(intent.instruction()).await? {
            expiry::recover_carrier(&self.engine, self.ledger.as_ref(), plan, cadence).await?;
            return self.ledger.finish_observation(lease).await;
        }
        let handle = self.engine.workflow(plan)?;
        if handle.progress()?.is_none() {
            return Err(eyre!(
                "AMX original pending admission has no signed carrier yet"
            ));
        }
        let progress = handle
            .recover(
                None,
                &WorkflowRunOptions {
                    observation_timeout: cadence,
                    poll_interval: cadence,
                    retransmit_identical_bytes: false,
                    retry_rejected_step: false,
                },
            )
            .await?;
        let identity = progress
            .steps
            .first()
            .and_then(|step| step.identities.last())
            .and_then(|attempt| attempt.identity.as_ref())
            .ok_or_else(|| eyre!("AMX pending admission still needs an original carrier"))?;
        if matches!(
            self.ledger.committed_outcome(identity).await,
            CommittedOutcome::Applied { .. }
        ) {
            self.ledger.finish_observation(lease).await
        } else {
            Err(eyre!(
                "AMX pending carrier awaits successful execution before authority permits new work"
            ))
        }
    }

    async fn deliver(
        &self,
        intent: NativeAmxRelayIntentV1,
        cadence: Duration,
        lease: &PendingObservationLease,
        clock: &dyn WorkflowClock,
    ) -> Result<()> {
        let (plan, boundary) = self.admitted_plan(&intent, lease)?;
        if boundary && self.ledger.recover_handoff(intent.instruction()).await? {
            // Independently authenticated effect, possibly another relayer's carrier.
            // Its success cannot close an unknown local signed carrier or its fees.
            expiry::recover_carrier(&self.engine, self.ledger.as_ref(), plan, cadence).await?;
            return self.ledger.finish_observation(lease).await;
        }
        let digest = plan.request_context_digest;
        let handle = self.engine.workflow(plan)?;
        let (_, instruction) = intent.into_parts();
        let delivery = if boundary {
            Delivery::Boundary
        } else if instruction
            .as_any()
            .is::<iroha_data_model::isi::sumeragi_amx::SettleAmxV1>()
        {
            Delivery::Settle
        } else {
            Delivery::Ordinary
        };
        let driver = RelayDriver {
            account: self.account.clone(),
            instruction: Mutex::new(Some(instruction)),
            fee_payment: self.config.fee_payment.clone(),
            digest,
        };
        let progress = run_delivery(&handle, &driver, delivery, cadence, clock).await?;
        // A decoded completed journal never substitutes for fresh destination authentication.
        let identity = progress
            .steps
            .first()
            .and_then(|step| step.identities.last())
            .and_then(|attempt| attempt.identity.as_ref())
            .ok_or_else(|| eyre!("completed AMX workflow has no exact carrier identity"))?;
        match self.ledger.committed_outcome(identity).await {
            CommittedOutcome::Applied { .. } => self.ledger.finish_observation(lease).await,
            _ => Err(eyre!(
                "AMX delivery awaits freshly authenticated successful execution"
            )),
        }
    }
}
#[derive(Clone, Copy, PartialEq, Eq)]
enum Delivery {
    Boundary,
    Settle,
    Ordinary,
}

// A scheduling hint only. A new signature, a confirmed admission and an
// exhausted attempt are never candidates for an early retransmission.
fn uncertain_settlement(progress: &WorkflowProgressV1) -> Option<(TransactionIdentityV1, u8)> {
    let [step] = progress.steps.as_slice() else {
        return None;
    };
    let attempt = step.identities.last()?;
    if progress.status != WorkflowStatusV1::InProgress
        || !matches!(
            TransactionStateV1::from_id(step.state),
            Some(TransactionStateV1::Submitting | TransactionStateV1::OutcomeUnknown)
        )
        || attempt.evidence.is_some()
        || !(1..MAX_DISPATCHES_PER_IDENTITY_V1).contains(&attempt.dispatch_ordinal)
    {
        return None;
    }
    Some((attempt.identity?, attempt.dispatch_ordinal))
}

// A nonzero first status-read latency leaves less than one full polling interval.
// A pending boundary or a refused lookup of an ambiguous old settlement can
// then wait for an entire source sweep. Reuse only the remaining cadence,
// original observation lease, source and proof allowance.
async fn run_delivery(
    handle: &WorkflowHandle,
    driver: &dyn WorkflowDriver,
    delivery: Delivery,
    cadence: Duration,
    clock: &dyn WorkflowClock,
) -> Result<WorkflowProgressV1> {
    let started = clock.now_unix_ms();
    let reopened = if delivery == Delivery::Settle {
        handle.progress()?.as_ref().and_then(uncertain_settlement)
    } else {
        None
    };
    let pending = match handle
        .run(
            driver,
            &WorkflowRunOptions {
                observation_timeout: cadence,
                poll_interval: cadence,
                retransmit_identical_bytes: true,
                retry_rejected_step: true,
            },
        )
        .await
    {
        Ok(progress) => return Ok(progress),
        Err(error)
            if delivery == Delivery::Boundary
                && error.code == WorkflowErrorCode::FinalityPending
                && error.transaction.is_some() =>
        {
            error
        }
        Err(error)
            if error.code == WorkflowErrorCode::SubmissionOutcomeUnknown
                && reopened.is_some_and(|(id, _)| error.transaction.as_deref() == Some(&id))
                && error.progress.as_deref().and_then(uncertain_settlement) == reopened =>
        {
            error
        }
        Err(error) => return Err(error.into()),
    };
    let elapsed = Duration::from_millis(clock.now_unix_ms().saturating_sub(started));
    if elapsed >= cadence
        || (delivery == Delivery::Boundary && cfg!(all(test, sumeragi_daemon_mutation = "DAMX105")))
        || (delivery == Delivery::Settle && cfg!(all(test, sumeragi_daemon_mutation = "DAMX109")))
    {
        return Err(pending.into());
    }
    clock.sleep(cadence.saturating_sub(elapsed)).await;
    if delivery == Delivery::Settle {
        // Only an unchanged dispatch ordinal gets here. The first lookup
        // consumed no send. Reopen the same journal, with no replacement or
        // further wait. The engine requires fresh exact absence, durable
        // dispatch intent and a new preflight before sending identical bytes.
        if handle.progress()?.as_ref() != pending.progress.as_deref() {
            return Err(pending.into());
        }
        return Ok(handle
            .run(
                driver,
                &WorkflowRunOptions {
                    observation_timeout: Duration::ZERO,
                    poll_interval: cadence,
                    retransmit_identical_bytes: true,
                    retry_rejected_step: false,
                },
            )
            .await?);
    }
    // No driver or dispatch permission. Recovery may return unfinished progress.
    // Only the same completed identity can proceed to the fresh ledger check.
    let progress = handle
        .recover(
            None,
            &WorkflowRunOptions {
                observation_timeout: Duration::ZERO,
                poll_interval: cadence,
                retransmit_identical_bytes: false,
                retry_rejected_step: false,
            },
        )
        .await?;
    let attempt = progress
        .steps
        .first()
        .and_then(|step| step.identities.last());
    let observed = attempt.and_then(|attempt| attempt.identity);
    if observed.as_ref() != pending.transaction.as_deref() {
        return Err(eyre!(
            "AMX handoff observation changed the original carrier identity"
        ));
    }
    // Recovery can close this identity while leaving the workflow open for a
    // later authorized replacement. Report the durable outcome of this attempt.
    let evidence = attempt
        .and_then(|attempt| attempt.evidence.as_ref())
        .map(|e| e.kind);
    let (code, stage, detail) = match (progress.status, evidence) {
        (WorkflowStatusV1::Completed, _) => return Ok(progress),
        (WorkflowStatusV1::Cancelled, _) => (
            WorkflowErrorCode::CancelledBeforeSubmission,
            WorkflowStage::Cancel,
            "AMX handoff cancelled without replacing the closed carrier",
        ),
        (_, Some(AttemptEvidenceKindV1::LedgerRejected)) => (
            WorkflowErrorCode::Rejected,
            WorkflowStage::Reconcile,
            "AMX handoff carrier rejected by the ledger",
        ),
        (_, Some(AttemptEvidenceKindV1::LedgerExpired)) => (
            WorkflowErrorCode::Expired,
            WorkflowStage::Reconcile,
            "AMX handoff carrier expired",
        ),
        (_, None) if progress.partial_completion.unresolved_steps.contains(&0) => {
            return Err(pending.with_progress(progress).into());
        }
        _ => (
            WorkflowErrorCode::BindingMismatch,
            WorkflowStage::Reconcile,
            "AMX handoff recovery returned inconsistent carrier progress",
        ),
    };
    Err(WorkflowError::new(code, stage, detail)
        .with_step(0)
        .with_transaction(observed)
        .with_progress(progress)
        .into())
}

/// Validate all explicit routes, then start one supervised original-source worker per route.
/// No routes means no signing, journal creation or background worker.
pub fn start(
    state: &Arc<State>,
    config: AmxRelay,
    shutdown: &ShutdownSignal,
) -> Result<Vec<Child>> {
    if config.routes.is_empty() {
        return Ok(Vec::new());
    }
    validate_route_set(&config.routes)?;
    let storage: Arc<dyn WorkflowStorage> =
        Arc::new(FileWorkflowStorage::open_or_create(&config.journal_dir)?);
    #[cfg(any(test, feature = "test-network-disposable-broker"))]
    crash::validate_target(
        &config.journal_dir,
        config
            .routes
            .iter()
            .map(|route| route.network_id.to_string()),
    )?;
    let routes = config
        .routes
        .into_iter()
        .map(|route| {
            let key = route.network_id;
            let account = iroha::config::Config::load_file(&route.account_config)?;
            let verifier = trust(&route, account.account_chain_discriminant)?;
            let directory = finality_directory(&config.journal_dir, key)?;
            let recovery = route
                .recovery_account
                .as_ref()
                .map(|(authority, file)| {
                    let recovery = iroha::config::Config::load_file(file)?;
                    if recovery.account_chain_discriminant != account.account_chain_discriminant {
                        return Err(eyre!(
                            "AMX recovery and primary destination account profiles differ"
                        ));
                    }
                    build_route(
                        AmxRelayRoute {
                            authority: authority.clone(),
                            account_config: file.clone(),
                            recovery_account: None,
                            ..route.clone()
                        },
                        recovery,
                        storage.clone(),
                        config.max_finality_proof_reads,
                        directory.with_extension("recovery"),
                        config.max_pending_finality_walks,
                        verifier.clone(),
                    )
                })
                .transpose()?;
            let primary = build_route(
                route,
                account,
                storage.clone(),
                config.max_finality_proof_reads,
                directory,
                config.max_pending_finality_walks,
                verifier,
            )?;
            Ok((key, Destination { primary, recovery }))
        })
        .collect::<Result<BTreeMap<NetworkId, Destination>>>()?;
    for destination in routes.values() {
        funding::bind_accounts(&config.journal_dir, &destination.primary.config)?;
    }
    let runtime = tokio::runtime::Handle::current();
    Ok(routes
        .into_values()
        .map(|route| {
            start_route(
                Arc::clone(state),
                route,
                config.max_source_heights_per_pass,
                config.max_finality_proof_reads,
                config.poll_interval,
                runtime.clone(),
                shutdown.clone(),
            )
        })
        .collect())
}

fn validate_route_set(routes: &[AmxRelayRoute]) -> Result<()> {
    if routes.len() > iroha_config::parameters::defaults::amx_relay::MAX_ROUTES {
        return Err(eyre!("AMX route count exceeds the supervised worker bound"));
    }
    let mut networks = BTreeSet::new();
    if routes
        .iter()
        .any(|route| !networks.insert(route.network_id))
    {
        return Err(eyre!(
            "AMX destinations must have one original-source worker each"
        ));
    }
    for route in routes {
        route
            .validate_fee_authorization()
            .map_err(|reason| eyre!("AMX {reason}"))?;
    }
    AmxRelayRoute::validate_recovery_isolation(routes).map_err(|reason| eyre!("AMX {reason}"))
}

fn start_route(
    state: Arc<State>,
    destination: Destination,
    max_source_heights_per_pass: usize,
    max_finality_proof_reads: usize,
    cadence: Duration,
    runtime: tokio::runtime::Handle,
    shutdown: ShutdownSignal,
) -> Child {
    let task = tokio::task::spawn_blocking(move || {
        RouteWorker {
            state,
            route: destination.primary,
            recovery: destination.recovery,
            admissions: FreshAdmissions::default(),
            recovery_admissions: FreshAdmissions::default(),
            handoff_order: HandoffOrder::default(),
            historical_handoff: ledger::HistoricalHandoff::default(),
            expiry_recovery: ExpiryRecovery::default(),
            clock: SystemWorkflowClock::new(),
            max_finality_proof_reads,
            cadence,
            runtime,
            shutdown,
        }
        .run(max_source_heights_per_pass);
    });
    Child::new(task, OnShutdown::Drain)
}

/// Which original intents of a source height a visit offers to the route.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Selection {
    /// Each signing account admits fresh work only through its own finite frontier.
    Ordinary { primary: u64, recovery: u64 },
    /// Epoch-boundary handoffs only: the pass that precedes each ordinary scan.
    Boundaries,
}

/// How the visit of one source height ended.
#[derive(Debug, PartialEq, Eq)]
enum HeightVisit {
    /// Every selected intent of the height was offered to the route.
    Visited,
    /// The original source is unavailable at this height; a later pass retries it.
    Unavailable,
    /// Shutdown was signalled.
    Shutdown,
}

// One route's scheduling state. All of it is in memory: a restart discards it and the
// source is authenticated again from canonical history.
struct RouteWorker {
    state: Arc<State>,
    route: Route,
    recovery: Option<Route>,
    admissions: FreshAdmissions,
    recovery_admissions: FreshAdmissions,
    handoff_order: HandoffOrder,
    historical_handoff: ledger::HistoricalHandoff,
    expiry_recovery: ExpiryRecovery,
    clock: SystemWorkflowClock,
    max_finality_proof_reads: usize,
    cadence: Duration,
    runtime: tokio::runtime::Handle,
    shutdown: ShutdownSignal,
}

impl RouteWorker {
    // Every sweep of the source, and so every restart, first offers the epoch-boundary
    // handoffs this process has not seen applied and then scans the heights from H2. A
    // destination follows the source only through those handoffs, and the ordinary scan
    // authenticates every height on its way to one.
    fn run(mut self, max_source_heights_per_pass: usize) {
        let mut height = 2u64;
        let mut begin_sweep = true;
        let mut boundaries = None;
        while !self.shutdown.is_sent() {
            // A State view is held only for a local read. Deliveries wait on the destination
            // root for up to a cadence each; holding one view across a whole pass of them
            // pinned the source root's snapshot for minutes under load.
            let observed = self.state.view().block_hashes().len() as u64;
            if begin_sweep {
                // Keep one finite tip for this handoff pass, even if the ordinary
                // admission frontier still waits for capacity on an older source.
                let completed = self
                    .handoff_order
                    .completed_height(self.route.config.network_id);
                boundaries = Some(pending_boundary_scan(observed, completed));
                begin_sweep = false;
            }
            let tip = self.admissions.sweep_tip(observed);
            let ordinary = Selection::Ordinary {
                primary: self.admissions.frontier(observed),
                recovery: self.recovery_admissions.frontier(observed),
            };
            for _ in 0..max_source_heights_per_pass {
                if self.shutdown.is_sent() {
                    return;
                }
                if let Some(scan) = &mut boundaries {
                    match scan.step(|probe| {
                        epoch_bounds(&self.state, probe, self.route.config.network_id)
                    }) {
                        Some(BoundaryStep::Probe(_)) => continue,
                        Some(BoundaryStep::Offer(boundary)) => {
                            match self.visit_height(boundary, Selection::Boundaries) {
                                HeightVisit::Visited => continue,
                                HeightVisit::Shutdown => return,
                                HeightVisit::Unavailable => {
                                    boundaries = None;
                                    self.handoff_order.restart_scan();
                                    continue;
                                }
                            }
                        }
                        None => {
                            // The ordinary scan reaches unresolved work again in source order.
                            boundaries = None;
                            self.handoff_order.restart_scan();
                        }
                    }
                }
                if height > tip {
                    break;
                }
                match self.visit_height(height, ordinary) {
                    HeightVisit::Visited => {}
                    HeightVisit::Unavailable => break,
                    HeightVisit::Shutdown => return,
                }
                height += 1;
            }
            if boundaries.is_none() && height > tip {
                height = 2;
                self.admissions.finish_sweep();
                self.recovery_admissions.finish_sweep();
                self.handoff_order.restart_scan();
                begin_sweep = true;
            }
            if wait(&self.runtime, &self.shutdown, self.cadence) {
                break;
            }
        }
    }

    // Discover one height and offer its selected intents to the route in source order.
    fn visit_height(&mut self, height: u64, selection: Selection) -> HeightVisit {
        let intents = match discover_height(
            &self.state,
            height,
            self.route.config.network_id,
            &self.runtime,
            &self.shutdown,
            self.cadence,
        ) {
            HeightDiscovery::Intents(intents) => intents,
            HeightDiscovery::Unavailable => return HeightVisit::Unavailable,
            HeightDiscovery::Shutdown => return HeightVisit::Shutdown,
        };
        // Count every original yielded source, including filtered intents.
        for (source_ordinal, intent) in (0u64..).zip(intents) {
            if self.shutdown.is_sent() {
                return HeightVisit::Shutdown;
            }
            if selection == Selection::Boundaries
                && !matches!(
                    intent.descriptor().source(),
                    NativeAmxRelaySourceV1::EpochBoundary { .. }
                )
            {
                continue;
            }
            if self.visit_intent(height, source_ordinal, intent, selection) {
                return HeightVisit::Shutdown;
            }
        }
        HeightVisit::Visited
    }

    // Offer one original intent to the route. Returns whether shutdown interrupted it.
    fn visit_intent(
        &mut self,
        height: u64,
        source_ordinal: u64,
        intent: NativeAmxRelayIntentV1,
        selection: Selection,
    ) -> bool {
        let recovery = self
            .recovery
            .as_ref()
            .filter(|_| recovery_instruction(intent.instruction()));
        let (route, admissions) = if let Some(route) = recovery {
            (route, &mut self.recovery_admissions)
        } else {
            (&self.route, &mut self.admissions)
        };
        let pending_only = match selection {
            Selection::Ordinary {
                primary,
                recovery: frontier,
            } => {
                height
                    > if recovery.is_some() {
                        frontier
                    } else {
                        primary
                    }
            }
            Selection::Boundaries => false,
        };
        let position = loop {
            match ledger::instruction_digest(intent.instruction())
                .and_then(|digest| ScanPosition::from_descriptor(intent.descriptor(), digest))
            {
                Ok(position) => break position,
                Err(error) => {
                    iroha_logger::warn!(height, %error, "AMX source scan identity unavailable");
                    // Keep this same opaque source through local identity refusal.
                    if wait(&self.runtime, &self.shutdown, self.cadence) {
                        return true;
                    }
                }
            }
        };
        let admission = AdmissionPosition {
            height: position.height,
            ordinal: source_ordinal,
            plan: position.identity,
        };
        // Authenticated existing custody is classified before scheduling hints.
        // Neither absence here nor a cursor grants a new signature or an outcome.
        let pending = match self
            .expiry_recovery
            .reservation(position.identity, route.has_pending(&intent))
        {
            Ok(pending) => pending,
            Err(error) => {
                admission_refused(admissions, admission, &error);
                if self.handoff_order.permits(position) {
                    self.handoff_order.observed(position, false);
                }
                iroha_logger::warn!(height, %error, "AMX pending custody cannot be classified");
                return false;
            }
        };
        let permitted = self.handoff_order.permits_visit(position, pending);
        if !permitted && !pending {
            admissions.skip(admission);
            return false;
        }
        if pending_only && !pending {
            // The boundary pass alone may initiate a fresh handoff beyond the
            // frontier. A missed boundary must still block later dispatch.
            self.handoff_order.observed(position, false);
            return false;
        }
        let now = self.clock.now_unix_ms();
        let ready = intent
            .descriptor()
            .ready_at_ms()
            .is_none_or(|wake| now >= wake);
        if !pending && !position.boundary && !admissions.consider(admission, ready) {
            return false;
        }
        let observation = if pending {
            Observation::Reopen
        } else {
            Observation::Admit
        };
        let lease = match route.admit(&intent, observation) {
            Ok(lease) => lease,
            Err(error) => {
                admission_refused(admissions, admission, &error);
                if permitted
                    && position.boundary
                    && !pending
                    && matches!(
                        error.downcast_ref::<CustodyError>(),
                        Some(CustodyError::Capacity)
                    )
                {
                    // A later handoff may already own both slots after restart. Only
                    // a newly verified destination effect can advance this barrier.
                    let shutdown = &self.shutdown;
                    let check = self.historical_handoff.applied(
                        &route.ledger,
                        position.identity,
                        intent.instruction(),
                    );
                    let result = self.runtime.block_on(async {
                        tokio::select! {
                            biased;
                            () = shutdown.receive() => None,
                            result = check => Some(result),
                        }
                    });
                    match result {
                        None => return true,
                        Some(Ok(true)) if !shutdown.is_sent() => {
                            self.handoff_order.observed(position, true);
                            return false;
                        }
                        Some(Err(refusal)) => {
                            iroha_logger::warn!(height, %refusal, "AMX historical handoff proof unavailable");
                        }
                        Some(Ok(_)) => {}
                    }
                }
                if permitted {
                    self.handoff_order.refused(position, pending, &error);
                }
                iroha_logger::warn!(height, %error, "AMX original admission remains resumable");
                return false;
            }
        };
        admissions.admitted(admission);
        // Read-only original-carrier recovery can bypass the authority barrier.
        // It does not update HandoffOrder, even when an older carrier finishes.
        let decided = if permitted {
            // A fresh view reads the local Decision prefix; it is released before
            // the delivery below. A later Decision is resolved by native Expire.
            let observed = {
                let view = self.state.view();
                self.expiry_recovery.observe(
                    &view,
                    &intent,
                    now,
                    self.max_finality_proof_reads,
                    &self.runtime,
                    &self.shutdown,
                    self.cadence,
                )
            };
            match observed {
                Ok(ExpiryProgress::Ordinary | ExpiryProgress::Ready) => false,
                Ok(ExpiryProgress::Decided) => true,
                Ok(ExpiryProgress::Waiting) => return false,
                Err(error) => {
                    iroha_logger::warn!(height, %error, "AMX expiry recovery remains resumable");
                    return false;
                }
            }
        } else {
            false
        };
        // The opaque source and observation lease survive the delivery; no State
        // view does. Shutdown never reports a successful observation.
        let (shutdown, cadence, clock) = (&self.shutdown, self.cadence, &self.clock);
        let result = self.runtime.block_on(async {
            tokio::select! {
                () = shutdown.receive() => None,
                result = async {
                    if !permitted {
                        route.recover_pending(&intent, cadence, &lease).await
                    } else if decided {
                        route.recover_decided_expiry(&intent, cadence, &lease).await
                    } else {
                        route.deliver(intent, cadence, &lease, clock).await
                    }
                } => Some(result),
            }
        });
        let Some(result) = result else {
            return true;
        };
        if permitted && position.boundary {
            self.handoff_order
                .observed(position, route.ledger.handoff_applied(&lease, &result));
        }
        if let Err(error) = result {
            iroha_logger::warn!(
                height, target = %position.target, boundary = position.boundary,
                pending, permitted, %error, "AMX workflow remains resumable"
            );
        }
        false
    }
}

fn pending_boundary_scan(tip: u64, completed: Option<u64>) -> BoundaryScan {
    if cfg!(all(test, sumeragi_daemon_mutation = "HC811")) {
        return BoundaryScan::new(0, None);
    }
    BoundaryScan::new(tip, completed)
}

// Each probe retains a State view only through this local read. The ordinary
// scan owns retries after a refusal and authenticates every height independently.
fn epoch_bounds(state: &State, height: u64, target: NetworkId) -> Option<(u64, u64)> {
    let view = state.view();
    match amx_relays_to(&view, height, target)
        .and_then(|mut original| original.complete_epoch_bounds())
    {
        Ok(interval) => Some(interval),
        Err(error) => {
            iroha_logger::warn!(height, %error, "AMX epoch boundary walk refused");
            None
        }
    }
}

/// One source height's original relay intents, or why the pass stops at that height.
#[derive(Debug, PartialEq, Eq)]
enum HeightDiscovery<T> {
    /// Every original intent for the route's destination, in source order. A relay intent is
    /// an owned descriptor and instruction; none borrows the State view that discovered it.
    Intents(Vec<T>),
    /// The original source is unavailable at this height; a later pass retries it.
    Unavailable,
    /// Shutdown was signalled before the height's discovery completed.
    Shutdown,
}

// Discovery borrows one State view for the whole height and keeps it, with the funded
// discovery job, through a local refusal instead of re-certifying with new credit. The view
// is released when this returns, before any intent is delivered.
fn discover_height(
    state: &State,
    height: u64,
    target: NetworkId,
    runtime: &tokio::runtime::Handle,
    shutdown: &ShutdownSignal,
    cadence: Duration,
) -> HeightDiscovery<NativeAmxRelayIntentV1> {
    let view = state.view();
    collect_intents(
        amx_relays_to(&view, height, target).map_err(eyre::Report::from),
        |original| original.complete_next().map_err(eyre::Report::from),
        height,
        || wait(runtime, shutdown, cadence),
        || shutdown.is_sent(),
    )
}

// Collect a height's intents from one discovery job. Separated from the State view and the
// runtime so its refusal, retry and shutdown order is testable without a chain.
fn collect_intents<J, T>(
    job: Result<J>,
    mut next: impl FnMut(&mut J) -> Result<Option<T>>,
    height: u64,
    mut wait_refusal: impl FnMut() -> bool,
    shutdown_sent: impl Fn() -> bool,
) -> HeightDiscovery<T> {
    let mut job = match job {
        Ok(job) => job,
        Err(error) => {
            iroha_logger::warn!(height, %error, "AMX original source unavailable");
            return HeightDiscovery::Unavailable;
        }
    };
    let mut intents = Vec::new();
    loop {
        if shutdown_sent() {
            return HeightDiscovery::Shutdown;
        }
        match next(&mut job) {
            Ok(Some(intent)) => intents.push(intent),
            Ok(None) => return HeightDiscovery::Intents(intents),
            Err(error) => {
                iroha_logger::warn!(height, %error, "AMX original proof retained for retry");
                if wait_refusal() {
                    return HeightDiscovery::Shutdown;
                }
            }
        }
    }
}

// Physical/local refusal retains the next fresh source's place. A malformed original may be
// skipped for this admission round, but that never produces a ledger outcome or retry permit.
fn retains_fresh_admission(error: &eyre::Report) -> bool {
    matches!(
        error.downcast_ref::<CustodyError>(),
        Some(
            CustodyError::Capacity
                | CustodyError::Busy
                | CustodyError::Conflict
                | CustodyError::Io(_)
                | CustodyError::Signing(_)
        )
    )
}

fn admission_refused(
    admissions: &mut FreshAdmissions,
    position: AdmissionPosition,
    error: &eyre::Report,
) {
    if !retains_fresh_admission(error) {
        admissions.skip(position);
    }
}

fn wait(runtime: &tokio::runtime::Handle, shutdown: &ShutdownSignal, duration: Duration) -> bool {
    runtime.block_on(async { tokio::select! { () = shutdown.receive() => true, () = tokio::time::sleep(duration) => false } })
}

#[cfg(test)]
mod tests {
    use super::*;
    use iroha_crypto::{Algorithm, KeyPair};
    use iroha_data_model::{
        account::AccountId, sumeragi_finality::test_fixtures::NativeFinalityFixture,
    };

    // Stand-in discovery job: yields scripted results and records when it is dropped.
    struct ScriptedJob<'a> {
        results: std::collections::VecDeque<Result<Option<u32>>>,
        calls: &'a std::cell::Cell<usize>,
        dropped: &'a std::cell::Cell<bool>,
    }
    impl Drop for ScriptedJob<'_> {
        fn drop(&mut self) {
            self.dropped.set(true);
        }
    }
    fn scripted<'a>(
        results: Vec<Result<Option<u32>>>,
        calls: &'a std::cell::Cell<usize>,
        dropped: &'a std::cell::Cell<bool>,
    ) -> ScriptedJob<'a> {
        ScriptedJob {
            results: results.into(),
            calls,
            dropped,
        }
    }
    fn next_scripted(job: &mut ScriptedJob<'_>) -> Result<Option<u32>> {
        job.calls.set(job.calls.get() + 1);
        job.results.pop_front().expect("script covers every call")
    }

    #[test]
    fn height_discovery_owns_its_intents_so_no_view_survives_into_delivery() {
        // A delivery may wait on the destination root for a cadence. The discovered intents
        // must not borrow the State view, or the route would pin it across every delivery.
        fn owns_no_borrow<T: 'static>() {}
        owns_no_borrow::<HeightDiscovery<NativeAmxRelayIntentV1>>();
        let (calls, dropped) = (std::cell::Cell::new(0), std::cell::Cell::new(false));
        let job = scripted(vec![Ok(Some(7)), Ok(Some(8)), Ok(None)], &calls, &dropped);
        let discovered = collect_intents(Ok(job), next_scripted, 9, || false, || false);
        assert_eq!(discovered, HeightDiscovery::Intents(vec![7, 8]));
        assert!(
            dropped.get(),
            "the discovery job is released before its intents are relayed"
        );
        assert_eq!(calls.get(), 3);
    }

    #[test]
    fn height_discovery_retains_its_job_through_refusal_and_stops_on_shutdown() {
        let (calls, dropped) = (std::cell::Cell::new(0), std::cell::Cell::new(false));
        let job = scripted(
            vec![Ok(Some(1)), Err(eyre!("capacity")), Ok(Some(2)), Ok(None)],
            &calls,
            &dropped,
        );
        let waits = std::cell::Cell::new(0);
        let discovered = collect_intents(
            Ok(job),
            next_scripted,
            3,
            || {
                waits.set(waits.get() + 1);
                false
            },
            || false,
        );
        // The same job resumes after one refusal wait; nothing yielded before it is lost.
        assert_eq!(discovered, HeightDiscovery::Intents(vec![1, 2]));
        assert_eq!((waits.get(), calls.get()), (1, 4));

        let (calls, dropped) = (std::cell::Cell::new(0), std::cell::Cell::new(false));
        let job = scripted(vec![Ok(Some(1)), Err(eyre!("capacity"))], &calls, &dropped);
        let discovered = collect_intents(Ok(job), next_scripted, 3, || true, || false);
        assert_eq!(discovered, HeightDiscovery::Shutdown);
        assert!(dropped.get());

        let (calls, dropped) = (std::cell::Cell::new(0), std::cell::Cell::new(false));
        let job = scripted(Vec::new(), &calls, &dropped);
        let discovered = collect_intents(Ok(job), next_scripted, 3, || false, || true);
        assert_eq!(discovered, HeightDiscovery::Shutdown);
        assert_eq!(calls.get(), 0, "a sent shutdown polls no further source");
    }

    #[test]
    fn unavailable_height_source_stops_the_pass_without_waiting() {
        let waits = std::cell::Cell::new(0);
        let discovered = collect_intents::<ScriptedJob<'_>, u32>(
            Err(eyre!("relay discovery height is outside captured history")),
            next_scripted,
            5,
            || {
                waits.set(waits.get() + 1);
                false
            },
            || false,
        );
        assert_eq!(discovered, HeightDiscovery::Unavailable);
        assert_eq!(waits.get(), 0);
    }

    #[test]
    fn pending_finality_directory_preserves_the_complete_journal_name_and_route() {
        let network = NetworkId::from_genesis_hash(iroha_crypto::HashOf::from_untyped_unchecked(
            iroha_crypto::Hash::new(b"pending-path"),
        ));
        let other = NetworkId::from_genesis_hash(iroha_crypto::HashOf::from_untyped_unchecked(
            iroha_crypto::Hash::new(b"another-pending-path"),
        ));
        let first = finality_directory(Path::new("storage/original.journal"), network).unwrap();
        assert_eq!(
            first,
            Path::new("storage/original.journal.finality").join(hex::encode(network.as_bytes()))
        );
        assert!(!first.starts_with("storage/original.journal"));
        assert_ne!(
            first,
            finality_directory(Path::new("storage/original.other"), network).unwrap()
        );
        assert_ne!(
            first,
            finality_directory(Path::new("storage/original.journal"), other).unwrap()
        );
        assert!(finality_directory(Path::new(""), network).is_err());
        assert!(finality_directory(Path::new(std::path::MAIN_SEPARATOR_STR), network).is_err());
    }

    #[test]
    fn relay_source_schema_roundtrips_and_binds_both_source_variants() {
        use iroha_data_model::sumeragi_amx::{AmxRecordKind, amx_record_witness_key};
        use norito::core::{DecodeFlagsGuard, default_encode_flags};

        assert_eq!(
            <NativeAmxRelaySourceV1 as norito::NoritoSchema>::nominal_name(),
            "iroha_core::query::native_receipts::NativeAmxRelaySourceV1"
        );
        let sources = [
            NativeAmxRelaySourceV1::Record {
                key: amx_record_witness_key(AmxRecordKind::Begin, [7; 32]),
            },
            NativeAmxRelaySourceV1::Record {
                key: amx_record_witness_key(AmxRecordKind::Prepared, [7; 32]),
            },
            NativeAmxRelaySourceV1::Record {
                key: amx_record_witness_key(AmxRecordKind::Begin, [8; 32]),
            },
            NativeAmxRelaySourceV1::EpochBoundary {
                epoch: 7,
                next_epoch: 8,
            },
            NativeAmxRelaySourceV1::EpochBoundary {
                epoch: 6,
                next_epoch: 8,
            },
            NativeAmxRelaySourceV1::EpochBoundary {
                epoch: 7,
                next_epoch: 9,
            },
        ];
        let mut identities = BTreeSet::new();
        for source in sources {
            let canonical = norito::encode_canonical(&source).unwrap();
            assert!(identities.insert(domain_digest(ID_DOMAIN, &[&canonical])));
            for flags in [
                0,
                default_encode_flags(),
                default_encode_flags() ^ norito::core::header_flags::COMPACT_LEN,
            ] {
                let _ambient = DecodeFlagsGuard::enter(flags);
                assert_eq!(norito::encode_canonical(&source).unwrap(), canonical);
                assert_eq!(
                    norito::decode_canonical::<NativeAmxRelaySourceV1>(&canonical).unwrap(),
                    source
                );
                assert_eq!(norito::core::get_decode_flags(), flags);
            }
        }
        // These public identity coordinates, including a successful decode, grant no
        // authority to construct the opaque relay intent, sign, fund or deliver work.
    }

    #[test]
    fn growing_source_tip_cannot_starve_pending_original_handoff_retry() {
        let mut admissions = FreshAdmissions::default();
        let mut height = 2;
        let mut retries = Vec::new();
        let mut independent_heights = Vec::new();
        // One selected source height per pass and one additional certified height
        // per observation reproduce the starvation of an ever-moving frontier.
        for pass in 0..8 {
            let tip = admissions.sweep_tip(3 + pass);
            if height <= tip {
                if height == 2 {
                    retries.push(pass);
                } else {
                    independent_heights.push(height);
                }
                height += 1;
            }
            if height > tip {
                height = 2;
                admissions.finish_sweep();
            }
        }
        assert_eq!(
            retries,
            [0, 2, 6],
            "continuous source growth must not starve bounded retry of the original handoff"
        );
        assert!(
            independent_heights.contains(&5),
            "independent source work also progresses"
        );
    }

    #[test]
    fn restarted_route_visits_pending_epoch_boundaries_before_ordinary_heights() {
        let epochs = [(1u64, 64u64), (65, 128), (129, 192), (193, 256)];
        let walk = |tip, completed, refusal| {
            let mut scan = pending_boundary_scan(tip, completed);
            let mut probes = Vec::new();
            let mut offers = Vec::new();
            while let Some(step) = scan.step(|probe| {
                probes.push(probe);
                if refusal == Some(probe) {
                    return None;
                }
                epochs
                    .iter()
                    .copied()
                    .find(|(first, last)| (*first..=*last).contains(&probe))
            }) {
                if let BoundaryStep::Offer(height) = step {
                    offers.push(height);
                }
            }
            (offers, probes)
        };
        assert_eq!(
            walk(193, None, None),
            (vec![64, 128, 192], vec![2, 65, 129, 193]),
            "a restarted route must visit pending epoch boundaries before ordinary heights"
        );
        // A completed handoff ends all earlier work. A final-height tip needs no successor.
        assert_eq!(walk(193, Some(128), None), (vec![192], vec![129, 193]));
        assert_eq!(walk(193, Some(192), None), (vec![], vec![193]));
        assert_eq!(walk(192, Some(64), None), (vec![128, 192], vec![65, 129]));
        assert_eq!(walk(192, Some(192), None), (vec![], vec![]));
        assert_eq!(walk(40, None, None), (vec![], vec![2]));
        // A refused later probe cannot discard an already offered, authenticated prefix.
        assert_eq!(walk(193, None, Some(65)), (vec![64], vec![2, 65]));
    }

    #[test]
    fn completed_handoff_height_is_scoped_to_its_destination() {
        let first = NativeFinalityFixture::start("amx-completed-height-first").network_id();
        let second =
            NativeFinalityFixture::start_with_explicit_parameters("amx-completed-height-second")
                .network_id();
        let position = |target, height, boundary| ScanPosition {
            target,
            context: [1; 32],
            identity: [2; 32],
            height,
            boundary,
        };
        let mut order = HandoffOrder::default();
        assert_eq!(order.completed_height(first), None);
        // Ordinary work and an unresolved handoff are not an applied handoff.
        order.observed(position(first, 30, false), true);
        order.observed(position(first, 64, true), false);
        assert_eq!(order.completed_height(first), None);
        order.observed(position(first, 64, true), true);
        order.observed(position(first, 128, true), true);
        assert_eq!(order.completed_height(first), Some(128));
        assert_eq!(order.completed_height(second), None);
    }

    #[test]
    fn cold_reserved_handoff_resumes_before_any_fresh_work() {
        use iroha::workflow::TransactionIdentityV1;
        use iroha_crypto::Hash;
        use pending_custody::{PendingKey, PendingKind, Progress, Slot};

        let native = NativeFinalityFixture::new();
        let key = KeyPair::from_seed(vec![71; 32], Algorithm::Ed25519);
        let target = native.network_id();
        let position = |id: u8| ScanPosition {
            target,
            context: [1; 32],
            identity: [id; 32],
            height: u64::from(id),
            boundary: true,
        };
        let group = |source: ScanPosition| {
            let effect = Hash::new(source.identity);
            let member = |kind| PendingKey {
                source_plan: source.identity,
                instruction: Hash::new([source.identity[0], 1]),
                kind,
            };
            [
                member(PendingKind::HandoffCarrier(effect)),
                member(PendingKind::Handoff(effect)),
            ]
        };
        let earlier = position(10);
        let resident = position(20);
        let later = position(30);
        let ordinary = ScanPosition {
            boundary: false,
            ..resident
        };
        let pair = group(resident);
        let carrier = Slot::Pending(pair[0].clone());
        let mut owner = PendingCustody::for_test_with_capacity(
            &native.verifier(),
            AccountId::new(key.public_key().clone()),
            1,
        );
        owner.reserve_group(&pair).unwrap();
        // Crash once before signing, then again before dispatch of the same identity.
        for signed in [false, true] {
            let identity = TransactionIdentityV1 {
                signed_transaction_hash: [82; 32],
                entrypoint_hash: [82; 32],
            };
            let saved = owner.load(&carrier).unwrap().unwrap();
            let digest = if signed {
                owner
                    .bind_signed_identity(&pair[0], &saved.digest, identity)
                    .unwrap()
            } else {
                saved.digest
            };
            owner = owner.reopen_for_test();
            let mut order = HandoffOrder::default();
            for applied in [false, true] {
                assert!(order.permits_visit(earlier, false));
                let error = owner.reserve_group(&group(earlier)).unwrap_err();
                assert!(matches!(error, CustodyError::Capacity));
                order.refused(earlier, false, &error.into());
                let has_pending = |position| {
                    owner
                        .contains(&Slot::Pending(group(position)[0].clone()))
                        .unwrap()
                };
                assert!(!order.permits_visit(ordinary, true));
                assert!(!order.permits_visit(later, has_pending(later)));
                assert!(!order.permits_visit(resident, false));
                assert!(
                    order.permits_visit(resident, has_pending(resident)),
                    "a cold resident handoff must resume through its own capacity refusal"
                );
                owner.reserve_group(&pair).unwrap();
                let retained = owner.load(&carrier).unwrap().unwrap();
                assert_eq!(retained.digest, digest);
                assert_eq!(
                    retained.progress,
                    if signed {
                        Progress::SignedCarrier { identity }
                    } else {
                        Progress::Reserved
                    }
                );
                assert_eq!(order.completed_height(target), None);
                // Only an authenticated effect reported by the delivery path can advance
                // the cursor. A refused observation keeps the earlier barrier intact.
                order.observed(resident, applied);
                assert_eq!(
                    order.completed_height(target),
                    applied.then_some(resident.height)
                );
                assert_eq!(order.permits_visit(ordinary, false), applied);
                assert_eq!(order.permits_visit(later, false), applied);
                order.restart_scan();
            }
        }
        for (pending, error) in [
            (false, CustodyError::Binding),
            (false, CustodyError::Busy),
            (true, CustodyError::Capacity),
        ] {
            let mut order = HandoffOrder::default();
            order.refused(earlier, pending, &error.into());
            assert!(!order.permits_visit(resident, true));
            assert_eq!(order.completed_height(target), None);
        }
    }

    #[test]
    fn unresolved_handoff_defers_later_route_work_until_an_authenticated_rescan() {
        let first = NativeFinalityFixture::start("amx-handoff-order-first").network_id();
        let second =
            NativeFinalityFixture::start_with_explicit_parameters("amx-handoff-order-second")
                .network_id();
        assert_ne!(
            first, second,
            "independent routes require distinct signed genesis, not just chain labels"
        );
        let early = ScanPosition {
            target: first,
            context: [1; 32],
            identity: [10; 32],
            height: 10,
            boundary: true,
        };
        let pending = ScanPosition {
            identity: [20; 32],
            height: 20,
            ..early
        };
        let record = ScanPosition {
            boundary: false,
            ..pending
        };
        let mut order = HandoffOrder::default();
        order.observed(record, false);
        assert!(
            order.permits(record),
            "ordinary pending work does not serialize independent obligations"
        );
        order.observed(early, true);
        order.observed(pending, false);
        assert!(
            !order.permits(record),
            "unresolved authority handoff must defer all later work for its route"
        );
        assert!(
            order.permits(ScanPosition {
                target: second,
                ..pending
            }),
            "a different independent root keeps progressing"
        );
        order.restart_scan();
        assert!(
            !order.permits(early),
            "an earlier authenticated handoff must not reset the pending recovery cursor"
        );
        assert!(
            order.permits(pending),
            "a new original-history pass must retry its earliest unresolved handoff"
        );
        order.observed(pending, true);
        assert!(
            order.permits(record),
            "authenticated delivery permits later sequential authority work"
        );
        let later = ScanPosition {
            height: 30,
            identity: [30; 32],
            ..pending
        };
        assert!(
            !order.permits(pending),
            "completed handoff is only an in-process scheduling skip"
        );
        assert!(
            !order.permits(ScanPosition {
                height: 15,
                identity: [15; 32],
                ..early
            }),
            "successful adjacent later handoff already required earlier original authority"
        );
        assert!(order.permits(later));
        order.observed(later, false);
        order.observed(early, true);
        assert_eq!(
            order.completed.get(&first).unwrap().height,
            20,
            "older recovered carrier cannot regress latest successful handoff"
        );
        assert_eq!(
            order.pending.get(&first).unwrap().height,
            30,
            "older recovered carrier cannot close a later pending handoff"
        );
        assert!(!order.permits(record));
        order.restart_scan();
        assert!(!order.permits(pending));
        assert!(order.permits(later));
        order.observed(later, true);
        assert_eq!(order.completed.len(), 1);
        assert_eq!(order.completed.get(&first).unwrap().height, 30);
        assert!(order.pending.is_empty());
        assert!(order.blocked.is_empty());
        assert!(
            order.permits(ScanPosition {
                identity: [31; 32],
                ..later
            }),
            "same-height substituted boundary invalidates the completed scheduling hint"
        );
        assert!(order.completed.is_empty());
        order.observed(later, true);
        order.restart_scan();
        assert!(
            order.permits(ScanPosition {
                context: [2; 32],
                ..early
            }),
            "changed source or destination roots discard the old scheduling cursor"
        );
        order.observed(pending, false);
        order.restart_scan();
        assert!(
            order.permits(ScanPosition {
                identity: [21; 32],
                ..pending
            }),
            "changed original carrier discards the old scheduling cursor"
        );
        assert!(order.pending.is_empty());
        assert!(order.completed.is_empty());
        assert!(
            HandoffOrder::default().permits(early),
            "restart authenticates original history again"
        );
    }

    #[test]
    fn earliest_unresolved_handoff_survives_later_custody_refusal() {
        let first = NativeFinalityFixture::start("amx-handoff-custody-first").network_id();
        let other =
            NativeFinalityFixture::start_with_explicit_parameters("amx-handoff-custody-other")
                .network_id();
        let boundary = |target, height, identity| ScanPosition {
            target,
            context: [1; 32],
            identity: [identity; 32],
            height,
            boundary: true,
        };
        let completed = boundary(first, 10, 1);
        let waiting = boundary(first, 20, 2);
        let later = boundary(first, 30, 3);
        let mut order = HandoffOrder::default();
        order.observed(completed, true);
        for _ in 0..3 {
            assert!(order.permits(waiting));
            order.observed(waiting, false);
            // A failed custody read is observed even when authority blocks dispatch.
            assert!(!order.permits(later));
            order.observed(later, false);
            assert!(order.permits(boundary(other, 30, 4)));
            order.restart_scan();
            assert!(
                order.permits(waiting),
                "later custody refusal displaced the earliest unresolved handoff"
            );
            assert_eq!(order.completed_height(first), Some(10));
            assert!(!order.permits(completed));
            assert!(
                !order.permits(later),
                "a new sweep does not resolve the missing handoff"
            );
            assert!(!order.permits(ScanPosition {
                boundary: false,
                ..later
            }));
            assert!(order.permits(ScanPosition {
                boundary: false,
                ..completed
            }));
        }
        order.observed(waiting, true);
        assert!(order.permits(later));
        assert_eq!(order.completed_height(first), Some(20));
        assert_eq!(order.completed_height(other), None);
    }

    #[test]
    fn physical_admission_refusal_retains_place_without_granting_an_outcome() {
        let first = AdmissionPosition {
            height: 70,
            ordinal: 0,
            plan: [1; 32],
        };
        let next = AdmissionPosition {
            height: 80,
            ordinal: 0,
            plan: [2; 32],
        };
        for refusal in [
            CustodyError::Capacity,
            CustodyError::Busy,
            CustodyError::Conflict,
            CustodyError::Io(std::io::Error::other("original publication unavailable")),
        ] {
            let refusal = eyre::Report::new(refusal);
            assert!(retains_fresh_admission(&refusal));
            let mut admissions = FreshAdmissions::default();
            admissions.frontier(80);
            assert!(admissions.consider(first, true));
            admission_refused(&mut admissions, first, &refusal);
            assert!(
                !admissions.finish_sweep(),
                "transient inventory or reservation failure retains exact fair place"
            );
            assert!(!admissions.consider(next, true));
            assert!(admissions.consider(first, true));
            admission_refused(
                &mut admissions,
                first,
                &eyre::Report::new(CustodyError::Binding),
            );
            assert!(
                admissions.consider(next, true),
                "malformed selected original does not strand unrelated work"
            );
        }
        assert!(!retains_fresh_admission(&eyre::Report::new(
            CustodyError::Binding
        )));
        assert!(!retains_fresh_admission(&eyre!(
            "malformed original business terms"
        )));
    }

    #[test]
    fn relay_trust_requires_exact_original_and_independent_signer() {
        let profile = iroha_data_model::account::address::chain_discriminant();
        let fixture = NativeFinalityFixture::start("amx-route-trust");
        let root = tempfile::tempdir().unwrap();
        let genesis = root.path().join("genesis.nrt");
        let wire = fixture.genesis().encode_wire().unwrap();
        std::fs::write(&genesis, &wire).unwrap();
        let key = KeyPair::from_seed(vec![41; 32], Algorithm::Ed25519);
        let route = AmxRelayRoute {
            network_id: fixture.network_id(),
            chain_id: fixture.chain_id().parse().unwrap(),
            scope: SumeragiRootScope::Global,
            authority: AccountId::new(key.public_key().clone()),
            account_config: root.path().join("account.toml"),
            recovery_account: None,
            signed_genesis: genesis,
            signed_genesis_sha256: Sha256::digest(&wire).into(),
            genesis_public_key: key.public_key().clone(),
            fee_payment: FeePaymentIntent::authority(Vec::new(), None),
        };
        assert!(validate_route_set(&[]).is_ok());
        assert!(validate_route_set(std::slice::from_ref(&route)).is_ok());
        assert!(
            validate_route_set(&[route.clone(), route.clone()])
                .unwrap_err()
                .to_string()
                .contains("one original-source worker")
        );
        let mut bounded = (0..iroha_config::parameters::defaults::amx_relay::MAX_ROUTES)
            .map(|index| {
                let mut selected = route.clone();
                selected.network_id =
                    NetworkId::from_genesis_hash(iroha_crypto::HashOf::from_untyped_unchecked(
                        iroha_crypto::Hash::new(index.to_le_bytes()),
                    ));
                selected
            })
            .collect::<Vec<_>>();
        assert!(validate_route_set(&bounded).is_ok());
        bounded.push(route.clone());
        assert!(
            validate_route_set(&bounded)
                .unwrap_err()
                .to_string()
                .contains("worker bound")
        );
        assert_eq!(
            trust(&route, profile).unwrap().instance(),
            fixture.verifier().instance()
        );
        let mut wrong = route.clone();
        wrong.signed_genesis_sha256[0] ^= 1;
        assert!(trust(&wrong, profile).is_err());
        wrong = route.clone();
        wrong.genesis_public_key = KeyPair::from_seed(vec![42; 32], Algorithm::Ed25519)
            .public_key()
            .clone();
        assert!(trust(&wrong, profile).is_err());
        wrong = route.clone();
        wrong.network_id =
            NetworkId::from_genesis_hash(iroha_crypto::HashOf::from_untyped_unchecked(
                iroha_crypto::Hash::new(b"foreign genesis identity"),
            ));
        assert!(trust(&wrong, profile).is_err());
        std::fs::write(&route.signed_genesis, &wire[..wire.len() - 1]).unwrap();
        assert!(trust(&route, profile).is_err());
    }
}
