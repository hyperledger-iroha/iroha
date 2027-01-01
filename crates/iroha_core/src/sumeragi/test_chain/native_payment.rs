//! Genuine maximum payment originals shared by Core and downstream HTTP-owner tests.
//!
//! This module exists only with the enclosing certified test-chain feature. It uses
//! original signed genesis, ordinary paid execution, mandatory availability and exact
//! committee certificates; it supplies no synthetic receipt or finality authority.

use super::{CertifiedTestChain, Signers, TestChainConfig};
use crate::state::{World, WorldReadOnly};
use iroha_data_model::{
    account::{Account, AccountId},
    asset::{AssetBalancePolicy, AssetDefinition, AssetDefinitionId, AssetId},
    block::{SignedBlock, consensus::NexusFeeSettlementV1},
    domain::Domain,
    isi::{
        AtomicSettlementEscrows, AtomicSettlementMovement, AtomicSettlementMovements, Mint,
        Register, SettleAtomic, SettlementId,
    },
    nexus::FeeDebitSource,
    parameter::{Parameter, Parameters},
    transaction::{
        FeeChargeKind, FeeChargeLimit, FeePaymentIntent, SignedTransaction, TransactionBuilder,
    },
};
use iroha_model_base::{domain::DomainId, metadata::Metadata};
use iroha_primitives::json::Json;
use iroha_sumeragi::types::ControlWitness;
use std::{num::NonZeroU64, sync::Arc, time::Duration};

/// Compare the entire customer ledger, every successful receipt, all certified outputs
/// (including fees on failed attempts) and the independently stored remaining principal.
pub fn assert_payment_replay(before: &CertifiedTestChain, after: &CertifiedTestChain) {
    use mv::storage::StorageReadOnly;

    assert_eq!(before.height(), after.height());
    assert_eq!(before.genesis().hash(), after.genesis().hash());
    for height in 2..=before.height() {
        let left = before.committed(height);
        let right = after.committed(height);
        assert_eq!(left.block().hash(), right.block().hash());
        assert_eq!(left.result(), right.result());
        assert_eq!(
            left.block().execution_outputs(),
            right.block().execution_outputs()
        );
    }
    let left = before.state().view();
    let right = after.state().view();
    assert!(
        left.world()
            .asset_definitions()
            .iter()
            .map(|(id, def)| (id, def.total_quantity()))
            .eq(right
                .world()
                .asset_definitions()
                .iter()
                .map(|(id, def)| (id, def.total_quantity()))),
        "asset supplies changed during replay"
    );
    assert!(
        left.world()
            .assets()
            .iter()
            .eq(right.world().assets().iter())
    );
    assert!(
        left.world()
            .settlement_receipts()
            .iter()
            .eq(right.world().settlement_receipts().iter())
    );
    // Compare the complete key set and canonical bytes, including exhausted
    // allowances and the original successful carrier associated with each one.
    assert!(
        left.world()
            .smart_contract_state()
            .iter()
            .eq(right.world().smart_contract_state().iter()),
        "persistent state including payment return limits changed during replay"
    );
}

/// Real execution shape selected by the signed original and its funded genesis.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PaymentKind {
    /// Unfunded original using the chain's ordinary rejected execution path.
    Rejected,
    /// Funded principal transfer with an explicit one-unit native fee.
    Applied,
}

/// Deterministic principal asset under the fixture domain.
pub fn asset(name: &str) -> AssetDefinitionId {
    AssetDefinitionId::derive_from_components(
        DomainId::try_new("nativeproof", "universal").unwrap(),
        name.parse().unwrap(),
    )
}

/// Registered universal recipient of the funded originals.
pub fn recipient() -> AccountId {
    AccountId::new(
        iroha_crypto::KeyPair::from_seed(vec![0xD1; 32], iroha_crypto::Algorithm::Ed25519)
            .public_key()
            .clone(),
    )
}

/// Exact native fee asset named by the fixture policy.
pub fn fee_asset() -> AssetDefinitionId {
    AssetDefinitionId::parse_address_literal(
        &iroha_config::parameters::defaults::nexus::fees::fee_asset_id(),
    )
    .unwrap()
}

