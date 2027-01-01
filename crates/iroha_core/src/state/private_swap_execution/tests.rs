//! The five private-swap carriers executed against a State.
//!
//! Every transaction here is a genuine signed transaction. Its one-use carrier
//! binding is derived by the function the executor calls
//! (`signed_private_swap_carrier_binding_v1`) and consumed by the typed
//! instruction handler. Every certificate is a genuine BLS aggregate of the
//! fixture committee committed as the native owner of its route.
//! After every transaction the thirteen tables of the State are compared with
//! the planners' plain-map ledger advanced by the same operation.
//!
//! The tests `a_genuine_apx1_swap_registers_through_the_carrier_and_moves_the_pool_head`
//! and both priced relayer tests use the linked APX1 adapter. The other
//! tests use `crate::private_swap::protocol::probe`. A carrier runs through the boxed
//! native dispatch (definition selection, root scope, registered handler) of
//! a State whose root activated the addition; the executor above it, which
//! charges fees and admits accounts, is not exercised here.
//!
//! TODO: run the five carriers through the transaction executor of a State
//! built from a signed genesis, so that fee charging, account admission and
//! the carrier-binding installation in `executor.rs` are covered as well.

use std::{
    collections::BTreeMap,
    num::{NonZeroU32, NonZeroU64},
};

use iroha_crypto::{Algorithm, HashOf, KeyPair};
use iroha_data_model::{
    block::BlockHeader,
    isi::{
        InstructionBox,
        error::InstructionExecutionError,
        private_settlement::{
            AbortAtomicPrivateSettlementV1, FinalizeAtomicPrivateSettlementV1,
            RegisterAtomicPrivateSettlementPrepareV1,
        },
        private_swap::{
            RecordPricedSettlementCommitV1, RegisterPricedSettlementPrepareV1,
            ReleaseExpiredPricedSettlementV1,
        },
    },
    nexus::{
        ATOMIC_PRIVATE_SETTLEMENT_VERSION_V1, PricedCommitRecordV1, PricedPhaseCertificateV1,
        PrivateSettlementAbortReasonV1, PrivateSettlementAbortReceiptV1,
        PrivateSettlementCommitBundleV1, SwapBookRootV1, SwapPoolHeadV1, SwapTransitionCauseV1,
        SwapTransitionRecordV1, priced_authority_for_leg_v1,
    },
    runtime::{
        definition::{RestrictionEntryV1, RestrictionV1, RootSelectionV1},
        lifecycle::RuntimeRejectionV1,
    },
    transaction::{FeePaymentIntent, SignedTransaction, TransactionBuilder},
};
use iroha_model_base::{chain::ChainId, peer::PeerId};

use super::*;
use crate::{
    kura::Kura,
    private_settlement::{
        PrivateSettlementCommitteeErrorV1, PrivateSettlementPhaseErrorV1,
        PrivateSettlementPhaseSignerV1,
        carrier::signed_private_settlement_carrier_binding_v1,
        global_state::{
            PrivateSettlementFinalizationReferenceV1, PrivateSettlementGlobalStateOutcomeV1,
            PrivateSettlementGlobalStateV1, prepare_barrier_from_receipt_v1,
            tests::{
                appended_head_v1, install_private_settlement_authority_fixture,
                world_from_private_settlement_state,
            },
        },
    },
    private_swap::{
        apx1_tests::{GenuineSwapV1, shape_apx1_market_v1},
        carrier::{
            private_swap_carrier_instruction_identity_v1, signed_private_swap_carrier_binding_v1,
        },
        committee_tests::{
            open_store,
            three_proof_tests::{
                assert_custody_files, certify_payments, check_prepare_refusals, proven_exchange,
                with_missing_record,
            },
        },
        protocol::{
            PricedProtocolErrorV1, aggregate_priced_phase_votes_v1, probe::ExecutionProbeGuardV1,
            sign_priced_phase_vote_v1,
        },
        tests::{
            BarrierSpecV1, CONTEXT_HEIGHT, EXPIRY_HEIGHT, MarketV1, PricedCoreFixtureV1,
            TestLedgerV1, account, priced_fixture_with_market, priced_state_fixture,
            registered_ledger, world_with_predecessor,
        },
    },
    query::store::LiveQueryStore,
    smartcontracts::Execute,
    state::{State, StateBlock},
};

/// Sponsor of every fixture intent.
const SPONSOR: u8 = 0x23;
/// Liquidity provider that owns both fixture swap pools.
const LP: u8 = 0x61;
/// A third account: neither the sponsor nor the liquidity provider.
const RECORDER: u8 = 0x52;

/// A State holding the governed note pools and the committee of both routes,
/// with the planners' plain-map ledger kept in step.
struct HarnessV1 {
    fixture: PricedCoreFixtureV1,
    state: State,
    model: TestLedgerV1,
}

/// A State over `world` with committed global-root metadata and the fixture
/// committee as the native owner of both routes. Its selection is the frozen
/// baseline: the private-swap addition is not active.
fn baseline_state_of(fixture: &PricedCoreFixtureV1, world: World) -> State {
    let state = State::new_with_chain_and_network_id_for_testing(
        crate::pipeline::overlay::test_support::with_global_root(world),
        Kura::blank_kura_for_testing(),
        LiveQueryStore::start_test(),
        ChainId::from("private-swap-state-test"),
        fixture.network_id,
    );
    install_private_settlement_authority_fixture(
        &state,
        &fixture.ordinary_receipt.manifest,
        &fixture.ordinary_receipt.authority_catalog,
        &fixture.keys,
    );
    state
}

/// [`baseline_state_of`] with the private-swap addition activated, as its
/// governed change set leaves the root.
fn state_of(fixture: &PricedCoreFixtureV1, world: World) -> State {
    let state = baseline_state_of(fixture, world);
    crate::runtime::activate_additions_for_testing(
        &state.world,
        crate::runtime::catalog::additions::PRIVATE_SWAP.module,
    )
    .expect("activate the private-swap addition");
    state
}

/// The State starts without any swap row: pools are registered by transactions.
fn harness() -> HarnessV1 {
    harness_of(priced_state_fixture())
}

/// A harness over a given fixture, so that two runs can share one fixture.
fn harness_of(fixture: PricedCoreFixtureV1) -> HarnessV1 {
    assert_eq!(fixture.sponsor, account(SPONSOR));
    assert_eq!(fixture.market.owner, account(LP));
    let model = TestLedgerV1 {
        notes: fixture.ledger.notes.clone(),
        native_routes: fixture.ledger.native_routes.clone(),
        authorities: fixture.ledger.authorities.clone(),
        ..TestLedgerV1::default()
    };
    let state = state_of(
        &fixture,
        world_from_private_settlement_state(model.notes.clone()),
    );
    HarnessV1 {
        fixture,
        state,
        model,
    }
}

fn header(height: u64) -> BlockHeader {
    BlockHeader::new(
        NonZeroU64::new(height).expect("fixture height"),
        None,
        None,
        0,
        0,
    )
}

/// An authority-paid fee intent: the signer pays its own fee.
fn own_fee() -> FeePaymentIntent {
    FeePaymentIntent::authority(Vec::new(), NonZeroU64::new(1))
}

/// The fee intent the fixture intent commits its sponsor to.
fn sponsor_fee(fixture: &PricedCoreFixtureV1) -> FeePaymentIntent {
    fixture.ordinary_receipt.manifest.public_fee_intent.clone()
}

/// Sign `instruction` as the single direct instruction of one transaction.
fn sign(
    fixture: &PricedCoreFixtureV1,
    signer: u8,
    fee: FeePaymentIntent,
    instruction: impl Into<InstructionBox>,
) -> SignedTransaction {
    let mut builder = TransactionBuilder::new(fixture.network_id, account(signer), fee)
        .with_instructions([instruction.into()]);
    builder.set_nonce(NonZeroU32::new(7).expect("fixture nonce"));
    builder.sign(KeyPair::from_seed(vec![signer; 32], Algorithm::Ed25519).private_key())
}

/// Every settlement table of one transaction overlay, as the planners' ledger.
fn tables(transaction: &StateTransaction<'_, '_>) -> TestLedgerV1 {
    let world = &transaction.world;
    TestLedgerV1 {
        notes: PrivateSettlementGlobalStateV1 {
            governance: world
                .private_settlement_governance
                .iter()
                .map(|(key, value)| (*key, value.clone()))
                .collect(),
            pools: world
                .private_settlement_pools
                .iter()
                .map(|(key, value)| (*key, value.clone()))
                .collect(),
            roots: world
                .private_settlement_roots
                .iter()
                .map(|(key, value)| (*key, *value))
                .collect(),
            nullifiers: world
                .private_settlement_nullifiers
                .iter()
                .map(|(key, value)| (*key, *value))
                .collect(),
            outputs: world
                .private_settlement_outputs
                .iter()
                .map(|(key, value)| (*key, value.clone()))
                .collect(),
            recipient_index: world
                .private_settlement_recipient_index
                .iter()
                .map(|(key, value)| (*key, *value))
                .collect(),
            staged_locks: world
                .private_settlement_staged_locks
                .iter()
                .map(|(key, value)| (*key, value.clone()))
                .collect(),
            receipts: world
                .private_settlement_receipts
                .iter()
                .map(|(key, value)| (*key, value.clone()))
                .collect(),
            aborts: world
                .private_settlement_aborts
                .iter()
                .map(|(key, value)| (*key, *value))
                .collect(),
        },
        swap_pools: world
            .private_swap_pools
            .iter()
            .map(|(key, value)| (*key, value.clone()))
            .collect(),
        bundles: world
            .priced_settlement_bundles
            .iter()
            .map(|(key, value)| (*key, value.clone()))
            .collect(),
        head_locks: world
            .private_swap_head_locks
            .iter()
            .map(|(key, value)| (*key, *value))
            .collect(),
        transitions: world
            .private_swap_transitions
            .iter()
            .map(|(key, value)| (*key, *value))
            .collect(),
        ..TestLedgerV1::default()
    }
}

/// The derived owner counts and the number of ordinary expiry-index entries.
fn lock_indexes(transaction: &StateTransaction<'_, '_>) -> (BTreeMap<Hash, usize>, usize) {
    (
        transaction
            .world
            .private_settlement_lock_counts
            .iter()
            .map(|(owner, count)| (*owner, *count))
            .collect(),
        transaction
            .world
            .private_settlement_lock_expiries
            .iter()
            .count(),
    )
}

/// The thirteen tables of a block overlay.
fn block_tables(block: &mut StateBlock<'_>) -> TestLedgerV1 {
    tables(&block.transaction())
}

/// The State and the planners' ledger hold the same thirteen tables.
fn assert_in_step(actual: &TestLedgerV1, model: &TestLedgerV1) {
    assert_eq!(actual.notes, model.notes, "note tables");
    assert_eq!(actual.swap_pools, model.swap_pools, "swap pools");
    assert_eq!(actual.bundles, model.bundles, "priced bundles");
    assert_eq!(actual.head_locks, model.head_locks, "pool-head locks");
    assert_eq!(actual.transitions, model.transitions, "pool transitions");
}

/// What one carrier transaction did.
struct RanV1 {
    result: Result<(), InstructionExecutionError>,
    events: Vec<PrivateSwapEventV1>,
    /// Entrypoint hash of the signed transaction.
    entrypoint: Hash,
}

/// Execute `instruction` as the single direct instruction of a transaction
/// signed by `signer`, at entrypoint `index` of `block`.
///
/// The binding is derived from the signed transaction exactly as the executor
/// derives it, and the instruction runs through the boxed native dispatch:
/// selection of its definition by the root, the root-scope check, and the
/// registered handler. A success is applied to the block overlay; a refusal
/// must have left every table and the event journal untouched.
fn run<I>(
    block: &mut StateBlock<'_>,
    fixture: &PricedCoreFixtureV1,
    index: u32,
    signer: u8,
    fee: FeePaymentIntent,
    instruction: I,
) -> RanV1
where
    I: Clone + Into<InstructionBox>,
{
    let signed = sign(fixture, signer, fee, instruction.clone());
    let entrypoint = Hash::from(signed.hash_as_entrypoint());
    let height = block.transaction().block_height();
    let mut transaction = block.transaction();
    transaction.current_entrypoint_index = Some(u64::from(index));
    transaction.tx_call_hash = Some(entrypoint);
    transaction.bind_private_swap_carrier_v1(
        signed_private_swap_carrier_binding_v1(&signed).expect("the carrier binding derives"),
    );
    let before = tables(&transaction);
    let indexes_before = lock_indexes(&transaction);
    let boxed: InstructionBox = instruction.into();
    let result = boxed.execute(&account(signer), &mut transaction);
    let journal = transaction.private_swap_events_v1().to_vec();
    for entry in &journal {
        assert_eq!(
            entry.position,
            LedgerPositionV1 {
                height,
                transaction_index: index,
            },
            "every event carries the position of its transaction"
        );
    }
    if result.is_ok() {
        transaction.apply();
    } else {
        assert!(
            tables(&transaction) == before,
            "a refused carrier must leave every table intact"
        );
        assert_eq!(lock_indexes(&transaction), indexes_before);
        assert!(journal.is_empty(), "a refused carrier journals no event");
    }
    RanV1 {
        result,
        events: journal.into_iter().map(|entry| entry.event).collect(),
        entrypoint,
    }
}

/// The exact reason the State gives for refusing a call, without a carrier.
fn refusal(
    block: &mut StateBlock<'_>,
    index: u32,
    call: impl FnOnce(
        &mut StateTransaction<'_, '_>,
    ) -> Result<PrivateSwapExecutionOutcomeV1, PrivateSwapExecutionErrorV1>,
) -> PrivateSwapExecutionErrorV1 {
    let mut transaction = block.transaction();
    transaction.current_entrypoint_index = Some(u64::from(index));
    transaction.tx_call_hash = Some(Hash::new(b"refusal probe entrypoint"));
    let before = tables(&transaction);
    let error = call(&mut transaction).expect_err("the call must be refused");
    assert!(
        tables(&transaction) == before,
        "a refused call must leave every table intact"
    );
    error
}

