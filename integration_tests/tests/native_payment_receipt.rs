//! Actual native payment execution joined to independent SDK verification and bank credit.
//! Four fixture validators certify Core execution; this is not process/network qualification.

use std::{num::NonZeroU64, sync::Arc, time::Duration};

use iroha::{
    client::{
        NativePaymentFullReturnRequest, PaymentCreditStatus, PaymentInbox,
        PaymentReceiptVerificationError, VerifiedPaymentReceipt,
    },
    workflow::FileWorkflowStorage,
};
use iroha_core::{
    state::{StorageReadOnly, World, WorldReadOnly},
    sumeragi::{
        finality::build_proof,
        test_chain::{CertifiedTestChain, TestChainConfig, native_payment::assert_payment_replay},
    },
};
use iroha_crypto::{Algorithm, HashOf, KeyPair};
use iroha_data_model::{
    account::{Account, AccountId},
    asset::{AssetBalancePolicy, AssetDefinition, AssetDefinitionId, AssetId},
    block::SignedBlock,
    domain::Domain,
    isi::{
        AtomicSettlementEscrows, AtomicSettlementMovement, AtomicSettlementMovements, Mint,
        Register, SettleAtomic, SettlementId,
    },
    parameter::{Parameter, system::ConsensusMode},
    query::CommittedTransaction,
    sumeragi_finality::{
        SignedGenesisPinsV1, SumeragiFinalityVerifier, authenticate_signed_genesis_v1,
    },
    transaction::{
        FeeChargeKind, FeeChargeLimit, FeePaymentIntent, SignedTransaction, TransactionBuilder,
    },
};
use iroha_model_base::{domain::DomainId, metadata::Metadata, name::Name};
use iroha_primitives::numeric::Quantity;
use sha2::{Digest as _, Sha256};

#[path = "native_payment_receipt/sdk_vectors.rs"]
mod sdk_vectors;

fn payer_key() -> KeyPair {
    KeyPair::from_seed(vec![0x78; 32], Algorithm::Ed25519)
}

fn payer() -> AccountId {
    AccountId::new(payer_key().public_key().clone())
}

fn recipient() -> AccountId {
    AccountId::new(recipient_key().public_key().clone())
}

fn recipient_key() -> KeyPair {
    KeyPair::from_seed(vec![0x79; 32], Algorithm::Ed25519)
}

fn principal() -> AssetDefinitionId {
    AssetDefinitionId::derive_from_components(
        DomainId::try_new("payment", "universal").unwrap(),
        "principal".parse().unwrap(),
    )
}

fn fee_asset() -> AssetDefinitionId {
    AssetDefinitionId::parse_address_literal(
        &iroha_config::parameters::defaults::nexus::fees::fee_asset_id(),
    )
    .unwrap()
}

fn config() -> TestChainConfig {
    funded_config(100, 100)
}

fn funded_config(payer_fees: u32, recipient_fees: u32) -> TestChainConfig {
    let mut config = TestChainConfig::new(World::new(), 1_000);
    // Execution consumes the original signed policy, never node-local fee configuration.
    let mut fees = iroha_config::parameters::defaults::nexus::fees::genesis_policy();
    fees.base_fee = Quantity::one();
    fees.per_byte_fee = Quantity::zero();
    fees.per_instruction_fee = Quantity::zero();
    fees.per_gas_unit_fee = Quantity::zero();
    fees.fee_asset_id = fee_asset();
    fees.fee_sink_account_id = AccountId::new(config.genesis_key.public_key().clone());
    config.genesis_parameters.push(Parameter::Custom(
        fees.into_custom_parameter()
            .expect("authored payment fee policy"),
    ));
    config.genesis_instructions = vec![
        Register::account(Account::new(payer())).into(),
        Register::account(Account::new(recipient())).into(),
        Register::domain(Domain::new(
            DomainId::try_new("payment", "universal").unwrap(),
        ))
        .into(),
        Register::asset_definition(AssetDefinition::numeric(
            principal(),
            "Payment principal",
            AssetBalancePolicy::Global,
            None,
        ))
        .into(),
        Register::asset_definition(AssetDefinition::numeric(
            fee_asset(),
            "Payment fees",
            AssetBalancePolicy::Global,
            None,
        ))
        .into(),
        Mint::asset_quantity(1_000_000_u32, AssetId::of(principal(), payer())).into(),
        Mint::asset_quantity(payer_fees, AssetId::of(fee_asset(), payer())).into(),
    ];
    if recipient_fees > 0 {
        config.genesis_instructions.push(
            Mint::asset_quantity(recipient_fees, AssetId::of(fee_asset(), recipient())).into(),
        );
    }
    config
}

