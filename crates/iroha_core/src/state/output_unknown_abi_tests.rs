//! Contracts bound to stored code with an ABI this release does not implement: every caller gets
//! an ordinary refusal, nothing runs and their state stays.

use super::*;
use crate::{smartcontracts::ivm::cache::IvmCache, state::world_projection::WorldStateAccumulator};
use iroha_data_model::{
    IntoKeyValue, ValidationFail,
    events::{
        EventFilterBox,
        data::prelude::AccountEventFilter,
        pipeline::{BlockEventFilter, BlockStatus},
        time::{ExecutionTime, Schedule, TimeEventFilter},
    },
    executor::{ArtifactAbiHashMismatchInfo, IvmAdmissionError},
    isi::{error::InstructionExecutionError, smart_contract_code::ActivateContractInstance},
    smart_contract::{ContractAddress, ContractArtifactId, manifest::ContractManifest},
    transaction::{
        IvmBytecode, SignedTransaction,
        error::TransactionRejectionReason,
        executable::{ContractInvocation, ExecutableBatchItem},
    },
};
use iroha_model_base::{state_path::StatePath, topology::DataSpaceId};
use ivm_abi::metadata::{HEADER_ABI_HASH_OFFSET, HEADER_SIZE};

/// Counts its runs in `Applied[1]`, so a run shows whether it read the carried state.
const SOURCE: &str = r"
seiyaku Kept {
  event Progress { bool flag; }
  state StateMap<int, int> Applied;
  kotoage fn run() authorize(anyone) {
    Applied[1] = Applied.get(1).unwrap_or(0) + 1;
    emit Progress { flag: true };
  }
}
";
/// Another program for the same address and state.
const REPLACEMENT: &str = r"
seiyaku Kept {
  event Progress { bool flag; }
  state StateMap<int, int> Applied;
  kotoage fn run() authorize(anyone) {
    Applied[2] = Applied.get(1).unwrap_or(0) + 1;
    emit Progress { flag: true };
  }
}
";
/// Names no release.
const UNKNOWN_ABI: [u8; 32] = [0x5e; 32];
const GAS: u64 = 1_000_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Caller {
    Network,
    /// A call inside a mixed batch of the same transaction.
    Batch,
    /// The program itself in the transaction, without its address.
    ByValue,
    Pipeline,
    Time,
    Data,
    ByCall,
}

impl Caller {
    const ALL: [Self; 7] = [
        Self::Network,
        Self::Batch,
        Self::ByValue,
        Self::Pipeline,
        Self::Time,
        Self::Data,
        Self::ByCall,
    ];
}

/// Everything one execution of a block can change.
#[derive(Debug, PartialEq, Eq)]
struct Observed {
    rows: String,
    ok: bool,
    reason: String,
    rejection: Option<TransactionRejectionReason>,
    events: usize,
    gas: u64,
    applied: Vec<(String, Vec<u8>)>,
    root: iroha_data_model::sumeragi_finality::KeyedStateRoot,
}

/// `program` under an ABI hash that no release has. Its code would run if anything looked
/// past the header.
fn with_unknown_abi(program: &[u8]) -> Vec<u8> {
    let mut bytes = program.to_vec();
    bytes[HEADER_ABI_HASH_OFFSET..HEADER_SIZE].copy_from_slice(&UNKNOWN_ABI);
    bytes
}

/// The reason the header check gives.
fn refusal() -> String {
    ivm::ProgramMetadata::parse(&with_unknown_abi(&ivm::ProgramMetadata::default().encode()))
        .expect_err("an unknown ABI never parses")
        .to_string()
}

/// Contract invocation and overlay preparation project the header failure onto the wire error.
fn expected_admission() -> IvmAdmissionError {
    IvmAdmissionError::ArtifactAbiHashMismatch(ArtifactAbiHashMismatchInfo {
        expected: Hash::prehashed(ivm::syscalls::compute_abi_hash(ivm::SyscallPolicy::AbiV1)),
        actual: Hash::prehashed(UNKNOWN_ABI),
    })
}

fn compiled(source: &str) -> (Vec<u8>, ContractManifest) {
    let (bytes, manifest) = kotodama_lang::compiler::Compiler::new()
        .compile_source_with_manifest(source)
        .expect("compile fixture");
    let signing = crate::manifest_signing_test_support::ManifestSigningFixture::new();
    let manifest = manifest
        .try_signed(signing.context(), signing.max_frame_bytes(), &ALICE_KEYPAIR)
        .expect("sign fixture manifest");
    (bytes, manifest)
}

fn artifact(code_hash: Hash) -> ContractArtifactId {
    ContractArtifactId::new(DataSpaceId::UNIVERSAL, code_hash)
}