fn ledger_refusal(error: PrivateSwapLedgerErrorV1) -> PrivateSwapExecutionErrorV1 {
    PrivateSwapExecutionErrorV1::Ledger(error)
}

/// Register both fixture pools in block six through the liquidity provider's
/// signed carriers, as the planner fixture registers them.
fn register_pools(harness: &mut HarnessV1) {
    let markets = [
        harness.fixture.market.clone(),
        harness.fixture.other_market.clone(),
    ];
    register_markets(harness, &markets);
}

fn register_markets(harness: &mut HarnessV1, markets: &[MarketV1]) {
    let owner = account(LP);
    let mut block = harness.state.block(header(6));
    for (index, market) in markets.iter().enumerate() {
        let index = u32::try_from(index).expect("fixture index");
        let ran = run(
            &mut block,
            &harness.fixture,
            index,
            LP,
            own_fee(),
            market.registration(),
        );
        assert_eq!(ran.result, Ok(()));
        let plan = plan_private_swap_pool_registration_v1(
            &harness.model,
            &harness.fixture.context((6, index)),
            &owner,
            &market.registration(),
        )
        .expect("the model registers the pool");
        harness.model.apply_pool_registration(plan);
        assert_eq!(
            ran.events,
            harness.model.events[harness.model.events.len() - 1..]
        );
    }
    assert_in_step(&block_tables(&mut block), &harness.model);
    block
        .commit_world_overlay_for_testing()
        .expect("commit the pool registrations");
    assert_eq!(
        harness.model.swap_pools, harness.fixture.ledger.swap_pools,
        "the State reproduces the planner fixture's pools"
    );
}

/// Register `barrier` at `(height, index)` through the sponsor's signed carrier.
fn register_bundle(
    harness: &mut HarnessV1,
    height: u64,
    index: u32,
    barrier: &PricedPrepareBarrierV1,
) {
    let _probe = ExecutionProbeGuardV1::install();
    let mut block = harness.state.block(header(height));
    let ran = run(
        &mut block,
        &harness.fixture,
        index,
        SPONSOR,
        sponsor_fee(&harness.fixture),
        RegisterPricedSettlementPrepareV1::new(barrier.clone()),
    );
    assert_eq!(ran.result, Ok(()));
    assert_eq!(
        harness
            .model
            .register(&harness.fixture, (height, index), barrier),
        Ok(true)
    );
    assert_eq!(
        ran.events,
        harness.model.events[harness.model.events.len() - 1..]
    );
    assert_in_step(&block_tables(&mut block), &harness.model);
    block
        .commit_world_overlay_for_testing()
        .expect("commit the registration");
}

/// Record one Commit certificate at `(height, index)` from the third account.
///
/// Returns whether the record completed the settlement.
fn record_commit(
    harness: &mut HarnessV1,
    height: u64,
    index: u32,
    certificate: &PricedPhaseCertificateV1,
) -> bool {
    let mut block = harness.state.block(header(height));
    let ran = run(
        &mut block,
        &harness.fixture,
        index,
        RECORDER,
        own_fee(),
        RecordPricedSettlementCommitV1::new(certificate.clone()),
    );
    assert_eq!(ran.result, Ok(()));
    let events_before = harness.model.events.len();
    let completed = harness
        .model
        .record(&harness.fixture, (height, index), certificate)
        .expect("the model records the certificate");
    assert_eq!(ran.events, harness.model.events[events_before..]);
    assert_eq!(ran.events.len(), if completed { 2 } else { 1 });
    assert_in_step(&block_tables(&mut block), &harness.model);
    block
        .commit_world_overlay_for_testing()
        .expect("commit the Commit record");
    completed
}

fn carriers(fixture: &PricedCoreFixtureV1) -> [(PrivateSwapCarrierKindV1, InstructionBox); 5] {
    let market = &fixture.market;
    let barrier = fixture.barrier(&fixture.ledger, market, &BarrierSpecV1::new(1));
    [
        (
            PrivateSwapCarrierKindV1::RegisterPool,
            market.registration().into(),
        ),
        (
            PrivateSwapCarrierKindV1::UpdatePool,
            update_of(market, market.initial_head, 11, 0x31).into(),
        ),
        (
            PrivateSwapCarrierKindV1::RegisterPrepare,
            RegisterPricedSettlementPrepareV1::new(barrier.clone()).into(),
        ),
        (
            PrivateSwapCarrierKindV1::RecordCommit,
            RecordPricedSettlementCommitV1::new(fixture.commit(&barrier, 0, [0, 1, 2])).into(),
        ),
        (
            PrivateSwapCarrierKindV1::ReleaseExpired,
            ReleaseExpiredPricedSettlementV1::new(
                barrier.manifest.intent.bundle_id,
                barrier.prepared_bundle_digest,
            )
            .into(),
        ),
    ]
}

fn update_of(
    market: &MarketV1,
    expected: SwapPoolHeadV1,
    rank: u32,
    root: u8,
) -> UpdatePrivateSwapPoolV1 {
    UpdatePrivateSwapPoolV1::new(
        market.config.pool_id,
        market.config.digest(),
        expected,
        rank,
        SwapBookRootV1::new([root; 32]),
    )
}

// ---------------------------------------------------------------------------
// Selection gate
// ---------------------------------------------------------------------------

#[test]
fn the_five_instructions_resolve_only_once_the_addition_activates() {
    use crate::runtime::catalog::additions::PRIVATE_SWAP;

    let fixture = priced_state_fixture();
    let baseline = World::new();
    let activated = World::new();
    crate::runtime::activate_additions_for_testing(&activated, PRIVATE_SWAP.module)
        .expect("activate the private-swap addition");
    for (kind, instruction) in &carriers(&fixture) {
        assert!(PRIVATE_SWAP.instructions.contains(&kind.wire_id()));
        assert_eq!(
            crate::runtime::resolve(
                instruction,
                baseline.runtime_selection.view().get(),
                2,
                || None
            ),
            Err(InstructionExecutionError::Runtime(
                RuntimeRejectionV1::DefinitionInactive {
                    wire_id: kind.wire_id().to_owned(),
                }
            )),
            "{kind:?} must stay inactive in the frozen baseline"
        );
        assert!(
            matches!(
                crate::runtime::resolve(
                    instruction,
                    activated.runtime_selection.view().get(),
                    2,
                    || None
                ),
                Ok(Some(_))
            ),
            "{kind:?} must resolve to its definition once activated"
        );
    }
}

#[test]
fn priced_availability_requires_the_selected_padding_revision() {
    use crate::{
        private_settlement::{
            global_state::tests::world_with_private_settlement_state,
            sidecar_store::tests::other_capsule_padding,
        },
        private_swap::committee_tests::three_proof_tests::{
            ExchangeProofsV1, exchange_with_proofs, fixture_upload,
        },
        runtime::{activate_additions_for_testing, catalog::additions::PRIVATE_SETTLEMENT_PADDING},
    };
    use iroha_data_model::nexus::{
        PrivateSettlementPaddingKeyV1 as Key, PrivateSettlementPaddingRevisionV1 as Row,
    };
    use iroha_model_base::peer::PeerId;

    // Both availability and Prepare check this body before verifying the proofs.
    let (fixture, evidence, audits) = exchange_with_proofs(ExchangeProofsV1::CustodyOnly);
    let notes = &fixture.ledger.notes;
    let requests = [evidence.request(0), evidence.request(1)];
    let uploads = [0, 1].map(|index| fixture_upload(&requests[index], &audits[index]));
    let (upload, expected) = uploads[0];
    let member = PeerId::from(fixture.keys[0].public_key().clone());
    let rows = [0, 1].map(|i| {
        let pool = fixture.market.sides[i].key();
        let governance = notes.governance[&pool].current_public_revision();
        let key = Key {
            pool,
            revision: governance.lifecycle.governance_revision,
        };
        let capsule_padding = uploads[i].0.policy.body.capsule_padding;
        (
            key,
            Row {
                governance,
                capsule_padding,
            },
        )
    });

    let with_pools = |world| {
        let state = state_of(
            &fixture,
            world_with_private_settlement_state(world, notes.clone()),
        );
        for height in 1..=19 {
            state.append_committed_block_header_for_tests(header(height));
        }
        state
    };
    let check = |state: &State| {
        let snapshot = state.view();
        let view = PricedCommitteeViewV1::read(&snapshot, 19).unwrap();
        upload
            .checked_body(&view, &member)
            .map(|checked| checked.body())
    };
    assert_eq!(check(&with_pools(World::default())), Ok(expected));

    let mut world = World::default();
    activate_additions_for_testing(&world, PRIVATE_SETTLEMENT_PADDING.module).unwrap();
    for (key, row) in rows {
        world.private_settlement_padding.insert(key, row);
    }
    let state = with_pools(world);
    assert_eq!(check(&state), Ok(expected));
    // The other leg's declaration and the authenticated policy remain intact.
    let (key, mut row) = rows[0];
    let mut block = state.world.private_settlement_padding.block();
    assert_eq!(block.remove(key), Some(row));
    block.commit();
    assert_eq!(
        check(&state),
        Err(PrivateSettlementCommitteeErrorV1::Rejected)
    );
    row.capsule_padding = other_capsule_padding(row.capsule_padding);
    let mut block = state.world.private_settlement_padding.block();
    block.insert(key, row);
    block.commit();
    assert_eq!(
        check(&state),
        Err(PrivateSettlementCommitteeErrorV1::Rejected)
    );
    let mut block = state.world.private_settlement_padding.block();
    block.insert(key, rows[0].1);
    block.commit();
    assert_eq!(check(&state), Ok(expected));
}

#[test]
fn a_signed_carrier_dispatches_only_under_a_root_that_activated_the_addition() {
    let fixture = priced_state_fixture();
    let registration = fixture.market.registration();

    // The frozen baseline selection: the boxed dispatch stops at the envelope
    // and writes nothing.
    let state = baseline_state_of(
        &fixture,
        world_from_private_settlement_state(fixture.ledger.notes.clone()),
    );
    let mut block = state.block(header(6));
    let ran = run(&mut block, &fixture, 0, LP, own_fee(), registration.clone());
    assert_eq!(
        ran.result,
        Err(InstructionExecutionError::Runtime(
            RuntimeRejectionV1::DefinitionInactive {
                wire_id: RegisterPrivateSwapPoolV1::WIRE_ID.to_owned(),
            }
        ))
    );
    assert!(block_tables(&mut block).swap_pools.is_empty());
    drop(block);

    // The same signed carrier executes once the root activated the addition.
    let state = state_of(
        &fixture,
        world_from_private_settlement_state(fixture.ledger.notes.clone()),
    );
    let mut block = state.block(header(6));
    let ran = run(&mut block, &fixture, 0, LP, own_fee(), registration);
    assert_eq!(ran.result, Ok(()));
    assert_eq!(
        block_tables(&mut block)
            .swap_pools
            .keys()
            .copied()
            .collect::<Vec<_>>(),
        [fixture.market.config.pool_id]
    );
}

// ---------------------------------------------------------------------------
// End to end: pool, registration, both Commit records
// ---------------------------------------------------------------------------

// These end-to-end fixtures keep State overlays, both legs and the reference
// ledger live across nested calls. Use the worker stack for the full scenario.
fn on_settlement_stack(test: fn()) {
    crate::sumeragi::threads::sumeragi_thread_builder("private-swap-settlement")
        .spawn(test)
        .expect("spawn private swap settlement fixture")
        .join()
        .unwrap_or_else(|failure| std::panic::resume_unwind(failure));
}

