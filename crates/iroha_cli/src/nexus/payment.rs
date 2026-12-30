//! Native payment commands over the SDK's original workflow, finality and inbox owners.

use std::{
    io::Read as _,
    num::{NonZeroU16, NonZeroU64},
    path::PathBuf,
    sync::Arc,
    time::Duration,
};

use eyre::{Result, ensure, eyre};
use iroha::{
    client::{
        NativePaymentOperation, NativePaymentRecovery, NativePaymentRequest,
        NativePaymentRunOptions, NativePaymentSession, PaymentCreditStatus, PaymentInbox,
        VerifiedPaymentReceipt,
    },
    workflow::{FileWorkflowStorage, WorkflowId},
};
use iroha_crypto::HashOf;
use iroha_data_model::{
    NetworkId,
    asset::{AssetDefinitionId, AssetId},
    isi::SettleAtomic,
    query::CommittedTransaction,
    sumeragi_finality::{
        AuthenticatedSignedGenesisV1, SumeragiFinalityProof, SumeragiFinalityVerifier,
        VerifiedSumeragiBlock, authenticate_signed_genesis_v1,
    },
    transaction::{FeeChargeKind, FeeChargeLimit, FeePaymentIntent, SignedTransaction},
};
use iroha_model_base::name::Name;
use iroha_primitives::numeric::Quantity;
use norito::json::Value;
use zeroize::Zeroizing;

use crate::{Run, RunContext};

/// Separately authorized payment and receipt operations.
#[derive(Debug, clap::Subcommand)]
pub enum Command {
    /// Authorize one paid native carrier, recovering existing successful settlement first
    Submit {
        /// Original payment, trust and custody inputs
        #[command(flatten)]
        payment: PaymentArgs,
        /// Authorize one new paid identity after independently verifying a prior rejection
        #[arg(long)]
        retry_rejected_step: bool,
    },
    /// Derive the exact original workflow ID offline, before submission or after lost output
    WorkflowId(PaymentTerms),
    /// Resume the exact original carrier; optional retransmission never builds or signs
    Resume(ResumeArgs),
    /// Authenticate the original outcome without building, signing or dispatching
    Recover(RecoverArgs),
    /// Independently verify supplied payment evidence and record one local customer credit
    Credit(CreditArgs),
}

/// Independently retained signed-genesis inputs, never selected by a payment response.
#[derive(Debug, clap::Args)]
pub struct TrustArgs {
    /// Canonical SignedBlockWire signed genesis
    #[arg(long, value_name = "PATH")]
    signed_genesis: PathBuf,
    /// Independently selected Norito JSON genesis pins; see the CLI README
    #[arg(long, value_name = "PATH")]
    trust_pins: PathBuf,
}

fn finality_key(
    path: &std::path::Path,
    signer: &iroha_crypto::PrivateKey,
) -> Result<Zeroizing<[u8; 32]>> {
    let mut original = iroha_fs::RetainedFile::open_private(path)?;
    let before = original.snapshot()?;
    ensure!(
        original.file().metadata()?.len() == 32,
        "payment finality key must be exactly 32 raw bytes"
    );
    let mut key = Zeroizing::new([0_u8; 32]);
    original.file_mut().read_exact(&mut key[..])?;
    ensure!(
        original.snapshot()? == before,
        "payment finality key changed during read"
    );
    let signing_payload = Zeroizing::new(signer.try_payload()?);
    NativePaymentSession::check_finality_key(&key[..], &signing_payload)?;
    Ok(key)
}

/// Immutable terms shared by offline identification and all payer commands.
#[derive(Debug, clap::Args)]
pub struct PaymentTerms {
    /// Independently retained complete SettleAtomic Norito JSON, including reference and expiry
    #[arg(long, value_name = "PATH")]
    intent: PathBuf,
    /// Asset definition for the signed Nexus fee limit. Omit both fee flags on fee-free networks.
    #[arg(long, requires = "max_fee")]
    fee_asset: Option<AssetDefinitionId>,
    /// Positive maximum Nexus charge to authorize, in units of the selected fee asset
    #[arg(long, requires = "fee_asset")]
    max_fee: Option<Quantity>,
}