/// A State whose contract is bound to `bytes`, without any admission of them.
fn install(bytes: Vec<u8>, manifest: ContractManifest) -> (State, ContractInvocation) {
    let state = fixture(65_536, None);
    let hash = ivm::contract_code_hash(&bytes);
    let address = ContractAddress::derive(&state.network_id, &ALICE_ID, 61, DataSpaceId::UNIVERSAL)
        .expect("derive fixture contract");
    let binding =
        crate::smartcontracts::code::ContractSubjectBinding::new_direct(&address, ALICE_ID.clone())
            .with_active_code_hash(hash);
    {
        let (mut setup, _recording) = output_fixture_setup(&state);
        let mut tx = setup.transaction_for_callback_testing();
        let (subject, value) = Account::new(binding.subject.clone())
            .build(&ALICE_ID)
            .into_key_value();
        tx.world.accounts.insert(subject, value);
        tx.world.contract_manifests.insert(artifact(hash), manifest);
        tx.world.contract_code.insert(artifact(hash), bytes);
        tx.world.contract_instances.insert(address.clone(), hash);
        tx.world
            .contract_subject_addresses
            .insert(binding.subject.clone(), address.clone());
        tx.world
            .contract_subject_bindings
            .insert(address.clone(), binding);
        tx.apply();
        setup.commit_world_overlay_for_testing().unwrap();
    }
    (
        state,
        ContractInvocation {
            contract_address: address,
            expected_code_hash: hash,
            entrypoint: "run".to_owned(),
            arguments: None,
        },
    )
}

fn write(state: &State, rows: &[(String, Vec<u8>)]) {
    let mut world = state.world.block();
    for (path, value) in rows {
        world
            .smart_contract_state
            .insert(path.parse::<StatePath>().unwrap(), value.clone());
    }
    world.commit();
}

/// The rows after one more run of the bound contract, which must complete.
fn rows_after_run(state: &State, invocation: &ContractInvocation) -> Vec<(String, Vec<u8>)> {
    let observed = execute_once(state, &call(state, invocation));
    assert!(observed.ok, "{}", observed.reason);
    assert_eq!((observed.applied.len(), observed.events), (1, 1));
    observed.applied
}

/// A State whose contract is bound to the working fixture program under an unknown ABI hash and
/// owns the rows of an earlier run.
fn retained() -> (State, ContractInvocation, Vec<(String, Vec<u8>)>) {
    let (program, mut manifest) = compiled(SOURCE);
    let bytes = with_unknown_abi(&program);
    let hash = ivm::contract_code_hash(&bytes);
    let (state, invocation) = install(program, manifest.clone());
    let rows = rows_after_run(&state, &invocation);
    write(&state, &rows);
    *state.trigger_ivm_cache.lock() = IvmCache::new();
    manifest.code_hash = Some(hash);
    let address = invocation.contract_address.clone();
    let mut world = state.world.block();
    world.contract_code.insert(artifact(hash), bytes);
    world.contract_manifests.insert(artifact(hash), manifest);
    world
        .contract_code
        .remove(artifact(invocation.expected_code_hash));
    world
        .contract_manifests
        .remove(artifact(invocation.expected_code_hash));
    world.contract_instances.insert(address.clone(), hash);
    let lifecycle = &mut world
        .contract_subject_bindings
        .get_mut(&address)
        .unwrap()
        .lifecycle;
    lifecycle.active_code_hash = Some(hash);
    lifecycle.retained_code_hash = Some(hash);
    world.commit();
    let invocation = ContractInvocation {
        expected_code_hash: hash,
        ..invocation
    };
    (state, invocation, rows)
}

fn transaction(state: &State, executable: Executable) -> SignedTransaction {
    let mut builder = TransactionBuilder::new(
        state.network_id,
        ALICE_ID.clone(),
        FeePaymentIntent::authority(vec![], std::num::NonZeroU64::new(GAS)),
    );
    builder.set_creation_time(output_fixture_input_time(state));
    builder
        .with_executable(executable)
        .sign(ALICE_KEYPAIR.private_key())
}

fn block_of(state: &State, executable: Executable) -> SignedBlock {
    carrier(
        state,
        vec![TransactionEntrypoint::External(transaction(
            state, executable,
        ))],
    )
}

fn call(state: &State, invocation: &ContractInvocation) -> SignedBlock {
    block_of(state, Executable::ContractCall(invocation.clone()))
}

fn instructions(state: &State, instruction: InstructionBox) -> SignedBlock {
    carrier(
        state,
        vec![input(
            state,
            vec![instruction],
            FeePaymentIntent::authority(vec![], None),
            false,
        )],
    )
}