/// Sign the fixture's one-unit atomic settlement with the configured fee intent.
///
/// # Panics
/// The reference must be a valid settlement name and metadata must fit the fixture.
pub fn signed_payment(
    chain: &CertifiedTestChain,
    signer: &iroha_crypto::KeyPair,
    reference: &str,
    created_ms: u64,
    text_bytes: usize,
    kind: PaymentKind,
) -> SignedTransaction {
    let payer = chain.genesis_account().clone();
    let mut metadata = Metadata::default();
    let mut remaining = text_bytes;
    let mut index = 0;
    while remaining != 0 {
        let count = remaining.min(iroha_primitives::json::MAX_JSON_BYTES - 2);
        metadata.insert(
            format!("reconciliation_text_{index:02}").parse().unwrap(),
            Json::try_new("r".repeat(count)).unwrap(),
        );
        remaining -= count;
        index += 1;
    }
    let payment = SettleAtomic::new(
        chain.network_id(),
        SettlementId::new(payer.clone(), reference.parse().unwrap()),
        AtomicSettlementMovements::try_from(vec![AtomicSettlementMovement {
            source: AssetId::of(asset("cash"), payer.clone()),
            recipient: recipient(),
            quantity: 1_u32.into(),
        }])
        .unwrap(),
        AtomicSettlementEscrows::empty(),
        NonZeroU64::new(101).unwrap(),
        metadata,
    );
    match kind {
        PaymentKind::Rejected => chain.sign(signer, [payment.into()], created_ms),
        PaymentKind::Applied => {
            let mut builder = TransactionBuilder::new(
                chain.network_id(),
                payer,
                FeePaymentIntent::authority(
                    vec![FeeChargeLimit::new(
                        FeeChargeKind::Nexus,
                        fee_asset(),
                        1_u32.into(),
                    )],
                    None,
                ),
            );
            builder.set_creation_time(Duration::from_millis(created_ms));
            builder
                .with_instructions([payment])
                .sign(signer.private_key())
        }
    }
}

#[inline(never)]
/// Start a genuine signed genesis, optionally funding principal and native fees.
pub fn payment_chain(
    kind: PaymentKind,
    principal: u32,
) -> (CertifiedTestChain, iroha_crypto::KeyPair) {
    let config = payment_config(World::new(), kind, principal, 10);
    let signer = config.genesis_key.clone();
    (CertifiedTestChain::start(config).unwrap(), signer)
}

/// Author the same paid originals on the World whose keyed cut will be restored.
///
/// # Panics
/// The fixed fixture fee policy or asset definitions cannot be encoded.
pub fn payment_config(
    world: World,
    kind: PaymentKind,
    principal: u32,
    fee_units: u32,
) -> TestChainConfig {
    let mut config = TestChainConfig::new(world, 10_000);
    if kind == PaymentKind::Applied {
        let payer = AccountId::new(config.genesis_key.public_key().clone());
        let mut fees = iroha_config::parameters::defaults::nexus::fees::genesis_policy();
        fees.fee_asset_id = fee_asset();
        fees.fee_sink_account_id = recipient();
        fees.base_fee = 1_u32.into();
        fees.per_byte_fee = 0_u32.into();
        fees.per_instruction_fee = 0_u32.into();
        fees.per_gas_unit_fee = 0_u32.into();
        config
            .genesis_parameters
            .push(Parameter::Custom(fees.into_custom_parameter().unwrap()));
        config.genesis_instructions.extend([
            Register::account(Account::new(recipient())).into(),
            Register::domain(Domain::new(
                DomainId::try_new("nativeproof", "universal").unwrap(),
            ))
            .into(),
            Register::asset_definition(AssetDefinition::numeric(
                asset("cash"),
                "Maximum payment principal",
                AssetBalancePolicy::Global,
                None,
            ))
            .into(),
            Mint::asset_quantity(principal, AssetId::of(asset("cash"), payer.clone())).into(),
            Register::asset_definition(AssetDefinition::numeric(
                fee_asset(),
                "Maximum payment fee",
                AssetBalancePolicy::Global,
                None,
            ))
            .into(),
            Mint::asset_quantity(fee_units, AssetId::of(fee_asset(), payer)).into(),
        ]);
    }
    config
}