/// Run the whole settlement, recording the legs' Commit certificates in `order`.
///
/// Returns the final tables of the State.
#[allow(clippy::too_many_lines)]
fn settle(fixture: PricedCoreFixtureV1, order: [usize; 2]) -> TestLedgerV1 {
    let mut harness = harness_of(fixture);
    register_pools(&mut harness);
    let market = harness.fixture.market.clone();
    let barrier = harness
        .fixture
        .barrier(&harness.model, &market, &BarrierSpecV1::new(1));
    let bundle_id = barrier.manifest.intent.bundle_id;
    let pool_id = market.config.pool_id;
    let before_registration = harness.model.clone();

    // Without the test probe the linked APX1 adapter recomputes the genuine
    // public-input digest, which is not the PROBE digest these barriers
    // certify: the registration is refused at the statement.
    {
        let sponsor = account(SPONSOR);
        let mut block = harness.state.block(header(20));
        assert_eq!(
            refusal(&mut block, 0, |transaction| {
                transaction.apply_priced_prepare_registration_v1(&sponsor, &barrier)
            }),
            ledger_refusal(PrivateSwapLedgerErrorV1::Statement)
        );
        let ran = run(
            &mut block,
            &harness.fixture,
            0,
            SPONSOR,
            sponsor_fee(&harness.fixture),
            RegisterPricedSettlementPrepareV1::new(barrier.clone()),
        );
        assert!(ran.result.is_err());
    }

    // At block 20 the sponsor takes sixteen resource locks, one swap-head
    // lock, one owner count and no entry in the ordinary expiry index.
    register_bundle(&mut harness, 20, 1, &barrier);
    {
        let mut block = harness.state.block(header(21));
        let transaction = block.transaction();
        let now = tables(&transaction);
        assert_eq!(
            now.notes.staged_locks.len(),
            PRICED_SETTLEMENT_RESOURCE_LOCKS_V1
        );
        assert_eq!(now.head_locks.len(), 1);
        assert!(now.head_locks.contains_key(&pool_id));
        assert_eq!(
            lock_indexes(&transaction),
            (
                BTreeMap::from([(bundle_id.0, PRICED_SETTLEMENT_RESOURCE_LOCKS_V1)]),
                0
            )
        );
        // Registration moved no note pool, no replay key and no pool head.
        assert_eq!(now.notes.pools, before_registration.notes.pools);
        assert_eq!(now.notes.roots, before_registration.notes.roots);
        assert!(now.notes.nullifiers.is_empty() && now.notes.outputs.is_empty());
        assert_eq!(now.swap_pools, before_registration.swap_pools);
        assert!(now.transitions.is_empty());
    }

    let certificates = [
        harness.fixture.commit(&barrier, 0, [0, 1, 2]),
        harness.fixture.commit(&barrier, 1, [1, 2, 3]),
    ];
    let (first, second) = (order[0], order[1]);

    // Block 30: a third account records the first certificate. Only the
    // certificate slot of the registration row changes.
    let registered = harness.model.clone();
    assert!(!record_commit(&mut harness, 30, 3, &certificates[first]));
    let first_record = PricedCommitRecordV1 {
        certificate: certificates[first].clone(),
        recorded_at: LedgerPositionV1 {
            height: 30,
            transaction_index: 3,
        },
    };
    {
        let mut expected = registered.clone();
        match expected.bundles.get_mut(&bundle_id) {
            Some(PricedBundleStateV1::Registered(registration)) => {
                registration.recorded[first] = Some(first_record.clone());
            }
            other => panic!("unexpected bundle state: {other:?}"),
        }
        let mut block = harness.state.block(header(31));
        let transaction = block.transaction();
        assert_in_step(&tables(&transaction), &expected);
        assert_eq!(
            lock_indexes(&transaction),
            (
                BTreeMap::from([(bundle_id.0, PRICED_SETTLEMENT_RESOURCE_LOCKS_V1)]),
                0
            ),
            "the first Commit record releases nothing"
        );
    }

    // Block 31: a refusal while the completion is planned keeps the first
    // record. The conflicting nullifier lives only in this transaction overlay.
    {
        let mut block = harness.state.block(header(31));
        let mut transaction = block.transaction();
        transaction.current_entrypoint_index = Some(0);
        transaction.world.private_settlement_nullifiers.insert(
            PrivateSettlementNullifierKeyV1 {
                pool: market.sides[1].key(),
                nullifier: barrier.deltas[1].nullifiers[0],
            },
            PrivateSettlementFinalizationReferenceV1 {
                bundle_id: Hash::new(b"another settlement"),
                receipt_digest: Hash::new(b"another receipt"),
                leg_ordinal: 0,
                finalized_height: 9,
            },
        );
        let injected = tables(&transaction);
        assert_eq!(
            transaction.apply_priced_commit_record_v1(&certificates[second]),
            Err(ledger_refusal(PrivateSwapLedgerErrorV1::Conflict))
        );
        assert!(
            tables(&transaction) == injected,
            "a refused completion writes nothing"
        );
        match injected.bundles.get(&bundle_id) {
            Some(PricedBundleStateV1::Registered(registration)) => {
                assert_eq!(registration.recorded[first], Some(first_record.clone()));
                assert_eq!(registration.recorded[second], None);
            }
            other => panic!("unexpected bundle state: {other:?}"),
        }
    }

    // Block 40: the third account records the last certificate, which
    // completes the settlement in one overlay.
    assert!(record_commit(&mut harness, 40, 5, &certificates[second]));
    let finalized_at = LedgerPositionV1 {
        height: 40,
        transaction_index: 5,
    };
    let mut block = harness.state.block(header(41));
    let transaction = block.transaction();
    let settled = tables(&transaction);
    let receipt = match &settled.bundles[&bundle_id] {
        PricedBundleStateV1::Completed(receipt) => receipt.clone(),
        other => panic!("unexpected bundle state: {other:?}"),
    };
    let receipt_digest = receipt.digest().expect("receipt digest");
    assert_eq!(receipt.barrier, barrier);
    assert_eq!(
        receipt.registered_at,
        LedgerPositionV1 {
            height: 20,
            transaction_index: 1,
        }
    );
    assert_eq!(receipt.finalized_at, finalized_at);
    assert_eq!(receipt.commits[first], first_record);
    assert_eq!(receipt.commits[second].certificate, certificates[second]);
    assert_eq!(receipt.commits[second].recorded_at, finalized_at);
    let successor = SwapPoolHeadV1 {
        epoch: 1,
        active_rank: 8,
        root: SwapBookRootV1::new([0x41; 32]),
    };
    assert_eq!(receipt.successor, successor);

    // Both note frontiers, every root, nullifier, output and recipient.
    for (index, delta) in barrier.deltas.iter().enumerate() {
        let key = market.sides[index].key();
        assert_ne!(
            settled.notes.pools[&key], before_registration.notes.pools[&key],
            "the note frontier advanced"
        );
        let appended = appended_head_v1(&registered.notes.pools[&key], delta);
        assert_eq!(
            transaction.private_settlement_pool_head_v1(delta.route, delta.pool_id),
            Some(appended)
        );
        let reference = PrivateSettlementFinalizationReferenceV1 {
            bundle_id: bundle_id.0,
            receipt_digest,
            leg_ordinal: u8::try_from(index).expect("ordinal"),
            finalized_height: 40,
        };
        assert_eq!(
            settled.notes.roots.get(&PrivateSettlementRootKeyV1 {
                pool: key,
                epoch: appended.0,
                root: appended.1,
            }),
            Some(&PrivateSettlementRootProvenanceV1::Settlement(reference))
        );
        for nullifier in &delta.nullifiers {
            assert_eq!(
                settled
                    .notes
                    .nullifiers
                    .get(&PrivateSettlementNullifierKeyV1 {
                        pool: key,
                        nullifier: *nullifier,
                    }),
                Some(&reference)
            );
        }
        for (commitment, output) in delta
            .output_commitments
            .iter()
            .zip(&delta.encrypted_outputs)
        {
            let record = &settled.notes.outputs[&PrivateSettlementOutputKeyV1 {
                pool: key,
                commitment: *commitment,
            }];
            assert_eq!(record.reference, reference);
            assert_eq!(&record.encrypted_output, output);
            assert_eq!(
                settled.notes.recipient_index.get(&output.recipient),
                Some(&reference)
            );
        }
    }
    assert_eq!(settled.notes.nullifiers.len(), 4);
    assert_eq!(settled.notes.outputs.len(), 6);
    assert_eq!(settled.notes.recipient_index.len(), 6);

    // The pool head advanced once, with its cause; every lock is gone.
    assert_eq!(settled.swap_pools[&pool_id].head, successor);
    assert_eq!(
        settled.transitions,
        BTreeMap::from([(
            SwapTransitionKeyV1 {
                pool_id,
                old_epoch: 0,
            },
            SwapTransitionRecordV1 {
                old: market.initial_head,
                new: successor,
                position: finalized_at,
                cause: SwapTransitionCauseV1::Settlement {
                    bundle_id,
                    receipt_digest,
                },
            }
        )])
    );
    assert!(settled.notes.staged_locks.is_empty());
    assert!(settled.head_locks.is_empty());
    assert_eq!(lock_indexes(&transaction), (BTreeMap::new(), 0));
    // The other market and the ordinary family saw nothing.
    assert_eq!(
        settled.swap_pools[&harness.fixture.other_market.config.pool_id],
        before_registration.swap_pools[&harness.fixture.other_market.config.pool_id]
    );
    assert!(settled.notes.receipts.is_empty() && settled.notes.aborts.is_empty());
    drop(transaction);

    // Terminal: no carrier can record, register or release again.
    for certificate in &certificates {
        assert_eq!(
            refusal(&mut block, 0, |transaction| {
                transaction.apply_priced_commit_record_v1(certificate)
            }),
            ledger_refusal(PrivateSwapLedgerErrorV1::Terminal)
        );
    }
    {
        let _probe = ExecutionProbeGuardV1::install();
        let sponsor = account(SPONSOR);
        assert_eq!(
            refusal(&mut block, 1, |transaction| {
                transaction.apply_priced_prepare_registration_v1(&sponsor, &barrier)
            }),
            ledger_refusal(PrivateSwapLedgerErrorV1::Terminal)
        );
    }
    drop(block);
    {
        let mut block = harness.state.block(header(EXPIRY_HEIGHT + 1));
        assert_eq!(
            refusal(&mut block, 0, |transaction| {
                transaction.apply_priced_release_v1(&bundle_id, &barrier.prepared_bundle_digest)
            }),
            ledger_refusal(PrivateSwapLedgerErrorV1::Terminal)
        );
    }

    // The committed World passes the startup validator at both cuts.
    assert_eq!(
        validate_private_settlement_and_swap_world_v1(
            &harness.state.world,
            Some(&harness.fixture.network_id)
        ),
        Ok(true)
    );
    assert_eq!(
        validate_private_settlement_and_swap_predecessor_v1(&harness.state.world),
        Ok(())
    );
    settled
}

#[test]
fn a_pool_a_registration_and_both_commit_records_settle_in_a_state() {
    on_settlement_stack(check_both_recording_orders);
}

fn check_both_recording_orders() {
    // One fixture for both runs: two separately built fixtures carry different
    // audit-policy digests (the auditor ML-KEM keys mix OS entropy), hence
    // different `restricted_pool_policy_digest` values in every note pool.
    let fixture = priced_state_fixture();
    let finals = [settle(fixture.clone(), [1, 0]), settle(fixture, [0, 1])];
    // Both recording orders reach the same notes and the same pool head. The
    // finalization references differ only through the receipt digest, which
    // binds the recording positions of the two certificates.
    assert_eq!(finals[0].notes.pools, finals[1].notes.pools);
    assert_eq!(
        finals[0].notes.nullifiers.keys().collect::<Vec<_>>(),
        finals[1].notes.nullifiers.keys().collect::<Vec<_>>()
    );
    assert_eq!(
        finals[0].notes.recipient_index.keys().collect::<Vec<_>>(),
        finals[1].notes.recipient_index.keys().collect::<Vec<_>>()
    );
    assert_eq!(
        finals[0]
            .notes
            .outputs
            .iter()
            .map(|(key, record)| (key, &record.encrypted_output))
            .collect::<Vec<_>>(),
        finals[1]
            .notes
            .outputs
            .iter()
            .map(|(key, record)| (key, &record.encrypted_output))
            .collect::<Vec<_>>()
    );
    assert_eq!(
        finals[0].notes.roots.keys().collect::<Vec<_>>(),
        finals[1].notes.roots.keys().collect::<Vec<_>>()
    );
    assert_eq!(
        finals[0]
            .swap_pools
            .values()
            .map(|pool| pool.head)
            .collect::<Vec<_>>(),
        finals[1]
            .swap_pools
            .values()
            .map(|pool| pool.head)
            .collect::<Vec<_>>()
    );
}

// ---------------------------------------------------------------------------
// Carrier binding
// ---------------------------------------------------------------------------

#[test]
fn a_carrier_executes_once_and_only_with_its_own_signed_binding() {
    let harness = harness();
    let fixture = &harness.fixture;
    let (market, other) = (&fixture.market, &fixture.other_market);
    let owner = account(LP);
    let mut block = harness.state.block(header(6));

    // No binding: a nested or generated instruction has none.
    {
        let mut transaction = block.transaction();
        transaction.current_entrypoint_index = Some(0);
        let before = tables(&transaction);
        assert!(
            market
                .registration()
                .execute(&owner, &mut transaction)
                .is_err()
        );
        assert!(tables(&transaction) == before);
        let identity = private_swap_carrier_instruction_identity_v1(
            PrivateSwapCarrierKindV1::RegisterPool,
            &market.registration(),
        )
        .expect("identity");
        assert_eq!(
            transaction.consume_private_swap_carrier_binding_v1(identity),
            Err(PrivateSwapCarrierBindingErrorV1::MissingBinding)
        );
    }

    // The binding of another signed instruction of the same kind.
    {
        let signed = sign(fixture, LP, own_fee(), other.registration());
        let mut transaction = block.transaction();
        transaction.current_entrypoint_index = Some(0);
        transaction.bind_private_swap_carrier_v1(
            signed_private_swap_carrier_binding_v1(&signed).expect("binding"),
        );
        let before = tables(&transaction);
        assert!(
            market
                .registration()
                .execute(&owner, &mut transaction)
                .is_err()
        );
        assert!(tables(&transaction) == before);
        // The exact instruction still executes: a mismatch does not burn the binding.
        assert_eq!(
            other.registration().execute(&owner, &mut transaction),
            Ok(())
        );
        // One use: the same instruction cannot execute a second time.
        let identity = private_swap_carrier_instruction_identity_v1(
            PrivateSwapCarrierKindV1::RegisterPool,
            &other.registration(),
        )
        .expect("identity");
        assert_eq!(
            transaction.consume_private_swap_carrier_binding_v1(identity),
            Err(PrivateSwapCarrierBindingErrorV1::AlreadyConsumed)
        );
        assert!(
            other
                .registration()
                .execute(&owner, &mut transaction)
                .is_err()
        );
    }

    // A transaction without an authenticated position.
    {
        let mut transaction = block.transaction();
        assert_eq!(
            transaction.apply_private_swap_pool_registration_v1(&owner, &market.registration()),
            Err(PrivateSwapExecutionErrorV1::Carrier(
                PrivateSwapCarrierBindingErrorV1::Position
            ))
        );
        transaction.current_entrypoint_index = Some(u64::from(u32::MAX) + 1);
        assert_eq!(
            transaction.apply_private_swap_pool_registration_v1(&owner, &market.registration()),
            Err(PrivateSwapExecutionErrorV1::Carrier(
                PrivateSwapCarrierBindingErrorV1::Position
            ))
        );
    }
    drop(block);

    // Genesis executes no private-swap carrier.
    let mut genesis = harness.state.block(header(1));
    let signed = sign(fixture, LP, own_fee(), market.registration());
    let mut transaction = genesis.transaction();
    transaction.current_entrypoint_index = Some(0);
    transaction.bind_private_swap_carrier_v1(
        signed_private_swap_carrier_binding_v1(&signed).expect("binding"),
    );
    let identity = private_swap_carrier_instruction_identity_v1(
        PrivateSwapCarrierKindV1::RegisterPool,
        &market.registration(),
    )
    .expect("identity");
    assert_eq!(
        transaction.consume_private_swap_carrier_binding_v1(identity),
        Err(PrivateSwapCarrierBindingErrorV1::GenesisCarrier)
    );
    assert!(
        market
            .registration()
            .execute(&owner, &mut transaction)
            .is_err()
    );
}

