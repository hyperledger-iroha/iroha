//! Payment runs against scalar execution of the same original signed block.
//!
//! An active decoder meter turns off every optional unmetered projection, so
//! one signed carrier has an exact reference for everything a run may change.

use super::*;
use crate::state::{
    fastpq_quantity_capture::{ARCHIVE_PRESSURE, QUANTITY_PRESSURE, QuantityCaptureIssue},
    output_capacity::producer::network::payment_run_probe::{
        AFTER_PREFIX, AHEAD, FILL_QUOTA_TO, GAVE_UP, HEADROOM, HELD, HOLD_AFTER, RANGES, REFUSE,
        RUNS, SPOIL, STAGED, STARVE, WORKER, matches_terms, scratch_holds,
    },
};
use iroha_crypto::{Algorithm, KeyPair};
use iroha_data_model::{
    account::{AccountController, AccountId},
    asset::{
        AssetBalancePolicy, AssetDefinition, AssetTransferAvailability, AssetTransferControlWindow,
        AssetTransferLimit,
    },
    block::consensus::NexusFeeReceipt,
    domain::Domain,
    isi::{
        Grant, Mint, SetAssetHoldingLimit, SetAssetTransferAvailability, SetAssetTransferControl,
        SetParameter, Transfer,
    },
};
use iroha_executor_data_model::permission::{asset::CanTransferAsset, parameter::CanSetParameters};
use iroha_primitives::numeric::Numeric;

/// Independent funded signers in the fixture.
const PAYERS: usize = 4;
/// Initial balance of each payer in each currency.
const FUNDS: u64 = 1_000_000_000_000;

/// Every fact that one block's ordinary network execution can leave behind.
#[derive(PartialEq)]
struct Outcome {
    rows: Vec<Vec<u8>>,
    witness: iroha_data_model::block::consensus::ExecWitness,
    events: Vec<Vec<u8>>,
    balances: Vec<(AssetId, Quantity)>,
    definitions: Vec<Vec<u8>>,
    accounts: Vec<(AccountId, Vec<u8>)>,
    indices: String,
    policy_state: String,
    fee_status: String,
    /// Amounts that this execution added to the State's own metrics.
    amounts: u64,
    transcripts: String,
    captures: String,
    quantities: (Vec<(Hash, Vec<u8>)>, String),
    /// Physical growth of both evidence tables, not only their contents.
    tables: [usize; 2],
    quota: String,
    lanes: String,
    gas: u64,
    fragments: usize,
    /// Transactions that hold an occurrence in the native UID binding sequence.
    bindings: usize,
}

/// A committed fixture World plus the keys needed to sign its next inputs.
struct Bank {
    state: State,
    principal: AssetDefinitionId,
    fee: AssetDefinitionId,
    payers: Vec<KeyPair>,
    payees: Vec<AccountId>,
    nonce: u32,
    /// Manifests that replace the empty registry of each executed block.
    lanes: Option<crate::governance::manifest::LaneManifestRegistryHandle>,
}

/// Later payments that runs complete in one block without another interruption.
/// The payment at each full evidence table stays ordinary, because it grows it.
fn after_growth(inputs: usize) -> usize {
    let growths = (7..usize::BITS)
        .take_while(|&power| 1 << power < inputs)
        .count();
    inputs - 128 - growths
}

/// Reproduce each signer across independent fixture instances.
fn key(label: &str, index: usize) -> KeyPair {
    KeyPair::try_from_seed(
        format!("payment-run/{label}/{index}").into_bytes(),
        Algorithm::Ed25519,
    )
    .unwrap()
}

impl Bank {
    /// Size the ordinary source quota for the signed input count.
    fn new(inputs: u32) -> Self {
        Self::configured(inputs, |_| {}, |_, _| {})
    }

    /// Register payers with both assets and payees that already hold one unit.
    fn configured(
        inputs: u32,
        fees: impl FnOnce(&mut iroha_data_model::block::consensus::RootFeePolicy),
        setup: impl FnOnce(&Self, &mut StateTransaction<'_, '_>),
    ) -> Self {
        Self::with_pipeline(inputs, |_| {}, fees, setup)
    }

    /// Install the execution effect limits through the original signed genesis.
    fn with_pipeline(
        inputs: u32,
        pipeline: impl FnOnce(&mut crate::pipeline_validity_policy::PipelineValidityPolicyV1),
        fees: impl FnOnce(&mut iroha_data_model::block::consensus::RootFeePolicy),
        setup: impl FnOnce(&Self, &mut StateTransaction<'_, '_>),
    ) -> Self {
        let fee = AssetDefinitionId::parse_address_literal(
            &iroha_config::parameters::defaults::nexus::fees::fee_asset_id(),
        )
        .unwrap();
        // Another test must not consume or refund credits during a pressure case.
        let pool = iroha_allocation::AllocationBudget::new(1024 * 1024 * 1024);
        let mut state = fixture_with_state(
            state_with_pool(65_536, Some(pool.clone())),
            None,
            Some(fee.clone()),
            pipeline,
        );
        assert!(state.ivm_execution_budget().same_pool(&pool));
        state.edit_pipeline_for_testing(|pipeline| pipeline.workers = 3);
        {
            let mut parameters =
                crate::state::parameter_cell_block_for_testing(&state.world).unwrap();
            let previous = parameters.get().block().fastpq_source();
            let profile = iroha_data_model::parameter::FastpqSourcePolicyV1::from_sizing(
                parameters.get().block().execution_output(),
                previous.intrinsic,
                previous.mandatory,
                inputs,
            )
            .unwrap();
            let mut policy = parameters.get().root_fees().unwrap().clone();
            fees(&mut policy);
            for parameter in [
                Parameter::Block(BlockParameter::FastpqSource(profile)),
                Parameter::Custom(policy.into_custom_parameter().unwrap()),
            ] {
                crate::state::set_parameter_cell_for_testing(
                    &mut parameters,
                    parameter,
                    state.world.sccp_committee_generations.allocation_budget(),
                )
                .unwrap();
            }
            parameters.commit();
        }
        let domain = DomainId::try_new("paymentrun", "universal").unwrap();
        let principal =
            AssetDefinitionId::derive_from_components(domain.clone(), "principal".parse().unwrap());
        let bank = Self {
            state,
            principal: principal.clone(),
            fee: fee.clone(),
            payers: (0..PAYERS).map(|index| key("payer", index)).collect(),
            payees: (0..PAYERS)
                .map(|index| AccountId::new(key("payee", index).public_key().clone()))
                .collect(),
            nonce: 0,
            lanes: None,
        };
        {
            let (mut block, _recording) = output_fixture_setup(&bank.state);
            let mut tx = block.transaction_for_callback_testing();
            crate::state::tests::seed_trigger_domain_name_lease(&mut tx, &ALICE_ID, &domain);
            Register::domain(Domain::new(domain))
                .execute(&ALICE_ID, &mut tx)
                .unwrap();
            Register::asset_definition(AssetDefinition::numeric(
                principal.clone(),
                "Payment principal".to_owned(),
                AssetBalancePolicy::Global,
                None,
            ))
            .execute(&ALICE_ID, &mut tx)
            .unwrap();
            for index in 0..PAYERS {
                let payer = bank.payer(index);
                for account in [&payer, &bank.payees[index]] {
                    Register::account(Account::new(account.clone()))
                        .execute(&ALICE_ID, &mut tx)
                        .unwrap();
                }
                for (asset, account, amount) in [
                    (&principal, &payer, FUNDS),
                    (&fee, &payer, FUNDS),
                    (&principal, &bank.payees[index], 1),
                ] {
                    Mint::asset_quantity(
                        Quantity::from(amount),
                        AssetId::of(asset.clone(), account.clone()),
                    )
                    .execute(&ALICE_ID, &mut tx)
                    .unwrap();
                }
            }
            setup(&bank, &mut tx);
            tx.apply();
            block.commit_world_overlay_for_testing().unwrap();
        }
        bank
    }

    /// Add payers behind the fixture's own, whose first payment writes their
    /// controller record and therefore passes no audit. A newcomer has the
    /// record already if `recorded`, and `funds` of the fee asset.
    fn with_newcomers(
        inputs: u32,
        count: usize,
        recorded: bool,
        funds: u64,
        fees: impl FnOnce(&mut iroha_data_model::block::consensus::RootFeePolicy),
    ) -> Self {
        let keys: Vec<_> = (0..count).map(|index| key("newcomer", index)).collect();
        let mut bank = Self::configured(inputs, fees, |bank, tx| {
            // Lets a test change the fee policy in the middle of a block.
            tx.world
                .add_account_permission(&ALICE_ID, CanSetParameters.into());
            for key in &keys {
                let controller = AccountController::single(key.public_key().clone());
                let payer = AccountId::new(key.public_key().clone());
                Register::account(Account::new(payer.clone()))
                    .execute(&ALICE_ID, tx)
                    .unwrap();
                for (asset, amount) in [(&bank.principal, FUNDS), (&bank.fee, funds)] {
                    if amount != 0 {
                        Mint::asset_quantity(
                            Quantity::from(amount),
                            AssetId::of(asset.clone(), payer.clone()),
                        )
                        .execute(&ALICE_ID, tx)
                        .unwrap();
                    }
                }
                if recorded {
                    tx.world
                        .record_account_controller(&payer, &controller)
                        .unwrap();
                }
            }
        });
        bank.payers.extend(keys);
        bank
    }

    /// Amounts that this State's metrics have counted so far.
    fn counted_amounts(&self) -> u64 {
        #[cfg(feature = "telemetry")]
        let counted = self
            .state
            .telemetry
            .metrics_ref()
            .tx_amounts
            .get_sample_count();
        #[cfg(not(feature = "telemetry"))]
        let counted = 0;
        counted
    }

    /// The universal identity of one funded signer.
    fn payer(&self, index: usize) -> AccountId {
        AccountId::new(self.payers[index].public_key().clone())
    }

    /// Build a principal movement independently of the signing authority.
    fn transfer(
        &self,
        payer: usize,
        to: &AccountId,
        amount: impl Into<Quantity>,
    ) -> InstructionBox {
        Transfer::asset_quantity(
            AssetId::of(self.principal.clone(), self.payer(payer)),
            amount,
            to.clone(),
        )
        .into()
    }

    /// Sign a normal authority-paid transaction with one unit of fee authority.
    fn sign(
        &mut self,
        payer: usize,
        body: Vec<InstructionBox>,
        edit: impl FnOnce(&mut TransactionBuilder),
    ) -> TransactionEntrypoint {
        self.sign_with_intent(payer, body, payment(&self.fee), edit)
    }

    /// Sign an actual fee intent, including its cap and any sponsor selection.
    fn sign_with_intent(
        &mut self,
        payer: usize,
        body: Vec<InstructionBox>,
        intent: FeePaymentIntent,
        edit: impl FnOnce(&mut TransactionBuilder),
    ) -> TransactionEntrypoint {
        self.nonce += 1;
        let mut tx = TransactionBuilder::new(self.state.network_id, self.payer(payer), intent);
        tx.set_creation_time(output_fixture_input_time(&self.state));
        tx.set_nonce(NonZeroU32::new(self.nonce).unwrap());
        edit(&mut tx);
        TransactionEntrypoint::External(
            tx.with_instructions(body)
                .sign(self.payers[payer].private_key()),
        )
    }

    /// Sign a transfer of the payer's own principal.
    fn pay(
        &mut self,
        payer: usize,
        to: &AccountId,
        amount: impl Into<Quantity>,
    ) -> TransactionEntrypoint {
        let body = vec![self.transfer(payer, to, amount)];
        self.sign(payer, body, |_| {})
    }

    /// Payments of all payers in turn, with varied recipients and amounts.
    fn varied(&mut self, count: usize) -> Vec<TransactionEntrypoint> {
        (0..count)
            .map(|index| {
                let to = self.payees[(index * 7 + index / 3) % PAYERS].clone();
                // Every encoded width from one byte to five bytes occurs.
                let amount = 1_u64 << (index * 5 % 34);
                self.pay(index % PAYERS, &to, amount)
            })
            .collect()
    }

    /// Use a stable payment shape, changing only the signed nonce.
    fn repeated(&mut self, count: usize) -> Vec<TransactionEntrypoint> {
        let to = self.payees[0].clone();
        (0..count).map(|_| self.pay(0, &to, 1_u32)).collect()
    }