/// One originally funded Queue admission, carried by the native payload builder through RS16.
pub struct QueuedPayment {
    /// Signed genesis and the executor that assembled this exact pending proposal.
    pub chain: CertifiedTestChain,
    /// The executor's original admission queue.
    pub queue: Arc<crate::queue::Queue>,
    /// Exact signed identity used for both membership and receipt verification.
    pub original: SignedTransaction,
    /// Available body with the original funded payload backing.
    pub body: iroha_sumeragi::availability::AvailableBody,
    /// Keep the original signing owner alive through the decision.
    pub admission: iroha_sumeragi::proposal_admission::ProposalAdmission,
}

const PAYMENT_REFERENCE: &str = "funded_handoff";

// The component fixture starts at a keyed genesis. Only the four-validator
// governance harness can establish a transition from another live profile.
fn queued_payment_config() -> TestChainConfig {
    let mut config = payment_config(World::new(), PaymentKind::Applied, 2, 10);
    crate::runtime::keyed_state::install_for_test(&mut config.world);
    config
}

/// Assemble one real fee-paying settlement directly from the queue.
///
/// # Panics
/// The ordinary admission, builder or availability owner refuses this funded fixture.
#[must_use]
pub fn queued_payment() -> QueuedPayment {
    use crate::sumeragi::driver::exec::{ExecDone, ExecOp};
    use iroha_sumeragi::{
        availability::PayloadAuthoring, crypto::Signer as _, message::BlockHeader,
        preimage::payload_hash, types::Hash32,
    };

    let config = queued_payment_config();
    let signer = config.genesis_key.clone();
    let mut chain = CertifiedTestChain::start(config).unwrap();
    let original = signed_payment(
        &chain,
        &signer,
        PAYMENT_REFERENCE,
        10_100,
        0,
        PaymentKind::Applied,
    );
    let now = Duration::from_millis(10_101);
    chain.set_execution_time(now);
    let (_clock, time) = iroha_primitives::time::TimeSource::new_mock(now);
    let queue = Arc::new(crate::queue::Queue::for_certified_fixture(time.clone()));
    let view = chain.state().view();
    let accepted = crate::tx::AcceptedTransaction::accept_with_time_source(
        original.clone(),
        &chain.network_id(),
        view.world().parameters().sumeragi().max_clock_drift(),
        view.world().parameters().transaction(),
        chain
            .state()
            .transaction_admission_parameters()
            .require_crypto_policy()
            .unwrap(),
        &time,
    )
    .unwrap();
    queue.push(accepted, view).unwrap();
    chain.executor.attach_queue(Arc::clone(&queue)).unwrap();
    let built = match chain.replay_worker(ExecOp::Build {
        req: 1,
        height: 2,
        view: 0,
        max_bytes: 1 << 20,
        exec_budget_ms: 100,
    }) {
        ExecDone::Built(Ok(Some(built))) => built,
        other => panic!("funded queued build: {other:?}"),
    };
    let config = chain.scheduled_height_config(2);
    let header = BlockHeader {
        control_witness: ControlWitness::default(),
        instance: chain.instance,
        epoch: config.epoch.id,
        height: 2,
        origin_view: 0,
        parent_hash: chain.tip.1,
        parent_result: chain.tip.2,
        payload_hash: payload_hash(&*chain.crypto, built.payload.as_slice()),
        availability_digest: Hash32::ZERO,
        payload_len: u32::try_from(built.payload.as_slice().len()).unwrap(),
        proposer: 0,
        skipped_leaders: Vec::new(),
    };
    let proposer = config.committee.get(header.proposer).unwrap();
    let signer = chain
        .signers
        .iter()
        .find(|key| key.public_key() == proposer)
        .unwrap();
    let original_payload = built.payload.as_slice().as_ptr();
    let body = PayloadAuthoring::new(header, built.payload)
        .complete(
            chain.instance,
            &config,
            &chain.execution_budget(),
            &*chain.crypto,
            signer,
        )
        .unwrap_or_else(|(_, error)| panic!("signed funded RS16 body: {error:?}"))
        .body;
    assert_eq!(body.payload().as_slice().as_ptr(), original_payload);
    assert_eq!(queue.queued_len(), 1);
    QueuedPayment {
        chain,
        queue,
        original,
        body,
        admission: built.admission,
    }
}

