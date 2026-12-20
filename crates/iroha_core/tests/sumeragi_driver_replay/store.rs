//! Kura journal, original-capacity retry and paid expiry replay tests.

#[path = "disk_recovery.rs"]
mod disk_recovery;
#[path = "publication.rs"]
mod publication;

use super::joined;
use iroha_core::{
    private_settlement::PreparedRegistration,
    state::{State, StateReadOnlyWithTransactions as _, World, WorldReadOnly as _},
    sumeragi::{
        driver::{
            exec::{Commit, ExecDone, ExecOp},
            traits::PublicationError,
        },
        test_chain::{
            CertifiedTestChain, TestChainConfig,
            native_payment::{
                PaymentKind, asset, fee_asset, payment_config, recipient, signed_payment,
            },
        },
    },
};
use iroha_crypto::HashOf;
use iroha_data_model::{
    account::AccountId,
    asset::AssetId,
    isi::{
        AtomicSettlementEscrows, AtomicSettlementMovement, AtomicSettlementMovements,
        ResolvedSettlementMovement, SettleAtomic, SettlementDetails, SettlementId,
    },
    transaction::signed::TransactionEntrypoint,
};
use mv::storage::StorageReadOnly as _;
use publication::drive_publication;
use std::{num::NonZeroU64, sync::Arc};

const DEADLINE: u64 = 11;
const RELEASE: u64 = DEADLINE + 1;
const FUNDING: u32 = 20;
const REFERENCE: &str = "expiry_payment";

#[test]
fn prepared_frame_survives_refused_append_disk_retry_and_state_publication() {
    let (store, mut joined) = replay_publication(false);
    if let Some(path) = std::env::var_os("SUMERAGI_LEAN_STORE_TRACE") {
        std::fs::write(path, store.join("\n") + "\n").unwrap();
    }
    if let Some(path) = std::env::var_os("SUMERAGI_LEAN_JOINED_TRACE") {
        joined.extend(store);
        std::fs::write(path, joined.join("\n") + "\n").unwrap();
    }
}

#[test]
fn original_state_capacity_retry_publishes_and_advances_core_parent() {
    // Keep retired fixture generations from refunding credits during the refusal.
    let _retirement = crossbeam_epoch::pin();
    replay_publication(true);
}

// Only the original case writes the Lean traces. The capacity case additionally
// refuses Prepare before taking the same append, journal and feedback path.
fn replay_publication(refuse_prepare: bool) -> (Vec<String>, Vec<String>) {
    let mut chain = CertifiedTestChain::start(TestChainConfig::new(World::new(), 1_000)).unwrap();
    let proposal = chain.proposal(None, Vec::new());
    drive_publication(&mut chain, proposal, refuse_prepare, |_, _| {})
}

fn block_time(height: u64) -> u64 {
    10_000 + 100 * height
}

fn paid_config(registration: &PreparedRegistration) -> TestChainConfig {
    let mut world = registration.world();
    iroha_core::runtime::keyed_state::install_for_test(&mut world);
    let mut config = payment_config(world, PaymentKind::Applied, FUNDING, FUNDING);
    config.clock_bootstrap_in_genesis = true;
    config
}

fn inspect_payment(
    state: &State,
    registration: &PreparedRegistration,
    payer: &AccountId,
    id: HashOf<TransactionEntrypoint>,
    published: bool,
) {
    let settlement = SettlementId::new(payer.clone(), REFERENCE.parse().unwrap());
    let height = if published { RELEASE } else { DEADLINE };
    assert_eq!(state.committed_height(), usize::try_from(height).unwrap());
    registration.assert_custody(state);
    let paid = u32::try_from(height - 1).unwrap();
    let view = state.view();
    assert_eq!(view.has_entrypoint(id), published);
    let world = view.world();
    for (key, amount) in [
        (AssetId::of(asset("cash"), payer.clone()), FUNDING - paid),
        (AssetId::of(asset("cash"), recipient()), paid),
        (AssetId::of(fee_asset(), payer.clone()), FUNDING - paid),
    ] {
        assert_eq!(world.assets().get(&key).unwrap().as_ref(), &amount.into());
    }
    assert!(
        world
            .assets()
            .get(&AssetId::of(fee_asset(), recipient()))
            .is_none()
    );
    assert_eq!(
        world
            .asset_definition(&asset("cash"))
            .unwrap()
            .total_quantity(),
        &FUNDING.into()
    );
    assert_eq!(
        world
            .asset_definition(&fee_asset())
            .unwrap()
            .total_quantity(),
        &(FUNDING - paid).into()
    );
    let receipts = world.settlement_receipts();
    assert_eq!(receipts.len(), usize::try_from(paid).unwrap());
    let receipt = receipts.get(&settlement);
    assert_eq!(receipt.is_some(), published);
    if let Some(payment) = receipt {
        assert_eq!(&payment.authority, payer);
        assert_eq!(payment.block_height, RELEASE);
        assert_eq!(payment.executed_at_ms, block_time(RELEASE));
        assert!(payment.metadata.is_empty());
        let SettlementDetails::Atomic(details) = &payment.details else {
            panic!("expected the original atomic cash transfer");
        };
        assert!(details.escrow_ids.is_empty());
        let source = AssetId::of(asset("cash"), payer.clone());
        assert_eq!(
            details.movements.as_slice(),
            &[ResolvedSettlementMovement {
                source: source.clone(),
                destination: AssetId::of(asset("cash"), recipient()),
                quantity: 1_u32.into(),
                metadata: Default::default(),
            }]
        );
        // Match the exact signed intent of native_payment::signed_payment.
        // Its height 101 expiry is separate from the private custody deadline.
        let intent = SettleAtomic::new(
            *state.network_id_ref(),
            settlement,
            AtomicSettlementMovements::try_from(vec![AtomicSettlementMovement {
                source,
                recipient: recipient(),
                quantity: 1_u32.into(),
            }])
            .unwrap(),
            AtomicSettlementEscrows::empty(),
            NonZeroU64::new(101).unwrap(),
            Default::default(),
        );
        assert_eq!(details.intent_hash, intent.intent_hash().unwrap());
    }
}