/// Register the program as the callback of `caller` and return the block that reaches it.
fn source(state: &State, invocation: &ContractInvocation, caller: Caller) -> SignedBlock {
    let id: TriggerId = "kept_callback".parse().unwrap();
    let plain = || Log::new(Level::DEBUG, "root".into()).into();
    let filter: EventFilterBox = match caller {
        Caller::Network => return call(state, invocation),
        Caller::Batch => {
            let items = vec![ExecutableBatchItem::ContractCall(invocation.clone())];
            return block_of(state, Executable::Batch(items.into()));
        }
        Caller::ByValue => {
            let view = state.view();
            let bytes = view
                .world()
                .contract_code()
                .get(&artifact(invocation.expected_code_hash))
                .unwrap()
                .clone();
            let bytecode = IvmBytecode::from_compiled(bytes);
            return block_of(state, Executable::Ivm(bytecode));
        }
        Caller::Pipeline => BlockEventFilter::new()
            .for_status(BlockStatus::Approved)
            .into(),
        Caller::Time => TimeEventFilter::new(ExecutionTime::Schedule(Schedule::starting_at(
            Duration::from_millis(output_fixture_parent_time(state) + 1),
        )))
        .into(),
        Caller::Data => EventFilterBox::Data(
            AccountEventFilter::new()
                .for_account(ALICE_ID.clone())
                .into(),
        ),
        Caller::ByCall => ExecuteTriggerEventFilter::new()
            .for_trigger(id.clone())
            .under_authority(ALICE_ID.clone())
            .into(),
    };
    if caller == Caller::Pipeline {
        let mut parameters = crate::state::parameter_cell_block_for_testing(&state.world)
            .expect("fund original parameter Cell acquisition");
        let mut policy = parameters.get().block().execution_output();
        policy.max_pipeline_triggers = 1;
        crate::state::set_parameter_cell_for_testing(
            &mut parameters,
            Parameter::Block(BlockParameter::ExecutionOutput(policy)),
            state.world.sccp_committee_generations.allocation_budget(),
        )
        .expect("valid fixture parameters");
        parameters.commit();
    }
    let (mut setup, _recording) = output_fixture_setup(state);
    let mut tx = setup.transaction_for_callback_testing();
    let action = Action::new(
        Executable::ContractCall(invocation.clone()),
        Repeats::Exactly(1),
        ALICE_ID.clone(),
        filter,
    )
    .unwrap();
    Register::trigger(Trigger::new(id.clone(), action))
        .execute(&ALICE_ID, &mut tx)
        .unwrap();
    tx.apply();
    setup.commit_world_overlay_for_testing().unwrap();
    let instruction = match caller {
        Caller::Data => {
            SetKeyValue::account(ALICE_ID.clone(), "cause".parse().unwrap(), Json::new(1)).into()
        }
        Caller::ByCall => ExecuteTrigger::new(id).into(),
        _ => plain(),
    };
    instructions(state, instruction)
}

fn outputs<'a>(block: &'a StateBlock<'_>) -> &'a RetainedExecutionOutputs {
    super::retained(block)
}

/// Execute `source` on `state` without committing it.
fn execute_once(state: &State, source: &SignedBlock) -> Observed {
    let (mut block, _recording) = recorded_network_block(state, source);
    block.reserve_ordinary_execution_outputs(source).unwrap();
    block
        .produce_ordinary_execution_outputs(source, |producer| {
            producer.execute_network_sources(None)?;
            producer.execute_pipeline_outputs()?;
            producer.execute_scheduled_time_outputs()
        })
        .unwrap();
    let rows = &outputs(&block).rows;
    let failed = rows.iter().find(|row| !row.result().is_ok());
    let applied = block
        .world
        .smart_contract_state
        .iter()
        .filter(|(path, _)| path.to_string().contains("/Applied"))
        .map(|(path, value)| (path.to_string(), value.clone()))
        .collect();
    Observed {
        ok: failed.is_none(),
        reason: failed.map_or_else(String::new, |row| format!("{:?}", row.result())),
        rejection: match failed {
            Some(ExecutionOutputV1::Network(row)) => row.result.as_ref().err().cloned(),
            _ => None,
        },
        events: rows
            .iter()
            .map(|row| row.result().contract_events().len())
            .sum(),
        gas: block.gas_used_in_block,
        applied,
        // The fixtures seed baseline World rows directly before execution.
        root: WorldStateAccumulator::capture(&block.world)
            .unwrap()
            .baseline_root()
            .unwrap()
            .into(),
        rows: format!("{rows:?}"),
    }
}

/// Execute `instruction` as the owner and commit it.
fn apply(state: &State, instruction: impl Execute) -> Result<(), InstructionExecutionError> {
    let (mut setup, _recording) = output_fixture_setup(state);
    let mut tx = setup.transaction_for_callback_testing();
    let result = instruction.execute(&ALICE_ID, &mut tx);
    if result.is_ok() {
        tx.apply();
        setup.commit_world_overlay_for_testing().unwrap();
    }
    result
}