fn intent(chain: &CertifiedTestChain) -> SettleAtomic {
    let mut metadata = Metadata::default();
    metadata.insert(
        "payment_reference".parse().unwrap(),
        iroha_primitives::json::Json::new("invoice-250000"),
    );
    SettleAtomic::new(
        chain.network_id(),
        SettlementId::new(payer(), "customer-250000".parse().unwrap()),
        AtomicSettlementMovements::try_from(vec![AtomicSettlementMovement {
            source: AssetId::of(principal(), payer()),
            recipient: recipient(),
            quantity: 250_000_u32.into(),
        }])
        .unwrap(),
        AtomicSettlementEscrows::empty(),
        NonZeroU64::new(2).unwrap(),
        metadata,
    )
}

fn signed(chain: &CertifiedTestChain, payment: &SettleAtomic, time_ms: u64) -> SignedTransaction {
    let mut builder = TransactionBuilder::new(
        chain.network_id(),
        payer(),
        FeePaymentIntent::authority(
            vec![FeeChargeLimit::new(
                FeeChargeKind::Nexus,
                fee_asset(),
                Quantity::one(),
            )],
            None,
        ),
    )
    .with_instructions([payment.clone()]);
    builder.set_creation_time(Duration::from_millis(time_ms));
    builder.sign(payer_key().private_key())
}

fn balance(
    chain: &CertifiedTestChain,
    definition: AssetDefinitionId,
    owner: AccountId,
) -> Quantity {
    chain
        .state()
        .view()
        .world()
        .assets()
        .get(&AssetId::of(definition, owner))
        .map_or_else(Quantity::zero, |value| value.as_ref().clone())
}

fn evidence(block: &SignedBlock, input: u32) -> CommittedTransaction {
    let entrypoint = block
        .network_entrypoint_at(usize::try_from(input).unwrap())
        .unwrap()
        .clone();
    let (index, _) = block.network_output_at(input).unwrap();
    let output = block.execution_outputs()[index as usize].clone();
    CommittedTransaction {
        block_hash: block.hash(),
        entrypoint_hash: entrypoint.hash(),
        entrypoint_proof: block.network_input_proof(input).unwrap(),
        entrypoint,
        output_hash: HashOf::new(&output),
        output_proof: block.output_proof(index).unwrap(),
        output,
    }
}

fn pinned_genesis(chain: &CertifiedTestChain) -> (Vec<u8>, SignedGenesisPinsV1) {
    // The test operator selects the original local genesis before receipt delivery.
    // A remote response cannot supply or replace these installation pins.
    let wire = chain.genesis().encode_wire().unwrap();
    let configuration = config();
    let fees = iroha_genesis::signed_genesis_root_fee_policy(chain.genesis())
        .expect("original signed genesis must authenticate the payment fee policy");
    assert_eq!(fees.fee_asset_id, fee_asset());
    assert_eq!(
        fees.fee_sink_account_id,
        AccountId::new(configuration.genesis_key.public_key().clone())
    );
    assert_eq!(fees.base_fee, Quantity::one());
    assert_eq!(fees.per_byte_fee, Quantity::zero());
    assert_eq!(fees.per_instruction_fee, Quantity::zero());
    assert_eq!(fees.per_gas_unit_fee, Quantity::zero());
    let pins = SignedGenesisPinsV1 {
        chain_id: configuration.chain_id.to_string(),
        network_id: chain.network_id(),
        genesis_hash: chain.genesis().hash(),
        signed_genesis_sha256: Sha256::digest(&wire).into(),
        genesis_public_key: configuration.genesis_key.public_key().clone(),
        roster: chain
            .validators()
            .iter()
            .map(|(peer, _)| peer.clone())
            .collect(),
        mode: ConsensusMode::Permissioned,
    };
    (wire, pins)
}

fn verifier(wire: &[u8], pins: &SignedGenesisPinsV1) -> SumeragiFinalityVerifier {
    let authenticated = authenticate_signed_genesis_v1(wire, pins).unwrap();
    SumeragiFinalityVerifier::new(
        authenticated.block(),
        &pins.chain_id,
        authenticated.validators().to_vec(),
    )
    .unwrap()
}