pub(crate) fn assert_single_effect(
    state: &crate::state::State,
    original: &SignedTransaction,
    expected_height: usize,
) {
    let payer = original.authority();
    assert_eq!(state.committed_height(), expected_height);
    assert_eq!(
        state.committed_entrypoint_height(&original.hash_as_entrypoint()),
        std::num::NonZeroUsize::new(2)
    );
    let view = state.view();
    let world = view.world();
    assert!(
        world
            .settlement_receipts
            .get(&SettlementId::new(
                payer.clone(),
                PAYMENT_REFERENCE.parse().unwrap()
            ))
            .is_some()
    );
    for account in [payer.clone(), recipient()] {
        assert_eq!(
            world
                .assets
                .get(&AssetId::of(asset("cash"), account))
                .unwrap()
                .0,
            1_u32.into()
        );
    }
    assert_eq!(
        world
            .assets
            .get(&AssetId::of(fee_asset(), payer.clone()))
            .unwrap()
            .0,
        9_u32.into()
    );
    assert_eq!(
        world
            .asset_definitions
            .get(&fee_asset())
            .unwrap()
            .total_quantity(),
        &9_u32.into()
    );
}

// Construct a fresh H0 on the Strict copy itself. Only the independently prepared
// bootstrap World and its policy cross this boundary, never a forward execution.
#[inline(never)]
fn payment_replay_state(
    bootstrap: Arc<crate::state::State>,
    strict: Arc<crate::kura::Kura>,
) -> Arc<crate::state::State> {
    let pristine = Arc::try_unwrap(bootstrap).unwrap_or_else(|_| panic!("exclusive H0 fixture"));
    let nexus = pristine.nexus_snapshot();
    let manifests = pristine.lane_manifests.read().clone();
    let chain = pristine.chain_id_ref().clone();
    let network = *pristine.network_id_ref();
    let pipeline = pristine.installed_pipeline().clone();
    let mut state = crate::state::State::try_new_for_isolated_replay(
        pristine.ivm_execution_budget(),
        pristine.world,
        strict,
        crate::query::store::LiveQueryStore::start_test(),
        chain,
        network,
        pipeline,
    )
    .unwrap();
    state.set_gov(pristine.gov);
    state.install_node_fraud_monitoring(pristine.fraud_monitoring);
    state.install_lane_manifests_for_testing(&manifests);
    state
        .prepare_configured_primary_geometry_anchor(&nexus.configured_lane_catalog)
        .unwrap();
    state
        .restore_kura_lane_segments_before_startup_replay()
        .unwrap();
    state.set_nexus_from_config(nexus).unwrap();
    Arc::new(state)
}

// Capture every journal at one quiescent cut, including any auxiliary State records.
// Strict opening determines the durable boundary independently of the forward State.
fn strict_payment_store(
    kura: &crate::kura::Kura,
    state: &crate::state::State,
) -> Arc<crate::kura::Kura> {
    use iroha_config::parameters::defaults::kura as defaults;

    let nexus = state.nexus_snapshot();
    let config = iroha_config::parameters::actual::Kura {
        init_mode: iroha_config::kura::InitMode::Strict,
        store_dir: iroha_config::base::WithOrigin::inline(kura.store_root()),
        max_disk_usage_bytes: defaults::MAX_DISK_USAGE_BYTES,
        blocks_in_memory: defaults::BLOCKS_IN_MEMORY,
        native_context_archive_max_bytes: defaults::NATIVE_CONTEXT_ARCHIVE_MAX_BYTES,
        history_checkpoint_cache_capacity: defaults::HISTORY_CHECKPOINT_CACHE_CAPACITY,
        block_hash_history_bytes: defaults::BLOCK_HASH_HISTORY_BYTES,
        transaction_history_bytes: defaults::TRANSACTION_HISTORY_BYTES,
        resident_block_bytes: defaults::RESIDENT_BLOCK_BYTES,
        membership_storage: defaults::MEMBERSHIP_STORAGE_POLICY,
        fastpq_artifacts: defaults::FASTPQ_ARTIFACT_POLICY,
        debug_output_new_blocks: false,
        fsync_mode: iroha_config::kura::FsyncMode::Always,
        fsync_interval: defaults::FSYNC_INTERVAL,
    };
    crate::sumeragi::node::replay_check::copy_store(
        kura,
        &config,
        &nexus.lane_config,
        &nexus.configured_lane_catalog,
        &mut |_| {},
    )
    .unwrap()
}

