//! Committed outcome of `Executable::IvmProved`, which no profile of this release can execute.
//!
//! Queue admission refuses the carrier (`queue::Error::ProvedExecutionUnavailable`), but a block
//! may still carry one. Its execution runs the binding checks in their fixed order, each with
//! its own committed rejection, and then commits the fixed refusal without any VM work. These
//! pins fix that outcome so that removing unreachable code cannot change it.

use super::*;
use crate::tx::TransactionRejectionReason;
use iroha_data_model::smart_contract::ContractArtifactId;

const UNAVAILABLE: &str =
    "zk_proof: IvmProved requires the complete native STARK execution relation";
const SOURCE: &str = r"
seiyaku ProvedRefusal {
  kotoage fn write(int value) authorize(anyone) {
    let _value = value;
  }
}
";

/// Compile the fixture contract in ZK mode: the program and its verified manifest.
fn proved_contract() -> (
    Vec<u8>,
    iroha_data_model::smart_contract::manifest::ContractManifest,
) {
    kotodama_lang::compiler::Compiler::new_with_options(kotodama_lang::compiler::CompilerOptions {
        force_zk: true,
        zk_trace_cycles: core::num::NonZeroU64::new(10_000).expect("non-zero trace bound"),
        ..kotodama_lang::compiler::CompilerOptions::default()
    })
    .compile_source_with_manifest(SOURCE)
    .expect("compile the proved-refusal contract")
}

fn fixture_address(authority: &AccountId) -> ContractAddress {
    ContractAddress::derive(
        &"hash:0000000000000000000000000000000000000000000000000000000000000001#C50E"
            .parse()
            .expect("canonical test network id"),
        authority,
        77,
        DataSpaceId::UNIVERSAL,
    )
    .expect("derive the proved-refusal contract address")
}

/// A World where `authority` owns one active instance of the fixture contract. Without
/// `with_manifest` the instance's manifest is missing.
fn bound_world(
    authority: &AccountId,
    (program, manifest): &(
        Vec<u8>,
        iroha_data_model::smart_contract::manifest::ContractManifest,
    ),
    with_manifest: bool,
) -> World {
    let manifest = manifest.clone();
    let code_hash = manifest.code_hash.expect("verified code hash");
    let domain = Domain::new(DomainId::try_new("wonderland", "universal").expect("domain id"))
        .build(authority);
    let account = Account::new(authority.clone()).build(authority);
    let mut world = World::with([domain], [account], []);
    let artifact = ContractArtifactId::new(DataSpaceId::UNIVERSAL, code_hash);
    world.contract_code.insert(artifact, program.clone());
    if with_manifest {
        world.contract_manifests.insert(artifact, manifest);
    }
    let address = fixture_address(authority);
    let binding = crate::smartcontracts::code::ContractSubjectBinding::new_direct(
        &address,
        authority.clone(),
    )
    .with_active_code_hash(code_hash);
    if world.accounts.view().get(&binding.subject).is_none() {
        world.accounts.insert(
            binding.subject.clone(),
            iroha_data_model::account::AccountValue::new(
                iroha_data_model::account::AccountDetails::default(),
            ),
        );
    }
    world.contract_instances.insert(address.clone(), code_hash);
    world
        .contract_subject_addresses
        .insert(binding.subject.clone(), address.clone());
    world.contract_subject_bindings.insert(address, binding);
    world
}