#[test]
fn executed_payment_at_final_tip_credits_once_across_carriers_and_restart() {
    let mut chain = CertifiedTestChain::start(config()).unwrap();
    assert_eq!(chain.validators().len(), 4);
    let (genesis_wire, pins) = pinned_genesis(&chain);
    let payment = intent(&chain);
    let first = signed(&chain, &payment, 1_001);
    let first_hash = first.hash();
    let second = signed(&chain, &payment, 1_002);
    let second_hash = second.hash();
    assert_ne!(first_hash, second_hash);
    assert_eq!(chain.commit(vec![first, second]), vec![true, false]);
    assert_eq!(chain.height(), 2, "no successor or unrelated transaction");
    assert_eq!(
        balance(&chain, principal(), recipient()),
        250_000_u32.into()
    );
    assert_eq!(balance(&chain, principal(), payer()), 750_000_u32.into());
    assert_eq!(balance(&chain, fee_asset(), payer()), 99_u32.into());

    let genesis_proof = build_proof(&chain.state().view(), 1).unwrap();
    let payment_proof = build_proof(&chain.state().view(), 2).unwrap();
    let mut independent = verifier(&genesis_wire, &pins);
    independent.verify(&genesis_proof).unwrap();
    let verified_block = independent.verify(&payment_proof).unwrap();
    let original_evidence = evidence(verified_block.block(), 0);
    let receipt = VerifiedPaymentReceipt::verify(
        &verified_block,
        pins.network_id,
        first_hash,
        &payment,
        original_evidence.clone(),
    )
    .unwrap();
    assert_eq!(
        receipt.nexus_fee_receipt().unwrap().fee_amount,
        Quantity::one()
    );
    assert_eq!(
        chain
            .state()
            .view()
            .world()
            .settlement_receipts()
            .get(&payment.settlement_id),
        Some(receipt.settlement()),
        "SDK projection equals the actual executed receipt",
    );
    assert!(
        VerifiedPaymentReceipt::verify(
            &verified_block,
            pins.network_id,
            second_hash,
            &payment,
            evidence(verified_block.block(), 1)
        )
        .is_err(),
        "included rejected retry cannot become a successful receipt"
    );

    let root = tempfile::tempdir().unwrap();
    let customer: Name = "customer-250000".parse().unwrap();
    let destination = AssetId::of(principal(), recipient());
    let inbox = PaymentInbox::new(Arc::new(
        FileWorkflowStorage::open_or_create(root.path().join("inbox")).unwrap(),
    ))
    .unwrap();
    assert_eq!(
        inbox.credit(&receipt, &customer, &destination).unwrap(),
        PaymentCreditStatus::Recorded
    );
    let notification = inbox
        .pending_notification(&receipt, &customer, &destination)
        .unwrap()
        .unwrap();
    assert_eq!(notification.quantity, 250_000_u32.into());
    assert_eq!(notification.transaction_hash, first_hash);

    // Persist only ordinary evidence. A new process must authenticate every byte again.
    let retained =
        norito::encode_canonical(&(genesis_proof, payment_proof, original_evidence)).unwrap();
    drop(inbox);
    drop(receipt);
    drop(verified_block);
    drop(independent);
    let mut restored = CertifiedTestChain::start(config()).unwrap();
    restored.replay_from(&chain).unwrap();
    assert_payment_replay(&chain, &restored);
    drop(chain);
    assert_eq!(
        restored.height(),
        2,
        "restart and credit recovery author no block"
    );
    let (genesis_proof, payment_proof, original_evidence): (
        iroha_data_model::sumeragi_finality::SumeragiFinalityProof,
        iroha_data_model::sumeragi_finality::SumeragiFinalityProof,
        CommittedTransaction,
    ) = norito::decode_canonical(&retained).unwrap();
    let mut independent = verifier(&genesis_wire, &pins);
    independent.verify(&genesis_proof).unwrap();
    let verified_block = independent.verify(&payment_proof).unwrap();
    let recovered = VerifiedPaymentReceipt::verify_recovered(
        &verified_block,
        pins.network_id,
        &payment,
        original_evidence,
    )
    .unwrap();
    let inbox = PaymentInbox::new(Arc::new(
        FileWorkflowStorage::open_or_create(root.path().join("inbox")).unwrap(),
    ))
    .unwrap();
    assert_eq!(
        inbox.credit(&recovered, &customer, &destination).unwrap(),
        PaymentCreditStatus::AlreadyRecorded {
            notification_pending: true
        }
    );
    assert_eq!(
        inbox
            .pending_notification(&recovered, &customer, &destination)
            .unwrap(),
        Some(notification)
    );
    inbox
        .acknowledge_notification(&recovered, &customer, &destination)
        .unwrap();
    inbox
        .acknowledge_notification(&recovered, &customer, &destination)
        .unwrap();
    assert_eq!(
        inbox.credit(&recovered, &customer, &destination).unwrap(),
        PaymentCreditStatus::AlreadyRecorded {
            notification_pending: false
        }
    );
    assert_eq!(
        balance(&restored, principal(), recipient()),
        250_000_u32.into()
    );
    assert_eq!(balance(&restored, fee_asset(), payer()), 99_u32.into());
}