/// Exact original payment terms and durable local observation policy.
#[derive(Debug, clap::Args)]
pub struct PaymentArgs {
    #[command(flatten)]
    terms: PaymentTerms,
    /// Owner-private journals and pending-finality checkpoints; retain the whole directory across restarts
    #[arg(long, value_name = "DIRECTORY")]
    journals: PathBuf,
    /// Owner-private file with the same 32 raw encryption-key bytes across restarts
    #[arg(long, value_name = "PATH")]
    finality_key_file: PathBuf,
    #[command(flatten)]
    trust: TrustArgs,
    /// Local observation allowance; defaults to the SDK's existing timeout
    #[arg(long)]
    wait_ms: Option<NonZeroU64>,
    /// Maximum authenticated proof reads in this invocation
    #[arg(long, default_value = "64")]
    max_proof_reads: NonZeroU16,
}

impl PaymentTerms {
    // A changing fee quote must never select a different payment journal on restart.
    fn request(&self, mut fees: FeePaymentIntent) -> Result<NativePaymentRequest> {
        if let Some((asset, maximum)) = self.fee_asset.as_ref().zip(self.max_fee.as_ref()) {
            let limits = match &mut fees {
                FeePaymentIntent::Authority(payment) => &mut payment.charge_limits,
                FeePaymentIntent::Sponsor(payment) => &mut payment.charge_limits,
            };
            limits.push(FeeChargeLimit::new(
                FeeChargeKind::Nexus,
                asset.clone(),
                maximum.clone(),
            ));
        }
        Ok(NativePaymentRequest::new(read_json(&self.intent)?, fees)?)
    }
}

/// Recovery of an explicitly selected original workflow.
#[derive(Debug, clap::Args)]
pub struct RecoverArgs {
    #[command(flatten)]
    payment: PaymentArgs,
    /// Exact workflow ID from workflow-id or submit; changed terms or fees must not select another
    #[arg(long, value_parser = workflow_id)]
    workflow_id: WorkflowId,
}

/// Exact-carrier resumption with separately authorized byte retransmission.
#[derive(Debug, clap::Args)]
pub struct ResumeArgs {
    #[command(flatten)]
    original: RecoverArgs,
    /// Permit retransmission of the same signed bytes after the SDK's fresh exact-absence check
    #[arg(long)]
    retransmit: bool,
}

/// Receiver-owned verification and one durable inbox credit; no payer credentials are used.
#[derive(Debug, clap::Args)]
pub struct CreditArgs {
    /// Independently expected complete SettleAtomic Norito JSON
    #[arg(long, value_name = "PATH")]
    intent: PathBuf,
    #[command(flatten)]
    trust: TrustArgs,
    /// Canonical Norito SumeragiFinalityProof files from certified height one through the payment
    #[arg(long = "proof", value_name = "PATH", required = true)]
    proofs: Vec<PathBuf>,
    /// Canonical Norito CommittedTransaction input/output evidence for the final supplied block
    #[arg(long, value_name = "PATH")]
    evidence: PathBuf,
    /// Independently known original signed transaction hash, when available
    #[arg(long)]
    transaction_hash: Option<HashOf<SignedTransaction>>,
    /// Local bound on the supplied prefix, independent of settlement validity
    #[arg(long, default_value = "64")]
    max_proof_reads: NonZeroU16,
    /// Dedicated owner-private PaymentInbox storage, separate from submission journals
    #[arg(long, value_name = "DIRECTORY")]
    inbox: PathBuf,
    /// Bank-selected customer mapping; never inferred from the receipt
    #[arg(long)]
    customer: Name,
    /// Exact bank-selected destination asset bucket, including its balance scope
    #[arg(long)]
    destination: AssetId,
}

fn workflow_id(value: &str) -> std::result::Result<WorkflowId, String> {
    if value.len() != 64 || value.bytes().any(|byte| !byte.is_ascii_hexdigit()) {
        return Err("workflow ID must contain exactly 64 hexadecimal digits".into());
    }
    let mut bytes = [0; 32];
    hex::decode_to_slice(value, &mut bytes).map_err(|error| error.to_string())?;
    Ok(WorkflowId::from_bytes(bytes))
}

fn read_json<T: norito::json::JsonDeserialize>(path: &std::path::Path) -> Result<T> {
    crate::parse_json(&crate::read_cli_text_file_bounded(path, "payment JSON")?)
}