/// A signed carrier for the fixture contract, created at `created_at` since the UNIX epoch.
fn proved_transaction(
    network_id: NetworkId,
    authority: &AccountId,
    keypair: &KeyPair,
    program: &[u8],
    gas_limit: Option<core::num::NonZeroU64>,
    with_entrypoint: bool,
    created_at: std::time::Duration,
) -> SignedTransaction {
    let mut metadata = Metadata::default();
    if with_entrypoint {
        metadata.insert(
            "contract_entrypoint".parse().expect("metadata key"),
            Json::new("write"),
        );
    }
    metadata.insert(
        "contract_payload".parse().expect("metadata key"),
        Json::from(norito::json!({ "value": "5" })),
    );
    metadata.insert(
        "contract_address".parse().expect("metadata key"),
        Json::new(fixture_address(authority).to_string()),
    );
    let mut builder = TransactionBuilder::new(
        network_id,
        authority.clone(),
        FeePaymentIntent::authority(Vec::new(), gas_limit),
    );
    builder.set_creation_time(created_at);
    builder
        .with_metadata(metadata)
        .with_executable(Executable::IvmProved(
            iroha_data_model::transaction::IvmProved {
                bytecode: IvmBytecode::from_compiled(program.to_vec()),
                overlay: Vec::<InstructionBox>::new().into(),
                events_commitment: Hash::new(b"proved-refusal-events"),
                gas_policy_commitment: Hash::new(b"proved-refusal-gas-policy"),
            },
        ))
        .sign(keypair.private_key())
}

/// Execute `transaction` as the next block's only transaction: its committed rejection, the
/// gas the attempt recorded, and whether durable contract State stayed unchanged.
fn execute(state: &State, transaction: &SignedTransaction) -> (ValidationFail, u64, bool) {
    let mut block = state.block(BlockHeader::new(
        nonzero!(2_u64),
        Some(
            state
                .view()
                .latest_block_hash()
                .expect("genuine genesis parent"),
        ),
        None,
        0,
        0,
    ));
    let mut state_tx =
        block.transaction_for_fastpq_testing(Hash::from(transaction.hash_as_entrypoint()));
    state_tx.current_dataspace_id = Some(DataSpaceId::UNIVERSAL);
    state_tx.world.current_dataspace_id = Some(DataSpaceId::UNIVERSAL);
    let initial = state_tx
        .world
        .smart_contract_state
        .iter()
        .map(|(key, value)| (key.clone(), value.clone()))
        .collect::<Vec<_>>();
    let mut ivm_cache = IvmCache::new();
    let error = crate::executor::Executor::Initial
        .execute_transaction(
            &mut state_tx,
            transaction.authority(),
            transaction,
            &mut ivm_cache,
        )
        .map_err(crate::execution_attempt::expect_completed_rejection)
        .expect_err("no profile of this release executes IvmProved");
    let unchanged = state_tx
        .world
        .smart_contract_state
        .iter()
        .map(|(key, value)| (key.clone(), value.clone()))
        .collect::<Vec<_>>()
        == initial;
    (error, state_tx.last_tx_gas_used, unchanged)
}

#[test]
fn ivm_proved_execution_commits_unavailable_relation_after_binding_checks() {
    let contract = proved_contract();
    let program = &contract.0;
    let (authority, keypair) = gen_account_in("wonderland");
    let state = state_after_genesis(bound_world(&authority, &contract, true));
    let transaction = proved_transaction(
        state.network_id,
        &authority,
        &keypair,
        program,
        core::num::NonZeroU64::new(1_000_000),
        true,
        std::time::Duration::ZERO,
    );
    ivm::reset_argument_record_decode_count();
    let (error, gas, unchanged) = execute(&state, &transaction);
    assert_eq!(error, ValidationFail::NotPermitted(UNAVAILABLE.to_owned()));
    assert_eq!(gas, 0, "the refusal records no VM work");
    assert!(unchanged, "the refusal writes no durable contract State");
    assert_eq!(
        ivm::argument_record_decode_count(),
        0,
        "the refusal decodes no argument record"
    );
}