#[test]
fn only_the_sponsor_registers_and_anyone_records_or_releases() {
    let mut harness = harness();
    register_pools(&mut harness);
    let market = harness.fixture.market.clone();
    let barrier = harness
        .fixture
        .barrier(&harness.model, &market, &BarrierSpecV1::new(1));
    let _probe = ExecutionProbeGuardV1::install();
    let register = RegisterPricedSettlementPrepareV1::new(barrier.clone());

    // The sponsor's own signed carrier executed for another authority.
    {
        let mut block = harness.state.block(header(20));
        let signed = sign(
            &harness.fixture,
            SPONSOR,
            sponsor_fee(&harness.fixture),
            register.clone(),
        );
        let mut transaction = block.transaction();
        transaction.current_entrypoint_index = Some(0);
        transaction.bind_private_swap_carrier_v1(
            signed_private_swap_carrier_binding_v1(&signed).expect("binding"),
        );
        let before = tables(&transaction);
        assert!(
            register
                .clone()
                .execute(&account(RECORDER), &mut transaction)
                .is_err()
        );
        assert!(tables(&transaction) == before);
        // The planner refuses a signer that is not the sponsor on its own, too.
        assert_eq!(
            transaction.apply_priced_prepare_registration_v1(&account(RECORDER), &barrier),
            Err(ledger_refusal(PrivateSwapLedgerErrorV1::Authority))
        );
    }
    // A transaction signed by a third account never derives a registration binding.
    assert!(
        signed_private_swap_carrier_binding_v1(&sign(
            &harness.fixture,
            RECORDER,
            own_fee(),
            register.clone()
        ))
        .is_err()
    );

    register_bundle(&mut harness, 20, 0, &barrier);
    // A fully reverified retry by the sponsor writes nothing.
    {
        let mut block = harness.state.block(header(21));
        let sponsor = account(SPONSOR);
        let mut transaction = block.transaction();
        transaction.current_entrypoint_index = Some(0);
        let before = tables(&transaction);
        assert_eq!(
            transaction.apply_priced_prepare_registration_v1(&sponsor, &barrier),
            Ok(PrivateSwapExecutionOutcomeV1::PrepareAlreadyRegistered)
        );
        assert!(tables(&transaction) == before);
        assert!(transaction.private_swap_events_v1().is_empty());
    }
    // The liquidity provider, the sponsor and a third account can each record.
    for signer in [LP, SPONSOR, RECORDER] {
        let mut block = harness.state.block(header(22));
        let ran = run(
            &mut block,
            &harness.fixture,
            0,
            signer,
            own_fee(),
            RecordPricedSettlementCommitV1::new(harness.fixture.commit(&barrier, 0, [0, 1, 3])),
        );
        assert_eq!(ran.result, Ok(()), "signer {signer:#x}");
    }
}

// ---------------------------------------------------------------------------
// Liquidity-provider updates
// ---------------------------------------------------------------------------

#[test]
fn the_liquidity_provider_update_is_a_compare_and_set_excluded_by_a_registration() {
    let mut harness = harness();
    register_pools(&mut harness);
    let market = harness.fixture.market.clone();
    let owner = account(LP);
    let pool_id = market.config.pool_id;
    let moved = SwapPoolHeadV1 {
        epoch: 1,
        active_rank: 11,
        root: SwapBookRootV1::new([0x31; 32]),
    };

    {
        let mut block = harness.state.block(header(7));
        let update = update_of(&market, market.initial_head, 11, 0x31);
        // Only the owner updates its book.
        assert_eq!(
            refusal(&mut block, 0, |transaction| {
                transaction.apply_private_swap_pool_update_v1(&account(RECORDER), &update)
            }),
            ledger_refusal(PrivateSwapLedgerErrorV1::Authority)
        );
        let ran = run(
            &mut block,
            &harness.fixture,
            2,
            LP,
            own_fee(),
            update.clone(),
        );
        assert_eq!(ran.result, Ok(()));
        let plan = plan_private_swap_pool_update_v1(
            &harness.model,
            &harness.fixture.context((7, 2)),
            &owner,
            ran.entrypoint,
            &update,
        )
        .expect("the model updates the pool");
        harness.model.apply_pool_update(plan);
        assert_eq!(
            ran.events,
            harness.model.events[harness.model.events.len() - 1..]
        );
        let now = block_tables(&mut block);
        assert_in_step(&now, &harness.model);
        assert_eq!(now.swap_pools[&pool_id].head, moved);
        assert_eq!(
            now.transitions[&SwapTransitionKeyV1 {
                pool_id,
                old_epoch: 0,
            }],
            SwapTransitionRecordV1 {
                old: market.initial_head,
                new: moved,
                position: LedgerPositionV1 {
                    height: 7,
                    transaction_index: 2,
                },
                cause: SwapTransitionCauseV1::LpUpdate {
                    transaction: ran.entrypoint,
                },
            }
        );
        // The same expected head is stale now, in the same block.
        assert_eq!(
            refusal(&mut block, 3, |transaction| {
                transaction.apply_private_swap_pool_update_v1(&owner, &update)
            }),
            ledger_refusal(PrivateSwapLedgerErrorV1::Head)
        );
        // An update needs the entrypoint hash of its transaction.
        let mut transaction = block.transaction();
        transaction.current_entrypoint_index = Some(4);
        assert_eq!(
            transaction
                .apply_private_swap_pool_update_v1(&owner, &update_of(&market, moved, 12, 0x32)),
            Err(PrivateSwapExecutionErrorV1::Carrier(
                PrivateSwapCarrierBindingErrorV1::Position
            ))
        );
        drop(transaction);
        block
            .commit_world_overlay_for_testing()
            .expect("commit the update");
    }

    // A bundle built on the stale head cannot register; one on the moved head can.
    let _probe = ExecutionProbeGuardV1::install();
    let sponsor = account(SPONSOR);
    let stale = harness
        .fixture
        .barrier(&harness.fixture.ledger, &market, &BarrierSpecV1::new(1));
    let live = harness
        .fixture
        .barrier(&harness.model, &market, &BarrierSpecV1::new(1));
    {
        let mut block = harness.state.block(header(20));
        assert_eq!(
            refusal(&mut block, 0, |transaction| {
                transaction.apply_priced_prepare_registration_v1(&sponsor, &stale)
            }),
            ledger_refusal(PrivateSwapLedgerErrorV1::Head)
        );
    }
    register_bundle(&mut harness, 20, 1, &live);

    // While the registration is live the book cannot move, and no second
    // bundle can take the same pool head.
    let mut block = harness.state.block(header(21));
    assert_eq!(
        refusal(&mut block, 0, |transaction| {
            transaction
                .apply_private_swap_pool_update_v1(&owner, &update_of(&market, moved, 12, 0x32))
        }),
        ledger_refusal(PrivateSwapLedgerErrorV1::PoolLocked)
    );
    let ran = run(
        &mut block,
        &harness.fixture,
        1,
        LP,
        own_fee(),
        update_of(&market, moved, 12, 0x32),
    );
    assert!(ran.result.is_err());
    let competitor = harness
        .fixture
        .barrier(&harness.model, &market, &BarrierSpecV1::new(2));
    assert!(matches!(
        refusal(&mut block, 2, |transaction| {
            transaction.apply_priced_prepare_registration_v1(&sponsor, &competitor)
        }),
        PrivateSwapExecutionErrorV1::Ledger(_)
    ));
    // The other pool is not held.
    let other = harness.fixture.other_market.clone();
    let ran = run(
        &mut block,
        &harness.fixture,
        3,
        LP,
        own_fee(),
        update_of(&other, other.initial_head, 12, 0x32),
    );
    assert_eq!(ran.result, Ok(()));
}

// ---------------------------------------------------------------------------
// Expiry and release
// ---------------------------------------------------------------------------

#[test]
fn expiry_is_inclusive_and_release_frees_exactly_the_registered_locks() {
    let mut harness = harness();
    register_pools(&mut harness);
    let market = harness.fixture.market.clone();
    let other = harness.fixture.other_market.clone();
    let _probe = ExecutionProbeGuardV1::install();
    let sponsor = account(SPONSOR);

    // A bundle on the other market stays registered throughout.
    let bystander = harness
        .fixture
        .barrier(&harness.model, &other, &BarrierSpecV1::new(2));
    register_bundle(&mut harness, CONTEXT_HEIGHT, 0, &bystander);

    let barrier = harness
        .fixture
        .barrier(&harness.model, &market, &BarrierSpecV1::new(1));
    let bundle_id = barrier.manifest.intent.bundle_id;
    assert_eq!(
        barrier.manifest.intent.material.expiry_height,
        EXPIRY_HEIGHT
    );
    let digest = barrier.prepared_bundle_digest;
    let before_registration = harness.model.clone();

    // H == expiry: registration and a Commit record are admitted, release is not.
    register_bundle(&mut harness, EXPIRY_HEIGHT, 0, &barrier);
    let first = harness.fixture.commit(&barrier, 0, [0, 1, 2]);
    assert!(!record_commit(&mut harness, EXPIRY_HEIGHT, 1, &first));
    {
        let mut block = harness.state.block(header(EXPIRY_HEIGHT));
        assert_eq!(
            refusal(&mut block, 2, |transaction| {
                transaction.apply_priced_release_v1(&bundle_id, &digest)
            }),
            ledger_refusal(PrivateSwapLedgerErrorV1::Height)
        );
        let ran = run(
            &mut block,
            &harness.fixture,
            2,
            RECORDER,
            own_fee(),
            ReleaseExpiredPricedSettlementV1::new(bundle_id, digest),
        );
        assert!(ran.result.is_err());
    }

    // H == expiry + 1: nothing can be recorded or registered any more.
    let last = harness.fixture.commit(&barrier, 1, [0, 1, 2]);
    let mut block = harness.state.block(header(EXPIRY_HEIGHT + 1));
    assert_eq!(
        refusal(&mut block, 0, |transaction| {
            transaction.apply_priced_commit_record_v1(&last)
        }),
        ledger_refusal(PrivateSwapLedgerErrorV1::Height)
    );
    // The ordinary block-start sweep releases no priced lock.
    {
        let mut transaction = block.transaction();
        let before = tables(&transaction);
        assert_eq!(
            transaction.reconcile_expired_private_settlement_staged_locks_v1(),
            Ok(0)
        );
        assert!(tables(&transaction) == before);
        assert_eq!(
            lock_indexes(&transaction),
            (
                BTreeMap::from([
                    (bundle_id.0, PRICED_SETTLEMENT_RESOURCE_LOCKS_V1),
                    (
                        bystander.manifest.intent.bundle_id.0,
                        PRICED_SETTLEMENT_RESOURCE_LOCKS_V1
                    ),
                ]),
                0
            )
        );
    }
    // A wrong prepared digest does not release.
    assert_eq!(
        refusal(&mut block, 0, |transaction| {
            transaction.apply_priced_release_v1(&bundle_id, &Hash::new(b"another barrier"))
        }),
        ledger_refusal(PrivateSwapLedgerErrorV1::Substitution)
    );

    // A third account releases: exactly this bundle's locks, nothing else.
    let ran = run(
        &mut block,
        &harness.fixture,
        4,
        RECORDER,
        own_fee(),
        ReleaseExpiredPricedSettlementV1::new(bundle_id, digest),
    );
    assert_eq!(ran.result, Ok(()));
    harness
        .model
        .release(&harness.fixture, (EXPIRY_HEIGHT + 1, 4), &barrier)
        .expect("the model releases");
    assert_eq!(
        ran.events,
        harness.model.events[harness.model.events.len() - 1..]
    );
    let transaction = block.transaction();
    let released = tables(&transaction);
    assert_in_step(&released, &harness.model);
    match &released.bundles[&bundle_id] {
        PricedBundleStateV1::Released(release) => {
            assert_eq!(release.barrier, barrier);
            assert!(release.recorded[0].is_some() && release.recorded[1].is_none());
            assert_eq!(
                release.released_at,
                LedgerPositionV1 {
                    height: EXPIRY_HEIGHT + 1,
                    transaction_index: 4,
                }
            );
        }
        other => panic!("unexpected bundle state: {other:?}"),
    }
    // The bystander keeps its sixteen resource locks and its swap head. The released
    // bundle moved no note pool, no replay key and no pool head.
    assert_eq!(
        lock_indexes(&transaction),
        (
            BTreeMap::from([(
                bystander.manifest.intent.bundle_id.0,
                PRICED_SETTLEMENT_RESOURCE_LOCKS_V1
            )]),
            0
        )
    );
    assert_eq!(
        released.notes.staged_locks,
        before_registration.notes.staged_locks
    );
    assert_eq!(released.head_locks, before_registration.head_locks);
    assert_eq!(released.notes.pools, before_registration.notes.pools);
    assert_eq!(released.notes.roots, before_registration.notes.roots);
    assert!(released.notes.nullifiers.is_empty() && released.notes.outputs.is_empty());
    assert_eq!(released.swap_pools, before_registration.swap_pools);
    assert!(released.transitions.is_empty());
    drop(transaction);

    // Terminal: neither a second release, a record nor a new registration.
    assert_eq!(
        refusal(&mut block, 5, |transaction| {
            transaction.apply_priced_release_v1(&bundle_id, &digest)
        }),
        ledger_refusal(PrivateSwapLedgerErrorV1::Terminal)
    );
    assert_eq!(
        refusal(&mut block, 5, |transaction| {
            transaction.apply_priced_commit_record_v1(&last)
        }),
        ledger_refusal(PrivateSwapLedgerErrorV1::Terminal)
    );
    assert!(matches!(
        refusal(&mut block, 5, |transaction| {
            transaction.apply_priced_prepare_registration_v1(&sponsor, &barrier)
        }),
        PrivateSwapExecutionErrorV1::Ledger(_)
    ));
    // The pool is free again for its owner.
    let ran = run(
        &mut block,
        &harness.fixture,
        6,
        LP,
        own_fee(),
        update_of(&market, market.initial_head, 12, 0x32),
    );
    assert_eq!(ran.result, Ok(()));
    block
        .commit_world_overlay_for_testing()
        .expect("commit the release");
    assert_eq!(
        validate_private_settlement_and_swap_world_v1(
            &harness.state.world,
            Some(&harness.fixture.network_id)
        ),
        Ok(true)
    );
    assert_eq!(
        validate_private_settlement_and_swap_predecessor_v1(&harness.state.world),
        Ok(())
    );
}