fn trusted_genesis(args: &TrustArgs) -> Result<AuthenticatedSignedGenesisV1> {
    let pin_bytes = crate::read_cli_file_bounded(&args.trust_pins, "payment genesis pins")?;
    let pins = iroha::client::NativePaymentSession::parse_genesis_pins(&pin_bytes)?;
    let bytes = crate::read_cli_file_bounded(&args.signed_genesis, "signed genesis")?;
    Ok(authenticate_signed_genesis_v1(&bytes, &pins)?)
}

fn trusted_verifier(args: &TrustArgs) -> Result<SumeragiFinalityVerifier> {
    let genesis = trusted_genesis(args)?;
    Ok(SumeragiFinalityVerifier::new(
        genesis.block(),
        &genesis.pins().chain_id,
        genesis.validators().to_vec(),
    )?)
}

#[derive(Clone, Copy)]
enum Action {
    Submit {
        retry_rejected_step: bool,
    },
    Resume {
        original: WorkflowId,
        retransmit: bool,
    },
    Recover {
        original: WorkflowId,
    },
}

impl Action {
    fn validate(self, id: WorkflowId) -> Result<()> {
        if let Self::Resume { original, .. } | Self::Recover { original } = self {
            ensure!(
                original == id,
                "request, fees or account differ from the original workflow ID"
            );
        }
        Ok(())
    }

    async fn advance(
        self,
        operation: &NativePaymentOperation,
        options: &NativePaymentRunOptions,
    ) -> Result<NativePaymentRecovery> {
        let settled = match self {
            Self::Submit { .. } => operation.submit(options).await?,
            Self::Resume { .. } => operation.resume(options).await?,
            Self::Recover { .. } => return Ok(operation.recover(options).await?),
        };
        Ok(NativePaymentRecovery {
            carrier: Some(settled.carrier),
            receipt: Some(settled.receipt),
        })
    }
}

fn receipt_json(receipt: &VerifiedPaymentReceipt) -> Result<Value> {
    Ok(norito::json!({
        "verified": true, "network_id": (receipt.network()),
        "transaction_hash": (receipt.transaction_hash()), "settlement_id": (receipt.settlement_id()),
        "native_context_id": (receipt.context_id()), "settlement": (receipt.settlement()),
        "nexus_fee_receipt": (receipt.nexus_fee_receipt()),
    }))
}

impl Run for Command {
    fn run<C: RunContext>(self, context: &mut C) -> Result<()> {
        ensure!(
            !context.input_instructions() && !context.output_instructions(),
            "payment operations do not accept instruction input/output modes"
        );
        if !matches!(self, Self::Credit(_)) {
            ensure!(
                context.has_client_config(),
                "payment operation requires an original client configuration"
            );
            ensure!(
                context
                    .transaction_metadata()
                    .is_none_or(|metadata| metadata.is_empty()),
                "payment metadata belongs in the retained SettleAtomic intent"
            );
        }
        match self {
            Self::Credit(args) => context.print_data(&credit(&args)?),
            Self::WorkflowId(terms) => {
                let request = terms.request(context.transaction_fee_payment()?)?;
                let account = context.client_from_config()?.account_client()?;
                let id = account.native_payment_workflow_id(&request)?;
                context.print_data(&norito::json!({"workflow_id": (id.to_hex())}))
            }
            Self::Submit {
                payment: args,
                retry_rejected_step,
            } => payment(
                args,
                Action::Submit {
                    retry_rejected_step,
                },
                context,
            ),
            Self::Recover(args) => payment(
                args.payment,
                Action::Recover {
                    original: args.workflow_id,
                },
                context,
            ),
            Self::Resume(args) => payment(
                args.original.payment,
                Action::Resume {
                    original: args.original.workflow_id,
                    retransmit: args.retransmit,
                },
                context,
            ),
        }
    }
}