#[test]
fn insufficient_funds_payment_is_included_but_cannot_authorize_customer_credit() {
    let mut chain = CertifiedTestChain::start(config()).unwrap();
    let (genesis_wire, pins) = pinned_genesis(&chain);
    let payment = SettleAtomic::new(
        chain.network_id(),
        SettlementId::new(payer(), "insufficient-principal".parse().unwrap()),
        AtomicSettlementMovements::try_from(vec![AtomicSettlementMovement {
            source: AssetId::of(principal(), payer()),
            recipient: recipient(),
            quantity: 2_000_000_u32.into(),
        }])
        .unwrap(),
        AtomicSettlementEscrows::empty(),
        NonZeroU64::new(2).unwrap(),
        Metadata::default(),
    );
    let transaction = signed(&chain, &payment, 1_001);
    let transaction_hash = transaction.hash();
    assert_eq!(chain.commit(vec![transaction]), vec![false]);
    assert_eq!(chain.height(), 2);
    assert_eq!(balance(&chain, principal(), payer()), 1_000_000_u32.into());
    assert_eq!(balance(&chain, principal(), recipient()), Quantity::zero());
    assert_eq!(balance(&chain, fee_asset(), payer()), 99_u32.into());
    assert_eq!(allowance(&chain, &payment), None);
    let mut restored = CertifiedTestChain::start(config()).unwrap();
    restored.replay_from(&chain).unwrap();
    assert_payment_replay(&chain, &restored);
    assert!(
        chain
            .state()
            .view()
            .world()
            .settlement_receipts()
            .get(&payment.settlement_id)
            .is_none()
    );

    let mut independent = verifier(&genesis_wire, &pins);
    independent
        .verify(&build_proof(&chain.state().view(), 1).unwrap())
        .unwrap();
    let block = independent
        .verify(&build_proof(&chain.state().view(), 2).unwrap())
        .unwrap();
    let included = evidence(block.block(), 0);
    assert!(included.result().is_err());
    assert!(matches!(
        VerifiedPaymentReceipt::verify(
            &block,
            pins.network_id,
            transaction_hash,
            &payment,
            included.clone()
        ),
        Err(PaymentReceiptVerificationError::Finality(_)),
    ));
    assert!(matches!(
        VerifiedPaymentReceipt::verify_recovered(&block, pins.network_id, &payment, included),
        Err(PaymentReceiptVerificationError::Finality(_)),
    ));
}

