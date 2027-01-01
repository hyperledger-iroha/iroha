//! Payment runs inside the actual native executor, with its own retained preparations.
use super::*;
use crate::{
    state::{World, asset_uid::binding_custody::retry::observation::Observer, payments_in_runs},
    sumeragi::test_chain::{CertifiedTestChain, TestChainConfig},
};
use iroha_crypto::{Algorithm, KeyPair};
use iroha_data_model::{
    account::{Account, AccountAdmissionPolicy},
    asset::{
        AssetBalancePolicy, AssetDefinition, AssetDefinitionId, AssetId,
        uid::{AssetUidBindingV1, AssetUidDailyWindowV1, AssetUidPolicyV1},
    },
    domain::Domain,
    isi::{InstructionBox, Mint, Register, Transfer},
    parameter::{Parameter, system::BlockParameters},
    transaction::{
        FeeChargeKind, FeeChargeLimit, FeePaymentIntent, SignedTransaction, TransactionBuilder,
    },
};
use iroha_model_base::domain::DomainId;
use iroha_primitives::numeric::Quantity;
use std::num::NonZeroU32;

const INPUTS: u32 = 256;
const PARTIES: u32 = 4;
const FUNDS: u32 = 1_000_000;
/// Position of the one payment to the recipient that may hold a UID binding.
const BOUND: u32 = 170;

fn domain() -> DomainId {
    DomainId::try_new("paymentrun", "universal").unwrap()
}

fn principal() -> AssetDefinitionId {
    AssetDefinitionId::derive_from_components(domain(), "principal".parse().unwrap())
}

fn fee_asset() -> AssetDefinitionId {
    AssetDefinitionId::parse_address_literal(
        &iroha_config::parameters::defaults::nexus::fees::fee_asset_id(),
    )
    .unwrap()
}

fn key(role: &str, index: u32) -> KeyPair {
    KeyPair::try_from_seed(
        format!("native-payment-run/{role}/{index}").into_bytes(),
        Algorithm::Ed25519,
    )
    .unwrap()
}

fn account(role: &str, index: u32) -> AccountId {
    AccountId::new(key(role, index).public_key().clone())
}

/// A genuine signed genesis with funded payers and, on request, one UID member.
fn chain(bound: bool) -> CertifiedTestChain {
    chain_with(bound, Vec::new())
}

/// The same genesis with further signed parameters.
fn chain_with(bound: bool, parameters: Vec<Parameter>) -> CertifiedTestChain {
    let mut config = TestChainConfig::new(World::new(), 1_000);
    config.genesis_parameters.extend(parameters);
    config.pipeline.workers = 3;
    config.genesis_parameters.extend(
        BlockParameters::throughput_benchmark(NonZeroU32::new(INPUTS).unwrap())
            .unwrap()
            .parameters()
            .map(Parameter::Block),
    );
    let sink = account("sink", 0);
    let mut fees = iroha_config::parameters::defaults::nexus::fees::genesis_policy();
    fees.fee_asset_id = fee_asset();
    fees.fee_sink_account_id = sink.clone();
    fees.base_fee = 1_u32.into();
    fees.per_byte_fee = 0_u32.into();
    fees.per_instruction_fee = 0_u32.into();
    fees.per_gas_unit_fee = 0_u32.into();
    config
        .genesis_parameters
        .push(Parameter::Custom(fees.into_custom_parameter().unwrap()));
    // The funding receipts create every other account.
    config.genesis_parameters.push(Parameter::Custom(
        AccountAdmissionPolicy {
            max_implicit_creations_per_tx: Some(2 * PARTIES + 1),
            ..AccountAdmissionPolicy::default()
        }
        .into_custom_parameter(),
    ));
    let mut instructions: Vec<InstructionBox> = vec![
        Register::domain(Domain::new(domain())).into(),
        Register::account(Account::new(sink)).into(),
    ];
    for definition in [principal(), fee_asset()] {
        instructions.push(
            Register::asset_definition(AssetDefinition::numeric(
                definition,
                "Payment run asset",
                AssetBalancePolicy::Global,
                None,
            ))
            .into(),
        );
    }
    for index in 0..PARTIES {
        let payer = account("payer", index);
        for definition in [principal(), fee_asset()] {
            instructions
                .push(Mint::asset_quantity(FUNDS, AssetId::of(definition, payer.clone())).into());
        }
        let payee = AssetId::of(principal(), account("payee", index));
        instructions.push(Mint::asset_quantity(1_u32, payee).into());
    }
    let member = account("member", 0);
    instructions.push(Mint::asset_quantity(1_u32, AssetId::of(principal(), member.clone())).into());
    config.genesis_instructions = instructions;
    if bound {
        let binding = AssetUidBindingV1 {
            asset_definition_id: principal(),
            account_id: member.clone(),
            uid: [9; 32],
        };
        let policy = AssetUidPolicyV1 {
            asset_definition_id: principal(),
            uid: binding.uid,
            revision: 1,
            accounts: std::collections::BTreeSet::from([member.clone()]),
            holding_limit: None,
            daily_window: AssetUidDailyWindowV1::UtcDay,
            daily_spend_limit: None,
            daily_outgoing_limit: None,
        };
        let state = &mut config.world.smart_contract_state;
        state.insert(
            crate::state::asset_uid::binding_key(&principal(), &member),
            norito::encode_canonical(&binding).unwrap(),
        );
        state.insert(
            crate::state::asset_uid::policy_key(&principal(), &binding.uid),
            norito::encode_canonical(&policy).unwrap(),
        );
    }
    CertifiedTestChain::start(config).expect("actual signed payment genesis")
}