#[test]
fn paid_expiry_survives_capacity_and_append_refusals_through_core() {
    exercise_paid_expiry(
        &PreparedRegistration::new(DEADLINE),
        |config| CertifiedTestChain::start(config).unwrap(),
        |_, _, _| {},
    );
}

fn exercise_paid_expiry(
    registration: &PreparedRegistration,
    begin: impl FnOnce(TestChainConfig) -> CertifiedTestChain,
    observe: impl Fn(&State, bool, HashOf<TransactionEntrypoint>),
) {
    // Keep the full pool stable across the refusal. A guard acquired after
    // the prefix is published cannot protect already retired generations.
    let retirement = crossbeam_epoch::pin();
    let config = paid_config(registration);
    let signer = config.genesis_key.clone();
    let mut chain = begin(config);
    let payer = chain.genesis_account().clone();
    for height in 2..=DEADLINE {
        let payment = signed_payment(
            &chain,
            &signer,
            &format!("expiry_control_{height}"),
            block_time(height) - 1,
            0,
            PaymentKind::Applied,
        );
        assert_eq!(chain.commit_at(block_time(height), vec![payment]), [true]);
        registration.assert_custody(chain.state());
    }

    let payment = signed_payment(
        &chain,
        &signer,
        REFERENCE,
        block_time(RELEASE) - 1,
        0,
        PaymentKind::Applied,
    );
    let id = payment.hash_as_entrypoint();
    let settlement = SettlementId::new(payer.clone(), REFERENCE.parse().unwrap());

    let proposal = chain.proposal(Some(block_time(RELEASE)), vec![payment]);

    let inspect = |state: &State, published: bool| {
        inspect_payment(state, registration, &payer, id, published)
    };
    inspect(chain.state(), false);
    let mut restarted = CertifiedTestChain::start(paid_config(registration)).unwrap();
    restarted.replay_from(&chain).unwrap();
    inspect(restarted.state(), false);
    drive_publication(&mut chain, proposal, true, |state, published| {
        inspect(state, published);
        observe(state, published, id);
    });
    drop(retirement);
    inspect(chain.state(), true);
    // A successful worker commit must advance both the published State and
    // the certified source used for restart, even outside PendingTestExecution.
    restarted.replay_from(&chain).unwrap();
    assert_eq!(restarted.height(), RELEASE);
    assert_eq!(chain.height(), RELEASE);
    inspect(restarted.state(), true);
    let committed = chain.committed(RELEASE);
    let replayed = restarted.committed(RELEASE);
    assert_eq!(
        committed.block().encode_wire().unwrap(),
        replayed.block().encode_wire().unwrap()
    );
    assert_eq!(replayed.result(), committed.result());

    // Retry the exact durable original, then submit the previous genuine decision.
    // Neither completion can replace the published parent or repeat its payment.
    let retry = |chain: &mut CertifiedTestChain, height| {
        let (block, qc) = chain.committed_body(height).unwrap().unwrap();
        chain.replay_worker(ExecOp::Commit(Arc::new(Commit { block, qc })))
    };
    assert!(matches!(
        retry(&mut chain, RELEASE),
        ExecDone::Committed(Ok(_))
    ));
    assert_eq!(chain.height(), RELEASE);
    assert!(matches!(
        retry(&mut chain, DEADLINE),
        ExecDone::Committed(Err(PublicationError::Retryable(_)))
    ));
    assert_eq!(chain.height(), RELEASE);
    inspect(chain.state(), true);
    // Equal-height replay authenticates the cached hash and result against the
    // independently replayed prefix. It cannot apply another block.
    chain.replay_from(&restarted).unwrap();
    restarted.replay_from(&chain).unwrap();
    inspect(restarted.state(), true);
    let view = chain.state().view();
    assert_eq!(
        view.world()
            .settlement_receipts()
            .get(&settlement)
            .unwrap()
            .block_hash,
        committed.block_hash()
    );
}