// ---------------------------------------------------------------------------
// Ordinary carriers and priced bundles
// ---------------------------------------------------------------------------

/// Execute one ordinary `AtomicPrivateSettlementV1` carrier with its own signed
/// binding and return whether it was accepted. The transaction is dropped.
fn ordinary_carrier_changes<I>(
    block: &mut StateBlock<'_>,
    fixture: &PricedCoreFixtureV1,
    instruction: I,
) -> (bool, TestLedgerV1, (BTreeMap<Hash, usize>, usize))
where
    I: Execute + Clone + Into<InstructionBox>,
{
    let signed = sign(fixture, SPONSOR, sponsor_fee(fixture), instruction.clone());
    let mut transaction = block.transaction();
    transaction.current_entrypoint_index = Some(0);
    transaction.tx_call_hash = Some(Hash::from(signed.hash_as_entrypoint()));
    if let Ok(binding) = signed_private_settlement_carrier_binding_v1(&signed) {
        transaction.bind_private_settlement_carrier_v1(binding);
    }
    // The same signed transaction never yields a private-swap binding.
    assert!(matches!(
        signed_private_swap_carrier_binding_v1(&signed),
        Ok(None)
    ));
    let accepted = instruction
        .execute(&account(SPONSOR), &mut transaction)
        .is_ok();
    (accepted, tables(&transaction), lock_indexes(&transaction))
}

#[test]
fn no_ordinary_carrier_acts_on_a_priced_bundle() {
    let mut harness = harness();
    register_pools(&mut harness);
    let market = harness.fixture.market.clone();
    let ordinary = harness.fixture.ordinary_receipt.clone();
    let ordinary_barrier = prepare_barrier_from_receipt_v1(&ordinary).expect("ordinary barrier");
    let priced = harness
        .fixture
        .barrier(&harness.model, &market, &BarrierSpecV1::new(1));
    let priced_id = priced.manifest.intent.bundle_id;
    assert_ne!(priced_id.0, ordinary.manifest.bundle_id);
    // The priced bundle is registered on the two note pools the ordinary
    // settlement spends from. Both families hold their own nullifier, output and
    // recipient rows in the note pools. The priced bundle also holds its swap head.
    register_bundle(&mut harness, CONTEXT_HEIGHT, 0, &priced);
    let held = harness.model.clone();
    let held_indexes = (
        BTreeMap::from([(priced_id.0, PRICED_SETTLEMENT_RESOURCE_LOCKS_V1)]),
        0,
    );

    let register = RegisterAtomicPrivateSettlementPrepareV1::new(ordinary_barrier.clone());
    let finalize = FinalizeAtomicPrivateSettlementV1::new(PrivateSettlementCommitBundleV1 {
        version: ordinary.version,
        manifest: ordinary.manifest.clone(),
        authority_catalog: ordinary.authority_catalog.clone(),
        legs: ordinary.legs.clone(),
    });
    let abort = |reason| AbortAtomicPrivateSettlementV1::new(ordinary.manifest.clone(), reason);

    // Register: the ordinary barrier registers beside the priced bundle on
    // the same pools, adds only its own rows, and leaves every priced row,
    // lock count and pool head as it was.
    let assert_priced_rows_held =
        |after: &TestLedgerV1, indexes: &(BTreeMap<Hash, usize>, usize)| {
            assert_eq!(after.bundles, held.bundles);
            assert_eq!(after.head_locks, held.head_locks);
            assert_eq!(after.swap_pools, held.swap_pools);
            assert_eq!(after.transitions, held.transitions);
            assert_eq!(after.notes.pools, held.notes.pools);
            assert_eq!(after.notes.roots, held.notes.roots);
            assert_eq!(after.notes.nullifiers, held.notes.nullifiers);
            assert_eq!(after.notes.outputs, held.notes.outputs);
            for (key, record) in &held.notes.staged_locks {
                assert_eq!(after.notes.staged_locks.get(key), Some(record));
            }
            assert_eq!(
                indexes.0.get(&priced_id.0),
                Some(&PRICED_SETTLEMENT_RESOURCE_LOCKS_V1)
            );
            assert!(indexes.0.contains_key(&ordinary.manifest.bundle_id));
        };
    {
        let mut block = harness.state.block(header(CONTEXT_HEIGHT));
        let (accepted, after, indexes) =
            ordinary_carrier_changes(&mut block, &harness.fixture, register.clone());
        assert!(accepted);
        assert_priced_rows_held(&after, &indexes);
        let mut transaction = block.transaction();
        assert_eq!(
            transaction.apply_private_settlement_prepare_locks_v1(&ordinary_barrier, &[]),
            Ok(PrivateSettlementGlobalStateOutcomeV1::Applied)
        );
        assert_priced_rows_held(&tables(&transaction), &lock_indexes(&transaction));
    }
    // Finalize: there is no ordinary registration to finalize.
    {
        let mut block = harness.state.block(header(ordinary.finalized_height));
        let (accepted, after, indexes) =
            ordinary_carrier_changes(&mut block, &harness.fixture, finalize.clone());
        assert!(!accepted);
        assert_in_step(&after, &held);
        assert_eq!(indexes, held_indexes);
        let mut transaction = block.transaction();
        assert!(
            transaction
                .apply_private_settlement_receipt_v1(ordinary.clone())
                .is_err()
        );
        assert_in_step(&tables(&transaction), &held);
    }
    // Abort: whatever the ordinary family decides about its own unregistered
    // bundle, no priced row, no lock and no pool head moves.
    for (height, reason) in [
        (
            CONTEXT_HEIGHT + 1,
            PrivateSettlementAbortReasonV1::ParticipantRejected,
        ),
        (EXPIRY_HEIGHT + 1, PrivateSettlementAbortReasonV1::Expired),
    ] {
        let mut block = harness.state.block(header(height));
        let (_, after, indexes) =
            ordinary_carrier_changes(&mut block, &harness.fixture, abort(reason));
        assert_eq!(after.bundles, held.bundles);
        assert_eq!(after.head_locks, held.head_locks);
        assert_eq!(after.swap_pools, held.swap_pools);
        assert_eq!(after.transitions, held.transitions);
        assert_eq!(after.notes.staged_locks, held.notes.staged_locks);
        assert_eq!(after.notes.pools, held.notes.pools);
        assert_eq!(after.notes.roots, held.notes.roots);
        assert_eq!(after.notes.nullifiers, held.notes.nullifiers);
        assert_eq!(after.notes.outputs, held.notes.outputs);
        assert_eq!(indexes, held_indexes);
        assert!(!after.notes.aborts.contains_key(&priced_id.0));
        assert!(!after.notes.receipts.contains_key(&priced_id.0));

        // An abort marker naming the priced identifier is refused outright.
        let mut transaction = block.transaction();
        assert!(
            transaction
                .apply_private_settlement_abort_v1(PrivateSettlementAbortReceiptV1 {
                    version: ATOMIC_PRIVATE_SETTLEMENT_VERSION_V1,
                    network_id: harness.fixture.network_id,
                    bundle_id: priced_id.0,
                    manifest_digest: Hash::new(b"ordinary manifest digest"),
                    finalized_height: height,
                    reason,
                })
                .is_err()
        );
        assert_in_step(&tables(&transaction), &held);
    }
    // Ordinary records relabelled with the priced identifier are refused.
    {
        let mut relabelled_barrier = ordinary_barrier.clone();
        relabelled_barrier.manifest.bundle_id = priced_id.0;
        let mut relabelled_receipt = ordinary.clone();
        relabelled_receipt.manifest.bundle_id = priced_id.0;
        {
            let mut block = harness.state.block(header(CONTEXT_HEIGHT));
            let mut transaction = block.transaction();
            assert!(
                transaction
                    .apply_private_settlement_prepare_locks_v1(&relabelled_barrier, &[])
                    .is_err()
            );
            assert_in_step(&tables(&transaction), &held);
        }
        // Only one State block may be open at a time.
        let mut block = harness.state.block(header(ordinary.finalized_height));
        let mut transaction = block.transaction();
        assert!(
            transaction
                .apply_private_settlement_receipt_v1(relabelled_receipt)
                .is_err()
        );
        assert_in_step(&tables(&transaction), &held);
    }

    // The priced bundle completes and appends its outputs to both note pools.
    // The ordinary barrier stays anchored at the heads it was proved against,
    // which remain retained inside the window, so it still registers without
    // a new proof, adds only its own rows and moves no head.
    let commits = [0, 1].map(|leg| harness.fixture.commit(&priced, leg, [0, 1, 2]));
    assert!(!record_commit(
        &mut harness,
        CONTEXT_HEIGHT + 1,
        0,
        &commits[0]
    ));
    assert!(record_commit(
        &mut harness,
        CONTEXT_HEIGHT + 1,
        1,
        &commits[1]
    ));
    let mut block = harness.state.block(header(CONTEXT_HEIGHT + 2));
    let mut transaction = block.transaction();
    let settled = tables(&transaction);
    assert_in_step(&settled, &harness.model);
    assert_eq!(
        transaction.apply_private_settlement_prepare_locks_v1(&ordinary_barrier, &[]),
        Ok(PrivateSettlementGlobalStateOutcomeV1::Applied)
    );
    let registered = tables(&transaction);
    assert_eq!(registered.notes.pools, settled.notes.pools);
    assert_eq!(registered.notes.roots, settled.notes.roots);
    assert_eq!(registered.notes.outputs, settled.notes.outputs);
    assert_eq!(registered.bundles, settled.bundles);
    assert!(
        lock_indexes(&transaction)
            .0
            .contains_key(&ordinary.manifest.bundle_id)
    );
}

#[test]
fn both_families_settle_side_by_side_in_one_state() {
    let mut harness = harness();
    register_pools(&mut harness);
    let other = harness.fixture.other_market.clone();
    let ordinary = harness.fixture.ordinary_receipt.clone();
    let ordinary_barrier = prepare_barrier_from_receipt_v1(&ordinary).expect("ordinary barrier");
    // The priced bundle settles in the second market's note pools.
    let priced = harness
        .fixture
        .barrier(&harness.model, &other, &BarrierSpecV1::new(1));
    let priced_id = priced.manifest.intent.bundle_id;

    // Block 10: the ordinary registration, then the priced one.
    {
        let mut block = harness.state.block(header(CONTEXT_HEIGHT));
        let mut transaction = block.transaction();
        assert_eq!(
            transaction.apply_private_settlement_prepare_locks_v1(&ordinary_barrier, &[]),
            Ok(PrivateSettlementGlobalStateOutcomeV1::Applied)
        );
        transaction.apply();
        block
            .commit_world_overlay_for_testing()
            .expect("commit the ordinary registration");
        assert_eq!(
            harness
                .model
                .notes
                .register_prepare(&ordinary_barrier, CONTEXT_HEIGHT),
            Ok(PrivateSettlementGlobalStateOutcomeV1::Applied)
        );
    }
    register_bundle(&mut harness, CONTEXT_HEIGHT, 1, &priced);
    let commits = [0, 1].map(|leg| harness.fixture.commit(&priced, leg, [0, 1, 2]));
    assert!(!record_commit(
        &mut harness,
        ordinary.finalized_height - 1,
        0,
        &commits[0]
    ));

    // The ordinary finalization releases only its own rows.
    {
        let mut block = harness.state.block(header(ordinary.finalized_height));
        let mut transaction = block.transaction();
        assert_eq!(
            transaction.apply_private_settlement_receipt_v1(ordinary.clone()),
            Ok(PrivateSettlementGlobalStateOutcomeV1::Applied)
        );
        assert_eq!(
            lock_indexes(&transaction),
            (
                BTreeMap::from([(priced_id.0, PRICED_SETTLEMENT_RESOURCE_LOCKS_V1)]),
                0
            )
        );
        transaction.apply();
        assert_eq!(
            harness
                .model
                .notes
                .apply_receipt(ordinary.clone(), ordinary.finalized_height),
            Ok(PrivateSettlementGlobalStateOutcomeV1::Applied)
        );
        assert_in_step(&block_tables(&mut block), &harness.model);
        block
            .commit_world_overlay_for_testing()
            .expect("commit the ordinary finalization");
    }
    assert!(record_commit(
        &mut harness,
        ordinary.finalized_height,
        3,
        &commits[1]
    ));

    let mut block = harness.state.block(header(ordinary.finalized_height + 1));
    let transaction = block.transaction();
    let settled = tables(&transaction);
    assert!(settled.notes.staged_locks.is_empty());
    assert_eq!(settled.notes.nullifiers.len(), 8);
    assert_eq!(settled.notes.outputs.len(), 12);
    assert_eq!(settled.notes.receipts.len(), 1);
    assert_eq!(lock_indexes(&transaction), (BTreeMap::new(), 0));
    drop(transaction);
    drop(block);
    assert_eq!(
        validate_private_settlement_and_swap_world_v1(
            &harness.state.world,
            Some(&harness.fixture.network_id)
        ),
        Ok(true)
    );
    assert_eq!(
        validate_private_settlement_and_swap_predecessor_v1(&harness.state.world),
        Ok(())
    );
}