#[test]
fn full_return_is_a_separate_once_only_payment_and_preserves_original_after_restart() {
    let mut chain = CertifiedTestChain::start(config()).unwrap();
    let (genesis_wire, pins) = pinned_genesis(&chain);
    let payment = intent(&chain);
    let original = signed(&chain, &payment, 1_001);
    let original_hash = original.hash();
    assert_eq!(chain.commit(vec![original]), vec![true]);
    let mut independent = verifier(&genesis_wire, &pins);
    independent
        .verify(&build_proof(&chain.state().view(), 1).unwrap())
        .unwrap();
    let original_block = independent
        .verify(&build_proof(&chain.state().view(), 2).unwrap())
        .unwrap();
    let original = VerifiedPaymentReceipt::verify(
        &original_block,
        pins.network_id,
        original_hash,
        &payment,
        evidence(original_block.block(), 0),
    )
    .unwrap();
    let original_receipt = original.settlement().clone();
    let return_fee = FeePaymentIntent::authority(
        vec![FeeChargeLimit::new(
            FeeChargeKind::Nexus,
            fee_asset(),
            Quantity::one(),
        )],
        None,
    );
    let first_gateway = NativePaymentFullReturnRequest::new(
        original.clone(),
        NonZeroU64::new(3).unwrap(),
        return_fee.clone(),
    )
    .unwrap();
    let second_gateway = NativePaymentFullReturnRequest::new(
        original,
        NonZeroU64::new(3).unwrap(),
        return_fee.clone(),
    )
    .unwrap();
    assert_eq!(
        first_gateway.settlement_id(),
        second_gateway.settlement_id()
    );
    assert_eq!(first_gateway.settlement_id().owner(), &recipient());
    assert_ne!(first_gateway.settlement_id(), &payment.settlement_id);
    let mut carriers = Vec::new();
    for (gateway, creation_time) in [(&first_gateway, 1_002), (&second_gateway, 1_003)] {
        let mut builder = TransactionBuilder::new(pins.network_id, recipient(), return_fee.clone())
            .with_instructions([gateway.payment().intent().clone()]);
        builder.set_creation_time(Duration::from_millis(creation_time));
        carriers.push(builder.sign(recipient_key().private_key()));
    }
    let reverse_hash = carriers[0].hash();
    let rejected_hash = carriers[1].hash();
    assert_ne!(reverse_hash, rejected_hash);
    assert_eq!(chain.commit(carriers), vec![true, false]);
    assert_eq!(chain.height(), 3, "the reverse payment needs no successor");
    assert_eq!(
        allowance(&chain, &payment),
        Some((original_hash, Quantity::zero()))
    );
    assert_eq!(balance(&chain, principal(), payer()), 1_000_000_u32.into());
    assert_eq!(balance(&chain, principal(), recipient()), Quantity::zero());
    assert_eq!(balance(&chain, fee_asset(), payer()), 99_u32.into());
    assert_eq!(balance(&chain, fee_asset(), recipient()), 99_u32.into());
    let reverse_block = independent
        .verify(&build_proof(&chain.state().view(), 3).unwrap())
        .unwrap();
    let reverse = VerifiedPaymentReceipt::verify(
        &reverse_block,
        pins.network_id,
        reverse_hash,
        first_gateway.payment().intent(),
        evidence(reverse_block.block(), 0),
    )
    .unwrap();
    let linked = first_gateway.verify_return(reverse).unwrap();
    assert_eq!(linked.original().settlement(), &original_receipt);
    assert_eq!(linked.reverse().transaction_hash(), reverse_hash);
    assert_eq!(
        linked.reverse().nexus_fee_receipt().unwrap().fee_amount,
        Quantity::one()
    );
    assert!(
        VerifiedPaymentReceipt::verify(
            &reverse_block,
            pins.network_id,
            rejected_hash,
            second_gateway.payment().intent(),
            evidence(reverse_block.block(), 1),
        )
        .is_err()
    );
    assert_eq!(
        chain
            .state()
            .view()
            .world()
            .settlement_receipts()
            .get(&payment.settlement_id),
        Some(&original_receipt),
        "return execution never rewrites the original successful receipt",
    );

    let mut restored = CertifiedTestChain::start(config()).unwrap();
    restored.replay_from(&chain).unwrap();
    assert_payment_replay(&chain, &restored);
    drop(chain);
    let mut fresh = verifier(&genesis_wire, &pins);
    fresh
        .verify(&build_proof(&restored.state().view(), 1).unwrap())
        .unwrap();
    let original_block = fresh
        .verify(&build_proof(&restored.state().view(), 2).unwrap())
        .unwrap();
    let original = VerifiedPaymentReceipt::verify_recovered(
        &original_block,
        pins.network_id,
        &payment,
        evidence(original_block.block(), 0),
    )
    .unwrap();
    let request =
        NativePaymentFullReturnRequest::new(original, NonZeroU64::new(3).unwrap(), return_fee)
            .unwrap();
    assert_eq!(request.settlement_id(), first_gateway.settlement_id());
    let reverse_block = fresh
        .verify(&build_proof(&restored.state().view(), 3).unwrap())
        .unwrap();
    let reverse = VerifiedPaymentReceipt::verify_recovered(
        &reverse_block,
        pins.network_id,
        request.payment().intent(),
        evidence(reverse_block.block(), 0),
    )
    .unwrap();
    let recovered = request.verify_return(reverse).unwrap();
    assert_eq!(recovered.original().settlement(), &original_receipt);
    assert_eq!(
        recovered.reverse().settlement(),
        linked.reverse().settlement()
    );
    assert_eq!(restored.height(), 3);
    assert_eq!(balance(&restored, fee_asset(), recipient()), 99_u32.into());
}

fn allowance(
    chain: &CertifiedTestChain,
    original: &SettleAtomic,
) -> Option<(HashOf<SignedTransaction>, Quantity)> {
    let key = iroha_data_model::isi::NativePaymentReturnLink::allowance_path(
        original.intent_hash().unwrap(),
    );
    chain
        .state()
        .view()
        .world()
        .smart_contract_state()
        .get(&key)
        .map(|bytes| norito::decode_canonical(bytes).unwrap())
}