    /// Run the real producer with the same preconditions on either path.
    fn outcome(
        &self,
        source: &SignedBlock,
        setup: &impl Fn(&mut StateBlock<'_>),
        check: &impl Fn(&StateBlock<'_>),
    ) -> Outcome {
        let (mut block, _recording) = recorded_network_block(&self.state, source);
        if let Some(lanes) = &self.lanes {
            block.lane_manifests = std::sync::Arc::clone(lanes);
        }
        // The native executor retains every block's UID binding reads this way.
        let pool = block
            .world
            .sccp_committee_generations
            .allocation_budget()
            .clone();
        let bindings =
            crate::state::asset_uid::binding_custody::retry::BindingPreparations::try_new(&pool)
                .unwrap();
        block.world.uid_binding_run = Some(bindings.run(&pool).unwrap());
        setup(&mut block);
        crate::status::reset_nexus_economics_for_tests();
        let counted = self.counted_amounts();
        execute(&mut block, source).unwrap();
        let amounts = self.counted_amounts() - counted;
        check(&block);
        for index in 0..source.network_entrypoint_count() {
            if let Some(receipt) = network_row(&block, index).result.nexus_fee_receipt() {
                receipt
                    .validate_for_network_input(source.network_entrypoint_at(index).unwrap(), 2)
                    .unwrap();
            }
        }
        // The original storage owners must agree with the classified children.
        block.observe_quantity_block_journals();
        let world = &block.world;
        Outcome {
            rows: retained(&block)
                .rows
                .iter()
                .map(norito::codec::Encode::encode)
                .collect(),
            witness: exec_witness::snapshot_exec_witness(),
            events: world
                .external_event_buf
                .iter()
                .map(norito::codec::Encode::encode)
                .collect(),
            balances: world
                .assets()
                .iter()
                .map(|(id, value)| (id.clone(), value.0.clone()))
                .collect(),
            // Equality of definitions and accounts compares identity only.
            definitions: world
                .asset_definitions()
                .iter()
                .map(|(_, definition)| norito::codec::Encode::encode(definition))
                .collect(),
            accounts: world
                .accounts()
                .iter()
                .map(|(id, account)| (id.clone(), norito::codec::Encode::encode(account)))
                .collect(),
            indices: format!(
                "{:?} {:?} {:?}",
                world.asset_definition_assets.iter().collect::<Vec<_>>(),
                world.asset_definition_holders.iter().collect::<Vec<_>>(),
                world
                    .asset_definition_nonzero_holders
                    .iter()
                    .collect::<Vec<_>>(),
            ),
            policy_state: format!(
                "{:?} {:?} {:?} {:?} {:?}",
                world.account_controllers.iter().collect::<Vec<_>>(),
                world.tx_sequences.iter().collect::<Vec<_>>(),
                world.smart_contract_state.iter().collect::<Vec<_>>(),
                world.fee_sponsor_vaults.iter().collect::<Vec<_>>(),
                world.fee_sponsor_budget_counters.iter().collect::<Vec<_>>(),
            ),
            fee_status: format!("{:?}", crate::status::nexus_fee_snapshot()),
            amounts,
            transcripts: format!("{:?}", block.fastpq_transcripts),
            captures: format!("{:?}", block.fastpq_source_captures),
            quantities: block.fastpq_quantity_candidate.facts_for_test(),
            tables: block.fastpq_quantity_candidate.table_capacities_for_test(),
            quota: format!(
                "{:?}",
                block
                    .fastpq_source_quota
                    .as_ref()
                    .unwrap()
                    .as_ref()
                    .unwrap()
                    .ordinary_facts()
            ),
            lanes: format!("{:?}", block.touched_lanes),
            gas: block.gas_used_in_block,
            fragments: block.committed_fragment_count(),
            bindings: block
                .world
                .uid_binding_run
                .as_ref()
                .expect("the native binding sequence survives every run")
                .transactions(),
        }
    }

    /// Execute the same carrier both ways. Returns the payments done by runs.
    fn compare(&self, inputs: Vec<TransactionEntrypoint>) -> usize {
        self.compare_with(inputs, |_| {}, |_| {})
            .iter()
            .map(|range| range.len())
            .sum()
    }

    /// Return the exact intervals published by the unmetered execution.
    fn compare_with(
        &self,
        inputs: Vec<TransactionEntrypoint>,
        setup: impl Fn(&mut StateBlock<'_>),
        check: impl Fn(&StateBlock<'_>),
    ) -> Vec<std::ops::Range<usize>> {
        let _guard = crate::status::operator_status_test_guard();
        let source = carrier(&self.state, inputs);
        RUNS.set(0);
        let scalar = norito::core::with_decode_limits_scope(
            norito::core::DecodeLimits::new(usize::MAX, usize::MAX, usize::MAX, usize::MAX, 256),
            || self.outcome(&source, &setup, &check),
        );
        assert_eq!(RUNS.get(), 0, "a metered block must stay scalar");
        RANGES.set(Some(Vec::new()));
        let actual = self.outcome(&source, &setup, &check);
        let ranges = RANGES.take().unwrap();
        assert_eq!(
            ranges.iter().map(|range| range.len()).sum::<usize>(),
            RUNS.get()
        );
        for (index, (actual, expected)) in actual.rows.iter().zip(&scalar.rows).enumerate() {
            assert_eq!(actual, expected, "output {index}");
        }
        assert_eq!(actual.balances, scalar.balances);
        assert_eq!(actual.definitions, scalar.definitions);
        assert_eq!(actual.accounts, scalar.accounts);
        assert_eq!(actual.indices, scalar.indices);
        assert_eq!(actual.policy_state, scalar.policy_state);
        assert_eq!(actual.fee_status, scalar.fee_status);
        assert_eq!(actual.amounts, scalar.amounts);
        assert_eq!(actual.events.len(), scalar.events.len());
        for (index, (actual, expected)) in actual.events.iter().zip(&scalar.events).enumerate() {
            assert_eq!(actual, expected, "event {index}");
        }
        assert_eq!(actual.transcripts, scalar.transcripts);
        assert_eq!(actual.captures, scalar.captures);
        assert_eq!(actual.quantities.0.len(), scalar.quantities.0.len());
        for (index, (actual, expected)) in actual
            .quantities
            .0
            .iter()
            .zip(&scalar.quantities.0)
            .enumerate()
        {
            assert_eq!(actual, expected, "quantity tape {index}");
        }
        assert_eq!(actual.quantities.1, scalar.quantities.1);
        assert_eq!(actual.tables, scalar.tables);
        assert_eq!(actual.quota, scalar.quota);
        assert_eq!(actual.lanes, scalar.lanes);
        assert_eq!(actual.gas, scalar.gas);
        assert_eq!(actual.fragments, scalar.fragments);
        assert_eq!(actual.bindings, scalar.bindings);
        assert_eq!(actual.witness, scalar.witness);
        assert!(actual == scalar);
        ranges
    }
}

#[test]
fn varied_recipients_and_amounts_match_scalar_execution() {
    let mut bank = Bank::new(600);
    let inputs = bank.varied(600);
    // The ordinary prefix observes every payer. Later payments are runs.
    assert_eq!(bank.compare(inputs), after_growth(600));
}

#[test]
fn repeated_and_shared_recipients_match_scalar_execution() {
    let mut bank = Bank::new(400);
    for shared in [false, true] {
        let inputs = (0..400)
            .map(|index| {
                let payer = index % PAYERS;
                let to = bank.payees[if shared { 0 } else { payer }].clone();
                bank.pay(payer, &to, 1_u32)
            })
            .collect();
        assert_eq!(bank.compare(inputs), after_growth(400));
    }
}

#[test]
fn payments_between_payers_follow_every_intermediate_balance() {
    let mut bank = Bank::new(400);
    let inputs = (0..400)
        .map(|index| {
            let payer = index % PAYERS;
            let to = bank.payer((payer + 1 + index % 3) % PAYERS);
            bank.pay(payer, &to, FUNDS / 100 + index as u64)
        })
        .collect();
    assert!(bank.compare(inputs) > 200);
}

#[test]
fn one_asset_can_carry_principal_and_fee() {
    let mut bank = Bank::new(400);
    bank.principal = bank.fee.clone();
    // Payees hold no fee asset. Their first credit stays ordinary.
    let inputs = bank.varied(400);
    assert_eq!(bank.compare(inputs), after_growth(400));
}

#[test]
fn exhausted_principal_and_fee_balances_reject_exactly_where_scalar_does() {
    for fee in [false, true] {
        let mut bank = Bank::new(700);
        let drained = bank.payer(1);
        let sink = bank.payees[0].clone();
        let mut inputs = bank.varied(200);
        // Leave payer 1 a balance that ends inside a later run.
        if fee {
            let asset = AssetId::of(bank.fee.clone(), drained);
            let body = vec![Transfer::asset_quantity(asset, FUNDS - 80, sink.clone()).into()];
            inputs.push(bank.sign(1, body, |_| {}));
        } else {
            let spent: u64 = (0..200)
                .filter(|index| index % PAYERS == 1)
                .map(|index| 1_u64 << (index * 5 % 34))
                .sum();
            inputs.push(bank.pay(1, &sink, FUNDS - spent - 40));
        }
        for index in 0..400 {
            let payer = index % PAYERS;
            inputs.push(bank.pay(payer, &sink, 1_u32));
        }
        assert!(bank.compare(inputs) > 100);
    }
}

#[test]
fn a_new_holder_and_a_new_account_stay_ordinary() {
    let account = |label| AccountId::new(key(label, 0).public_key().clone());
    let mut bank = Bank::configured(
        600,
        |_| {},
        |_, tx| {
            Register::account(Account::new(account("unfunded")))
                .execute(&ALICE_ID, tx)
                .unwrap();
        },
    );
    let mut inputs = bank.varied(260);
    for to in [account("unfunded"), account("unregistered")] {
        inputs.push(bank.pay(2, &to, 5_u32));
        inputs.extend(bank.varied(100));
        inputs.push(bank.pay(3, &to, 6_u32));
    }
    let ranges = bank.compare_with(
        inputs,
        |_| {},
        |block| {
            assert!(
                block
                    .world
                    .assets()
                    .get(&AssetId::of(bank.principal.clone(), account("unfunded")))
                    .is_some()
            );
        },
    );
    assert!(!ranges.is_empty());
    for index in [260, 362] {
        assert!(!ranges.iter().any(|range| range.contains(&index)));
    }
}

#[test]
fn unusual_payments_inside_a_block_match_scalar_execution() {
    let mut bank = Bank::new(1_200);
    let to = bank.payees[1].clone();
    let own = bank.payer(0);
    let half = Quantity::from_canonical_numeric(Numeric::new(5_u32, 1)).unwrap();
    let foreign = bank.transfer(3, &to, 1_u32);
    let two = vec![bank.transfer(0, &to, 1_u32), bank.transfer(0, &to, 2_u32)];
    let wide = Quantity::from(u128::MAX);
    let missing: InstructionBox =
        Unregister::trigger("missing_payment_run_trigger".parse().unwrap()).into();
    let log: InstructionBox = Log::new(Level::INFO, "between payments".to_owned()).into();
    let one = bank.transfer(0, &to, 1_u32);
    let mut inputs = bank.varied(200);
    for body in [
        vec![foreign],
        two,
        vec![missing],
        vec![log],
        vec![bank.transfer(0, &own, 1_u32)],
        vec![bank.transfer(0, &to, wide)],
        vec![bank.transfer(0, &to, 0_u32)],
        vec![bank.transfer(0, &to, half)],
    ] {
        inputs.push(bank.sign(0, body, |_| {}));
        inputs.extend(bank.varied(70));
    }
    // A signature with other terms needs its own complete ordinary decision.
    inputs.push(bank.sign(1, vec![bank.transfer(1, &to, 1_u32)], |tx| {
        tx.set_ttl(Duration::from_secs(77));
    }));
    inputs.extend(bank.varied(70));
    inputs.push(bank.sign(0, vec![one], |tx| {
        tx.set_ttl(Duration::from_secs(88));
    }));
    inputs.extend(bank.varied(70));
    assert!(bank.compare(inputs) > 200);
}

/// The low word of the oversized amount is affordable. Narrowing it before
/// the inline check would incorrectly credit one unit and publish a tape.
#[test]
fn oversized_principal_splits_projected_runs_without_truncation() {
    let mut bank = Bank::new(400);
    let to = bank.payees[0].clone();
    let mut inputs = bank.repeated(200);
    let oversized = bank.pay(0, &to, Quantity::from((1_u128 << 64) + 1));
    let call = Hash::from(oversized.execution_call_hash());
    inputs.push(oversized);
    inputs.extend(bank.repeated(199));
    let ranges = bank.compare_with(
        inputs,
        |_| {},
        |block| {
            assert!(network_row(block, 200).result.is_err());
            assert!(!block.fastpq_transcripts.contains_key(&call));
            assert_eq!(block.fastpq_transcripts.len(), 399);
        },
    );
    assert!(ranges.iter().any(|range| range.end == 200));
    assert!(!ranges.iter().any(|range| range.contains(&200)));
    assert!(ranges.iter().any(|range| range.start > 200));
}

/// Two ordinary successes with the same payer and different signed widths.
/// Return the second row and its receipt with the first payment's source and
/// byte count. Only the first payment also pays for its controller record, so
/// the rest of its receipt never stands for the second one.
fn transfer_fee_example() -> (SignedBlock, ExecutionOutputV1, NexusFeeReceipt) {
    let _guard = crate::status::operator_status_test_guard();
    let mut bank = Bank::new(64);
    let to = bank.payees[0].clone();
    let inputs = vec![bank.pay(0, &to, 127_u32), bank.pay(0, &to, 32_768_u32)];
    let source = carrier(&bank.state, inputs);
    let (row, template) = {
        let (mut block, _recording) = recorded_network_block(&bank.state, &source);
        execute(&mut block, &source).unwrap();
        let receipt = |index| {
            network_row(&block, index)
                .result
                .nexus_fee_receipt()
                .unwrap()
                .clone()
        };
        let first = receipt(0);
        let mut template = receipt(1);
        assert!(first.schedule.tx_bytes_len < template.schedule.tx_bytes_len);
        assert!(first.schedule.gas_used > template.schedule.gas_used);
        template.source_id = first.source_id;
        template.schedule.tx_bytes_len = first.schedule.tx_bytes_len;
        (retained(&block).rows[1].clone(), template)
    };
    (source, row, template)
}

/// Supply an empty local success for the same index as the ordinary second row.
fn empty_transfer_success() -> ExecutionOutputV1 {
    ExecutionOutputV1::Network(NetworkExecutionOutputV1 {
        input_index: 1,
        result: TransactionResult::new(Ok(Vec::new())),
        completions: Vec::new(),
    })
}

/// Neither a stale count nor a matching signature on another object supplies
/// a byte measurement. A received fee still needs independent validation.
#[test]
fn transfer_fee_measurement_belongs_to_the_original_signed_occurrence() {
    use iroha_data_model::block::execution_output::{
        NetworkExecutionOutputV2, TriggerLifecycleEffectsV1,
    };

    let (source, expected, mut template) = transfer_fee_example();
    let TransactionEntrypoint::External(signed) = source.network_entrypoint_at(1).unwrap() else {
        unreachable!()
    };
    let TransactionEntrypoint::External(first) = source.network_entrypoint_at(0).unwrap() else {
        unreachable!()
    };
    template.schedule.tx_bytes_len = u64::MAX;
    let prepare = |signed: &iroha_data_model::transaction::SignedTransaction, receipt| {
        empty_transfer_success().with_measured_transfer_fee(&source, signed, receipt)
    };
    let actual = prepare(signed, template.clone()).unwrap();
    actual.validate_structure(2, &source).unwrap();
    assert_eq!(
        norito::encode_canonical(&actual).unwrap(),
        norito::encode_canonical(&expected).unwrap()
    );
    let with_trace = |row: &ExecutionOutputV1| {
        ExecutionOutputV1::NetworkWithLifecycle(NetworkExecutionOutputV2 {
            execution: row.network().unwrap().clone(),
            trigger_lifecycle: TriggerLifecycleEffectsV1::Complete {
                effects: Vec::new(),
            },
        })
    };
    let traced = with_trace(&empty_transfer_success())
        .with_measured_transfer_fee(&source, signed, template.clone())
        .unwrap();
    traced.validate_structure(2, &source).unwrap();
    assert_eq!(traced, with_trace(&expected));
    assert!(prepare(first, template.clone()).is_none());
    assert!(prepare(&signed.clone(), template.clone()).is_none());
    let mut wrong_height = template.clone();
    wrong_height.block_height += 1;
    assert!(prepare(signed, wrong_height).is_none());
    assert!(
        expected
            .clone()
            .with_measured_transfer_fee(&source, signed, template.clone())
            .is_none()
    );
    let mut wrong_price = template.clone();
    wrong_price.schedule.per_byte_fee = Quantity::one();
    assert!(prepare(signed, wrong_price).is_none());
    template.fee_amount = Quantity::from(2_u32);
    template.schedule.base_fee = template.fee_amount.clone();
    assert!(
        prepare(signed, template).is_none(),
        "exceeds the signed cap"
    );

    let ExecutionOutputV1::Network(mut received) = actual else {
        unreachable!()
    };
    let mut forged = received.result.nexus_fee_receipt().unwrap().clone();
    forged.schedule.tx_bytes_len += 1;
    received.result.set_nexus_fee_receipt(Some(forged));
    assert!(
        ExecutionOutputV1::Network(received)
            .validate_structure(2, &source)
            .is_err()
    );
}

/// Even a warm transfer must spend the same operations and byte visits under
/// an active meter. One operation short must refuse both constructions.
#[test]
fn transfer_fee_under_encode_pressure_keeps_both_meter_visits() {
    use norito::core::{
        EncodeWorkBudget, EncodeWorkLimits, with_bounded_encode_work, with_cumulative_encode_work,
    };
    let (source, expected, template) = transfer_fee_example();
    let input = source.network_entrypoint_at(1).unwrap();
    let TransactionEntrypoint::External(signed) = input else {
        unreachable!()
    };
    let prepare =
        || empty_transfer_success().with_measured_transfer_fee(&source, signed, template.clone());
    assert_eq!(prepare().as_ref(), Some(&expected));
    let measure = |construct: bool, operations| {
        let mut budget = EncodeWorkBudget::new(usize::MAX, operations);
        let result = with_cumulative_encode_work(&mut budget, || {
            with_bounded_encode_work(
                EncodeWorkLimits {
                    max_frame_bytes: 1 << 20,
                    max_byte_visits: usize::MAX,
                    max_operations: usize::MAX,
                    max_depth: 256,
                },
                || {
                    if construct {
                        return prepare().ok_or(norito::Error::LengthMismatch);
                    }
                    let mut receipt = template.clone();
                    receipt.source_id = *Hash::from(input.hash()).as_ref();
                    let meter = crate::executor::ExecutionFeeInput::new(signed);
                    receipt.schedule.tx_bytes_len = u64::try_from(meter.metered_bytes()?).unwrap();
                    let ExecutionOutputV1::Network(mut row) = empty_transfer_success() else {
                        unreachable!()
                    };
                    row.result.set_nexus_fee_receipt(Some(receipt));
                    let row = ExecutionOutputV1::Network(row);
                    row.validate_structure(2, &source)
                        .map_err(|_| norito::Error::LengthMismatch)?;
                    Ok(row)
                },
            )
        })
        .unwrap();
        (
            result.map_err(|error| format!("{error:?}")),
            operations - budget.remaining_operations(),
            usize::MAX - budget.remaining_byte_visits(),
        )
    };
    let ordinary = measure(false, usize::MAX);
    assert_eq!(ordinary.0.as_ref().unwrap(), &expected);
    assert_eq!(measure(true, usize::MAX), ordinary);
    let short = ordinary.1.checked_sub(1).unwrap();
    let refusal = measure(false, short);
    assert!(refusal.0.is_err());
    assert_eq!(measure(true, short), refusal);
}

/// The first differently sized amount needs a new fee decision. Both width
/// classes must subsequently be paid by runs at their own exact price.
#[test]
fn byte_priced_payments_charge_their_own_encoded_width() {
    let mut bank = Bank::configured(
        400,
        |fees| {
            // A fractional fee stays scalar. Charge one whole unit per byte.
            fees.base_fee = Quantity::zero();
            fees.per_byte_fee = Quantity::one();
        },
        |_, _| {},
    );
    let intent = FeePaymentIntent::authority(
        vec![FeeChargeLimit::new(
            FeeChargeKind::Nexus,
            bank.fee.clone(),
            Quantity::from(65_536_u32),
        )],
        None,
    );
    let inputs = (0..400)
        .map(|index| {
            let amount = if index < 208 { 1_u64 } else { 1_u64 << 32 };
            let transfer = bank.transfer(0, &bank.payees[0], amount);
            bank.sign_with_intent(0, vec![transfer], intent.clone(), |_| {})
        })
        .collect();
    let ranges = bank.compare_with(
        inputs,
        |_| {},
        |block| {
            let charge = |index| {
                let receipt = network_row(block, index)
                    .result
                    .nexus_fee_receipt()
                    .unwrap();
                assert_eq!(
                    receipt.fee_amount,
                    Quantity::from(receipt.schedule.tx_bytes_len)
                );
                receipt.schedule.tx_bytes_len
            };
            assert!(charge(208) > charge(207));
        },
    );
    assert!(ranges.iter().any(|range| range.end == 208));
    assert!(!ranges.iter().any(|range| range.contains(&208)));
    assert!(ranges.iter().any(|range| range.start > 208));
}

/// Replacing the first observation moves the last payer into its slot. The
/// next run uses both signers, with different prices and last-occurrence order.
#[test]
fn replacing_one_payer_preserves_all_other_slots_and_charge_order() {
    let mut bank = Bank::configured(
        400,
        |fees| {
            fees.base_fee = Quantity::zero();
            fees.per_byte_fee = Quantity::one();
        },
        |_, _| {},
    );
    let intent = FeePaymentIntent::authority(
        vec![FeeChargeLimit::new(
            FeeChargeKind::Nexus,
            bank.fee.clone(),
            Quantity::from(65_536_u32),
        )],
        None,
    );
    let inputs = (0..400)
        .map(|index| {
            let payer = if index < 200 {
                index % PAYERS
            } else {
                [0, 3, 1, 3, 2][index % 5]
            };
            let amount = if payer == 0 && index >= 200 {
                32_768_u32
            } else {
                127_u32
            };
            let transfer = bank.transfer(payer, &bank.payees[payer], amount);
            bank.sign_with_intent(payer, vec![transfer], intent.clone(), |_| {})
        })
        .collect();
    let ranges = bank.compare_with(
        inputs,
        |_| {},
        |block| {
            let charge = |i| {
                network_row(block, i)
                    .result
                    .nexus_fee_receipt()
                    .unwrap()
                    .fee_amount
                    .clone()
            };
            assert!(charge(200) > charge(196));
            assert_eq!(charge(200), charge(395));
            assert_eq!(charge(199), charge(398));
        },
    );
    assert!(ranges.iter().any(|range| range.end == 200));
    assert!(!ranges.iter().any(|range| range.contains(&200)));
    assert!(
        ranges
            .iter()
            .any(|range| range.contains(&395) && range.end == 400)
    );
}

#[test]
fn controlled_recipients_and_payers_stay_ordinary() {
    let limit = |bank: &Bank, tx: &mut StateTransaction<'_, '_>| {
        SetAssetHoldingLimit::new(
            bank.payees[0].clone(),
            bank.principal.clone(),
            Some(Quantity::from(1_u64 << 33)),
        )
        .execute(&ALICE_ID, tx)
        .unwrap();
    };
    let closed = |bank: &Bank, tx: &mut StateTransaction<'_, '_>| {
        SetAssetTransferAvailability::new(
            bank.payees[1].clone(),
            bank.principal.clone(),
            0,
            AssetTransferAvailability::Disabled,
            AssetTransferAvailability::Enabled,
            None,
        )
        .execute(&ALICE_ID, tx)
        .unwrap();
    };
    let capped = |bank: &Bank, tx: &mut StateTransaction<'_, '_>| {
        SetAssetTransferControl {
            account_id: bank.payer(2),
            asset_definition_id: bank.principal.clone(),
            limits: vec![AssetTransferLimit {
                window: AssetTransferControlWindow::Week,
                cap_amount: Some(Quantity::from(1_u64 << 34)),
            }],
        }
        .execute(&ALICE_ID, tx)
        .unwrap();
    };
    let cases: [&dyn Fn(&Bank, &mut StateTransaction<'_, '_>); 3] = [&limit, &closed, &capped];
    for setup in cases {
        let mut bank = Bank::configured(500, |_| {}, setup);
        let mut inputs = bank.varied(300);
        // Runs still serve the payments that no control concerns.
        let to = bank.payees[3].clone();
        for index in 0..200 {
            inputs.push(bank.pay([0, 1, 3][index % 3], &to, 1_u32));
        }
        assert!(bank.compare(inputs) > 0);
    }
}

#[test]
fn a_refused_run_leaves_no_trace() {
    let mut bank = Bank::new(400);
    let inputs = bank.varied(400);
    STAGED.set(0);
    REFUSE.set(true);
    let runs = bank.compare(inputs);
    REFUSE.set(false);
    assert!(STAGED.get() > 0, "no child actually reached rollback");
    assert_eq!(runs, 0);
}

/// The state's own lanes, which every payment is routed to, and one more.
fn with_lane(
    state: &State,
    status: crate::governance::manifest::LaneManifestStatus,
) -> std::sync::Arc<crate::governance::manifest::LaneManifestRegistry> {
    let mut statuses: std::collections::BTreeMap<_, _> = state
        .lane_manifests
        .read()
        .statuses()
        .into_iter()
        .map(|known| (known.lane, known))
        .collect();
    assert!(!statuses.is_empty(), "payments need their own ready lane");
    assert!(statuses.insert(status.lane, status).is_none());
    std::sync::Arc::new(crate::governance::manifest::LaneManifestRegistry::from_statuses(statuses))
}

/// Ordinary admission charges each transaction for a projection of the lanes'
/// privacy commitments, so such a block never executes a run.
#[test]
fn lanes_with_privacy_commitments_execute_every_payment_ordinarily() {
    use crate::governance::manifest::LaneManifestStatus;
    use iroha_crypto::privacy::{LaneCommitmentId, LanePrivacyCommitment, MerkleCommitment};
    use iroha_model_base::topology::{DataSpaceId, LaneId};
    let mut bank = Bank::new(400);
    let commitment = LanePrivacyCommitment::merkle(
        LaneCommitmentId::new(1),
        MerkleCommitment::from_root_bytes([1; 32], 8),
    );
    for (commitments, expected) in [(vec![], after_growth(400)), (vec![commitment], 0)] {
        let lane = LaneId::new(7);
        bank.lanes = Some(with_lane(
            &bank.state,
            LaneManifestStatus {
                lane,
                alias: "private".to_owned(),
                dataspace: DataSpaceId::new(99),
                visibility: iroha_data_model::nexus::LaneVisibility::default(),
                storage: iroha_data_model::nexus::LaneStorageProfile::CommitmentOnly,
                governance: None,
                manifest_path: None,
                governance_rules: None,
                privacy_commitments: commitments,
            },
        ));
        let inputs = bank.varied(400);
        assert_eq!(bank.compare(inputs), expected);
    }
}

#[test]
fn blocks_without_repeated_payers_keep_the_ordinary_windows() {
    let mut bank = Bank::new(200);
    let log = || -> InstructionBox { Log::new(Level::INFO, "no payment".to_owned()).into() };
    let inputs = (0..200)
        .map(|index| bank.sign(index % PAYERS, vec![log()], |_| {}))
        .collect();
    assert_eq!(bank.compare(inputs), 0);
}

/// Each stored rule that reads an amount, a balance or a holder must end the
/// answer that covers every later payment.
#[test]
fn amount_rules_and_missing_holders_end_later_payments() {
    use crate::smartcontracts::isi::asset::isi::{
        admits_later_payments, credits_ignore_amounts, debits_ignore_amounts,
    };
    let bank = Bank::new(64);
    let (mut block, _recording) = output_fixture_setup(&bank.state);
    let mut check = |edit: &dyn Fn(&mut StateTransaction<'_, '_>), payee: &AccountId| {
        let mut tx = block.transaction_for_callback_testing();
        edit(&mut tx);
        let id = |asset: &AssetDefinitionId, account: &AccountId| {
            AssetId::of(asset.clone(), account.clone())
        };
        let source = id(&bank.principal, &bank.payer(0));
        let fee = id(&bank.fee, &bank.payer(0));
        let destination = id(&bank.principal, payee);
        let debits = debits_ignore_amounts(&tx, &source, &fee);
        let credits = credits_ignore_amounts(&tx, &destination);
        let pair = admits_later_payments(&mut tx, &source, &destination);
        (debits, credits, debits && credits && pair)
    };
    let payee = &bank.payees[0];
    assert_eq!(check(&|_| {}, payee), (true, true, true));
    let unknown = AccountId::new(key("unknown", 0).public_key().clone());
    assert_eq!(check(&|_| {}, &unknown), (true, false, false));
    let limit = |tx: &mut StateTransaction<'_, '_>| {
        SetAssetHoldingLimit::new(
            payee.clone(),
            bank.principal.clone(),
            Some(Quantity::from(1_u64 << 33)),
        )
        .execute(&ALICE_ID, tx)
        .unwrap();
    };
    assert_eq!(check(&limit, payee), (true, false, false));
    assert_eq!(check(&limit, &bank.payees[1]), (true, true, true));
    // Each side answers for its own account only, and either one is enough.
    for (account, debits) in [(bank.payer(0), false), (payee.clone(), true)] {
        let control = |tx: &mut StateTransaction<'_, '_>| {
            SetAssetTransferControl {
                account_id: account.clone(),
                asset_definition_id: bank.principal.clone(),
                limits: vec![AssetTransferLimit {
                    window: AssetTransferControlWindow::Week,
                    cap_amount: Some(Quantity::from(1_u64 << 34)),
                }],
            }
            .execute(&ALICE_ID, tx)
            .unwrap();
        };
        assert_eq!(check(&control, payee), (debits, !debits, false));
    }
}

/// Another local user of the policy pool must never decide a payment. The
/// ordinary path already finished its own reads when the audit starts.
#[test]
fn audit_needs_no_policy_capacity() {
    let mut bank = Bank::configured(
        500,
        |_| {},
        |bank, tx| {
            for account in [bank.payer(2), bank.payees[1].clone()] {
                SetAssetTransferControl {
                    account_id: account,
                    asset_definition_id: bank.principal.clone(),
                    limits: vec![AssetTransferLimit {
                        window: AssetTransferControlWindow::Week,
                        cap_amount: Some(Quantity::from(1_u64 << 40)),
                    }],
                }
                .execute(&ALICE_ID, tx)
                .unwrap();
            }
        },
    );
    let mut inputs = bank.varied(300);
    let to = bank.payees[3].clone();
    for index in 0..200 {
        inputs.push(bank.pay([0, 1, 3][index % 3], &to, 1_u32));
    }
    STARVE.set(true);
    let done = bank.compare(inputs);
    STARVE.set(false);
    assert!(done > 0);
}

/// Flat fees remove the price-width guard. With only the narrow instruction's
/// exact byte allowance, a wider amount in the suffix must still be refused.
#[test]
fn a_flat_fee_does_not_hide_the_signed_instruction_byte_limit() {
    use norito::codec::Encode as _;

    let principal = AssetDefinitionId::derive_from_components(
        DomainId::try_new("paymentrun", "universal").unwrap(),
        "principal".parse().unwrap(),
    );
    let payer = AccountId::new(key("payer", 0).public_key().clone());
    let to = AccountId::new(key("payee", 0).public_key().clone());
    let narrow: InstructionBox =
        Transfer::asset_quantity(AssetId::of(principal, payer), 1_u32, to.clone()).into();
    let bytes = u64::try_from(narrow.encode().len()).unwrap();
    let mut bank = Bank::with_pipeline(
        192,
        |policy| policy.overlay_max_bytes = bytes,
        |_| {},
        |_, _| {},
    );
    let wide = bank.transfer(0, &to, 1_u64 << 32);
    assert!(wide.encode().len() > narrow.encode().len());
    let mut inputs = bank.repeated(110);
    inputs.push(bank.sign(0, vec![wide], |_| {}));
    inputs.extend(bank.repeated(81));
    let ranges = bank.compare_with(
        inputs,
        |_| {},
        |block| {
            assert!(network_row(block, 109).result.is_ok());
            let result = &network_row(block, 110).result;
            assert!(result.is_err());
            assert!(result.nexus_fee_receipt().is_none());
            assert!(network_row(block, 111).result.is_ok());
            assert_eq!(block.fastpq_transcripts.len(), 191);
        },
    );
    assert!(ranges.is_empty());
}

/// Simulate two nodes with different worker counts on exactly the same signed
/// carrier. Neither execution uses the scalar reference's decoder meter, and
/// only the parallel one executes the late payer ahead of its turn.
#[test]
fn unmetered_one_worker_and_three_workers_publish_identical_results() {
    let _guard = crate::status::operator_status_test_guard();
    let mut bank = Bank::with_newcomers(192, 1, true, FUNDS, |_| {});
    let mut inputs = bank.varied(192);
    let to = bank.payees[0].clone();
    for late in [150, 180] {
        inputs[late] = bank.pay(PAYERS, &to, 5_u32);
    }
    let source = carrier(&bank.state, inputs);
    RUNS.set(0);
    AHEAD.set(0);
    let parallel = bank.outcome(&source, &|_| {}, &|_| {});
    assert!(RUNS.get() > 0);
    assert_eq!(AHEAD.take(), 1);
    bank.state
        .edit_pipeline_for_testing(|pipeline| pipeline.workers = 1);
    assert!(bank.state.pipeline_parallelism().pool().is_none());
    RUNS.set(0);
    let single = bank.outcome(&source, &|_| {}, &|_| {});
    assert_eq!(RUNS.get(), 0);
    assert_eq!(AHEAD.get(), 0);
    assert!(
        parallel == single,
        "worker count changed the payment result"
    );
}

/// Two matching terms have separate signed routing capabilities. Check the
/// accelerated predicate against the ordinary route owner for both inputs.
#[test]
fn physical_grant_is_bound_to_the_exact_signed_input_and_native_route() {
    let mut bank = Bank::new(64);
    let inputs = bank.repeated(2);
    let source = carrier(&bank.state, inputs);
    let (mut block, _recording) = recorded_network_block(&bank.state, &source);
    let (native, capability) = block
        .network_policy_routes
        .as_ref()
        .unwrap()
        .get(&source, 0)
        .unwrap();
    let physical = capability.physical().unwrap();
    let mut wrong = native;
    wrong.lane_id = iroha_model_base::topology::LaneId::new(7);
    let tx = block.transaction();
    for index in 0..2 {
        let Some(TransactionEntrypoint::External(signed)) = source.network_entrypoint_at(index)
        else {
            unreachable!()
        };
        for route in [native, wrong] {
            let ordinary = capability
                .for_signed(signed, &tx, route)
                .is_ok_and(|actual| actual == physical);
            assert_eq!(ordinary, index == 0 && route == native);
            assert_eq!(capability.grants(signed, route, physical), ordinary);
        }
    }
}

/// An authorized sponsored transfer spends the vault's only block credit.
/// The next identical intent must fail and subsequent ordinary debits must
/// resume against the payer, with the actual post-sponsor fee supply.
#[test]
fn sponsored_transfer_spends_the_original_vault_budget_only_once() {
    use iroha_data_model::nexus::{
        FeeSponsorAssetBudget, FeeSponsorEligibility, FeeSponsorEnrollment,
        FeeSponsorEnrollmentKey, FeeSponsorNativeInstructionSelector, FeeSponsorProgram,
        FeeSponsorProgramId, FeeSponsorProgramLifecycle, FeeSponsorProgramRevision,
        FeeSponsorProgramRevisionKey, FeeSponsorRule, FeeSponsorRuleEffect, FeeSponsorRuleSelector,
        FeeSponsorVault, FeeSponsorVaultKey,
    };
    use iroha_test_samples::BOB_ID;

    let program_id = FeeSponsorProgramId::new(BOB_ID.clone(), "payments".parse().unwrap());
    let mut bank = Bank::configured(
        400,
        |fees| fees.sponsor_vault_custody_account_id = BOB_ID.clone(),
        |bank, tx| {
            Mint::asset_quantity(10_u32, AssetId::of(bank.fee.clone(), BOB_ID.clone()))
                .execute(&ALICE_ID, tx)
                .unwrap();
            let transfer = bank.transfer(0, &bank.payees[0], 1_u32);
            let wire_id = iroha_data_model::isi::instruction_wire_id(&transfer)
                .unwrap()
                .to_owned();
            let mut program = FeeSponsorProgram::new(program_id.clone(), BOB_ID.clone());
            program.lifecycle = FeeSponsorProgramLifecycle::Active;
            program.active_revision = Some(1);
            tx.world
                .fee_sponsor_programs
                .insert(program_id.clone(), program);
            tx.world.fee_sponsor_program_revisions.insert(
                FeeSponsorProgramRevisionKey::new(program_id.clone(), 1),
                FeeSponsorProgramRevision {
                    program_id: program_id.clone(),
                    revision: 1,
                    eligibility: FeeSponsorEligibility::EnrolledOnly,
                    rules: vec![FeeSponsorRule {
                        id: "allow_transfer".parse().unwrap(),
                        effect: FeeSponsorRuleEffect::Allow,
                        selectors: vec![FeeSponsorRuleSelector::NativeInstruction(
                            FeeSponsorNativeInstructionSelector {
                                wire_id,
                                asset_definition_id: Some(bank.principal.clone()),
                            },
                        )],
                    }],
                    asset_budgets: vec![FeeSponsorAssetBudget {
                        asset_definition_id: bank.fee.clone(),
                        per_transaction: Quantity::one(),
                        per_block: Quantity::one(),
                        per_program_epoch: Quantity::from(10_u32),
                        per_beneficiary_epoch: Quantity::from(10_u32),
                        reserve_floor: Quantity::zero(),
                        epoch_length_blocks: NonZeroU64::MIN,
                    }],
                },
            );
            let key = FeeSponsorEnrollmentKey {
                program_id: program_id.clone(),
                beneficiary: bank.payer(0),
            };
            tx.world.fee_sponsor_enrollments.insert(
                key.clone(),
                FeeSponsorEnrollment {
                    key,
                    enrolled_at_height: 1,
                },
            );
            let key = FeeSponsorVaultKey {
                program_id: program_id.clone(),
                asset_definition_id: bank.fee.clone(),
            };
            tx.world.fee_sponsor_vaults.insert(
                key.clone(),
                FeeSponsorVault {
                    key,
                    balance: Quantity::from(10_u32),
                },
            );
        },
    );
    let intent = FeePaymentIntent::sponsor(
        program_id.clone(),
        1,
        payment(&bank.fee).charge_limits().to_vec(),
        None,
    );
    let mut inputs = bank.repeated(200);
    for _ in 0..2 {
        let transfer = bank.transfer(0, &bank.payees[0], 1_u32);
        inputs.push(bank.sign_with_intent(0, vec![transfer], intent.clone(), |_| {}));
    }
    inputs.extend(bank.repeated(198));
    let ranges = bank.compare_with(
        inputs,
        |_| {},
        |block| {
            let paid = &network_row(block, 200).result;
            assert!(paid.is_ok());
            assert_eq!(
                paid.nexus_fee_receipt().unwrap().debit_source,
                FeeDebitSource::SponsorProgram(program_id.clone())
            );
            let denied = &network_row(block, 201).result;
            assert!(denied.is_err());
            assert!(denied.nexus_fee_receipt().is_none());
            let key = FeeSponsorVaultKey {
                program_id: program_id.clone(),
                asset_definition_id: bank.fee.clone(),
            };
            assert_eq!(
                block.world.fee_sponsor_vaults.get(&key).unwrap().balance,
                Quantity::from(9_u32)
            );
            let payer = AssetId::of(bank.fee.clone(), bank.payer(0));
            assert_eq!(
                block.world.assets().get(&payer).unwrap().0,
                Quantity::from(FUNDS - 398)
            );
        },
    );
    assert!(ranges.iter().any(|range| range.end == 200));
    assert!(ranges.iter().any(|range| range.start > 201));
}

/// The original payment pattern must reject a private fee balance even when
/// the principal is global and every account and amount is unchanged.
#[test]
fn a_data_space_fee_burn_is_never_a_global_payment_pattern() {
    use crate::state::fastpq_quantity_capture::ordered::run::ObservedPayment;

    let _guard = crate::status::operator_status_test_guard();
    let mut bank = Bank::new(64);
    let inputs = bank.repeated(1);
    let source = carrier(&bank.state, inputs);
    let call = Hash::from(
        source
            .network_entrypoint_at(0)
            .unwrap()
            .execution_call_hash(),
    );
    let (mut block, _recording) = recorded_network_block(&bank.state, &source);
    execute(&mut block, &source).unwrap();
    // Reuse the genuine tape and journal only in a disposable observation.
    let mut tx = block.transaction();
    tx.pending_fastpq_quantity_candidate = std::mem::take(tx.block_fastpq_quantity_candidate);
    assert!(ObservedPayment::from_pending(&tx, &call).is_some());
    tx.pending_fastpq_quantity_candidate
        .substitute_payment_fee_scope_for_test(iroha_model_base::topology::DataSpaceId::new(7));
    assert!(ObservedPayment::from_pending(&tx, &call).is_none());
}

/// A direct grant and a role authorize their exact delegates, but cannot
/// substitute the delegate's balance or authorize another signer.
#[test]
fn delegated_and_unauthorized_transfers_split_owner_payments() {
    use iroha_data_model::{
        permission::Permission,
        role::{Role, RoleId},
    };
    use iroha_executor_data_model::permission::asset::CanTransferAssetWithDefinition;

    let mut bank = Bank::configured(
        400,
        |_| {},
        |bank, tx| {
            let direct = Permission::from(CanTransferAsset {
                asset: AssetId::of(bank.principal.clone(), bank.payer(1)),
            });
            tx.world
                .account_permissions
                .insert(bank.payer(0), std::collections::BTreeSet::from([direct]));
            let delegate = bank.payer(2);
            let id: RoleId = "payment_delegate".parse().unwrap();
            let role = Role::new(id.clone(), delegate.clone())
                .add_permission(Permission::from(CanTransferAssetWithDefinition {
                    asset_definition: bank.principal.clone(),
                }))
                .build(&delegate);
            tx.world.roles.insert(id.clone(), role);
            tx.world
                .account_roles
                .insert(crate::role::RoleIdWithOwner::new(delegate, id), ());
        },
    );
    let mut inputs = bank.repeated(200);
    let transfer = bank.transfer(1, &bank.payees[0], 7_u32);
    for signer in [0, 2, 3] {
        inputs.push(bank.sign(signer, vec![transfer.clone()], |_| {}));
    }
    inputs.extend(bank.repeated(197));
    let ranges = bank.compare_with(
        inputs,
        |_| {},
        |block| {
            assert!(network_row(block, 200).result.is_ok());
            assert!(network_row(block, 201).result.is_ok());
            assert!(network_row(block, 202).result.is_err());
            let asset = AssetId::of(bank.principal.clone(), bank.payer(1));
            assert_eq!(
                block.world.assets().get(&asset).unwrap().0,
                Quantity::from(FUNDS - 14)
            );
        },
    );
    assert!(ranges.iter().any(|range| range.end == 200));
    assert!(ranges.iter().any(|range| range.start > 202));
}

/// The account's direct-signing prohibition and an absent sponsor program
/// both outrank a prior payer observation. Neither can charge that payer.
#[test]
fn multisig_marker_and_missing_sponsor_preserve_admission_refusals() {
    use iroha_data_model::nexus::FeeSponsorProgramId;

    let mut bank = Bank::configured(
        400,
        |_| {},
        |bank, tx| {
            // Direct-signing admission reads presence only, as in tx's stateful test.
            let key =
                crate::smartcontracts::isi::multisig::multisig_account_state_key(&bank.payer(1));
            tx.world.smart_contract_state.insert(key, vec![1]);
        },
    );
    let mut inputs = bank.repeated(200);
    let sponsor = FeePaymentIntent::sponsor(
        FeeSponsorProgramId::new(bank.payer(2), "absent".parse().unwrap()),
        1,
        payment(&bank.fee).charge_limits().to_vec(),
        None,
    );
    inputs.push(bank.sign_with_intent(
        0,
        vec![bank.transfer(0, &bank.payees[0], 1_u32)],
        sponsor,
        |_| {},
    ));
    let to = bank.payees[0].clone();
    inputs.push(bank.pay(1, &to, 1_u32));
    inputs.extend(bank.repeated(198));
    let ranges = bank.compare_with(
        inputs,
        |_| {},
        |block| {
            for index in [200, 201] {
                let result = &network_row(block, index).result;
                assert!(result.is_err());
                assert!(result.nexus_fee_receipt().is_none());
            }
            assert_eq!(block.fastpq_transcripts.len(), 398);
        },
    );
    assert!(ranges.iter().any(|range| range.end == 200));
    assert!(ranges.iter().any(|range| range.start > 201));
}

/// A claim by an exempt authority changes the fee supply without paying a
/// fee. The surrounding transfers must each pay against the correct supply.
#[test]
fn exempt_claim_resets_the_projected_fee_supply() {
    use iroha_model_base::metadata::Metadata;

    let mut bank = Bank::configured(
        400,
        |fees| {
            fees.successful_claim_fee_exempt_authorities
                .try_insert(ALICE_ID.clone())
                .unwrap();
        },
        |_, _| {},
    );
    let mut inputs = bank.repeated(200);
    let mut metadata = Metadata::default();
    metadata.insert(
        "sora_v2_claim_tx_hash".parse().unwrap(),
        Json::new("ab".repeat(32)),
    );
    metadata.insert(
        "sora_nexus_claim_recipient".parse().unwrap(),
        Json::new(ALICE_ID.to_string()),
    );
    let mut builder =
        TransactionBuilder::new(bank.state.network_id, ALICE_ID.clone(), payment(&bank.fee));
    builder.set_creation_time(output_fixture_input_time(&bank.state));
    let claim = builder
        .with_metadata(metadata)
        .with_instructions([Mint::asset_quantity(
            1_u32,
            AssetId::of(bank.fee.clone(), ALICE_ID.clone()),
        )])
        .sign(ALICE_KEYPAIR.private_key());
    inputs.push(TransactionEntrypoint::External(claim));
    inputs.extend(bank.repeated(199));
    let ranges = bank.compare_with(
        inputs,
        |_| {},
        |block| {
            let result = &network_row(block, 200).result;
            assert!(result.is_ok());
            assert!(result.nexus_fee_receipt().is_none());
            assert!(network_row(block, 199).result.nexus_fee_receipt().is_some());
            assert!(network_row(block, 201).result.nexus_fee_receipt().is_some());
            assert_eq!(balance(block, &bank.fee), Quantity::from(11_u32));
        },
    );
    assert!(ranges.iter().any(|range| range.end == 200));
    assert!(ranges.iter().any(|range| range.start > 200));
}

/// The cached recipient becomes controlled in the middle of the carrier.
/// Only the next two credits fit, and removing the limit must reopen it.
#[test]
fn changing_a_holding_limit_invalidates_the_recipient_decision() {
    let mut bank = Bank::new(400);
    let mut inputs = bank.repeated(200);
    let limit =
        |cap| SetAssetHoldingLimit::new(bank.payees[0].clone(), bank.principal.clone(), cap);
    let set = input(
        &bank.state,
        vec![limit(Some(Quantity::from(203_u32))).into()],
        payment(&bank.fee),
        false,
    );
    let clear = input(
        &bank.state,
        vec![limit(None).into()],
        payment(&bank.fee),
        false,
    );
    inputs.push(set);
    inputs.extend(bank.repeated(40));
    inputs.push(clear);
    inputs.extend(bank.repeated(158));
    let ranges = bank.compare_with(
        inputs,
        |_| {},
        |block| {
            for index in [200, 201, 202, 241, 242] {
                assert!(network_row(block, index).result.is_ok(), "row {index}");
            }
            for index in 203..241 {
                assert!(network_row(block, index).result.is_err(), "row {index}");
            }
        },
    );
    assert!(ranges.iter().any(|range| range.end == 200));
    assert!(
        ranges
            .iter()
            .all(|range| range.end <= 200 || range.start > 241)
    );
    assert!(ranges.iter().any(|range| range.start > 241));
}

/// A new limit that leaves room for another run must still stop that run.
/// No payment is rejected between the change and the next attempt at a run.
#[test]
fn a_new_holding_limit_forgets_every_credit_proof() {
    let mut bank = Bank::new(400);
    let mut inputs = bank.repeated(200);
    let cap = Some(Quantity::from(301_u32));
    let limit = SetAssetHoldingLimit::new(bank.payees[0].clone(), bank.principal.clone(), cap);
    inputs.push(input(
        &bank.state,
        vec![limit.into()],
        payment(&bank.fee),
        false,
    ));
    inputs.extend(bank.repeated(199));
    let ranges = bank.compare_with(
        inputs,
        |_| {},
        |block| {
            assert!(network_row(block, 300).result.is_ok());
            assert!(network_row(block, 301).result.is_err());
        },
    );
    assert!(ranges.iter().any(|range| range.end == 200));
    assert!(ranges.iter().all(|range| range.end <= 200));
}

/// This recipient can receive two units before its UID ceiling binds. A
/// one-unit probe at the start must never authorize the third credit.
#[test]
fn a_uid_holding_limit_observes_every_intermediate_credit() {
    use crate::state::asset_uid;
    use iroha_data_model::asset::uid::{
        AssetUidBindingV1, AssetUidDailyWindowV1, AssetUidPolicyV1,
    };

    let mut bank = Bank::configured(
        400,
        |_| {},
        |bank, tx| {
            let account = bank.payees[1].clone();
            let binding = AssetUidBindingV1 {
                asset_definition_id: bank.principal.clone(),
                account_id: account.clone(),
                uid: [7; 32],
            };
            let policy = AssetUidPolicyV1 {
                asset_definition_id: bank.principal.clone(),
                uid: binding.uid,
                revision: 1,
                accounts: std::collections::BTreeSet::from([account.clone()]),
                holding_limit: Some(3_u32.into()),
                daily_window: AssetUidDailyWindowV1::UtcDay,
                daily_spend_limit: None,
                daily_outgoing_limit: None,
            };
            tx.world.smart_contract_state.insert(
                asset_uid::binding_key(&bank.principal, &account),
                asset_uid::encode(&binding).unwrap(),
            );
            tx.world.smart_contract_state.insert(
                asset_uid::policy_key(&bank.principal, &policy.uid),
                asset_uid::encode(&policy).unwrap(),
            );
        },
    );
    let mut inputs = bank.repeated(200);
    let to = bank.payees[1].clone();
    inputs.extend((0..40).map(|_| bank.pay(0, &to, 1_u32)));
    inputs.extend(bank.repeated(160));
    let ranges = bank.compare_with(
        inputs,
        |_| {},
        |block| {
            assert!(network_row(block, 201).result.is_ok());
            assert!(network_row(block, 202).result.is_err());
            let id = AssetId::of(bank.principal.clone(), to.clone());
            assert_eq!(
                block.world.assets().get(&id).unwrap().0,
                Quantity::from(3_u32)
            );
        },
    );
    assert!(ranges.iter().any(|range| range.end == 200));
    assert!(
        ranges
            .iter()
            .all(|range| range.end <= 200 || range.start >= 240)
    );
    assert!(ranges.iter().any(|range| range.start >= 240));
}

/// A missing domain alias and a wallet with no supporting retail registry
/// must each reach their original refusal after an unrestricted recipient.
#[test]
fn issuer_binding_and_retail_enrollment_are_recipient_specific() {
    use iroha_data_model::{
        asset::{
            ASSET_ISSUER_USAGE_POLICY_METADATA_KEY, AssetIssuerUsagePolicyV1, AssetSubjectBindingV1,
        },
        validation_fee::RetailFeeAccountStateV1,
    };

    let mut bank = Bank::configured(
        400,
        |_| {},
        |bank, tx| {
            let mut issuer = AssetIssuerUsagePolicyV1::default();
            issuer.subject_bindings.insert(
                bank.payees[1].clone(),
                AssetSubjectBindingV1 {
                    allowed_domains: std::collections::BTreeSet::from([DomainId::try_new(
                        "paymentrun",
                        "universal",
                    )
                    .unwrap()]),
                    ..AssetSubjectBindingV1::default()
                },
            );
            tx.world
                .asset_definition_metadata_mut(&bank.principal)
                .unwrap()
                .metadata_mut()
                .insert(
                    ASSET_ISSUER_USAGE_POLICY_METADATA_KEY.parse().unwrap(),
                    Json::new(issuer),
                );
            let wallet =
                RetailFeeAccountStateV1::enroll(bank.payees[2].clone(), 1_793_451_600_000, 1_000)
                    .unwrap();
            crate::retail_fee::test_support::seed_account(&mut tx.world, &wallet).unwrap();
        },
    );
    let mut inputs = bank.repeated(200);
    for index in [1, 2] {
        let to = bank.payees[index].clone();
        inputs.push(bank.pay(0, &to, 1_u32));
    }
    inputs.extend(bank.repeated(198));
    let ranges = bank.compare_with(
        inputs,
        |_| {},
        |block| {
            assert!(network_row(block, 200).result.is_err());
            assert!(network_row(block, 201).result.is_err());
            assert_eq!(block.fastpq_transcripts.len(), 398);
        },
    );
    assert!(ranges.iter().any(|range| range.end == 200));
    assert!(ranges.iter().any(|range| range.start > 201));
}

/// A live filter which matches only a later recipient must suppress even
/// otherwise eligible runs. The callback writes an observable account key.
#[test]
fn data_trigger_matches_only_a_later_payment() {
    use iroha_data_model::events::data::prelude::{
        AssetEventFilter, AssetEventSet, DataEventFilter,
    };

    let mut bank = Bank::configured(
        192,
        |_| {},
        |bank, tx| {
            // The filter watches another account's asset.
            tx.world.add_account_permission(
                &ALICE_ID,
                iroha_executor_data_model::permission::trigger::CanRegisterGlobalDataTrigger {
                    authority: ALICE_ID.clone(),
                }
                .into(),
            );
            let target = AssetId::of(bank.principal.clone(), bank.payees[1].clone());
            let filter = AssetEventFilter::new()
                .for_asset(target)
                .for_events(AssetEventSet::Added);
            let write = SetKeyValue::account(
                ALICE_ID.clone(),
                "payment_seen".parse().unwrap(),
                Json::new(1_u32),
            );
            let action = Action::new(
                vec![InstructionBox::from(write)],
                Repeats::Indefinitely,
                ALICE_ID.clone(),
                DataEventFilter::Asset(filter),
            )
            .unwrap();
            Register::trigger(Trigger::new("observe_payment".parse().unwrap(), action))
                .execute(&ALICE_ID, tx)
                .unwrap();
        },
    );
    let mut inputs = bank.repeated(110);
    let to = bank.payees[1].clone();
    inputs.push(bank.pay(0, &to, 1_u32));
    inputs.extend(bank.repeated(81));
    let ranges = bank.compare_with(
        inputs,
        |_| {},
        |block| {
            assert!(network_row(block, 110).result.is_ok());
            assert!(
                block
                    .world
                    .account(&ALICE_ID)
                    .unwrap()
                    .metadata()
                    .get("payment_seen")
                    .is_some()
            );
            assert_eq!(block.fastpq_transcripts.len(), 192);
        },
    );
    assert!(ranges.is_empty());
}

/// A one-unit change at the last payment must change only that payment.
/// Include the first controller record in the baseline rather than guessing
/// whether the applying selection charges it. A payer whose only payment is
/// the last one executes it ahead of its turn, where it fits either limit.
#[test]
fn gas_limit_at_the_last_run_payment_preserves_the_scalar_frontier() {
    for late in [false, true] {
        let mut bank = Bank::with_newcomers(400, 1, true, FUNDS, |_| {});
        let to = bank.payees[0].clone();
        let mut inputs = bank.repeated(399);
        inputs.push(bank.pay(if late { PAYERS } else { 0 }, &to, 1_u32));
        let exact = {
            let _guard = crate::status::operator_status_test_guard();
            let source = carrier(&bank.state, inputs.clone());
            norito::core::with_decode_limits_scope(
                norito::core::DecodeLimits::new(
                    usize::MAX,
                    usize::MAX,
                    usize::MAX,
                    usize::MAX,
                    256,
                ),
                || bank.outcome(&source, &|_| {}, &|_| {}).gas,
            )
        };
        assert!(exact > 0);
        for short in [false, true] {
            AHEAD.set(0);
            let ranges = bank.compare_with(
                inputs.clone(),
                |block| {
                    block.gas_limit_per_block = exact - u64::from(short);
                },
                |block| {
                    assert!(network_row(block, 398).result.is_ok());
                    assert_eq!(network_row(block, 399).result.is_err(), short);
                    assert!(block.gas_used_in_block <= block.gas_limit_per_block);
                    assert_eq!(
                        block.fastpq_transcripts.len(),
                        if short { 399 } else { 400 }
                    );
                },
            );
            assert_eq!(AHEAD.get(), usize::from(late));
            assert!(
                ranges
                    .iter()
                    .any(|range| range.end == if short { 399 } else { 400 })
            );
        }
    }
}

/// The last row needs its exact receipt bytes plus the still-reserved Time
/// terminal. When one byte is missing, the speculative run must release its
/// entire budget and ordinary execution must roll back the unpaid transfer.
#[test]
fn output_limit_at_the_last_run_payment_preserves_unspent_terminals() {
    let mut bank = Bank::new(400);
    let inputs = bank.repeated(400);
    let (mut policy, exact) = {
        let _guard = crate::status::operator_status_test_guard();
        let source = carrier(&bank.state, inputs.clone());
        let (mut block, _recording) = recorded_network_block(&bank.state, &source);
        execute(&mut block, &source).unwrap();
        let frozen = block.frozen_output_capacity().unwrap();
        let envelope = frozen
            .terminals
            .envelope(frozen.pipeline_candidates, frozen.time_invocations);
        let time = envelope.terminal_bytes[2] * u64::from(frozen.time_invocations);
        assert!(time > 0);
        (frozen.policy, retained(&block).row_bytes + time)
    };
    for short in [false, true] {
        policy.max_total_output_bytes = exact - u64::from(short);
        policy.validate().unwrap();
        {
            let mut parameters =
                crate::state::parameter_cell_block_for_testing(&bank.state.world).unwrap();
            crate::state::set_parameter_cell_for_testing(
                &mut parameters,
                Parameter::Block(BlockParameter::ExecutionOutput(policy)),
                bank.state
                    .world
                    .sccp_committee_generations
                    .allocation_budget(),
            )
            .unwrap();
            parameters.commit();
        }
        let ranges = bank.compare_with(
            inputs.clone(),
            |_| {},
            |block| {
                assert!(network_row(block, 398).result.is_ok());
                assert_eq!(retained(block).rows[399].is_output_limit_rejection(), short);
                assert_eq!(
                    network_row(block, 399).result.nexus_fee_receipt().is_none(),
                    short
                );
                assert_eq!(
                    block.fastpq_transcripts.len(),
                    if short { 399 } else { 400 }
                );
            },
        );
        assert!(!ranges.is_empty());
        assert_eq!(ranges.iter().any(|range| range.contains(&399)), !short);
    }
}

/// A three-transfer invocation exceeds the committed intrinsic limit. No
/// partially retained business transcript may leak across the rejected row.
#[test]
fn intrinsic_source_refusal_splits_two_successful_runs() {
    let mut bank = Bank::new(400);
    {
        let mut parameters =
            crate::state::parameter_cell_block_for_testing(&bank.state.world).unwrap();
        let previous = parameters.get().block().fastpq_source();
        let mut intrinsic = previous.intrinsic;
        intrinsic.max_transcripts = 1;
        // Two effects are required to archive an ordinary transfer and burn.
        intrinsic.max_deltas = 2;
        let profile = iroha_data_model::parameter::FastpqSourcePolicyV1::from_sizing(
            parameters.get().block().execution_output(),
            intrinsic,
            previous.mandatory,
            400,
        )
        .unwrap();
        crate::state::set_parameter_cell_for_testing(
            &mut parameters,
            Parameter::Block(BlockParameter::FastpqSource(profile)),
            bank.state
                .world
                .sccp_committee_generations
                .allocation_budget(),
        )
        .unwrap();
        parameters.commit();
    }
    let mut inputs = bank.repeated(200);
    let transfer = bank.transfer(0, &bank.payees[0], 1_u32);
    let rejected = bank.sign(0, vec![transfer; 3], |_| {});
    let call = Hash::from(rejected.execution_call_hash());
    inputs.push(rejected);
    inputs.extend(bank.repeated(199));
    let ranges = bank.compare_with(
        inputs,
        |_| {},
        |block| {
            let result = &network_row(block, 200).result;
            assert!(matches!(result.as_ref(),
                Err(iroha_data_model::transaction::error::TransactionRejectionReason::Validation(
                    iroha_data_model::ValidationFail::NotPermitted(reason)
                )) if reason == crate::fastpq::source_reservation::admission::SOURCE_INTRINSIC_REJECTION
            ));
            assert!(result.nexus_fee_receipt().is_some());
            assert!(!block.fastpq_transcripts.contains_key(&call));
            assert_eq!(block.fastpq_transcripts.len(), 399);
        },
    );
    assert!(ranges.iter().any(|range| range.end == 200));
    assert!(ranges.iter().any(|range| range.start > 200));
}

/// The block may already hold a row under a later call. Its transcript alone,
/// or its capture alone, keeps that payment out of every run.
#[test]
fn a_call_with_an_earlier_row_never_joins_a_run() {
    use iroha_model_base::topology::{DataSpaceId, LaneId};

    let mut bank = Bank::new(400);
    let inputs = bank.repeated(400);
    // Input 128 grows the evidence tables, and the run after it reaches 200.
    let held = 200;
    let call = Hash::from(inputs[held].execution_call_hash());
    for captured in [false, true] {
        let ranges = bank.compare_with(
            inputs.clone(),
            |block| {
                if captured {
                    let (lane, dataspace) = (LaneId::SINGLE, DataSpaceId::UNIVERSAL);
                    let context = block.fastpq_source_context.as_ref().unwrap();
                    let source = context
                        .capture_transcript(Some(call), call, Some(lane), Some(dataspace), 0)
                        .unwrap();
                    block.fastpq_source_captures.record(Ok(source));
                } else {
                    block.fastpq_transcripts.insert(call, Vec::new());
                }
            },
            |block| {
                assert!(network_row(block, held).result.is_ok());
                assert_eq!(block.fastpq_transcripts[&call].len(), 1);
                assert_eq!(block.fastpq_transcripts.len(), 400);
            },
        );
        assert!(!ranges.iter().any(|range| range.contains(&held)));
        assert!(ranges.iter().any(|range| range.start > held));
    }
}

/// The fixture reserves 400 Network entries and one Time entry. Fill the
/// first disposable child to 400, so it can retain just one real payment
/// before the next exhausts the quota. All original inputs must then fit.
#[test]
fn aggregate_source_shortage_restores_the_partial_run_journal() {
    let mut bank = Bank::new(400);
    let inputs = bank.repeated(400);
    FILL_QUOTA_TO.set(Some(400));
    let ranges = bank.compare_with(
        inputs,
        |_| {},
        |block| {
            let (profile, output) = block.fastpq_source_policy_at_block_start();
            assert_eq!(profile.maximum_network_inputs(output).unwrap(), 400);
            assert_eq!(output.max_time_invocations, 1);
            assert_eq!(output.max_pipeline_triggers, 0);
            assert_eq!(block.fastpq_transcripts.len(), 400);
            let (ordinary, _) = block.fastpq_source_usage_for_testing();
            assert_eq!(ordinary.executed_entries, 400);
            assert_eq!(ordinary.transcripts, 400);
            assert!(retained(block).rows.iter().all(|row| row.result().is_ok()));
        },
    );
    assert!(
        FILL_QUOTA_TO.get().is_none(),
        "the quota probe was not reached"
    );
    assert!(!ranges.is_empty(), "subsequent runs must recover");
}

/// Refuse the last bundle of the first 127-payment run. A payer's fee
/// debits the same balance as its principal, and the next payer immediately
/// spends the credit. The retry must reproduce all intermediate tape values.
#[test]
fn last_bundle_refusal_reprojects_shared_balances_in_order() {
    let mut bank = Bank::new(400);
    bank.principal = bank.fee.clone();
    let inputs = (0..400)
        .map(|index| {
            let payer = index % PAYERS;
            let recipient = bank.payer((payer + 1) % PAYERS);
            bank.pay(
                payer,
                &recipient,
                [127_u32, 128, 32_767, 32_768][index % PAYERS],
            )
        })
        .collect();
    // The ordinary source journal has room for 400 Network and one Time
    // invocation. Occupy all but 126 places after growth at input 128.
    FILL_QUOTA_TO.set(Some(401 - 126));
    let ranges = bank.compare_with(
        inputs,
        |_| {},
        |block| {
            let (ordinary, _) = block.fastpq_source_usage_for_testing();
            assert_eq!(
                (ordinary.executed_entries, ordinary.transcripts),
                (400, 400)
            );
            assert_eq!(block.fastpq_transcripts.len(), 400);
            assert!(retained(block).rows.iter().all(|row| row.result().is_ok()));
        },
    );
    assert_eq!(FILL_QUOTA_TO.get(), None);
    assert!(!ranges.iter().any(|range| range.contains(&129)));
    assert!(ranges.iter().any(|range| range.contains(&255)));
    assert!(ranges.iter().any(|range| range.end == 400));
}

/// Re-execute the original signed inputs through the consuming seal. The
/// manifest, ordered leaves, every exported tape and the complete result wire
/// must agree with a fresh scalar replay without sharing an execution owner.
#[test]
fn consuming_seal_replays_all_payment_tapes_in_source_order() {
    let _guard = crate::status::operator_status_test_guard();
    let mut bank = Bank::new(192);
    let inputs = bank.varied(192);
    let original = carrier(&bank.state, inputs);
    let replay = || {
        RUNS.set(0);
        let mut source = original.clone();
        let (mut block, _recording) = recorded_network_block(&bank.state, &source);
        block.reserve_ordinary_execution_outputs(&source).unwrap();
        block.execute_ordinary_output_plan(&source, None).unwrap();
        block
            .seal_execution_outputs::<String>(&mut source, |block, source, routes| {
                assert_eq!(routes.len(), 192);
                Ok(crate::state::ExecutionOutputSealMetadata {
                    sccp_finality_header:
                        iroha_data_model::sumeragi_finality::SccpFinalityHeaderV1::inactive(
                            *block.network_id().as_bytes(),
                            source.header().height().get(),
                            source.header().creation_time_ms,
                        )
                        .unwrap(),
                    committed_fragment_count: u64::try_from(block.committed_fragment_count())
                        .unwrap(),
                })
            })
            .unwrap();
        block.verified_execution_output(&source).unwrap();
        let inventory = block
            .verified_fastpq_source_inventory_for_capture()
            .unwrap();
        let captured = exec_witness::drain_exec_witness_checked(|raw| {
            inventory.verify_finalized_transcript_map(raw)
        })
        .unwrap();
        inventory
            .verify_ordinary_witness_bundles(&captured.fastpq_transcripts)
            .unwrap();
        let retained = block.retain_quantity_source_witness(captured).unwrap();
        let archive = retained.admit_quantity_archive(None).unwrap();
        let (manifest, leaves, bytes) = block.finalized_quantity_source_for_test().unwrap();
        assert_eq!(manifest.statement_count, 192);
        assert_eq!(leaves.len(), 192);
        let tapes = (0..192)
            .map(|index| {
                let entry = archive.entry(index).unwrap();
                assert_eq!(entry.leaf(), &leaves[index]);
                assert_eq!(
                    entry.effects().context.entry.entry_hash,
                    leaves[index].entry_hash
                );
                assert_eq!(entry.leaf().effect_count, 2);
                assert_eq!(
                    <[u8; 32]>::from(
                        iroha_data_model::fastpq::execution_effects_digest_v1(entry.effects())
                            .unwrap()
                    ),
                    entry.leaf().effects_digest,
                );
                norito::encode_canonical(entry.effects()).unwrap()
            })
            .collect::<Vec<_>>();
        (
            source.encode_wire().unwrap(),
            norito::codec::Encode::encode(retained.wire()),
            bytes.to_vec(),
            leaves.to_vec(),
            tapes,
        )
    };
    let scalar = norito::core::with_decode_limits_scope(
        norito::core::DecodeLimits::new(usize::MAX, usize::MAX, usize::MAX, usize::MAX, 256),
        replay,
    );
    assert_eq!(RUNS.get(), 0);
    let actual = replay();
    assert!(RUNS.get() > 0);
    assert_eq!(actual, scalar);
}

/// A successful worker prefix cannot publish if another worker refuses.
/// The ordinary executor always takes the first input of a refused run, so
/// that input never belongs to a run, and a later run must still work.
#[test]
fn worker_refusal_discards_the_entire_projection() {
    let mut bank = Bank::new(400);
    let inputs = bank.repeated(400);
    // Input 128 grows the evidence tables and the first run starts after it.
    // Every worker takes at least 16 neighbours in order, so the payments just
    // before the refused one are complete when it fails.
    let first = 129;
    let refused = first + 8;
    WORKER.set(Some(refused));
    let ranges = bank.compare_with(
        inputs,
        |_| {},
        |block| {
            assert!(network_row(block, refused).result.is_ok());
        },
    );
    assert_eq!(WORKER.get(), None, "the worker injection was never reached");
    assert!(!ranges.iter().any(|range| range.contains(&first)));
    assert!(ranges.iter().any(|range| range.start > first));
}

/// Each ordinary payment briefly needs more memory than it retains. A run
/// must not finish inside a shortage that would stop or degrade those payments.
#[test]
fn a_run_never_outlasts_the_temporary_memory_of_ordinary_payments() {
    compare_pressure(0);
}

/// The observation of a payer who first appears inside the run needs the same
/// memory beside the reserved headroom. Without it nothing may be left behind.
#[test]
fn an_unfunded_observation_leaves_the_payments_to_the_ordinary_executor() {
    compare_pressure(1);
}

/// Compare both executions under every shortage, with that many newcomers.
fn compare_pressure(newcomers: usize) {
    const KIB: usize = 1024;
    let _pin = crossbeam_epoch::pin();
    let mut bank = Bank::with_newcomers(256, newcomers, true, FUNDS, |_| {});
    let to = bank.payees[0].clone();
    let inputs = (0..256)
        .map(|index| {
            let late = newcomers != 0 && index == 140;
            bank.pay(if late { PAYERS } else { 0 }, &to, 1_u32)
        })
        .collect();
    let source = carrier(&bank.state, inputs);
    let _guard = crate::status::operator_status_test_guard();
    // Both evidence tables have room for every input after the one that grew them.
    let attempt = |leave: usize| {
        let (mut block, _recording) = recorded_network_block(&bank.state, &source);
        RUNS.set(0);
        AHEAD.set(0);
        HOLD_AFTER.set(Some((128, leave)));
        let result = execute(&mut block, &source);
        let held = HELD.take();
        assert!(held.is_some() && HOLD_AFTER.get().is_none());
        let refusal = result.is_err().then(|| capacity_refusal(&block, result));
        (
            refusal,
            format!("{:?}", block.fastpq_quantity_candidate.issue_for_test()),
            block.fastpq_transcripts.len(),
            block.fastpq_quantity_candidate.facts_for_test(),
            block.fastpq_quantity_candidate.table_capacities_for_test(),
            block.gas_used_in_block,
            block.committed_fragment_count(),
            exec_witness::snapshot_exec_witness(),
            block.fastpq_source_usage_for_testing(),
        )
    };
    let healthy = format!("{:?}", None::<QuantityCaptureIssue>);
    let (mut short, mut completed, mut unfunded) = (0, 0, 0);
    let exact = (0..8).map(|step| HEADROOM + 64 * KIB * step);
    for leave in [64 * KIB, 256 * KIB, HEADROOM - 1]
        .into_iter()
        .chain(exact)
        .chain([8 * HEADROOM])
    {
        let scalar = norito::core::with_decode_limits_scope(
            norito::core::DecodeLimits::new(usize::MAX, usize::MAX, usize::MAX, usize::MAX, 256),
            || attempt(leave),
        );
        assert_eq!(RUNS.get(), 0);
        let actual = attempt(leave);
        assert!(actual == scalar, "{leave} bytes left");
        assert!(leave >= HEADROOM || RUNS.get() == 0);
        assert!(AHEAD.get() <= newcomers);
        unfunded += usize::from(AHEAD.get() != 0 && RUNS.get() == 0);
        short += usize::from(scalar.0.is_some() || scalar.1 != healthy);
        completed = RUNS.get();
    }
    assert!(short > 0, "no headroom was short for the ordinary executor");
    assert_eq!(unfunded > 0, newcomers != 0);
    assert_eq!(completed, 127);
}

/// The tables of a full-size block and its longest run fit the shared scratch
/// together, so the ceiling does not shorten the runs of the only producer.
#[test]
fn a_full_size_block_fits_the_run_scratch() {
    let _guard = crate::status::operator_status_test_guard();
    assert!(scratch_holds(20_000));
}

/// Same payload authority and different carried keys must never share terms.
/// The malformed value stays at this predicate's boundary.
#[test]
fn matching_authority_does_not_substitute_for_the_controller_witness() {
    let mut bank = Bank::new(64);
    let to = bank.payees[0].clone();
    let body = vec![bank.transfer(0, &to, 1_u32)];
    let TransactionEntrypoint::External(known) = bank.sign(0, body.clone(), |_| {}) else {
        unreachable!()
    };
    let TransactionEntrypoint::External(other) = bank.sign(1, body, |_| {}) else {
        unreachable!()
    };
    let mismatched = other.with_authority(bank.payer(0));
    assert_eq!(known.authority(), mismatched.authority());
    assert!(known.bound_authority_witness().is_ok());
    assert!(mismatched.bound_authority_witness().is_err());
    assert!(matches_terms(&known, &known));
    assert!(!matches_terms(&known, &mismatched));
}

/// With 511 matching payments the old bulk allocation retained exactly 511
/// slots. Scalar doubling at input 257 already provided both owners with 512.
/// Leave ample room for one payment, but too little to replace either table.
#[test]
fn a_full_run_cannot_move_growth_onto_a_later_ordinary_payment() {
    let _pin = crossbeam_epoch::pin();
    let mut bank = Bank::new(512);
    let mut inputs = bank.repeated(511);
    let transfer = bank.transfer(0, &bank.payees[0], 1_u32);
    let last = bank.sign(0, vec![transfer], |tx| {
        tx.set_ttl(Duration::from_secs(77));
    });
    let call = Hash::from(last.execution_call_hash());
    inputs.push(last);
    let ranges = bank.compare_with(
        inputs,
        |_| QUANTITY_PRESSURE.set(Some((call, 32 * 1024))),
        |block| {
            assert!(QUANTITY_PRESSURE.get().is_none());
            assert!(network_row(block, 511).result.is_ok());
            assert_eq!(block.fastpq_quantity_candidate.issue_for_test(), None);
            assert_eq!(block.fastpq_transcripts.len(), 512);
        },
    );
    for growth in [128, 256] {
        assert!(!ranges.iter().any(|range| range.contains(&growth)));
    }
    assert!(ranges.iter().any(|range| range.end == 511));
}

/// Read the original physical refusal before dropping an unusable attempt.
/// No retained result or synthetic business rejection may replace it.
fn capacity_refusal(
    block: &StateBlock<'_>,
    result: Result<(), ExecutionOutputAttemptError>,
) -> (usize, usize) {
    let Err(ExecutionOutputAttemptError::Deferred(cause)) = result else {
        panic!("expected local deferral, got {result:?}")
    };
    let Some(iroha_allocation::AllocationRefusal::Capacity {
        requested_bytes,
        reserved_bytes,
        limit_bytes,
        release,
    }) = cause.allocation_refusal()
    else {
        panic!("lost original capacity refusal: {cause:?}")
    };
    let pool = block.pipeline_ivm_prepared_cache.execution_budget();
    assert!(pool.is_source_of(release));
    assert_eq!(*limit_bytes, pool.limit_bytes());
    assert!(block.retained_execution_outputs_for_test().is_err());
    (*requested_bytes, limit_bytes - reserved_bytes)
}

/// Compare the original shortage and the applied prefix with observation
/// disabled and enabled. Dropping each block discards the entire local attempt.
fn compare_refusal(
    bank: &Bank,
    source: &SignedBlock,
    setup: impl Fn(&mut StateBlock<'_>),
    completed: usize,
) -> (usize, usize) {
    let _guard = crate::status::operator_status_test_guard();
    let attempt = || {
        let (mut block, _recording) = recorded_network_block(&bank.state, source);
        RUNS.set(0);
        setup(&mut block);
        let result = execute(&mut block, source);
        let held = HELD.take();
        assert!(AFTER_PREFIX.get().is_none());
        assert!(QUANTITY_PRESSURE.get().is_none());
        let refusal = capacity_refusal(&block, result);
        assert_eq!(block.fastpq_transcripts.len(), completed);
        assert_eq!(
            block
                .world
                .assets()
                .get(&AssetId::of(bank.principal.clone(), bank.payer(0)))
                .unwrap()
                .0,
            Quantity::from(FUNDS - completed as u64),
        );
        let facts = block.fastpq_quantity_candidate.facts_for_test();
        assert_eq!(facts.0.len(), completed);
        if let Some(held) = held {
            let pool = block.pipeline_ivm_prepared_cache.execution_budget();
            let retained = pool.reserved_bytes() - held.remaining_bytes();
            drop(held);
            assert_eq!(pool.reserved_bytes(), retained);
        }
        let fee = AssetId::of(bank.fee.clone(), bank.payer(0));
        assert_eq!(
            block.world.assets().get(&fee).unwrap().0,
            Quantity::from(FUNDS - completed as u64),
        );
        (
            refusal,
            facts,
            block.gas_used_in_block,
            block.committed_fragment_count(),
            exec_witness::snapshot_exec_witness(),
            block.fastpq_source_usage_for_testing(),
        )
    };
    let scalar = norito::core::with_decode_limits_scope(
        norito::core::DecodeLimits::new(usize::MAX, usize::MAX, usize::MAX, usize::MAX, 256),
        attempt,
    );
    assert_eq!(RUNS.get(), 0);
    let actual = attempt();
    assert_eq!(actual, scalar);
    actual.0
}

/// The first payment needing a new backing after a successful run must
/// preserve a mandatory refusal even if the disposable projection could fit.
#[test]
fn a_mandatory_journal_refusal_stops_before_growth_and_retries() {
    let _pin = crossbeam_epoch::pin();
    let mut bank = Bank::new(288);
    let inputs = bank.repeated(288);
    let source = carrier(&bank.state, inputs.clone());
    let call = Hash::from(
        source
            .network_entrypoint_at(256)
            .unwrap()
            .execution_call_hash(),
    );
    // The permits and one pending row fit. Neither 512 nor even the exact
    // 257-entry replacement can fit, so observe the actual backing refusal.
    let headroom = 32 * 1024;
    let (requested, remaining) = compare_refusal(
        &bank,
        &source,
        |_| QUANTITY_PRESSURE.set(Some((call, headroom))),
        256,
    );
    assert!(requested > headroom);
    assert!(remaining > 0 && remaining < headroom);
    assert!(RUNS.get() > 0);
    let ranges = bank.compare_with(
        inputs,
        |_| {},
        |block| {
            assert!(network_row(block, 256).result.is_ok());
            assert_eq!(block.fastpq_transcripts.len(), 288);
        },
    );
    assert!(!ranges.is_empty());
    assert!(!ranges.iter().any(|range| range.contains(&256)));
}

/// A shortage confined to the optional archive keeps the original prefix
/// and diagnostic. Every transfer, burn and mandatory commitment still applies.
#[test]
fn optional_growth_refusal_preserves_the_paid_suffix() {
    let _pin = crossbeam_epoch::pin();
    let mut bank = Bank::new(320);
    let inputs = bank.repeated(320);
    let call = Hash::from(inputs[256].execution_call_hash());
    let ranges = bank.compare_with(
        inputs,
        |_| ARCHIVE_PRESSURE.set(Some(call)),
        |block| {
            assert!(ARCHIVE_PRESSURE.get().is_none());
            let Some(QuantityCaptureIssue::Admission(
                iroha_allocation::AllocationRefusal::Capacity {
                    release,
                    requested_bytes,
                    reserved_bytes,
                    limit_bytes,
                },
            )) = block.fastpq_quantity_candidate.issue_for_test()
            else {
                panic!("optional backing refusal lost its original cause")
            };
            assert!(
                block
                    .pipeline_ivm_prepared_cache
                    .execution_budget()
                    .is_source_of(&release)
            );
            assert_eq!(reserved_bytes, limit_bytes);
            assert!(requested_bytes > 0);
            assert_eq!(
                block.fastpq_quantity_candidate.payment_counts_for_test(),
                (256, 320)
            );
            assert_eq!(block.fastpq_transcripts.len(), 320);
            assert!(
                retained(block)
                    .rows
                    .iter()
                    .all(|row| row.result().is_ok() && row.result().nexus_fee_receipt().is_some())
            );
        },
    );
    assert!(!ranges.is_empty());
    assert!(ranges.iter().all(|range| range.end <= 256));
}

/// Even an unrelated lane contributes to every transaction's privacy registry.
/// Keep the local cache empty and use real, distinct manifest commitments.
fn privacy_manifest(
    state: &State,
    count: u16,
) -> std::sync::Arc<crate::governance::manifest::LaneManifestRegistry> {
    use crate::governance::manifest::LaneManifestStatus;
    use iroha_crypto::privacy::{LaneCommitmentId, LanePrivacyCommitment, MerkleCommitment};
    use iroha_data_model::nexus::{LaneStorageProfile, LaneVisibility};
    use iroha_model_base::topology::{DataSpaceId, LaneId};

    let lane = LaneId::new(7);
    let status = LaneManifestStatus {
        lane,
        alias: "other".to_owned(),
        dataspace: DataSpaceId::UNIVERSAL,
        visibility: LaneVisibility::Public,
        storage: LaneStorageProfile::FullReplica,
        governance: None,
        manifest_path: None,
        governance_rules: None,
        privacy_commitments: (1..=count)
            .map(|id| {
                LanePrivacyCommitment::merkle(
                    LaneCommitmentId::new(id),
                    MerkleCommitment::from_root_bytes([0x11; 32], 4),
                )
            })
            .collect(),
    };
    with_lane(state, status)
}

/// Forty payers first appear in the middle of the block. None of them may end
/// a run, so only the payments that grow the evidence tables stay ordinary.
#[test]
fn payers_who_appear_late_join_the_run_that_reaches_them() {
    let mut bank = Bank::with_newcomers(600, 40, true, FUNDS, |_| {});
    let inputs = (0..600_usize)
        .map(|index| {
            let newcomer = index
                .checked_sub(140)
                .filter(|after| after.is_multiple_of(8) && after / 8 < 40)
                .map(|after| PAYERS + after / 8);
            let to = bank.payees[index % 3].clone();
            let amount = 1_u64 << (index * 5 % 34);
            bank.pay(newcomer.unwrap_or(index % PAYERS), &to, amount)
        })
        .collect();
    AHEAD.set(0);
    assert_eq!(bank.compare(inputs), after_growth(600));
    assert_eq!(AHEAD.get(), 40);
}

/// Payers, recipients and amounts without any order, as in the benchmark's
/// mixed workload. Payers also receive from each other between their payments.
#[test]
fn shuffled_payments_match_scalar_execution() {
    let mut bank = Bank::with_newcomers(900, 60, true, FUNDS, |_| {});
    let payers = bank.payers.len();
    let mut state = 0_u64;
    let mut random = |bound: usize| {
        // SplitMix64, as the benchmark draws its payments.
        state = state.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut word = state;
        word = (word ^ (word >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        word = (word ^ (word >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        usize::try_from((word ^ (word >> 31)) % bound as u64).unwrap()
    };
    let inputs = (0..900)
        .map(|index| {
            // The fixture's own payers write their controller records first.
            let payer = if index < PAYERS {
                index
            } else {
                random(payers)
            };
            let to = match random(payers + PAYERS) {
                other if other >= payers => bank.payees[other - payers].clone(),
                other if other == payer => bank.payees[0].clone(),
                other => bank.payer(other),
            };
            bank.pay(payer, &to, 1 + random(5_000) as u64)
        })
        .collect();
    AHEAD.set(0);
    assert_eq!(bank.compare(inputs), after_growth(900));
    assert!(AHEAD.get() > 0);
}

/// One late payer whose early execution is refused: by its missing controller
/// record, by its empty fee balance, or by a child that poisons the block's
/// plan and local storage. Each costs one attempt and changes nothing else.
#[test]
fn a_refused_observation_costs_one_attempt_and_leaves_no_trace() {
    for (recorded, funds, spoil) in [(false, FUNDS, false), (true, 0, false), (true, FUNDS, true)] {
        let mut bank = Bank::with_newcomers(400, 1, recorded, funds, |_| {});
        let to = bank.payees[0].clone();
        let inputs = (0..400)
            .map(|index| {
                let late = [140, 220, 300].contains(&index);
                bank.pay(if late { PAYERS } else { index % PAYERS }, &to, 1_u32)
            })
            .collect();
        AHEAD.set(0);
        SPOIL.set(spoil);
        let ranges = bank.compare_with(
            inputs,
            |_| {},
            |block| {
                for index in [140, 220, 300] {
                    assert_eq!(network_row(block, index).result.is_ok(), funds != 0);
                }
            },
        );
        assert!(!SPOIL.take(), "the early execution was never reached");
        assert_eq!(AHEAD.get(), 1);
        let ran = |index| ranges.iter().any(|range| range.contains(&index));
        assert!(!ran(140));
        // Its ordinary payment at 140 passed the audit only in the last case,
        // and the one at 220 if it had funds.
        assert_eq!(ran(220), spoil);
        assert_eq!(ran(300), funds != 0);
        assert!(ran(180));
    }
}

/// The holding limit of `changing_a_holding_limit_invalidates_the_recipient_decision`
/// between payers observed ahead. Nothing learned before the change survives
/// it, and a payer known before it is observed again after it.
#[test]
fn a_rule_change_between_two_runs_reaches_payers_observed_ahead() {
    let mut bank = Bank::with_newcomers(400, 5, true, FUNDS, |_| {});
    let to = bank.payees[0].clone();
    let limit = |bank: &Bank, cap: Option<Quantity>| {
        let change = SetAssetHoldingLimit::new(bank.payees[0].clone(), bank.principal.clone(), cap);
        input(&bank.state, vec![change.into()], payment(&bank.fee), false)
    };
    let inputs = (0..400)
        .map(|index| match index {
            200 => limit(&bank, Some(Quantity::from(203_u32))),
            241 => limit(&bank, None),
            _ => {
                let payer = match index {
                    135 | 310 => PAYERS,
                    190 => PAYERS + 1,
                    202 => PAYERS + 2,
                    230 => PAYERS + 3,
                    300 => PAYERS + 4,
                    _ => index % PAYERS,
                };
                bank.pay(payer, &to, 1_u32)
            }
        })
        .collect();
    AHEAD.set(0);
    let ranges = bank.compare_with(
        inputs,
        |_| {},
        |block| {
            for index in [200, 201, 202, 241, 242] {
                assert!(network_row(block, index).result.is_ok(), "row {index}");
            }
            for index in 203..241 {
                assert!(network_row(block, index).result.is_err(), "row {index}");
            }
        },
    );
    assert_eq!(AHEAD.get(), 4);
    assert!(
        ranges
            .iter()
            .any(|range| range.contains(&135) && range.contains(&190) && range.end == 200)
    );
    assert!(
        ranges
            .iter()
            .all(|range| range.end <= 200 || range.start > 241)
    );
    assert!(
        ranges
            .iter()
            .any(|range| range.contains(&300) && range.contains(&310))
    );
}

/// Sign `change` into inputs 200 and later, between two turns of a payer that
/// was observed ahead: it pays at 140 and 160, and again at 300 and 380, where
/// `paid` tells which payments are valid. `check` sees either execution.
/// Returns which of those two payments belonged to a run.
///
/// The change cannot come between an early observation and the payment that it
/// observed: every input in between is a payment of the same run.
fn compare_change(
    bank: &mut Bank,
    change: Vec<TransactionEntrypoint>,
    paid: [bool; 2],
    check: impl Fn(&StateBlock<'_>),
) -> [bool; 2] {
    let to = bank.payees[0].clone();
    let mut inputs: Vec<_> = (0..400)
        .map(|index| {
            let late = [140, 160, 300, 380].contains(&index);
            bank.pay(if late { PAYERS } else { index % PAYERS }, &to, 1_u32)
        })
        .collect();
    let changed = 200..200 + change.len();
    inputs.splice(changed.clone(), change);
    AHEAD.set(0);
    let ranges = bank.compare_with(
        inputs,
        |_| {},
        |block| {
            for index in changed.clone() {
                assert!(network_row(block, index).result.is_ok(), "change {index}");
            }
            for (index, paid) in [300, 380].into_iter().zip(paid) {
                assert_eq!(
                    network_row(block, index).result.is_ok(),
                    paid,
                    "row {index}"
                );
            }
            check(block);
        },
    );
    // The payer was known before the change and had to be observed again.
    assert_eq!(AHEAD.get(), 2);
    let ran = |index| ranges.iter().any(|range| range.contains(&index));
    assert!(ran(140) && ran(160));
    assert!(ranges.iter().any(|range| range.end == 200));
    [300, 380].map(ran)
}

/// Stop every outgoing payment of the late payer.
fn freeze(bank: &Bank) -> InstructionBox {
    SetAssetTransferAvailability::new(
        bank.payer(PAYERS),
        bank.principal.clone(),
        0,
        AssetTransferAvailability::Enabled,
        AssetTransferAvailability::Disabled,
        None,
    )
    .into()
}

#[test]
fn a_freeze_reaches_a_payer_observed_ahead() {
    let mut bank = Bank::with_newcomers(400, 1, true, FUNDS, |_| {});
    let change = input(&bank.state, vec![freeze(&bank)], payment(&bank.fee), false);
    let ran = compare_change(&mut bank, vec![change], [false, false], |_| {});
    assert_eq!(ran, [false, false]);
}

/// The freeze is signed by the definition's new owner, so it is valid only
/// after the handover.
#[test]
fn a_change_of_the_definition_owner_reaches_a_payer_observed_ahead() {
    let mut bank = Bank::with_newcomers(400, 1, true, FUNDS, |_| {});
    let handover =
        Transfer::asset_definition(ALICE_ID.clone(), bank.principal.clone(), bank.payer(1));
    let handover = input(
        &bank.state,
        vec![handover.into()],
        payment(&bank.fee),
        false,
    );
    let frozen = vec![freeze(&bank)];
    let frozen = bank.sign(1, frozen, |_| {});
    let ran = compare_change(&mut bank, vec![handover, frozen], [false, false], |_| {});
    assert_eq!(ran, [false, false]);
}

/// No permission limits an owner's own payment. A new one lets another signer
/// take all but two units, so the payer's last payment empties its balance.
#[test]
fn a_permission_change_reaches_a_payer_observed_ahead() {
    let mut bank = Bank::with_newcomers(400, 1, true, FUNDS, |_| {});
    let asset = AssetId::of(bank.principal.clone(), bank.payer(PAYERS));
    let grant = Grant::account_permission(CanTransferAsset { asset }, bank.payer(1));
    let taken = bank.transfer(PAYERS, &bank.payees[1], FUNDS - 4);
    let change = vec![
        bank.sign(PAYERS, vec![grant.into()], |_| {}),
        bank.sign(1, vec![taken], |_| {}),
    ];
    let ran = compare_change(&mut bank, change, [true, true], |_| {});
    assert_eq!(ran, [true, false]);
}

/// A block charges every payment under the policy that it started with. The
/// signed limit of one unit would reject the new fee of two.
#[test]
fn a_fee_policy_change_leaves_the_rest_of_its_block_at_the_old_fee() {
    let mut bank = Bank::with_newcomers(400, 1, true, FUNDS, |_| {});
    let world = &bank.state.world;
    let mut policy = world.parameters.view().get().root_fees().unwrap().clone();
    policy.base_fee = Quantity::from(2_u32);
    let change = SetParameter::new(Parameter::Custom(policy.into_custom_parameter().unwrap()));
    let change = input(&bank.state, vec![change.into()], payment(&bank.fee), false);
    let ran = compare_change(&mut bank, vec![change], [true, true], |block| {
        let changed = block.world.parameters.get().root_fees().unwrap();
        assert_eq!(changed.base_fee, Quantity::from(2_u32));
        for index in [300, 380] {
            let result = &network_row(block, index).result;
            let receipt = result.nexus_fee_receipt().unwrap();
            assert_eq!(receipt.fee_amount, Quantity::from(1_u32));
        }
    });
    assert_eq!(ran, [true, true]);
}

/// The payer joins an identity that may send one unit a day. Every payment
/// now records its usage, so even the one that is still allowed stays ordinary.
#[test]
fn a_uid_change_reaches_a_payer_observed_ahead() {
    use iroha_data_model::{
        asset::uid::{AssetUidDailyWindowV1, AssetUidPolicyV1},
        isi::asset_uid::SetAssetUidPolicyV1,
    };

    let mut bank = Bank::with_newcomers(400, 1, true, FUNDS, |_| {});
    let change = SetAssetUidPolicyV1 {
        policy: AssetUidPolicyV1 {
            asset_definition_id: bank.principal.clone(),
            uid: [7; 32],
            revision: 1,
            accounts: std::collections::BTreeSet::from([bank.payer(PAYERS)]),
            holding_limit: None,
            daily_window: AssetUidDailyWindowV1::UtcDay,
            daily_spend_limit: None,
            daily_outgoing_limit: Some(1_u32.into()),
        },
    };
    let change = input(&bank.state, vec![change.into()], payment(&bank.fee), false);
    let ran = compare_change(&mut bank, vec![change], [true, false], |_| {});
    assert_eq!(ran, [false, false]);
}

/// The attempt ahead reads the balances from before the run. It refuses a
/// payment that only the run itself makes affordable, never the payment.
#[test]
fn a_payer_funded_by_the_same_run_waits_for_the_ordinary_executor() {
    let mut bank = Bank::with_newcomers(400, 1, true, FUNDS, |_| {});
    let late = bank.payer(PAYERS);
    let to = bank.payees[0].clone();
    let inputs = (0..400)
        .map(|index| match index {
            150 => bank.pay(0, &late, 10_u32),
            170 => bank.pay(PAYERS, &to, FUNDS + 5),
            230 | 300 => bank.pay(PAYERS, &to, 1_u32),
            _ => bank.pay(index % PAYERS, &to, 1_u32),
        })
        .collect();
    AHEAD.set(0);
    let ranges = bank.compare_with(
        inputs,
        |_| {},
        |block| assert!(network_row(block, 170).result.is_ok()),
    );
    assert_eq!(AHEAD.get(), 1);
    let ran = |index| ranges.iter().any(|range| range.contains(&index));
    assert!(ran(150) && ran(230) && ran(300));
    assert!(ranges.iter().any(|range| range.end == 170));
}

/// The attempt ahead decides the terms of a payer, not its later balances. Its
/// principal, or its fee balance of three units, runs out inside the same run.
#[test]
fn a_run_ends_where_a_payer_observed_ahead_runs_out() {
    for (funds, first) in [(FUNDS, FUNDS - 3), (3, 1)] {
        let mut bank = Bank::with_newcomers(400, 1, true, funds, |_| {});
        let to = bank.payees[0].clone();
        let inputs = (0..400)
            .map(|index| match index {
                140 => bank.pay(PAYERS, &to, first),
                170 | 180 | 190 => bank.pay(PAYERS, &to, 2_u32),
                _ => bank.pay(index % PAYERS, &to, 1_u32),
            })
            .collect();
        AHEAD.set(0);
        let ranges = bank.compare_with(
            inputs,
            |_| {},
            |block| {
                let paid = |index| network_row(block, index).result.is_ok();
                assert!(paid(140) && paid(170));
                // The last unit of the fee balance still pays, ordinarily.
                assert_eq!(paid(180), funds == 3);
                assert!(!paid(190));
            },
        );
        assert_eq!(AHEAD.get(), 1);
        assert!(
            ranges
                .iter()
                .any(|range| range.contains(&140) && range.contains(&170) && range.end == 180)
        );
    }
}

/// One asset carries principal and fee. The late payer can afford the fee when
/// it is admitted and spends it as principal, so the burn fails, which the
/// node's fee status counts. The attempt ahead fails there too, uncounted.
#[test]
fn a_fee_that_fails_ahead_of_its_turn_is_counted_once() {
    let mut bank = Bank::with_newcomers(400, 1, true, 5, |_| {});
    bank.principal = bank.fee.clone();
    let to = bank.payees[0].clone();
    let inputs = (0..400)
        .map(|index| {
            let (payer, amount) = if index == 170 {
                (PAYERS, 5_u32)
            } else {
                (index % PAYERS, 1)
            };
            bank.pay(payer, &to, amount)
        })
        .collect();
    AHEAD.set(0);
    let ranges = bank.compare_with(
        inputs,
        |_| {},
        |block| {
            assert!(network_row(block, 170).result.is_err());
            let fees = crate::status::nexus_fee_snapshot();
            assert_eq!(fees.transfer_failures_total, 1);
        },
    );
    assert_eq!(AHEAD.get(), 1);
    assert!(ranges.iter().any(|range| range.end == 170));
}

/// The width of a payer's first amount fixes the price of its later payments,
/// also if that payment was only executed ahead of its turn.
#[test]
fn payers_observed_ahead_pay_for_their_own_encoded_width() {
    let mut bank = Bank::with_newcomers(400, 2, true, FUNDS, |fees| {
        fees.base_fee = Quantity::zero();
        fees.per_byte_fee = Quantity::one();
    });
    let intent = FeePaymentIntent::authority(
        vec![FeeChargeLimit::new(
            FeeChargeKind::Nexus,
            bank.fee.clone(),
            Quantity::from(65_536_u32),
        )],
        None,
    );
    let wide = 1_u64 << 32;
    let inputs = (0..400)
        .map(|index| {
            let (payer, amount) = match index {
                140 => (PAYERS, 1),
                200.. if index % 4 == 0 && index != 300 => (PAYERS, wide),
                300.. if index % 4 < 2 => (PAYERS + 1, wide),
                _ => (0, 1),
            };
            let transfer = bank.transfer(payer, &bank.payees[0], amount);
            bank.sign_with_intent(payer, vec![transfer], intent.clone(), |_| {})
        })
        .collect();
    AHEAD.set(0);
    let ranges = bank.compare_with(
        inputs,
        |_| {},
        |block| {
            let charge = |index| {
                let receipt = network_row(block, index)
                    .result
                    .nexus_fee_receipt()
                    .unwrap();
                assert_eq!(
                    receipt.fee_amount,
                    Quantity::from(receipt.schedule.tx_bytes_len)
                );
                receipt.schedule.tx_bytes_len
            };
            assert!(charge(200) > charge(140));
            assert!(charge(300) > charge(140));
        },
    );
    // Both newcomers were known in time, and the first one's wider amount
    // needed an ordinary decision of its own.
    assert_eq!(AHEAD.get(), 2);
    let ran = |index| ranges.iter().any(|range| range.contains(&index));
    assert!(ran(140) && ran(300));
    assert!(!ran(200));
    assert!(ran(304));
}

/// The table keeps 256 payers, and the block turns to 300 after its sample. The
/// last ones never get a slot, and the block stops looking for runs that none
/// of its payments can form any more.
#[test]
fn payers_without_a_slot_stop_the_audits_but_change_no_result() {
    let mut bank = Bank::with_newcomers(1_200, 296, true, FUNDS, |_| {});
    let to = bank.payees[0].clone();
    let inputs = (0..1_200)
        .map(|index| {
            let payer = if index < 600 {
                index % 250
            } else {
                (index * 7_919 + index / 3) % 300
            };
            bank.pay(payer, &to, 1_u32)
        })
        .collect();
    AHEAD.set(0);
    GAVE_UP.set(false);
    let ranges = bank.compare_with(inputs, |_| {}, |_| {});
    assert!(GAVE_UP.take());
    assert!(AHEAD.get() >= 250 - 128 && AHEAD.get() <= 256);
    assert!(ranges.iter().any(|range| range.contains(&599)));
    assert!(ranges.iter().all(|range| range.end < 900));
}

/// Nonempty privacy policy blocks every run, even without proof attachments.
/// An empty commitment list on the identical status must leave runs eligible.
#[test]
fn privacy_gate_uses_all_statuses_and_the_original_manifest() {
    let mut bank = Bank::new(192);
    for count in [0, 1] {
        let manifest = privacy_manifest(&bank.state, count);
        let inputs = bank.repeated(192);
        let ranges = bank.compare_with(
            inputs,
            |block| {
                block.lane_manifests = manifest.clone();
                block.lane_privacy_registry = crate::interlane::LanePrivacyRegistry::empty();
            },
            |block| {
                assert_eq!(block.fastpq_transcripts.len(), 192);
                assert!(block.lane_privacy_registry.is_empty());
            },
        );
        assert_eq!(ranges.is_empty(), count != 0);
    }
}

/// After the ordinary prefix a concurrent owner leaves enough for a small
/// run but less than the manifest projection. Compare the exact demand with
/// the registry constructor, then retry against the same original snapshot.
#[test]
fn privacy_projection_pressure_defers_the_first_suffix_payment() {
    let _pin = crossbeam_epoch::pin();
    let mut bank = Bank::new(192);
    let inputs = bank.repeated(192);
    let source = carrier(&bank.state, inputs.clone());
    let manifest = privacy_manifest(&bank.state, 4096);
    let install = |block: &mut StateBlock<'_>| {
        block.lane_manifests = manifest.clone();
        block.lane_privacy_registry = crate::interlane::LanePrivacyRegistry::empty();
    };
    let pool = bank.state.ivm_execution_budget();
    // Fund the borrowed status index alone to measure the exact graph request.
    let occupied = pool
        .try_reserve_bytes(pool.limit_bytes() - pool.reserved_bytes() - 1024)
        .unwrap();
    let Err(cause) =
        crate::interlane::LanePrivacyRegistry::try_from_manifest_registry(&manifest, &pool)
    else {
        panic!("the privacy graph must exceed the available headroom")
    };
    let Some(iroha_allocation::AllocationRefusal::Capacity {
        requested_bytes, ..
    }) = cause.allocation_refusal()
    else {
        panic!("expected a graph capacity refusal")
    };
    let expected = *requested_bytes;
    drop(occupied);
    // Leave room for the transaction itself on either pointer width.
    assert!(expected > 96 * 1024);
    let leave = expected - 4096;
    let (requested, _) = compare_refusal(
        &bank,
        &source,
        |block| {
            install(block);
            AFTER_PREFIX.set(Some(leave));
        },
        96,
    );
    assert_eq!(requested, expected);
    assert_eq!(RUNS.get(), 0);
    let ranges = bank.compare_with(inputs, install, |block| {
        assert_eq!(block.fastpq_transcripts.len(), 192);
    });
    assert!(ranges.is_empty());
}