fn binding(state: &State, address: &ContractAddress) -> (Option<Hash>, u64) {
    let view = state.view();
    let lifecycle = &view
        .world()
        .contract_subject_bindings()
        .get(address)
        .unwrap()
        .lifecycle;
    assert_eq!(
        view.world().contract_instances().get(address).copied(),
        lifecycle.active_code_hash
    );
    (lifecycle.active_code_hash, lifecycle.revision)
}

#[test]
fn every_caller_of_code_with_an_unknown_abi_is_refused_and_its_state_stays() {
    for caller in Caller::ALL {
        let (state, invocation, rows) = retained();
        let source = source(&state, &invocation, caller);
        let cold = execute_once(&state, &source);
        let case = format!("{caller:?}: {}", cold.reason);
        assert!(!cold.ok, "{case}");
        match caller {
            Caller::Network => assert_eq!(
                cold.rejection,
                Some(TransactionRejectionReason::Validation(
                    ValidationFail::IvmAdmission(expected_admission()),
                )),
                "{case}"
            ),
            // Inline bytecode must pass transaction metadata limits before dispatch.
            Caller::ByValue => assert_eq!(
                cold.rejection,
                Some(TransactionRejectionReason::LimitCheck(
                    iroha_data_model::transaction::error::TransactionLimitError {
                        reason: format!("Failed to parse IVM metadata: {}", refusal()),
                    }
                )),
                "{case}"
            ),
            _ => assert!(cold.reason.contains(&refusal()), "{case}"),
        }
        assert_eq!((cold.events, &cold.applied), (0, &rows), "{case}");
        // Nothing prepared remains that a repeated or later run could use.
        assert_eq!(execute_once(&state, &source), cold, "{case}");
        *state.trigger_ivm_cache.lock() = IvmCache::new();
        assert_eq!(execute_once(&state, &source), cold, "{case}");
    }
}

#[test]
fn views_and_overlays_find_no_program_in_code_with_an_unknown_abi() {
    let (state, invocation, rows) = retained();
    let hash = invocation.expected_code_hash;
    let view = state.view();
    let world = view.world();
    let bytes = world.contract_code().get(&artifact(hash)).unwrap();
    let queries = parking_lot::Mutex::new(IvmCache::new());
    let prepared = view.prepared_contract_cache();
    for _ in 0..2 {
        let error = IvmCache::prepare_query(&queries, world, hash, bytes)
            .err()
            .expect("no view of an unknown ABI");
        assert_eq!(error.to_string(), refusal());
        assert!(prepared.get_in_world(world, hash).is_none());
        assert!(
            prepared
                .get_or_prepare_in_world(world, hash, bytes)
                .is_err()
        );
    }
    let queued = transaction(&state, Executable::ContractCall(invocation.clone()));
    let error = crate::pipeline::overlay::build_overlay_for_transaction(&queued, &view)
        .err()
        .expect("no overlay of an unknown ABI");
    let crate::pipeline::overlay::OverlayBuildError::HeaderPolicy(reason) = error else {
        panic!("expected a header policy refusal, got {error:?}");
    };
    assert_eq!(reason, expected_admission());
    // Everything but execution stays readable.
    assert_eq!(
        world.contract_instances().get(&invocation.contract_address),
        Some(&hash)
    );
    assert!(world.contract_manifests().get(&artifact(hash)).is_some());
    for (path, value) in &rows {
        assert_eq!(
            world
                .smart_contract_state()
                .get(&path.parse::<StatePath>().unwrap()),
            Some(value)
        );
    }
}

#[test]
fn the_owner_gets_an_ordinary_refusal_when_the_bound_code_has_an_unknown_abi() {
    let (state, invocation, _) = retained();
    let address = invocation.contract_address;
    let before = binding(&state, &address);
    let (code, manifest) = compiled(REPLACEMENT);
    let replacement = ivm::contract_code_hash(&code);
    let mut world = state.world.block();
    world.contract_code.insert(artifact(replacement), code);
    world
        .contract_manifests
        .insert(artifact(replacement), manifest);
    world.commit();
    // The state layout of the bound code cannot be read, so no replacement can be compared.
    let activate = || {
        apply(
            &state,
            ActivateContractInstance {
                contract_address: address.clone(),
                expected_revision: before.1,
                code_hash: replacement,
            },
        )
    };
    let error = activate().unwrap_err();
    assert!(
        matches!(error, InstructionExecutionError::InvariantViolation(_)),
        "{error:?}"
    );
    assert_eq!(activate().unwrap_err(), error);
    assert_eq!(binding(&state, &address), before);
}