#[test]
fn failed_fee_burn_rolls_back_payment_and_reverse_before_charging_rejection() {
    use iroha_data_model::{
        ValidationFail, block::consensus::NexusFeeSettlementV1,
        isi::error::InstructionExecutionError, nexus::FeeDebitSource,
        transaction::error::TransactionRejectionReason,
    };

    // Principal and fees use the same bucket. The movement itself can execute,
    // but exhausts the asset row before its successful-execution fee can burn.
    let start = || CertifiedTestChain::start(funded_config(102, 0)).unwrap();
    let mut chain = start();
    let (wire, pins) = pinned_genesis(&chain);
    let payment = |reference: &str, amount: u32| {
        SettleAtomic::new(
            pins.network_id,
            SettlementId::new(payer(), reference.parse().unwrap()),
            AtomicSettlementMovements::try_from(vec![AtomicSettlementMovement {
                source: AssetId::of(fee_asset(), payer()),
                recipient: recipient(),
                quantity: amount.into(),
            }])
            .unwrap(),
            AtomicSettlementEscrows::empty(),
            NonZeroU64::new(3).unwrap(),
            Metadata::default(),
        )
    };
    let check_failure = |chain: &CertifiedTestChain, failed: &SettleAtomic, debit: AccountId| {
        let block = chain.committed(chain.height());
        let included = evidence(block.block(), 0);
        let result = included.result();
        // The fee custody check reads an exhausted asset row as zero and
        // rejects the debit before the burn instruction can run.
        assert_eq!(
            result.baseline().unwrap().0.as_ref().unwrap_err(),
            &TransactionRejectionReason::Validation(ValidationFail::InstructionFailed(
                InstructionExecutionError::InvariantViolation(
                    "insufficient fee custody balance".into(),
                ),
            ))
        );
        let fee = result.nexus_fee_receipt().unwrap();
        assert_eq!(fee.debit_source, FeeDebitSource::Account(debit));
        assert_eq!(fee.block_height, chain.height());
        assert_eq!(fee.fee_asset_id, fee_asset());
        assert_eq!(fee.fee_amount, Quantity::one());
        assert_eq!(fee.settlement, NexusFeeSettlementV1::Burn);
        assert_eq!(allowance(chain, failed), None);
        assert!(
            chain
                .state()
                .view()
                .world()
                .settlement_receipts()
                .get(&failed.settlement_id)
                .is_none()
        );
    };
    let exhausted = payment("exhausted", 102);
    let tx = signed(&chain, &exhausted, 1_001);
    assert_eq!(chain.commit(vec![tx]), vec![false]);
    check_failure(&chain, &exhausted, payer());
    assert_eq!(balance(&chain, fee_asset(), payer()), 101_u32.into());
    assert_eq!(balance(&chain, fee_asset(), recipient()), Quantity::zero());
    let mut restarted = start();
    restarted.replay_from(&chain).unwrap();
    assert_payment_replay(&chain, &restarted);

    let paid = payment("one-left-for-fee", 100);
    let tx = signed(&restarted, &paid, 1_002);
    let hash = tx.hash();
    assert_eq!(restarted.commit(vec![tx]), vec![true]);
    assert_eq!(balance(&restarted, fee_asset(), payer()), Quantity::zero());
    assert_eq!(
        balance(&restarted, fee_asset(), recipient()),
        100_u32.into()
    );
    let mut trusted = verifier(&wire, &pins);
    for height in 1..=2 {
        trusted
            .verify(&build_proof(&restarted.state().view(), height).unwrap())
            .unwrap();
    }
    let block = trusted
        .verify(&build_proof(&restarted.state().view(), 3).unwrap())
        .unwrap();
    let original = VerifiedPaymentReceipt::verify(
        &block,
        pins.network_id,
        hash,
        &paid,
        evidence(block.block(), 0),
    )
    .unwrap();
    let fee = FeePaymentIntent::authority(
        vec![FeeChargeLimit::new(
            FeeChargeKind::Nexus,
            fee_asset(),
            Quantity::one(),
        )],
        None,
    );
    let reverse = NativePaymentFullReturnRequest::new(
        original.clone(),
        NonZeroU64::new(4).unwrap(),
        fee.clone(),
    )
    .unwrap();
    let intent = reverse.payment().intent();
    let mut builder = TransactionBuilder::new(pins.network_id, recipient(), fee)
        .with_instructions([intent.clone()]);
    builder.set_creation_time(Duration::from_millis(1_003));
    assert_eq!(
        restarted.commit(vec![builder.sign(recipient_key().private_key())]),
        vec![false]
    );
    check_failure(&restarted, intent, recipient());
    assert_eq!(balance(&restarted, fee_asset(), payer()), Quantity::zero());
    assert_eq!(balance(&restarted, fee_asset(), recipient()), 99_u32.into());
    assert_eq!(
        restarted
            .state()
            .view()
            .world()
            .asset_total_amount(&fee_asset())
            .unwrap(),
        99_u32.into()
    );
    assert_eq!(allowance(&restarted, &paid), Some((hash, 100_u32.into())));
    assert_eq!(
        restarted
            .state()
            .view()
            .world()
            .settlement_receipts()
            .get(&paid.settlement_id),
        Some(original.settlement())
    );
    let mut restored = start();
    restored.replay_from(&restarted).unwrap();
    assert_payment_replay(&restarted, &restored);
    check_failure(&restored, intent, recipient());
}