/// Independently reopen the durable journals while Core still awaits application feedback.
/// A fresh State and allocation pool replay the canonical genesis and paid block from disk.
/// The returned node is ready to start a new Core without any in-memory acknowledgement.
///
/// # Panics
/// Signed identity, fee, monetary state, membership or either replayed root differs.
pub fn assert_single_payment_replay(
    chain: CertifiedTestChain,
    original: &SignedTransaction,
) -> crate::sumeragi::node::Prepared {
    replay_payment_cut(chain, original, None)
}

fn replay_payment_cut(
    chain: CertifiedTestChain,
    original: &SignedTransaction,
    before_publication: Option<Arc<crate::kura::Kura>>,
) -> crate::sumeragi::node::Prepared {
    use crate::{
        kura::{BlockIndex, BlockStore, Kura},
        state::StateReadOnly,
        sumeragi::node,
    };
    use iroha_data_model::block::decode_framed_signed_block;

    let committed = chain.committed(2);
    let block = committed.block();
    assert_eq!(block.network_input_hashes().len(), 1);
    assert_eq!(block.external_signed_transaction_ref_at(0), Some(original));
    let result = &block.network_output_at(0).unwrap().1.result;
    assert!(result.is_ok());
    let fee = result.nexus_fee_receipt().unwrap();
    fee.validate_for_network_input(block.network_entrypoint_at(0).unwrap(), 2)
        .unwrap();
    assert_eq!(fee.fee_asset_id, fee_asset());
    assert_eq!(fee.fee_amount, 1_u32.into());
    assert_eq!(
        fee.debit_source,
        FeeDebitSource::Account(chain.genesis_account().clone())
    );
    assert_eq!(fee.settlement, NexusFeeSettlementV1::Burn);
    assert_single_effect(chain.state(), original, 2);

    let published = chain.state().verify_replayed_state_commitment().unwrap();
    let tip = chain.state().view().native_execution_tip().unwrap();
    let genesis = chain.genesis().hash();
    let genesis_account = chain.genesis_account().clone();
    let kura = Arc::clone(chain.kura());
    let paid_wire = block.encode_wire().unwrap();
    // No live worker participates in cold replay. A pre-publication copy cannot
    // acquire any subsequent writes made by the successful forward publisher.
    drop(committed);
    drop(chain);
    let restarted = CertifiedTestChain::prepare(queued_payment_config()).unwrap();
    assert_eq!(restarted.genesis.block().hash(), genesis);
    let strict =
        before_publication.unwrap_or_else(|| strict_payment_store(&kura, &restarted.state));
    drop(kura);
    let boundary = strict.exact_replay_boundary().unwrap();
    assert_eq!(boundary.count, 2);
    assert_eq!(boundary.hashes, [genesis, tip.iroha_hash()]);
    let mut disk =
        BlockStore::open_read_only(Kura::canonical_storage_path(&strict.store_root())).unwrap();
    let mut indexes = [BlockIndex::default(); 2];
    disk.read_block_indices(0, &mut indexes).unwrap();
    for (index, expected) in indexes.into_iter().zip(&boundary.hashes) {
        let bytes = disk.block_bytes(index.start, index.length).unwrap();
        let decoded = decode_framed_signed_block(bytes).unwrap();
        assert_eq!(decoded.hash(), *expected);
        assert_eq!(decoded.encode_wire().unwrap(), bytes);
        if *expected == tip.iroha_hash() {
            assert_eq!(bytes, paid_wire.as_slice());
        }
    }
    drop(disk);
    let state = payment_replay_state(restarted.state, Arc::clone(&strict));
    assert!(Arc::ptr_eq(&state.kura_handle(), &strict));
    assert_eq!(state.view().height(), 0);
    let node = node::prepare(node::PrepareInputs {
        state: Arc::clone(&state),
        events: tokio::sync::broadcast::channel(1024).0,
        genesis: None,
        genesis_account,
        consensus_mode: iroha_data_model::parameter::system::ConsensusMode::Permissioned,
    })
    .unwrap();
    assert_eq!(strict.exact_replay_boundary().unwrap(), boundary);
    assert_single_effect(&state, original, 2);
    assert_eq!(state.verify_replayed_state_commitment().unwrap(), published);
    assert_eq!(state.view().native_execution_tip(), Some(tip));
    node
}