fn payment<C: RunContext>(args: PaymentArgs, action: Action, context: &mut C) -> Result<()> {
    let request = args.terms.request(context.transaction_fee_payment()?)?;
    let verifier = trusted_verifier(&args.trust)?;
    let mut options = NativePaymentRunOptions::default();
    if let Some(timeout) = args.wait_ms {
        options.workflow.observation_timeout = Duration::from_millis(timeout.get());
    }
    options.max_finality_proof_reads = args.max_proof_reads;
    options.workflow.retry_rejected_step = matches!(
        action,
        Action::Submit {
            retry_rejected_step: true
        }
    );
    options.workflow.retransmit_identical_bytes = matches!(
        action,
        Action::Resume {
            retransmit: true,
            ..
        }
    );
    let deadline = std::time::Instant::now()
        .checked_add(options.workflow.observation_timeout)
        .ok_or_else(|| eyre!("payment observation deadline overflow"))?;
    let account = context
        .client_from_config()?
        .with_request_deadline(deadline)
        .account_client()?;
    // Fail a mismatched restart before even opening or creating local custody.
    action.validate(account.native_payment_workflow_id(&request)?)?;
    let key = finality_key(
        &args.finality_key_file,
        context.config().key_pair.private_key(),
    )?;
    let storage = FileWorkflowStorage::open_or_create(&args.journals)?;
    let finality = request.open_finality(args.journals.join("pending-finality"), &key)?;
    drop(key);
    let operation = account.native_payment(request, Arc::new(storage), finality, verifier)?;
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    let outcome = runtime.block_on(Box::pin(action.advance(&operation, &options)));
    match outcome {
        Ok(outcome) => context.print_data(&norito::json!({
            "workflow_id": (operation.id().to_hex()),
            "verified": (outcome.receipt.is_some()),
            "receipt": (outcome.receipt.as_ref().map(receipt_json).transpose()?),
            "carrier": (outcome.carrier.as_ref().map(|progress| progress.to_json())),
        })),
        Err(error) => {
            context.print_data(
                &norito::json!({"workflow_id": (operation.id().to_hex()), "verified": false}),
            )?;
            Err(error)
        }
    }
}

fn verify_receipt(
    block: &VerifiedSumeragiBlock,
    network: NetworkId,
    intent: &SettleAtomic,
    hash: Option<HashOf<SignedTransaction>>,
    evidence: CommittedTransaction,
) -> Result<VerifiedPaymentReceipt> {
    Ok(match hash {
        Some(hash) => VerifiedPaymentReceipt::verify(block, network, hash, intent, evidence)?,
        None => VerifiedPaymentReceipt::verify_recovered(block, network, intent, evidence)?,
    })
}

/// Verify receiver evidence and publish at most one credit without payer configuration.
pub(crate) fn credit(args: &CreditArgs) -> Result<Value> {
    ensure!(
        !args.proofs.is_empty() && args.proofs.len() <= usize::from(args.max_proof_reads.get()),
        "supplied proof count exceeds the original local read allowance"
    );
    let intent: SettleAtomic = read_json(&args.intent)?;
    let mut verifier = trusted_verifier(&args.trust)?;
    let network = verifier.initial_epoch().network_id;
    ensure!(
        intent.network_id == network,
        "expected payment and pinned genesis networks differ"
    );
    let mut verified = None;
    for path in &args.proofs {
        let bytes = crate::read_cli_file_bounded(path, "payment finality proof")?;
        let proof: SumeragiFinalityProof = norito::decode_canonical(&bytes)?;
        verified = Some(verifier.verify(&proof)?);
        // Only the next consecutive proof and the final payment are needed by this command.
        verifier.retain_recent_decisions(3);
    }
    let evidence = norito::decode_canonical(&crate::read_cli_file_bounded(
        &args.evidence,
        "payment input/output evidence",
    )?)?;
    let receipt = verify_receipt(
        &verified.ok_or_else(|| eyre!("payment finality proof absent"))?,
        network,
        &intent,
        args.transaction_hash,
        evidence,
    )?;
    // No inbox file or monetary entry is created until the existing verifier grants this type.
    let inbox = PaymentInbox::new(Arc::new(FileWorkflowStorage::open_or_create(&args.inbox)?))?;
    let status = inbox.credit(&receipt, &args.customer, &args.destination)?;
    let (new_credit, notification_pending) = match status {
        PaymentCreditStatus::Recorded => (true, true),
        PaymentCreditStatus::AlreadyRecorded {
            notification_pending,
        } => (false, notification_pending),
    };
    Ok(norito::json!({"receipt": (receipt_json(&receipt)?),
        "customer": (&args.customer), "destination": (&args.destination),
        "new_credit": new_credit, "notification_pending": notification_pending}))
}

#[cfg(test)]
mod tests;
