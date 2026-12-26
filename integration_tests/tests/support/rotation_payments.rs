//! Staged actual customer workload for finite native committee ceremony heights.
//!
//! Every height-driving operation has one distinct owner-scoped monetary intent.
//! The existing workflow owns signing, exact-byte retries and durable recovery.

use std::{
    num::NonZeroU64,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use crate::amx_harness::owned_task::owned_payment_until;
use eyre::{Result, ensure, eyre};
use iroha::{
    blocking::Client,
    client::{
        FileNativePaymentFinality, MAX_NATIVE_PAYMENT_FINALITY_BYTES, NativePaymentRequest,
        NativePaymentRunOptions, NativePaymentSession, VerifiedPaymentReceipt,
    },
    workflow::{FileWorkflowStorage, WorkflowRunOptions},
};
use iroha_data_model::{
    account::AccountId,
    asset::{AssetDefinitionId, AssetId},
    isi::{
        AtomicSettlementEscrows, AtomicSettlementMovement, AtomicSettlementMovements, SettleAtomic,
        SettlementId,
    },
    sumeragi_finality::{
        SignedGenesisPinsV1, SumeragiFinalityVerifier, VerifiedSumeragiBlock,
        authenticate_signed_genesis_v1,
    },
    transaction::{FeeChargeKind, FeePaymentIntent},
};
use iroha_model_base::metadata::Metadata;
use iroha_primitives::numeric::Quantity;

/// An independently pinned, durable owner for the monetary workload used by the ceremony.
pub struct CustomerWorkload {
    session: NativePaymentSession,
    asset: AssetDefinitionId,
    recipient: AccountId,
    fee: FeePaymentIntent,
    directory: PathBuf,
    last_height: NonZeroU64,
    receipts: Mutex<Vec<VerifiedPaymentReceipt>>,
}
impl CustomerWorkload {
    pub(super) fn new(
        pins: &SignedGenesisPinsV1,
        genesis: &[u8],
        asset: AssetDefinitionId,
        recipient: AccountId,
        fee: FeePaymentIntent,
        directory: PathBuf,
        last_height: NonZeroU64,
    ) -> Result<Self> {
        let selected = authenticate_signed_genesis_v1(genesis, pins)?;
        let verifier = SumeragiFinalityVerifier::new(
            selected.block(),
            &pins.chain_id,
            selected.validators().to_vec(),
        )?;
        let session = NativePaymentSession::new(
            verifier,
            std::num::NonZeroUsize::new(64).expect("nonzero local history capacity"),
        )?;
        Ok(Self {
            session,
            asset,
            recipient,
            fee,
            directory,
            last_height,
            receipts: Mutex::new(Vec::new()),
        })
    }
    pub(super) async fn submit(
        &self,
        client: &Client,
        height: u64,
        deadline: Instant,
    ) -> Result<()> {
        let receipt = customer_payment_at_height(
            client,
            self.recipient.clone(),
            self.asset.clone(),
            NonZeroU64::new(height).ok_or_else(|| eyre!("customer workload height is zero"))?,
            self.last_height,
            self.fee.clone(),
            &self.directory,
            self.session.clone(),
            deadline,
        )
        .await?;
        let mut receipts = self
            .receipts
            .lock()
            .map_err(|_| eyre!("customer receipt owner poisoned"))?;
        ensure!(
            receipts
                .iter()
                .all(|prior| prior.settlement_id() != receipt.settlement_id()),
            "one ceremony height cannot credit the customer twice"
        );
        receipts.push(receipt);
        Ok(())
    }
    /// Join the original SDK receipt to an independently verified single-input
    /// successor. A different result for the same successful input cannot qualify.
    pub(super) fn verify_original_payment(&self, block: &VerifiedSumeragiBlock) -> Result<()> {
        let receipts = self
            .receipts
            .lock()
            .map_err(|_| eyre!("customer receipt owner poisoned"))?;
        let receipt = receipts
            .iter()
            .find(|receipt| receipt.settlement().block_height == block.height())
            .ok_or_else(|| eyre!("missing customer payment at height {}", block.height()))?;
        ensure!(
            block.block().network_entrypoint_count() == 1
                && receipt.context_id() == block.context_id(),
            "paid successor must retain the sole original customer payment and certified result"
        );
        block.verify_committed_transaction(&receipt.network(), receipt.evidence())?;
        Ok(())
    }
    pub(super) fn credited_units(&self) -> Result<Quantity> {
        let receipts = self
            .receipts
            .lock()
            .map_err(|_| eyre!("customer receipt owner poisoned"))?;
        ensure!(
            !receipts.is_empty(),
            "rotation must perform actual customer work"
        );
        Ok(Quantity::from(u64::try_from(receipts.len())?))
    }
}

/// Make precisely one customer payment at the ceremony's requested next height.
///
/// `session` retains the test's original independently signed-genesis-rooted verifier.
/// `deadline` is the original absolute phase deadline, shared by transport and task wait.
/// The caller must retain this original request/storage when its outcome is unknown.
#[expect(
    clippy::too_many_arguments,
    reason = "One payment receives its client, route, heights, fee, journal, session and deadline explicitly."
)]
pub async fn customer_payment_at_height(
    client: &Client,
    recipient: AccountId,
    asset: AssetDefinitionId,
    target_height: NonZeroU64,
    last_workload_height: NonZeroU64,
    fee: FeePaymentIntent,
    directory: &Path,
    session: NativePaymentSession,
    deadline: Instant,
) -> Result<VerifiedPaymentReceipt> {
    ensure!(
        Instant::now() < deadline,
        "original ceremony payment deadline exhausted"
    );
    ensure!(target_height <= last_workload_height);
    ensure!(
        fee.charge_limits()
            .iter()
            .all(|limit| limit.kind == FeeChargeKind::Nexus),
        "customer workload uses the committed Nexus-only fee policy supported by verified receipts"
    );
    let bounded = client.with_request_deadline(deadline)?;
    let account = bounded.account_client();
    let owner = account.authority().clone();
    ensure!(owner != recipient);
    let id = SettlementId::new(
        owner.clone(),
        format!("rotation-customer-{}", target_height.get()).parse()?,
    );
    let terms = SettleAtomic::new(
        *account.network_id(),
        id.clone(),
        AtomicSettlementMovements::try_from(vec![AtomicSettlementMovement {
            source: AssetId::of(asset, owner.clone()),
            recipient,
            quantity: Quantity::one(),
        }])
        .map_err(|error| eyre!(error))?,
        AtomicSettlementEscrows::empty(),
        last_workload_height,
        Metadata::default(),
    );
    let operation = account.native_payment_with_session(
        NativePaymentRequest::new(terms, fee)?,
        Arc::new(FileWorkflowStorage::open_or_create(directory)?),
        // Each original payment keeps its own bounded prefix beside the shared journal.
        // This explicit key is fixture-only and remains identical on a cold retry.
        Arc::new(FileNativePaymentFinality::open(
            directory
                .with_extension("finality")
                .join(target_height.get().to_string()),
            &[0x79; 32],
            MAX_NATIVE_PAYMENT_FINALITY_BYTES,
        )?),
        session,
    )?;
    let completed = owned_payment_until(deadline, async move {
        let options = NativePaymentRunOptions {
            workflow: WorkflowRunOptions {
                observation_timeout: deadline.saturating_duration_since(Instant::now()),
                poll_interval: Duration::from_millis(150),
                ..WorkflowRunOptions::default()
            },
            // Every operation uses the same independently selected original prefix.
            // Keep the existing finite workload observation allowance unchanged;
            // retained history and per-call proof reads are separate local limits.
            max_finality_proof_reads: std::num::NonZeroU16::new(u16::try_from(
                last_workload_height
                    .get()
                    .checked_add(2)
                    .ok_or_else(|| eyre!("workload proof bound overflow"))?,
            )?)
            .ok_or_else(|| eyre!("workload proof bound is zero"))?,
        };
        Ok(operation.submit(&options).await?)
    })
    .await?;
    ensure!(completed.receipt.settlement_id() == &id);
    ensure!(
        completed.receipt.settlement().block_height == target_height.get(),
        "customer workload must certify exactly the requested ceremony height"
    );
    let paid = completed
        .receipt
        .nexus_fee_receipt()
        .ok_or_else(|| eyre!("customer workload has no authenticated fee outcome"))?;
    ensure!(!paid.fee_amount.is_zero() && paid.block_height == target_height.get());
    ensure!(paid.debit_source == iroha_data_model::nexus::FeeDebitSource::Account(owner.clone()));
    Ok(completed.receipt)
}