#[test]
fn funded_queue_payment_survives_kura_crash_cuts_refusal_and_replay() {
    crate::sumeragi::threads::sumeragi_thread_builder("funded-queue-replay")
        .spawn(|| {
            let QueuedPayment {
                mut chain,
                queue,
                original,
                body,
                admission,
            } = queued_payment();
            let signing = iroha_sumeragi::testing::proposal_signing_request(
                &body,
                body.hash(&*chain.crypto),
                0,
                iroha_sumeragi::types::Hash32::ZERO,
                false,
            );
            assert_eq!(admission.check(&signing), Ok(()));
            let replacement = Arc::new(crate::queue::Queue::for_certified_fixture(
                chain.execution_time_source(),
            ));
            assert!(
                chain.executor.attach_queue(replacement).is_err(),
                "the funded proposal must retain its original Queue before validation"
            );
            let genesis = chain.committed(1);
            let kura = Arc::clone(chain.kura());
            let state = Arc::clone(chain.state());
            let mut pending = chain.begin_available_proposal(body).unwrap();
            let overlay = pending
                .inspect(|view| std::ptr::from_ref(view.state).addr())
                .unwrap();
            pending.prepare(Signers::Quorum).unwrap();
            let frame = pending
                .inspect_staged(|successor, _| {
                    crate::kura::BlockStore::check_canonical_append_crash_cuts(
                        genesis.block(),
                        successor,
                    );
                    std::ptr::from_ref(successor).addr()
                })
                .unwrap();
            kura.fail_next_store_for_tests();
            assert!(pending.append_prepared().is_err());
            assert_eq!(state.committed_height(), 1);
            assert_eq!(queue.queued_len(), 1);
            let result = pending.result();
            kura.check_funded_append_refusals(|| {
                let refusal = pending.append_prepared().unwrap_err();
                assert_eq!(pending.result(), result);
                assert_eq!(state.committed_height(), 1);
                assert_eq!(queue.queued_len(), 1);
                refusal
            });
            pending.append_prepared().unwrap();
            assert_eq!(kura.exact_durable_blocks_count().unwrap(), 2);
            assert_eq!(state.committed_height(), 1);
            assert_eq!(queue.queued_len(), 1);
            // Preserve the exact disk image before the first State publication attempt.
            let before_publication = strict_payment_store(&kura, &state);
            assert_eq!(before_publication.exact_replay_boundary().unwrap().count, 2);
            let _retirement = crossbeam_epoch::pin();
            pending
                .prepare_publication_for_inspection(Signers::Quorum)
                .unwrap();
            let identity = |source: crate::sumeragi::executor::PreparedExecutionView<'_, '_>| {
                (
                    std::ptr::from_ref(source.block.as_ref()).addr(),
                    std::ptr::from_ref(source.state).addr(),
                    std::ptr::from_ref(source.witness).addr(),
                )
            };
            let original_execution = pending.inspect_prepared(identity).unwrap();
            assert_eq!(
                (original_execution.0, original_execution.1),
                (frame, overlay)
            );
            let held = state.ivm_execution_budget().reserved_bytes();
            pending
                .prepare_publication_for_inspection(Signers::Quorum)
                .unwrap();
            assert_eq!(
                pending.inspect_prepared(identity).unwrap(),
                original_execution
            );
            assert_eq!(state.ivm_execution_budget().reserved_bytes(), held);
            drop(_retirement);
            assert_eq!(state.committed_height(), 1);
            assert_eq!(queue.queued_len(), 1);
            assert_eq!(pending.publish(Signers::Quorum).unwrap().result(), result);
            assert_eq!(pending.publish(Signers::Quorum).unwrap().result(), result);
            drop(pending);
            assert_eq!(queue.queued_len(), 0);
            drop((state, admission, queue, kura, genesis));
            replay_payment_cut(chain, &original, Some(before_publication));
        })
        .unwrap()
        .join()
        .unwrap();
}