// ---------------------------------------------------------------------------
// Startup validation
// ---------------------------------------------------------------------------

fn start(
    world: World,
    network_id: NetworkId,
) -> Result<State, crate::state::MergeLedgerCommitError> {
    State::try_new_with_chain_and_network_id_with_default_telemetry(
        world.sccp_committee_generations.allocation_budget().clone(),
        world,
        Kura::blank_kura_for_testing(),
        LiveQueryStore::start_test(),
        ChainId::from("private-swap-startup-test"),
        network_id,
    )
}

#[test]
fn startup_validates_swap_rows_at_the_node_network() {
    let fixture = priced_state_fixture();
    let (registered, barrier) = registered_ledger(&fixture, true);
    let other_network = NetworkId::from_genesis_hash(
        HashOf::<BlockHeader>::from_untyped_unchecked(Hash::new(b"another swap network")),
    );
    assert_ne!(other_network, fixture.network_id);

    // A cut without any swap row is left to the ordinary validator.
    let ordinary_only = TestLedgerV1 {
        notes: fixture.ledger.notes.clone(),
        ..TestLedgerV1::default()
    };
    let world = world_with_predecessor(&ordinary_only, &ordinary_only);
    assert_eq!(
        validate_private_settlement_and_swap_world_v1(&world, Some(&fixture.network_id)),
        Ok(false)
    );
    assert_eq!(
        validate_private_settlement_and_swap_predecessor_v1(&world),
        Ok(())
    );
    assert!(start(world, other_network).is_ok());

    // Swap rows of this network start; the same rows start nowhere else.
    let world = || world_with_predecessor(&fixture.ledger, &registered);
    assert_eq!(
        validate_private_settlement_and_swap_world_v1(&world(), Some(&fixture.network_id)),
        Ok(true)
    );
    assert_eq!(
        validate_private_settlement_and_swap_world_v1(&world(), None),
        Ok(true)
    );
    assert!(validate_private_settlement_and_swap_world_v1(&world(), Some(&other_network)).is_err());
    assert!(start(world(), fixture.network_id).is_ok());
    let Err(refused) = start(world(), other_network) else {
        panic!("swap rows of another network must not start");
    };
    assert!(
        format!("{refused:?}").contains("persisted private-swap state is invalid during startup"),
        "{refused:?}"
    );

    // A registration without its pool-head lock starts nowhere, at either cut.
    let mut damaged = registered.clone();
    damaged.head_locks.clear();
    assert!(
        start(
            world_with_predecessor(&fixture.ledger, &damaged),
            fixture.network_id
        )
        .is_err()
    );
    let mut completed = registered.clone();
    assert_eq!(
        completed.record(&fixture, (12, 0), &fixture.commit(&barrier, 0, [0, 1, 2])),
        Ok(true)
    );
    let world = world_with_predecessor(&damaged, &completed);
    assert_eq!(
        validate_private_settlement_and_swap_world_v1(&world, Some(&fixture.network_id)),
        Ok(true)
    );
    assert!(validate_private_settlement_and_swap_predecessor_v1(&world).is_err());
    assert_eq!(
        validate_private_settlement_and_swap_predecessor_v1(&world_with_predecessor(
            &registered,
            &completed
        )),
        Ok(())
    );
}

// ---------------------------------------------------------------------------
// The runtime kernel and note-pool governance
// ---------------------------------------------------------------------------

/// `selection` with `restriction` on the interface `wire` is bound to, or on
/// its implementation, replacing any restriction that definition had.
fn restricted(
    selection: &RootSelectionV1,
    wire: &str,
    implementation: bool,
    restriction: RestrictionV1,
) -> RootSelectionV1 {
    let mut after = selection.clone();
    let bound = after
        .bindings
        .iter()
        .find(|binding| binding.wire_id == wire)
        .expect("the selection binds the wire");
    let definition = if implementation {
        bound.implementation
    } else {
        bound.interface
    };
    after
        .restrictions
        .retain(|entry| entry.definition != definition);
    after.restrictions.push(RestrictionEntryV1 {
        definition,
        restriction,
    });
    after.restrictions.sort_by_key(|entry| entry.definition);
    after
}

/// Commit `restrictions` into the canonical selection of `state`.
fn restrict_canonical(state: &State, restrictions: &[(&str, bool, RestrictionV1)]) {
    let mut block = state.world.block();
    let mut selection = block.runtime_selection.get().clone();
    for (wire, implementation, restriction) in restrictions {
        selection = restricted(&selection, wire, *implementation, *restriction);
    }
    *block.runtime_selection.get_mut() = selection;
    block.commit();
}

/// Each change set that restricts, disables or unbinds one priced
/// continuation, with why it would strand the live obligations of the State
/// at `height`, if it would.
fn priced_continuation_strandings(state: &State, height: u64) -> Vec<(String, Option<String>)> {
    use crate::runtime::{
        change_set::PublishedDefinitions,
        obligations::{LiveObligations, stranded},
    };

    let mut block = state.block(header(height));
    let transaction = block.transaction();
    let world = &transaction.world;
    let before = world.runtime_selection.canonical().clone();
    let published = PublishedDefinitions(&world.runtime_definitions);
    let live = LiveObligations::of(world);
    let mut outcomes = Vec::new();
    for wire in [
        RecordPricedSettlementCommitV1::WIRE_ID,
        ReleaseExpiredPricedSettlementV1::WIRE_ID,
    ] {
        for implementation in [false, true] {
            for restriction in [
                RestrictionV1::AdmissionClosed(height),
                RestrictionV1::CompletionOnly(height),
                RestrictionV1::Disabled(height),
            ] {
                let after = restricted(&before, wire, implementation, restriction);
                outcomes.push((
                    format!("{wire} implementation={implementation} {restriction:?}"),
                    stranded(&before, &after, &published, &live),
                ));
            }
        }
        let mut unbound = before.clone();
        unbound.bindings.retain(|binding| binding.wire_id != wire);
        outcomes.push((
            format!("{wire} unbound"),
            stranded(&before, &unbound, &published, &live),
        ));
    }
    outcomes
}

/// How many priced bundles the runtime kernel sees live at `height`, whether
/// it sees no live obligation at all, and how each instruction acts on them.
fn kernel_view(
    state: &State,
    height: u64,
    instructions: &[InstructionBox],
) -> (usize, bool, Vec<Option<crate::runtime::obligations::Step>>) {
    use crate::runtime::obligations::{LiveObligations, step};

    let mut block = state.block(header(height));
    let transaction = block.transaction();
    let live = LiveObligations::of(&transaction.world);
    (
        live.priced_bundles(),
        live.is_empty(),
        instructions
            .iter()
            .map(|instruction| step(instruction, &transaction.world))
            .collect(),
    )
}

/// A registered priced bundle is a live obligation of the runtime kernel until
/// the Commit record that completes it. Recording and releasing complete it,
/// so both run while the addition is completion-only and a new registration
/// does not; a change set that would leave either continuation unexecutable
/// strands it, and an executor replacement waits for it.
#[test]
fn a_registered_priced_bundle_is_a_live_runtime_obligation_until_it_completes() {
    use crate::runtime::obligations::Step;

    let mut harness = harness();
    register_pools(&mut harness);
    let market = harness.fixture.market.clone();
    let barrier = harness
        .fixture
        .barrier(&harness.model, &market, &BarrierSpecV1::new(1));
    let bundle_id = barrier.manifest.intent.bundle_id;
    let certificates = [
        harness.fixture.commit(&barrier, 0, [0, 1, 2]),
        harness.fixture.commit(&barrier, 1, [1, 2, 3]),
    ];
    let instructions: [InstructionBox; 4] = [
        RecordPricedSettlementCommitV1::new(certificates[0].clone()).into(),
        RecordPricedSettlementCommitV1::new(certificates[1].clone()).into(),
        ReleaseExpiredPricedSettlementV1::new(bundle_id, barrier.prepared_bundle_digest).into(),
        RegisterPricedSettlementPrepareV1::new(barrier.clone()).into(),
    ];
    let stranding = "held by priced private settlement bundles";

    // Nothing is live before the registration, so no change set strands it.
    assert_eq!(
        kernel_view(&harness.state, 19, &instructions),
        (0, true, vec![None; 4])
    );
    for (change, outcome) in priced_continuation_strandings(&harness.state, 19) {
        assert_eq!(outcome, None, "{change}");
    }

    // While registered, recording and releasing complete it; registering is
    // new work. Closing admission or allowing only completion strands
    // nothing; disabling or unbinding a continuation does.
    register_bundle(&mut harness, 20, 1, &barrier);
    let complete = Some(Step::Complete);
    assert_eq!(
        kernel_view(&harness.state, 21, &instructions),
        (1, false, vec![complete, complete, complete, None])
    );
    for (change, outcome) in priced_continuation_strandings(&harness.state, 21) {
        if change.contains("Disabled") || change.ends_with("unbound") {
            let reason = outcome.unwrap_or_else(|| panic!("{change} must strand the bundle"));
            assert!(reason.contains(stranding), "{change}: {reason}");
        } else {
            assert_eq!(outcome, None, "{change}");
        }
    }

    // Governance makes the addition completion-only and closes admission of
    // registrations. Both Commit records still run and complete the bundle.
    let selection = harness.state.world.runtime_selection.view().get().clone();
    let binding = |wire: &str| {
        selection
            .bindings
            .iter()
            .find(|binding| binding.wire_id == wire)
            .cloned()
            .expect("the addition binds the wire")
    };
    let implementation = binding(RecordPricedSettlementCommitV1::WIRE_ID).implementation;
    let registration_interface = binding(RegisterPricedSettlementPrepareV1::WIRE_ID).interface;
    restrict_canonical(
        &harness.state,
        &[
            (
                RecordPricedSettlementCommitV1::WIRE_ID,
                true,
                RestrictionV1::CompletionOnly(25),
            ),
            (
                RegisterPricedSettlementPrepareV1::WIRE_ID,
                false,
                RestrictionV1::AdmissionClosed(25),
            ),
        ],
    );
    assert!(!record_commit(&mut harness, 30, 3, &certificates[0]));
    {
        let mut block = harness.state.block(header(31));
        let ran = run(
            &mut block,
            &harness.fixture,
            0,
            SPONSOR,
            sponsor_fee(&harness.fixture),
            RegisterPricedSettlementPrepareV1::new(barrier.clone()),
        );
        assert_eq!(
            ran.result,
            Err(InstructionExecutionError::Runtime(
                RuntimeRejectionV1::DefinitionRestricted {
                    definition: registration_interface,
                    restriction: RestrictionV1::AdmissionClosed(25),
                }
            ))
        );
    }
    assert!(record_commit(&mut harness, 40, 5, &certificates[1]));

    // Completed, the bundle is no obligation: completion-only refuses a
    // further record at resolution, and no change set strands anything.
    assert_eq!(
        kernel_view(&harness.state, 41, &instructions),
        (0, true, vec![None; 4])
    );
    {
        let mut block = harness.state.block(header(41));
        let ran = run(
            &mut block,
            &harness.fixture,
            0,
            RECORDER,
            own_fee(),
            RecordPricedSettlementCommitV1::new(certificates[0].clone()),
        );
        assert_eq!(
            ran.result,
            Err(InstructionExecutionError::Runtime(
                RuntimeRejectionV1::DefinitionRestricted {
                    definition: implementation,
                    restriction: RestrictionV1::CompletionOnly(25),
                }
            ))
        );
    }
    for (change, outcome) in priced_continuation_strandings(&harness.state, 41) {
        assert_eq!(outcome, None, "{change}");
    }
}

/// The successor of a note pool's governance that activates at `height`.
fn rotated_governance(
    current: &iroha_data_model::nexus::PrivateSettlementPoolGovernanceProjectionV1,
    height: u64,
) -> iroha_data_model::nexus::PrivateSettlementPoolGovernanceProjectionV1 {
    let tagged = |tag: &[u8]| Hash::new([tag, current.pool_id.as_bytes().as_slice()].concat());
    let mut replacement = current.clone();
    replacement.audit_policy_digest = tagged(b"rotated audit policy");
    replacement.audit_key_epoch += 1;
    replacement.lifecycle.governance_revision += 1;
    replacement.lifecycle.activation_height = height;
    replacement.governance_digest = tagged(b"rotated governance");
    replacement
}