#[test]
fn partial_returns_compete_for_one_funded_ceiling_and_recover_at_the_final_tip() {
    use iroha::client::NativePaymentPartialReturnRequest;
    use iroha_data_model::executor::{SettlementReplayDispositionV1, ValidationFail};
    use iroha_data_model::transaction::error::TransactionRejectionReason;

    let funded = || {
        let mut configuration = config();
        // Even the over-limit full return could be funded. Only the allowance can stop it.
        configuration
            .genesis_instructions
            .push(Mint::asset_quantity(300_000_u32, AssetId::of(principal(), recipient())).into());
        configuration
    };
    let mut chain = CertifiedTestChain::start(funded()).unwrap();
    let (wire, pins) = pinned_genesis(&chain);
    let payment = intent(&chain);
    let tx = signed(&chain, &payment, 1_001);
    let hash = tx.hash();
    assert_eq!(chain.commit(vec![tx]), vec![true]);
    assert_eq!(
        allowance(&chain, &payment),
        Some((hash, 250_000_u32.into()))
    );
    let mut trusted = verifier(&wire, &pins);
    trusted
        .verify(&build_proof(&chain.state().view(), 1).unwrap())
        .unwrap();
    let block = trusted
        .verify(&build_proof(&chain.state().view(), 2).unwrap())
        .unwrap();
    let original = VerifiedPaymentReceipt::verify(
        &block,
        pins.network_id,
        hash,
        &payment,
        evidence(block.block(), 0),
    )
    .unwrap();
    let fee = FeePaymentIntent::authority(
        vec![FeeChargeLimit::new(
            FeeChargeKind::Nexus,
            fee_asset(),
            Quantity::one(),
        )],
        None,
    );
    let expiry = NonZeroU64::new(4).unwrap();
    let part = |number, amount: u32| {
        NativePaymentPartialReturnRequest::new(
            original.clone(),
            NonZeroU64::new(number).unwrap(),
            amount.into(),
            expiry,
            fee.clone(),
        )
        .unwrap()
    };
    let first = part(1, 150_000);
    let other_gateway = part(1, 150_000);
    let conflict = part(1, 130_000);
    // The two authorized parts match the shared SDK vectors. A competing
    // third part is one unit over the live limit, despite sufficient funds.
    let last = part(2, 100_000);
    let excess = part(3, 100_001);
    let after_exhaustion = part(4, 1);
    let full = NativePaymentFullReturnRequest::new(original.clone(), expiry, fee.clone()).unwrap();
    assert_eq!(first.settlement_id(), other_gateway.settlement_id());
    assert_eq!(first.settlement_id(), conflict.settlement_id());
    assert_ne!(first.settlement_id(), last.settlement_id());
    let sign = |terms: &SettleAtomic, time| {
        let mut builder = TransactionBuilder::new(pins.network_id, recipient(), fee.clone())
            .with_instructions([terms.clone()]);
        builder.set_creation_time(Duration::from_millis(time));
        builder.sign(recipient_key().private_key())
    };
    let carriers = vec![
        sign(first.payment().intent(), 1_002),
        sign(other_gateway.payment().intent(), 1_003),
        sign(conflict.payment().intent(), 1_004),
        sign(excess.payment().intent(), 1_005),
        sign(full.payment().intent(), 1_006),
    ];
    let first_hash = carriers[0].hash();
    assert_eq!(
        chain.commit(carriers),
        vec![true, false, false, false, false]
    );
    let first_block = trusted
        .verify(&build_proof(&chain.state().view(), 3).unwrap())
        .unwrap();
    let included = |index| evidence(first_block.block(), index);
    let reverse = first
        .verify_return(
            VerifiedPaymentReceipt::verify(
                &first_block,
                pins.network_id,
                first_hash,
                first.payment().intent(),
                included(0),
            )
            .unwrap(),
        )
        .unwrap();
    assert_eq!(reverse.original().settlement(), original.settlement());
    assert_eq!(
        reverse.reverse().nexus_fee_receipt().unwrap().fee_amount,
        Quantity::one()
    );
    for (index, expected) in [
        (1, SettlementReplayDispositionV1::AlreadySettled),
        (2, SettlementReplayDispositionV1::ConflictingIntent),
    ] {
        let retry = included(index);
        let Err(TransactionRejectionReason::Validation(ValidationFail::SettlementReplay(record))) =
            retry.result().baseline().unwrap().0.as_ref()
        else {
            panic!("expected uncharged replay at {index}")
        };
        assert_eq!(record.disposition, expected);
        assert!(retry.result().nexus_fee_receipt().is_none());
    }
    let assert_over_limit = |failed: CommittedTransaction| {
        assert!(matches!(failed.result().baseline().unwrap().0.as_ref(),
            Err(TransactionRejectionReason::Validation(ValidationFail::InstructionFailed(
                iroha_data_model::isi::error::InstructionExecutionError::InvariantViolation(reason)
            ))) if reason.as_ref() == "return exceeds remaining original principal"
        ));
        assert_eq!(
            failed.result().nexus_fee_receipt().unwrap().fee_amount,
            Quantity::one()
        );
    };
    for index in [3, 4] {
        assert_over_limit(included(index));
    }
    assert_eq!(balance(&chain, principal(), payer()), 900_000_u32.into());
    assert_eq!(
        balance(&chain, principal(), recipient()),
        400_000_u32.into()
    );
    assert_eq!(balance(&chain, fee_asset(), recipient()), 97_u32.into());
    assert_eq!(
        allowance(&chain, &payment),
        Some((hash, 100_000_u32.into()))
    );
    assert_eq!(allowance(&chain, first.payment().intent()), None);
    let mut restarted = CertifiedTestChain::start(funded()).unwrap();
    restarted.replay_from(&chain).unwrap();
    assert_payment_replay(&chain, &restarted);
    let final_tx = sign(last.payment().intent(), 2_001);
    let final_hash = final_tx.hash();
    let exhausted = sign(after_exhaustion.payment().intent(), 2_002);
    assert_eq!(
        restarted.commit(vec![final_tx, exhausted]),
        vec![true, false]
    );
    assert_over_limit(evidence(restarted.committed(4).block(), 1));
    assert_eq!(
        allowance(&restarted, &payment),
        Some((hash, Quantity::zero()))
    );
    assert_eq!(
        balance(&restarted, principal(), payer()),
        1_000_000_u32.into()
    );
    assert_eq!(
        balance(&restarted, principal(), recipient()),
        300_000_u32.into()
    );
    assert_eq!(balance(&restarted, fee_asset(), payer()), 99_u32.into());
    assert_eq!(balance(&restarted, fee_asset(), recipient()), 95_u32.into());
    assert_eq!(
        restarted.state().view().world().settlement_receipts().len(),
        3
    );
    assert_eq!(allowance(&restarted, last.payment().intent()), None);
    assert_eq!(
        allowance(&restarted, after_exhaustion.payment().intent()),
        None
    );
    let mut cold = CertifiedTestChain::start(funded()).unwrap();
    cold.replay_from(&restarted).unwrap();
    assert_payment_replay(&restarted, &cold);
    assert_over_limit(evidence(cold.committed(4).block(), 1));
    let mut fresh = verifier(&wire, &pins);
    fresh
        .verify(&build_proof(&cold.state().view(), 1).unwrap())
        .unwrap();
    for (height, terms, expected_hash) in [
        (2, &payment, hash),
        (3, first.payment().intent(), first_hash),
        (4, last.payment().intent(), final_hash),
    ] {
        let block = fresh
            .verify(&build_proof(&cold.state().view(), height).unwrap())
            .unwrap();
        let receipt = VerifiedPaymentReceipt::verify_recovered(
            &block,
            pins.network_id,
            terms,
            evidence(block.block(), 0),
        )
        .unwrap();
        assert_eq!(receipt.transaction_hash(), expected_hash);
        assert_eq!(
            receipt.nexus_fee_receipt().unwrap().fee_amount,
            Quantity::one()
        );
        assert_eq!(
            cold.state()
                .view()
                .world()
                .settlement_receipts()
                .get(&terms.settlement_id),
            Some(receipt.settlement())
        );
        if height == 3 {
            assert_eq!(
                first.verify_return(receipt).unwrap().reverse().settlement(),
                reverse.reverse().settlement()
            );
        } else if height == 4 {
            assert_eq!(
                last.verify_return(receipt).unwrap().original().settlement(),
                original.settlement()
            );
        }
    }
    assert_eq!(cold.height(), 4);
}