#[test]
fn customer_successor_requires_the_original_receipt_alone_and_exact_certified_result() -> Result<()>
{
    use iroha_core::sumeragi::test_chain::NativeFinalityFixture;
    use iroha_data_model::{
        block::{BlockSignatures, builder::BlockBuilder},
        isi::{InstructionBox, SettlementInstructionBox},
        transaction::TransactionBuilder,
    };
    use iroha_test_samples::{ALICE_ID, ALICE_KEYPAIR, BOB_ID};

    // Synthetic outputs isolate the receipt join. The rotation scan independently
    // requires a positive, authenticated Nexus burn for every real carrier.
    crate::init_instruction_registry();
    let native = NativeFinalityFixture::start("rotation-original-payment");
    let network = native.network_id();
    let workload = CustomerWorkload {
        session: NativePaymentSession::new(
            native.verifier(),
            std::num::NonZeroUsize::new(64).unwrap(),
        )?,
        asset: crate::amx_harness::fee_asset(),
        recipient: BOB_ID.clone(),
        fee: FeePaymentIntent::authority(vec![], None),
        directory: PathBuf::new(),
        last_height: NonZeroU64::new(2).unwrap(),
        receipts: Mutex::new(Vec::new()),
    };
    let payment = SettleAtomic::new(
        network,
        SettlementId::new(ALICE_ID.clone(), "rotation-customer-2".parse()?),
        AtomicSettlementMovements::try_from(vec![AtomicSettlementMovement {
            source: AssetId::of(workload.asset.clone(), ALICE_ID.clone()),
            recipient: workload.recipient.clone(),
            quantity: Quantity::one(),
        }])
        .map_err(|error| eyre!(error))?,
        AtomicSettlementEscrows::empty(),
        workload.last_height,
        Metadata::default(),
    );
    let header = native.next_header();
    let mut tx = TransactionBuilder::new(network, ALICE_ID.clone(), workload.fee.clone())
        .with_instructions([InstructionBox::from(SettlementInstructionBox::Atomic(
            payment.clone(),
        ))]);
    tx.set_creation_time(Duration::from_millis(header.creation_time_ms - 1));
    let tx = tx.sign(ALICE_KEYPAIR.private_key());
    let certify = |extra: bool, world: &[u8]| -> Result<VerifiedSumeragiBlock> {
        let mut builder = BlockBuilder::new(native.next_header());
        builder.push_transaction(tx.clone());
        if extra {
            let other = native.block_with_submitted_work(native.next_header());
            builder.push_transaction(other.external_transactions().next().unwrap().clone());
        }
        let mut block = builder.build(BlockSignatures::default());
        let count = block.network_entrypoint_count();
        NativeFinalityFixture::install_network_results(&mut block, vec![Ok(Vec::new()); count]);
        let proof = native
            .clone()
            .certify_with_world_root(block, iroha_crypto::Hash::new(world));
        Ok(native.verifier().verify(&proof)?)
    };
    let original = certify(false, b"original World")?;
    assert!(workload.verify_original_payment(&original).is_err());
    let record = |block: &VerifiedSumeragiBlock| -> Result<()> {
        let receipt = VerifiedPaymentReceipt::verify(
            block,
            network,
            tx.hash(),
            &payment,
            crate::amx_harness::proofs::evidence(block.block(), 0)?,
        )?;
        *workload.receipts.lock().unwrap() = vec![receipt];
        Ok(())
    };
    record(&original)?;
    workload.verify_original_payment(&original)?;
    let different = certify(false, b"different World")?;
    assert_eq!(different.header().hash(), original.header().hash());
    assert_ne!(different.context_id(), original.context_id());
    assert!(workload.verify_original_payment(&different).is_err());
    let batched = certify(true, b"two inputs")?;
    record(&batched)?;
    assert!(workload.verify_original_payment(&batched).is_err());
    Ok(())
}