/// A note pool's governance rotates only after the height at which a priced
/// completion applied a leg to it, as after an ordinary receipt: reserved
/// outputs exclude it while the registration is live, the completing height refuses
/// it, and one height later it applies.
#[test]
fn a_note_pool_rotates_only_after_the_height_of_its_priced_completion() {
    use crate::private_settlement::global_state::PrivateSettlementGlobalStateErrorV1;

    let mut harness = harness();
    register_pools(&mut harness);
    let market = harness.fixture.market.clone();
    let barrier = harness
        .fixture
        .barrier(&harness.model, &market, &BarrierSpecV1::new(1));
    let certificates = [
        harness.fixture.commit(&barrier, 0, [0, 1, 2]),
        harness.fixture.commit(&barrier, 1, [1, 2, 3]),
    ];
    let pools = [market.sides[0].key(), market.sides[1].key()];
    register_bundle(&mut harness, 20, 1, &barrier);
    let attempt =
        |state: &State, height: u64, pool: iroha_data_model::nexus::PrivateSettlementPoolKeyV1| {
            let mut block = state.block(header(height));
            let mut transaction = block.transaction();
            let current = transaction
                .world
                .private_settlement_governance
                .get(&pool)
                .cloned()
                .expect("governed note pool");
            let before = tables(&transaction);
            let outcome = transaction.rotate_private_settlement_pool_policy_v1(
                current.governance_digest,
                rotated_governance(&current, height),
            );
            if outcome.is_err() {
                assert!(
                    tables(&transaction) == before,
                    "a refused rotation writes nothing"
                );
            }
            outcome
        };

    // While the registration is live its head locks exclude a rotation.
    for pool in pools {
        assert_eq!(
            attempt(&harness.state, 25, pool),
            Err(PrivateSettlementGlobalStateErrorV1::Conflict)
        );
    }
    assert!(!record_commit(&mut harness, 30, 3, &certificates[0]));
    assert!(record_commit(&mut harness, 40, 5, &certificates[1]));

    // The completion at height 40 released the locks, but neither note pool
    // rotates at that height.
    for pool in pools {
        assert_eq!(
            attempt(&harness.state, 40, pool),
            Err(PrivateSettlementGlobalStateErrorV1::Governance)
        );
    }
    // One height later both rotate.
    for pool in pools {
        assert_eq!(
            attempt(&harness.state, 41, pool),
            Ok(PrivateSettlementGlobalStateOutcomeV1::Applied)
        );
    }
}

/// A genuine APX1 swap registers through the sponsor's signed carrier with the
/// linked adapter (no probe), both Commit records complete it, and the pool
/// head moves exactly as the statement says. The same registration with one
/// changed public value, still certified over the honest digest, is refused.
#[test]
fn a_genuine_apx1_swap_registers_through_the_carrier_and_moves_the_pool_head() {
    let mut harness = harness_of(priced_fixture_with_market(true, shape_apx1_market_v1));
    register_pools(&mut harness);
    let genuine = GenuineSwapV1::certify(&harness.fixture, &harness.model);
    let barrier = genuine.barrier.clone();
    let pool_id = harness.fixture.market.config.pool_id;
    let changed = genuine.changed_barriers(&harness.fixture, &harness.model);
    let sponsor = account(SPONSOR);
    {
        let mut block = harness.state.block(header(20));
        for (name, changed) in &changed {
            assert_eq!(
                refusal(&mut block, 0, |transaction| {
                    transaction.apply_priced_prepare_registration_v1(&sponsor, changed)
                }),
                ledger_refusal(PrivateSwapLedgerErrorV1::Statement),
                "{name}"
            );
        }
        let ran = run(
            &mut block,
            &harness.fixture,
            0,
            SPONSOR,
            sponsor_fee(&harness.fixture),
            RegisterPricedSettlementPrepareV1::new(changed[1].1.clone()),
        );
        assert!(ran.result.is_err(), "a carrier with a changed new root");
        let ran = run(
            &mut block,
            &harness.fixture,
            1,
            SPONSOR,
            sponsor_fee(&harness.fixture),
            RegisterPricedSettlementPrepareV1::new(barrier.clone()),
        );
        assert_eq!(ran.result, Ok(()));
        let plan = plan_priced_prepare_registration_v1(
            &harness.model,
            &harness.fixture.context((20, 1)),
            &harness.fixture.admission(),
            &harness.fixture.sponsor,
            &barrier,
        )
        .expect("the model admits the genuine registration")
        .expect("a new registration");
        harness.model.apply_registration(plan);
        assert_eq!(
            ran.events,
            harness.model.events[harness.model.events.len() - 1..]
        );
        assert_in_step(&block_tables(&mut block), &harness.model);
        block
            .commit_world_overlay_for_testing()
            .expect("commit the registration");
    }
    let commits = [1, 0].map(|leg| harness.fixture.commit(&barrier, leg, [0, 1, 2]));
    assert!(!record_commit(&mut harness, 21, 0, &commits[0]));
    assert!(record_commit(&mut harness, 22, 0, &commits[1]));
    let expected = SwapPoolHeadV1 {
        epoch: 1,
        active_rank: genuine.swap.new_active_rank,
        root: genuine.swap.inputs.new_root,
    };
    assert_eq!(genuine.statement.successor(), Some(expected));
    let mut block = harness.state.block(header(23));
    assert_eq!(block_tables(&mut block).swap_pools[&pool_id].head, expected);
}

// ---------------------------------------------------------------------------
// Relayer end to end: committees, sponsor registration, relayed Commit records
// ---------------------------------------------------------------------------

/// Table row 4 of `SWAP_LEDGER_DESIGN.md`: two governed note pools, the swap
/// pool registered by its signed carrier, both Prepare QCs formed from votes
/// of the priced committee path over a genuine APX1 wire, the sponsor's signed
/// registration, and both Commit QCs recorded by a third account through
/// signed native dispatch.
///
/// The linked proof systems verify the common APX1 wire and the APZ1
/// proof of each payment. The two routes share a four-key committee.
/// Both phases use the signer with a separate store per member and route.
/// Each auditor opens its own encrypted payment after the members certify
/// both local and shared custody. The harness omits executor fee charging.
#[test]
fn priced_relayer_atomic_end_to_end() {
    on_settlement_stack(|| run_priced_relayer(None));
}

/// Run the same three genuine proofs, durable custody and signed dispatch
/// with two disjoint 3-of-4 committees and distinct signing and capsule keys
/// for the two data spaces' auditors.
#[test]
fn priced_relayer_atomic_end_to_end_with_disjoint_committees_and_auditors() {
    on_settlement_stack(check_disjoint_committees_and_auditors);
}

fn check_disjoint_committees_and_auditors() {
    let mut quote_keys = [0x80_u8, 0x81, 0x82, 0x83]
        .map(|seed| KeyPair::from_seed(vec![seed; 32], Algorithm::BlsNormal));
    quote_keys.sort_by_cached_key(|key| {
        crate::sumeragi::schedule::consensus_key(&PeerId::from(key.public_key().clone()))
            .expect("native committee key")
    });
    run_priced_relayer(Some(&quote_keys));
}