fn payments(chain: &CertifiedTestChain, created_ms: u64) -> Vec<SignedTransaction> {
    let fee = FeePaymentIntent::authority(
        vec![FeeChargeLimit::new(
            FeeChargeKind::Nexus,
            fee_asset(),
            Quantity::one(),
        )],
        None,
    );
    (0..INPUTS)
        .map(|index| {
            let signer = key("payer", index % PARTIES);
            let payer = AccountId::new(signer.public_key().clone());
            let payee = if index == BOUND {
                account("member", 0)
            } else {
                account("payee", index / PARTIES % PARTIES)
            };
            let mut tx = TransactionBuilder::new(chain.network_id(), payer.clone(), fee.clone())
                .with_instructions([Transfer::asset_quantity(
                    AssetId::of(principal(), payer),
                    1 + index % 7,
                    payee,
                )]);
            tx.set_nonce(NonZeroU32::new(index + 1).unwrap());
            tx.set_creation_time(Duration::from_millis(created_ms));
            tx.sign(signer.private_key())
        })
        .collect()
}

/// Execute one signed block of payments and return its input, its complete
/// result commitment and the number of payments that runs completed.
fn result_of(refuse_runs: bool) -> (Hash32, Hash32, usize) {
    let (sender, receiver) = std::sync::mpsc::channel();
    publication_tests::with_worker_from(
        || chain(false),
        ConsensusMode::Permissioned,
        move |chain, worker, _blocks, _events| {
            let block = publication_tests::proposal_with_transactions(chain, worker, payments);
            let hash = block.hash(&**worker.context.crypto.as_ref().unwrap());
            let (result, completed) =
                payments_in_runs(refuse_runs, || worker.run_execution(&block, hash, false));
            let result = result
                .expect("native payment block")
                .expect("completed native payment block");
            sender.send((hash, result, completed)).unwrap();
        },
    );
    receiver.recv().unwrap()
}

/// The production executor gives every transaction a UID binding occurrence.
/// Runs must still happen there and must commit to the ordinary result.
#[test]
fn native_blocks_complete_payment_runs_with_the_ordinary_result() {
    let (block, ordinary, none) = result_of(true);
    let (same, actual, completed) = result_of(false);
    assert_eq!(block, same);
    assert_eq!(none, 0);
    // All but the ordinary prefix and the payment that grows the evidence tables.
    assert_eq!(completed, 127);
    assert_eq!(actual, ordinary);
}

/// Each cross-space source receipt binds the State root on both sides of its own
/// payment. A root that selects them must execute every payment individually.
#[test]
fn source_receipts_keep_every_payment_ordinary() {
    let selected = || {
        vec![Parameter::Custom(
            crate::runtime::catalog::axt_source_receipts_genesis_parameter_v1().unwrap(),
        )]
    };
    publication_tests::with_worker_from(
        move || chain_with(false, selected()),
        ConsensusMode::Permissioned,
        |chain, worker, _blocks, _events| {
            let block = publication_tests::proposal_with_transactions(chain, worker, payments);
            let hash = block.hash(&**worker.context.crypto.as_ref().unwrap());
            let (result, completed) =
                payments_in_runs(false, || worker.run_execution(&block, hash, false));
            assert!(matches!(result, Ok(Some(_))), "{result:?}");
            assert_eq!(completed, 0);
        },
    );
}

/// The first pass stops at a local shortage in the one bound recipient, after it
/// executed the payments before that recipient alone or together. The retry must
/// find the retained binding at the same occurrence either way, and no credit
/// of the abandoned pass may end its own wait.
#[test]
fn native_retries_rejoin_a_captured_binding_however_payments_were_grouped() {
    use iroha_allocation::{AllocationBudget, release::ReleaseRegistration};
    use std::task::{Context, Waker};

    for alone in [true, false] {
        publication_tests::with_worker_from(
            || chain(true),
            ConsensusMode::Permissioned,
            move |chain, worker, _blocks, _events| {
                let _retirement = crossbeam_epoch::pin();
                let block = publication_tests::proposal_with_transactions(chain, worker, payments);
                let hash = block.hash(&**worker.context.crypto.as_ref().unwrap());
                let observer = Observer::occupy_after_capture();
                let (first, completed) =
                    payments_in_runs(alone, || worker.run_execution(&block, hash, false));
                let reason = match &first {
                    Err(PublicationError::Deferred(reason)) => reason,
                    other => panic!("the binding decoder must meet the shortage: {other:?}"),
                };
                // One run fits between the first table growth and `BOUND`.
                assert_eq!(completed, if alone { 0 } else { 41 });
                assert_eq!(observer.snapshot(), (1, false));

                let watch = AllocationBudget::new(ReleaseRegistration::allocation_layout().size());
                let mut credit = watch
                    .try_reserve(ReleaseRegistration::allocation_layout())
                    .unwrap();
                let mut registration = ReleaseRegistration::from_reservation(&mut credit).unwrap();
                let release = reason.release_wait().expect("original capacity source");
                let mut context = Context::from_waker(Waker::noop());
                assert!(registration.poll_wait(release, &mut context).is_pending());
                // The observer reserved inside this attempt, so its bytes return to the
                // attempt's own credits and only the retry may spend them.
                observer.release();
                assert!(registration.poll_wait(release, &mut context).is_pending());
                registration.cancel();

                let (retry, completed) =
                    payments_in_runs(false, || worker.run_execution(&block, hash, false));
                assert!(matches!(retry, Ok(Some(_))), "{retry:?}");
                // The same run, then 54 payments after the payers are known again.
                assert_eq!(completed, 95);
                assert_eq!(observer.snapshot(), (2, false));
            },
        );
    }
}