#[test]
fn ivm_proved_binding_check_failures_commit_their_own_rejections_in_order() {
    let contract = proved_contract();
    let program = &contract.0;
    let (authority, keypair) = gen_account_in("wonderland");
    let bound = state_after_genesis(bound_world(&authority, &contract, true));
    let unregistered = state_after_genesis(bound_world(&authority, &contract, false));
    let gas = core::num::NonZeroU64::new(1_000_000);
    let cases = [
        (
            "missing gas limit",
            &bound,
            proved_transaction(
                bound.network_id,
                &authority,
                &keypair,
                program,
                None,
                true,
                std::time::Duration::ZERO,
            ),
        ),
        (
            "manifest missing for the bound instance",
            &unregistered,
            proved_transaction(
                unregistered.network_id,
                &authority,
                &keypair,
                program,
                gas,
                true,
                std::time::Duration::ZERO,
            ),
        ),
        (
            "missing contract_entrypoint metadata",
            &bound,
            proved_transaction(
                bound.network_id,
                &authority,
                &keypair,
                program,
                gas,
                false,
                std::time::Duration::ZERO,
            ),
        ),
    ];
    let observed = cases
        .iter()
        .map(|(label, state, transaction)| {
            let (error, gas, unchanged) = execute(state, transaction);
            assert_eq!(gas, 0, "{label}: no VM work precedes the refusal");
            assert!(unchanged, "{label}: no durable contract State changes");
            (*label, error)
        })
        .collect::<Vec<_>>();
    assert_eq!(
        observed,
        [
            (
                "missing gas limit",
                ValidationFail::NotPermitted("missing gas limit in fee payment intent".to_owned()),
            ),
            (
                // The selector's permission check reads the retained signed manifest before
                // the pre-registration check would.
                "manifest missing for the bound instance",
                ValidationFail::NotPermitted(
                    "contract permission requires the current signed manifest".to_owned(),
                ),
            ),
            (
                "missing contract_entrypoint metadata",
                ValidationFail::NotPermitted(
                    "self-describing proved raw-IVM contract dispatch requires explicit contract_entrypoint metadata"
                        .to_owned(),
                ),
            ),
        ]
    );
}

#[test]
fn block_carrying_ivm_proved_is_valid_and_commits_the_same_rejection() {
    let contract = proved_contract();
    let program = &contract.0;
    let (authority, keypair) = gen_account_in("wonderland");
    let state = State::new(
        bound_world(&authority, &contract, true),
        Kura::blank_kura_for_testing(),
        query::store::LiveQueryStore::start_test(),
    );
    let chain = crate::block::tests::component_chain(state);
    let state = chain.state();
    // Block validation checks expiry against the block's own time, so the carrier is current.
    let transaction = proved_transaction(
        state.network_id,
        &authority,
        &keypair,
        program,
        core::num::NonZeroU64::new(1_000_000),
        true,
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock after the UNIX epoch"),
    );
    // The stateless predicate a validating peer applies to block transactions admits it.
    let (max_clock_drift, limits) = {
        let view = state.world.view();
        let parameters = view.parameters();
        (
            parameters.sumeragi().max_clock_drift(),
            parameters.transaction(),
        )
    };
    let (_clock, time_source) =
        iroha_primitives::time::TimeSource::new_mock(transaction.creation_time());
    let accepted = crate::tx::AcceptedTransaction::accept_with_time_source(
        transaction,
        &state.network_id,
        max_clock_drift,
        limits,
        &iroha_data_model::crypto_admission_policy::CryptoAdmissionPolicyV1::new(vec![
            iroha_crypto::Algorithm::Ed25519,
            iroha_crypto::Algorithm::Secp256k1,
        ])
        .expect("this stateless fixture selects Ed25519 and Secp256k1"),
        &time_source,
    )
    .expect("stateless block-transaction admission accepts the carrier");
    let block = crate::block::BlockBuilder::new(vec![accepted])
        .chain(
            0,
            state
                .view()
                .latest_block()
                .expect("parent block read")
                .as_deref(),
        )
        .sign(keypair.private_key())
        .unpack(|_| {});
    let (mut state_block, recorder) =
        crate::block::ValidBlock::start_component_execution(&block.clone().into(), state)
            .expect("writer-first component execution");
    let valid = block
        .validate_and_record_transactions(&mut state_block, recorder)
        .unpack(|_| {});
    assert_eq!(
        valid.as_ref().network_entrypoints().count(),
        1,
        "the block keeps its one transaction"
    );
    let (output_index, output) = valid
        .as_ref()
        .network_output_at(0)
        .expect("the carrier has its Network output");
    assert_eq!(output_index, 0);
    assert!(
        matches!(
            &output.result.0,
            Err(TransactionRejectionReason::Validation(ValidationFail::NotPermitted(message)))
                if message == UNAVAILABLE
        ),
        "{:?}",
        output.result.0
    );
}