#[allow(clippy::too_many_lines)]
fn run_priced_relayer(quote_keys: Option<&[KeyPair; 4]>) {
    let (fixture, mut evidence, audits) = proven_exchange(quote_keys);
    let mut harness = harness_of(fixture.clone());
    let base = fixture.keys.as_slice();
    let keys = [base, quote_keys.map_or(base, |keys| keys.as_slice())];
    if let Some(quote) = quote_keys {
        assert_eq!(evidence.authorities.rosters.len(), 2);
        assert_eq!(evidence.authorities.leg_roster_indices, [0, 1]);
        let [base_roster, quote_roster] = evidence.authorities.rosters.as_slice() else {
            unreachable!()
        };
        assert_eq!(base_roster.validators.len(), 4);
        assert_eq!(quote_roster.validators.len(), 4);
        assert!(
            base_roster
                .validators
                .iter()
                .all(|peer| !quote_roster.validators.contains(peer))
        );
        // The ordinary harness installed the base committee on both routes.
        // Before the first block, register the quote keys and pin each route
        // to the roster bound into this exchange's signed material. The catalog names both
        // committees, so both committees' keys supply their pinned proofs of possession.
        install_private_settlement_authority_fixture(
            &harness.state,
            &fixture.ordinary_receipt.manifest,
            &evidence.authorities,
            &[base, quote.as_slice()].concat(),
        );
    } else {
        assert_eq!(evidence.authorities.rosters.len(), 1);
    }
    let market = fixture.market.clone();
    register_markets(&mut harness, std::slice::from_ref(&market));
    // Prepare against the committed predecessor of the registration block.
    // Availability is promised one block earlier, and a block lands while the
    // last member is still checking: a verdict must outlive both.
    const AVAILABILITY_HEIGHT: u64 = 18;
    const PREPARE_HEIGHT: u64 = 19;
    for height in 1..=AVAILABILITY_HEIGHT {
        harness
            .state
            .append_committed_block_header_for_tests(header(height));
    }
    let pool_id = market.config.pool_id;
    let stores: Vec<_> = (0..6)
        .map(|_| tempfile::tempdir().expect("tempdir"))
        .collect();
    let members: Vec<_> = stores
        .iter()
        .enumerate()
        .map(|(i, root)| {
            let signer = PrivateSettlementPhaseSignerV1::new(keys[i / 3][i % 3].clone())
                .expect("phase signer");
            (open_store(root.path()), signer)
        })
        .collect();
    let certified = certify_payments(
        &fixture,
        &mut evidence,
        &audits,
        &harness.state,
        &members,
        AVAILABILITY_HEIGHT,
        keys,
    );
    assert_eq!(
        u64::try_from(harness.state.view().height()).ok(),
        Some(PREPARE_HEIGHT)
    );
    let manifest = evidence.manifest.clone();
    let bundle_id = manifest.intent.bundle_id;
    let routes = manifest.routes();

    // Prepare: three members of each leg's committee check their own leg
    // against the committed State, stage it, then sign.
    let prepares = {
        let view = harness.state.view();
        let committee =
            PricedCommitteeViewV1::read(&view, PREPARE_HEIGHT).expect("committed policy");
        assert_eq!(
            (committee.context.network_id, committee.context.position),
            (
                fixture.network_id,
                LedgerPositionV1 {
                    height: PREPARE_HEIGHT,
                    transaction_index: 0,
                }
            )
        );

        check_prepare_refusals(
            &fixture,
            &evidence,
            &audits[0],
            &certified[0],
            &view,
            &members[0],
            PREPARE_HEIGHT,
        );

        let mut members = members.into_iter();
        [0_usize, 1].map(|leg| {
            let authority = priced_authority_for_leg_v1(&evidence.authorities, &routes, leg)
                .expect("leg authority");
            let request = &certified[leg];
            let wire = norito::encode_canonical(request).unwrap();
            assert!(
                wire.len() < 64 * 1024,
                "fixture Prepare must omit retained evidence"
            );
            for restricted in [
                &evidence.apx[..64],
                &evidence.apz[leg][..64],
                &audits[leg].capsule.ciphertext[..64],
            ] {
                assert!(
                    !wire
                        .windows(restricted.len())
                        .any(|window| window == restricted)
                );
            }
            let votes = [0_usize, 1, 2].map(|member| {
                let root = stores[leg * 3 + member].path();
                let (store, signer) = members.next().expect("availability issuer");
                assert!(authority.validators.contains(signer.peer_id()));
                if member == 0 && quote_keys.is_some() {
                    let foreign =
                        PrivateSettlementPhaseSignerV1::new(keys[1 - leg][member].clone()).unwrap();
                    assert_eq!(
                        foreign.priced_prepare_vote(&view, &store, request.clone(), PREPARE_HEIGHT),
                        Err(PrivateSettlementCommitteeErrorV1::Rejected)
                    );
                    let mut substituted = certified[leg].clone();
                    substituted.approvals = certified[1 - leg].approvals.clone();
                    assert_eq!(
                        signer.priced_prepare_vote(&view, &store, substituted, PREPARE_HEIGHT),
                        Err(PrivateSettlementCommitteeErrorV1::Rejected)
                    );
                    assert_custody_files(root, &["apl1", "apw1"]);
                }
                let prepare =
                    || signer.priced_prepare_vote(&view, &store, request.clone(), PREPARE_HEIGHT);
                // The invalid approvals and certificates above must fail before reuse.
                assert_eq!(store.priced_prepare_proof_hits_v1(), 0);
                let vote = prepare().expect("a member's priced Prepare vote");
                assert_eq!(store.priced_prepare_proof_hits_v1(), 1);
                assert_custody_files(root, &["apl1", "apq1", "apw1"]);
                if leg == 0 && member == 0 {
                    for extension in ["apl1", "apw1"] {
                        with_missing_record(root, extension, || {
                            assert_eq!(prepare(), Err(PrivateSettlementCommitteeErrorV1::Rejected));
                        });
                    }
                    assert_eq!(store.priced_prepare_proof_hits_v1(), 1);
                    assert_eq!(prepare(), Ok(vote.clone()));
                    assert_eq!(store.priced_prepare_proof_hits_v1(), 2);
                    assert_custody_files(root, &["apl1", "apq1", "apw1"]);
                }
                let staged = store
                    .staged_priced_prepare_v1(bundle_id.0, request.leg_ordinal)
                    .expect("store read")
                    .expect("staged before the vote");
                assert_eq!(*staged.prepare_body(), vote.body);
                assert_eq!(
                    store.priced_shared_evidence_v1(manifest.shared_evidence_digest),
                    Ok(Some(evidence.shared()))
                );
                assert_eq!(
                    signer.priced_commit_vote(
                        &view,
                        &store,
                        bundle_id,
                        request.leg_ordinal,
                        PREPARE_HEIGHT
                    ),
                    Err(PrivateSettlementPhaseErrorV1),
                    "a staged Prepare alone cannot authorize Commit"
                );
                if leg == 0 && member == 0 {
                    // Reopening keeps both objects and the stage, but no proof verdict.
                    drop(store);
                    let cold = open_store(root);
                    assert_eq!(cold.priced_prepare_proof_hits_v1(), 0);
                    assert_eq!(
                        signer.priced_prepare_vote(&view, &cold, request.clone(), PREPARE_HEIGHT,),
                        Ok(vote.clone())
                    );
                    assert_eq!(cold.priced_prepare_proof_hits_v1(), 0);
                }
                vote
            });
            if quote_keys.is_some() {
                let mut mixed = votes.clone();
                mixed[1] = sign_priced_phase_vote_v1(votes[0].body, &keys[1 - leg][1]).unwrap();
                assert_eq!(
                    aggregate_priced_phase_votes_v1(votes[0].body, &authority, &mixed),
                    Err(PricedProtocolErrorV1::Vote)
                );
            }
            aggregate_priced_phase_votes_v1(votes[0].body, &authority, &votes).expect("Prepare QC")
        })
    };
    let barrier = PricedPrepareBarrierV1::new(
        manifest.clone(),
        evidence.authorities.clone(),
        evidence.deltas.clone(),
        prepares,
    )
    .expect("the committees' Prepare barrier");
    // The public registration carries commitments and certificates. The
    // private proofs, audit capsules and approvals stay off the ledger.
    let public = norito::encode_canonical(&barrier).unwrap();
    let contains = |bytes: &[u8]| public.windows(bytes.len()).any(|window| window == bytes);
    assert!(!contains(&evidence.apx[..64]));
    for ((payment, proof), audit) in certified.iter().zip(&evidence.apz).zip(&audits) {
        assert!(!contains(&proof[..64]));
        assert!(!contains(&audit.capsule.ciphertext[..64]));
        assert!(!contains(payment.approvals[0].signature.payload()));
    }
    let before_registration = harness.model.clone();

    // Block 20: the sponsor registers the barrier through its signed carrier,
    // checked by the linked APX1 adapter (no probe).
    {
        let mut block = harness.state.block(header(20));
        let ran = run(
            &mut block,
            &fixture,
            1,
            SPONSOR,
            sponsor_fee(&fixture),
            RegisterPricedSettlementPrepareV1::new(barrier.clone()),
        );
        assert_eq!(ran.result, Ok(()));
        let plan = plan_priced_prepare_registration_v1(
            &harness.model,
            &fixture.context((20, 1)),
            &fixture.admission(),
            &fixture.sponsor,
            &barrier,
        )
        .expect("the model admits the registration")
        .expect("a new registration");
        harness.model.apply_registration(plan);
        assert_eq!(
            ran.events,
            harness.model.events[harness.model.events.len() - 1..]
        );
        assert_in_step(&block_tables(&mut block), &harness.model);
        block
            .commit_world_overlay_for_testing()
            .expect("commit the registration");
    }
    let registered = harness.model.clone();
    assert_eq!(registered.notes.pools, before_registration.notes.pools);
    assert_eq!(registered.swap_pools, before_registration.swap_pools);

    // Reopen each member's journal. The committed registration supplies
    // the two Prepare QCs, including the one for the other route.
    harness
        .state
        .append_committed_block_header_for_tests(header(20));
    for extension in ["apl1", "apw1"] {
        let root = stores[0].path();
        with_missing_record(root, extension, || {
            use crate::private_settlement::sidecar_store::{
                PrivateSettlementFileSidecarStoreV1 as Store,
                PrivateSettlementSidecarStoreErrorV1 as Error,
            };
            assert!(matches!(
                Store::open(root.join("sidecar"), Default::default()),
                Err(Error::Corrupt)
            ));
        });
    }
    let charged_sponsor = manifest.intent.material.sponsor();
    assert_eq!(
        open_store(stores[0].path()).unbound_leg_count_v1(charged_sponsor),
        1
    );
    let certificates = {
        let view = harness.state.view();
        [0_u8, 1].map(|leg| {
            let slot = usize::from(leg);
            let authority = barrier.authority_for_leg(slot).unwrap();
            let votes = [0_usize, 1, 2].map(|member| {
                let root = stores[slot * 3 + member].path();
                let store = open_store(root);
                let signer =
                    PrivateSettlementPhaseSignerV1::new(keys[slot][member].clone()).unwrap();
                if member == 0 && quote_keys.is_some() {
                    let foreign =
                        PrivateSettlementPhaseSignerV1::new(keys[1 - slot][member].clone())
                            .unwrap();
                    assert_eq!(
                        foreign.priced_commit_vote(&view, &store, bundle_id, leg, 20),
                        Err(PrivateSettlementPhaseErrorV1)
                    );
                }
                for (ordinal, height) in [(leg, 19), (1 - leg, 20), (u8::MAX, 20)] {
                    assert_eq!(
                        signer.priced_commit_vote(&view, &store, bundle_id, ordinal, height),
                        Err(PrivateSettlementPhaseErrorV1)
                    );
                }
                if member == 0 {
                    // An intact index cannot substitute for any of the three records.
                    for extension in ["apl1", "apq1", "apw1"] {
                        with_missing_record(root, extension, || {
                            assert_eq!(
                                signer.priced_commit_vote(&view, &store, bundle_id, leg, 20),
                                Err(PrivateSettlementPhaseErrorV1)
                            );
                        });
                    }
                }
                signer
                    .priced_commit_vote(&view, &store, bundle_id, leg, 20)
                    .expect("a member's priced Commit vote")
            });
            if quote_keys.is_some() {
                let mut mixed = votes.clone();
                mixed[1] = sign_priced_phase_vote_v1(votes[0].body, &keys[1 - slot][1]).unwrap();
                assert_eq!(
                    aggregate_priced_phase_votes_v1(votes[0].body, &authority, &mixed),
                    Err(PricedProtocolErrorV1::Vote)
                );
            }
            aggregate_priced_phase_votes_v1(votes[0].body, &authority, &votes).expect("Commit QC")
        })
    };

    // The matching registration frees unbound quota without dropping custody.
    for directory in &stores {
        assert_eq!(
            open_store(directory.path()).unbound_leg_count_v1(charged_sponsor),
            0
        );
        assert_custody_files(directory.path(), &["apl1", "apq1", "apw1"]);
    }

    // Block 30: a third account relays the first Commit QC. Note heads, book
    // and receipts stay as registered; only the certificate slot changes.
    assert!(!record_commit(&mut harness, 30, 3, &certificates[0]));
    for height in 21..=30 {
        harness
            .state
            .append_committed_block_header_for_tests(header(height));
    }
    {
        let view = harness.state.view();
        let signer = PrivateSettlementPhaseSignerV1::new(keys[0][0].clone()).unwrap();
        assert_eq!(
            signer.priced_commit_vote(&view, &open_store(stores[0].path()), bundle_id, 0, 30),
            Err(PrivateSettlementPhaseErrorV1),
            "a recorded leg no longer needs a Commit vote"
        );
        let signer = PrivateSettlementPhaseSignerV1::new(keys[1][0].clone()).unwrap();
        assert_eq!(
            signer
                .priced_commit_vote(&view, &open_store(stores[3].path()), bundle_id, 1, 30)
                .unwrap()
                .body,
            certificates[1].body,
            "the remaining leg still binds the same barrier"
        );
    }
    let first_record = PricedCommitRecordV1 {
        certificate: certificates[0].clone(),
        recorded_at: LedgerPositionV1 {
            height: 30,
            transaction_index: 3,
        },
    };
    {
        let mut block = harness.state.block(header(31));
        let transaction = block.transaction();
        let now = tables(&transaction);
        assert_eq!(now.notes.pools, registered.notes.pools);
        assert_eq!(now.notes.roots, registered.notes.roots);
        assert!(now.notes.nullifiers.is_empty() && now.notes.outputs.is_empty());
        assert!(now.notes.receipts.is_empty());
        assert_eq!(now.swap_pools, registered.swap_pools);
        assert!(now.transitions.is_empty());
        match now.bundles.get(&bundle_id) {
            Some(PricedBundleStateV1::Registered(registration)) => {
                assert_eq!(registration.recorded, [Some(first_record.clone()), None]);
            }
            other => panic!("unexpected bundle state: {other:?}"),
        }
    }

    // Block 31: a refusal while the completion is planned keeps the first
    // record. The conflicting nullifier lives only in this overlay.
    {
        let mut block = harness.state.block(header(31));
        let mut transaction = block.transaction();
        transaction.current_entrypoint_index = Some(0);
        transaction.world.private_settlement_nullifiers.insert(
            PrivateSettlementNullifierKeyV1 {
                pool: market.sides[1].key(),
                nullifier: barrier.deltas[1].nullifiers[0],
            },
            PrivateSettlementFinalizationReferenceV1 {
                bundle_id: Hash::new(b"another settlement"),
                receipt_digest: Hash::new(b"another receipt"),
                leg_ordinal: 0,
                finalized_height: 9,
            },
        );
        let injected = tables(&transaction);
        assert_eq!(
            transaction.apply_priced_commit_record_v1(&certificates[1]),
            Err(ledger_refusal(PrivateSwapLedgerErrorV1::Conflict))
        );
        assert!(
            tables(&transaction) == injected,
            "a refused completion writes nothing"
        );
        match injected.bundles.get(&bundle_id) {
            Some(PricedBundleStateV1::Registered(registration)) => {
                assert_eq!(registration.recorded, [Some(first_record.clone()), None]);
            }
            other => panic!("unexpected bundle state: {other:?}"),
        }
    }

    // Block 40: the third account relays the second Commit QC, which
    // completes the settlement.
    assert!(record_commit(&mut harness, 40, 5, &certificates[1]));
    let finalized_at = LedgerPositionV1 {
        height: 40,
        transaction_index: 5,
    };
    let mut block = harness.state.block(header(41));
    let transaction = block.transaction();
    let settled = tables(&transaction);
    let receipt = match &settled.bundles[&bundle_id] {
        PricedBundleStateV1::Completed(receipt) => receipt.clone(),
        other => panic!("unexpected bundle state: {other:?}"),
    };
    let receipt_digest = receipt.digest().expect("receipt digest");
    assert_eq!(receipt.barrier, barrier);
    assert_eq!(
        receipt.registered_at,
        LedgerPositionV1 {
            height: 20,
            transaction_index: 1,
        }
    );
    assert_eq!(receipt.finalized_at, finalized_at);
    assert_eq!(receipt.commits[0], first_record);
    assert_eq!(receipt.commits[1].certificate, certificates[1]);
    assert_eq!(receipt.commits[1].recorded_at, finalized_at);
    // The fee intent the sponsor committed to is the one the receipt binds.
    assert_eq!(
        receipt.barrier.manifest.intent.material.fee_intent_digest,
        manifest.intent.material.fee_intent_digest
    );
    // The book moved to the proved epoch, rank and root.
    let successor = SwapPoolHeadV1 {
        epoch: 1,
        active_rank: manifest.swap_statement.new_active_rank,
        root: manifest.swap_statement.new_root,
    };
    assert_eq!(manifest.swap_statement.successor(), Some(successor));
    assert_eq!(receipt.successor, successor);
    assert_eq!(settled.swap_pools[&pool_id].head, successor);

    // Both note frontiers, every root, nullifier, output and recipient.
    for (index, delta) in barrier.deltas.iter().enumerate() {
        let key = market.sides[index].key();
        assert_ne!(settled.notes.pools[&key], registered.notes.pools[&key]);
        let appended = appended_head_v1(&registered.notes.pools[&key], delta);
        assert_eq!(
            transaction.private_settlement_pool_head_v1(delta.route, delta.pool_id),
            Some(appended)
        );
        let reference = PrivateSettlementFinalizationReferenceV1 {
            bundle_id: bundle_id.0,
            receipt_digest,
            leg_ordinal: u8::try_from(index).expect("ordinal"),
            finalized_height: 40,
        };
        assert_eq!(
            settled.notes.roots.get(&PrivateSettlementRootKeyV1 {
                pool: key,
                epoch: appended.0,
                root: appended.1,
            }),
            Some(&PrivateSettlementRootProvenanceV1::Settlement(reference))
        );
        for nullifier in &delta.nullifiers {
            assert_eq!(
                settled
                    .notes
                    .nullifiers
                    .get(&PrivateSettlementNullifierKeyV1 {
                        pool: key,
                        nullifier: *nullifier,
                    }),
                Some(&reference)
            );
        }
        for (commitment, output) in delta
            .output_commitments
            .iter()
            .zip(&delta.encrypted_outputs)
        {
            let record = &settled.notes.outputs[&PrivateSettlementOutputKeyV1 {
                pool: key,
                commitment: *commitment,
            }];
            assert_eq!(record.reference, reference);
            assert_eq!(&record.encrypted_output, output);
            assert_eq!(
                settled.notes.recipient_index.get(&output.recipient),
                Some(&reference)
            );
        }
    }
    assert_eq!(settled.notes.nullifiers.len(), 4);
    assert_eq!(settled.notes.outputs.len(), 6);
    assert_eq!(settled.notes.recipient_index.len(), 6);
    assert_eq!(
        settled.transitions,
        BTreeMap::from([(
            SwapTransitionKeyV1 {
                pool_id,
                old_epoch: 0,
            },
            SwapTransitionRecordV1 {
                old: market.initial_head,
                new: successor,
                position: finalized_at,
                cause: SwapTransitionCauseV1::Settlement {
                    bundle_id,
                    receipt_digest,
                },
            }
        )])
    );
    // Every resource lock and pool-head lock is gone.
    assert!(settled.notes.staged_locks.is_empty());
    assert!(settled.head_locks.is_empty());
    assert_eq!(lock_indexes(&transaction), (BTreeMap::new(), 0));
    drop(transaction);
    drop(block);
    assert_eq!(
        validate_private_settlement_and_swap_world_v1(
            &harness.state.world,
            Some(&harness.fixture.network_id)
        ),
        Ok(true)
    );
    // The signed retention deadline remains inclusive after settlement.
    let root = stores[0].path();
    let deadline = certified[0].availability.body.local.retention_until_height;
    assert_eq!(open_store(root).prune(deadline), Ok(0));
    assert_custody_files(root, &["apl1", "apq1", "apw1"]);
    assert_eq!(open_store(root).prune(deadline + 1), Ok(1));
    assert_custody_files(root, &[]);
    assert_eq!(open_store(root).prune(deadline + 1), Ok(0));
}