#[inline(never)]
/// Commit two exact maximum signed payment originals at H2 and H3.
pub fn maximum_payment_chain(kind: PaymentKind) -> CertifiedTestChain {
    let (mut chain, signer) = payment_chain(kind, 2);
    let maximum =
        usize::try_from(Parameters::default().transaction().max_tx_bytes().get()).unwrap();
    assert_eq!(maximum, 10 * 1024 * 1024);
    for (reference, created_ms) in [("maximum_first", 10_100), ("maximum_second", 10_200)] {
        let initial_text = maximum - 16 * 1024;
        let probe = signed_payment(&chain, &signer, reference, created_ms, initial_text, kind);
        let measured = norito::canonical_frame_len(&probe).unwrap();
        let text_bytes = initial_text + maximum.checked_sub(measured).unwrap();
        drop(probe);
        let payment = signed_payment(&chain, &signer, reference, created_ms, text_bytes, kind);
        assert_eq!(norito::canonical_frame_len(&payment).unwrap(), maximum);
        payment.verify_signature().unwrap();
        // Both real execution outcomes traverse SignedBlockWire, genuine quorum
        // certification, Kura and native finality. The applied shape additionally
        // retains the complete reconciliation text in its immutable receipt.
        assert_eq!(chain.commit(vec![payment]), [kind == PaymentKind::Applied]);
        let view = chain.state().view();
        let receipt = view.world().settlement_receipts.get(&SettlementId::new(
            chain.genesis_account().clone(),
            reference.parse().unwrap(),
        ));
        assert_eq!(receipt.is_some(), kind == PaymentKind::Applied);
        if let Some(receipt) = receipt {
            assert_eq!(
                receipt.metadata.iter().len(),
                text_bytes.div_ceil(iroha_primitives::json::MAX_JSON_BYTES - 2)
            );
            assert!(norito::canonical_frame_len(receipt).unwrap() >= maximum - 16 * 1024);
        }
    }
    if kind == PaymentKind::Applied {
        let view = chain.state().view();
        assert_eq!(
            view.world()
                .assets
                .get(&AssetId::of(asset("cash"), recipient()))
                .unwrap()
                .0,
            2_u32.into(),
            "both original principal effects execute"
        );
        assert_eq!(
            view.world()
                .assets
                .get(&AssetId::of(fee_asset(), chain.genesis_account().clone()))
                .unwrap()
                .0,
            8_u32.into(),
            "the original payer pays both one-unit fees"
        );
        assert_eq!(
            view.world()
                .asset_definitions
                .get(&fee_asset())
                .unwrap()
                .total_quantity(),
            &8_u32.into(),
            "direct Nexus fee settlement burns the two paid units"
        );
        assert!(
            view.world()
                .assets
                .get(&AssetId::of(fee_asset(), recipient()))
                .is_none(),
            "the committed fee sink receives no fee credit"
        );
        eprintln!(
            "maximum successful payment original source policy: {:?}",
            view.world().parameters().block().fastpq_source()
        );
        for height in [2, 3] {
            let committed = chain.committed(height);
            let block = committed.block();
            let input = block.network_entrypoint_at(0).unwrap();
            let result = &block.network_output_at(0).unwrap().1.result;
            assert!(result.is_ok());
            let fee = result
                .nexus_fee_receipt()
                .expect("original paid native output");
            fee.validate_for_network_input(input, height).unwrap();
            assert_eq!(fee.fee_asset_id, fee_asset());
            assert_eq!(fee.fee_amount, 1_u32.into());
            assert_eq!(
                fee.debit_source,
                FeeDebitSource::Account(chain.genesis_account().clone())
            );
            assert_eq!(fee.settlement, NexusFeeSettlementV1::Burn);
            let output_bytes: Vec<_> = committed
                .block()
                .execution_outputs()
                .iter()
                .map(|output| norito::canonical_frame_len(output).unwrap())
                .collect();
            eprintln!(
                "maximum successful payment H{height} actual output frame bytes: {output_bytes:?}"
            );
        }
    }
    chain
}

/// Exact pair of independently signed originals and their canonical proposal.
pub struct PaymentBlock {
    /// Unexecuted proposal produced by the original chain's payload builder.
    pub proposal: SignedBlock,
    /// Reviewed signed payment carriers in their original order.
    pub originals: [SignedTransaction; 2],
    /// Reconciliation-text extent of the second original, used for first-over checks.
    pub second_text_bytes: usize,
}

fn sized_first(chain: &CertifiedTestChain, signer: &iroha_crypto::KeyPair) -> SignedTransaction {
    let maximum = usize::try_from(
        chain
            .state()
            .view()
            .world()
            .parameters()
            .transaction()
            .max_tx_bytes()
            .get(),
    )
    .unwrap();
    assert_eq!(maximum, 10 * 1024 * 1024);
    let initial = maximum - 16 * 1024;
    let reference = format!("block_{}_first", chain.height() + 1);
    let created_ms = 10_000 + (chain.height() + 1) * 100;
    let probe = signed_payment(
        chain,
        signer,
        &reference,
        created_ms,
        initial,
        PaymentKind::Applied,
    );
    let text = initial
        + maximum
            .checked_sub(norito::canonical_frame_len(&probe).unwrap())
            .unwrap();
    drop(probe);
    let original = signed_payment(
        chain,
        signer,
        &reference,
        created_ms,
        text,
        PaymentKind::Applied,
    );
    assert_eq!(norito::canonical_frame_len(&original).unwrap(), maximum);
    original
}

/// Assemble two native payment originals without executing or signing a block.
pub fn assemble(
    chain: &CertifiedTestChain,
    signer: &iroha_crypto::KeyPair,
    first: &SignedTransaction,
    second_text_bytes: usize,
) -> PaymentBlock {
    let second = signed_payment(
        chain,
        signer,
        &format!("block_{}_second", chain.height() + 1),
        10_001 + (chain.height() + 1) * 100,
        second_text_bytes,
        PaymentKind::Applied,
    );
    let maximum = usize::try_from(
        chain
            .state()
            .view()
            .world()
            .parameters()
            .transaction()
            .max_tx_bytes()
            .get(),
    )
    .unwrap();
    for original in [first, &second] {
        assert!(norito::canonical_frame_len(original).unwrap() <= maximum);
        original.verify_signature().unwrap();
    }
    let proposal = chain.proposal(None, vec![first.clone(), second.clone()]);
    assert_eq!(proposal.network_entrypoint_count(), 2);
    PaymentBlock {
        proposal,
        originals: [first.clone(), second],
        second_text_bytes,
    }
}

/// Build an exact committed 16 MiB proposal from two independently signed payments.
pub fn exact_block(chain: &CertifiedTestChain, signer: &iroha_crypto::KeyPair) -> PaymentBlock {
    let maximum = chain
        .state()
        .view()
        .world()
        .parameters()
        .sumeragi()
        .max_block_bytes
        .get() as usize;
    assert_eq!(maximum, 16 * 1024 * 1024);
    let first = sized_first(chain, signer);
    let mut text = maximum - 10 * 1024 * 1024 - 32 * 1024;
    // Correct the actual canonical proposal extent, including every nested
    // length prefix and original execution context. No proof/body padding exists.
    for _ in 0..8 {
        let candidate = assemble(chain, signer, &first, text);
        let actual = candidate.proposal.resultless_proposal_wire_len().unwrap();
        if actual == maximum {
            return candidate;
        }
        text = if actual < maximum {
            text.checked_add(maximum - actual).unwrap()
        } else {
            text.checked_sub(actual - maximum).unwrap()
        };
    }
    panic!("canonical two-payment proposal must attain the exact committed ceiling");
}

/// Execute two complete maximum proposals with four original principal and fee effects.
/// The returned originals are caller evidence to compare against independently verified proofs.
pub fn full_payment_chain() -> (CertifiedTestChain, [[SignedTransaction; 2]; 2]) {
    let (mut chain, signer) = payment_chain(PaymentKind::Applied, 4);
    let originals = std::array::from_fn(|_| {
        let block = exact_block(&chain, &signer);
        chain.commit_proposal(block.proposal, Signers::Quorum, ControlWitness::default());
        block.originals
    });
    assert_eq!(
        chain.height(),
        3,
        "no unrelated successor after the last payment"
    );
    (chain, originals)
}
