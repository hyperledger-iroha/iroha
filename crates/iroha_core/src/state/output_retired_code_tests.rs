//! Contracts still bound to code of a retired release, as an upgrade in place leaves them: every
//! dispatch refuses them, their state stays, and their owner replaces them by ordinary
//! instructions.

use super::*;
use crate::{
    runtime::retired_host_profile::{stamped_on, test_support::Format},
    smartcontracts::ivm::cache::IvmCache,
    state::world_projection::WorldStateAccumulator,
};
use iroha_data_model::{
    IntoKeyValue, ValidationFail,
    events::{
        EventFilterBox,
        data::prelude::AccountEventFilter,
        pipeline::{BlockEventFilter, BlockStatus},
        time::{ExecutionTime, Schedule, TimeEventFilter},
    },
    executor::{ArtifactAbiHashMismatchInfo, IvmAdmissionError},
    isi::{
        error::InstructionExecutionError,
        smart_contract_code::{
            ActivateContractInstance, DeactivateContractInstance, RegisterSmartContractBytes,
            RegisterSmartContractCode,
        },
    },
    smart_contract::{ContractAddress, ContractArtifactId, manifest::ContractManifest},
    transaction::{
        IvmBytecode, SignedTransaction,
        error::TransactionRejectionReason,
        executable::{ContractInvocation, ExecutableBatchItem},
    },
};
use iroha_model_base::{state_path::StatePath, topology::DataSpaceId};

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
/// The first program with a trigger of its own, which runs in every block.
const TRIGGERED: &str = r"
seiyaku Kept {
  event Progress { bool flag; }
  state StateMap<int, int> Applied;
  kotoage fn run() authorize(anyone) {
    Applied[1] = Applied.get(1).unwrap_or(0) + 1;
    emit Progress { flag: true };
  }
  trigger wake -> run { on time pre_commit; }
}
";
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

/// Contract invocation and overlay preparation project the header failure onto the
/// wire error. The 48-byte format reaches the ABI hash check.
fn expected_admission(format: Format) -> IvmAdmissionError {
    match format {
        Format::Original | Format::Older => IvmAdmissionError::UnsupportedAbiVersion(0),
        Format::Later => IvmAdmissionError::ArtifactAbiHashMismatch(ArtifactAbiHashMismatchInfo {
            expected: Hash::prehashed(ivm::syscalls::compute_abi_hash(ivm::SyscallPolicy::AbiV1)),
            actual: Hash::prehashed(format.abi_hash()),
        }),
    }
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

/// A State whose contract is bound to a retired original and owns the rows of an earlier run.
///
/// The original is the working fixture program under a retired header, so it would run if any
/// path looked past that header.
fn retained(format: Format) -> (State, ContractInvocation, Vec<(String, Vec<u8>)>) {
    retained_from(SOURCE, format)
}

fn retained_from(
    source: &str,
    format: Format,
) -> (State, ContractInvocation, Vec<(String, Vec<u8>)>) {
    let (program, mut manifest) = compiled(source);
    let bytes = format.stamp(&program);
    assert!(stamped_on(&bytes));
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
    let keyed = crate::runtime::keyed_state::selected(block.world.runtime_selection.get());
    if keyed {
        // The normal output seal stages the paid input set before projecting keyed State,
        // including rejected entrypoints. This fixture stops before sealing the block.
        block
            .stage_prepaid_ordinary_carrier_membership(
                source,
                source.header().height().try_into().unwrap(),
            )
            .unwrap();
    }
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
        // The snapshot chain commits keyed State, including rows outside World.
        // The other fixtures seed baseline World rows directly before execution.
        root: if keyed {
            block.world_state_transition().unwrap().world_state_root
        } else {
            WorldStateAccumulator::capture(&block.world)
                .unwrap()
                .baseline_root()
                .unwrap()
                .into()
        },
        rows: format!("{rows:?}"),
    }
}

/// Authenticate the first ordinary snapshot against its certified successor and replay it.
fn restore(chain: &mut crate::sumeragi::test_chain::CertifiedTestChain) -> std::sync::Arc<State> {
    use std::sync::Arc;

    chain.commit(Vec::new());
    let snapshot = crate::snapshot::CapturedStateSnapshot::capture(chain.state()).unwrap();
    chain.commit(Vec::new());
    let state = chain.state();
    let mut restored = crate::state::deserialize::KuraSeed {
        execution_budget: iroha_allocation::AllocationBudget::new(
            iroha_config::parameters::defaults::pipeline::IVM_EXECUTION_MAX_BYTES,
        ),
        lane_manifests: state.lane_manifests.read().clone(),
        kura: Arc::clone(chain.kura()),
        query_handle: LiveQueryStore::start_test(),
        #[cfg(feature = "telemetry")]
        telemetry: crate::telemetry::StateTelemetry::default(),
    }
    .into_state_from_json_str_with_configured_nexus(snapshot.as_json(), state.nexus_snapshot())
    .expect("a retained original is valid stored state");
    restored.set_gov(state.gov.clone());
    restored.set_pipeline(state.pipeline.clone());
    restored.install_node_fraud_monitoring(state.fraud_monitoring.clone());
    let restored: Arc<State> = Arc::from(restored);
    assert_eq!(restored.committed_height(), 2);
    let _prepared = crate::sumeragi::node::prepare(crate::sumeragi::node::PrepareInputs {
        state: Arc::clone(&restored),
        events: tokio::sync::broadcast::channel(16).0,
        genesis: None,
        genesis_account: chain.genesis_account().clone(),
        consensus_mode: iroha_data_model::parameter::system::ConsensusMode::Permissioned,
    })
    .expect("authenticate the keyed snapshot and replay the certified successor");
    assert_eq!(restored.committed_height(), 3);
    assert_eq!(
        restored.verify_replayed_state_commitment().unwrap(),
        state.verify_replayed_state_commitment().unwrap()
    );
    restored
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
fn every_dispatch_refuses_a_retained_original_and_leaves_its_state() {
    for format in Format::ALL {
        for caller in Caller::ALL {
            let (state, invocation, rows) = retained(format);
            let source = source(&state, &invocation, caller);
            let cold = execute_once(&state, &source);
            let case = format!("{format:?} {caller:?}: {}", cold.reason);
            assert!(!cold.ok, "{case}");
            match caller {
                Caller::Network => assert_eq!(
                    cold.rejection,
                    Some(TransactionRejectionReason::Validation(
                        ValidationFail::IvmAdmission(expected_admission(format)),
                    )),
                    "{case}"
                ),
                // Inline bytecode must pass transaction metadata limits before dispatch.
                Caller::ByValue => assert_eq!(
                    cold.rejection,
                    Some(TransactionRejectionReason::LimitCheck(
                        iroha_data_model::transaction::error::TransactionLimitError {
                            reason: format!("Failed to parse IVM metadata: {}", format.refusal()),
                        }
                    )),
                    "{case}"
                ),
                _ => assert!(cold.reason.contains(&format.refusal()), "{case}"),
            }
            assert_eq!((cold.events, &cold.applied), (0, &rows), "{case}");
            // Nothing prepared remains that a repeated or later run could use.
            assert_eq!(execute_once(&state, &source), cold, "{case}");
            *state.trigger_ivm_cache.lock() = IvmCache::new();
            assert_eq!(execute_once(&state, &source), cold, "{case}");
        }
    }
}

#[test]
fn views_overlays_and_access_planning_find_no_program_in_a_retained_original() {
    for format in Format::ALL {
        let (state, invocation, rows) = retained(format);
        let hash = invocation.expected_code_hash;
        let view = state.view();
        let world = view.world();
        let bytes = world.contract_code().get(&artifact(hash)).unwrap();
        let queries = parking_lot::Mutex::new(IvmCache::new());
        let prepared = view.prepared_contract_cache();
        for _ in 0..2 {
            let error = IvmCache::prepare_query(&queries, world, hash, bytes)
                .err()
                .expect("no view of a retained original");
            assert_eq!(error.to_string(), format.refusal());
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
            .expect("no overlay of a retained original");
        let crate::pipeline::overlay::OverlayBuildError::HeaderPolicy(reason) = error else {
            panic!("expected a header policy refusal, got {error:?}");
        };
        assert_eq!(reason, expected_admission(format));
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
}

#[test]
fn a_node_restored_from_a_snapshot_refuses_a_retained_original_alike() {
    use std::mem::swap;

    use crate::sumeragi::test_chain::CertifiedTestChain;

    for format in Format::ALL {
        let (mut original, invocation, rows) = retained(format);
        // Seed the carried contract before genesis so the authenticated keyed history
        // includes its retired bytes, binding and the state of its earlier run.
        let mut component = state(65_536);
        let world = &mut component.world;
        crate::runtime::keyed_state::install_for_test(world);
        let address = &invocation.contract_address;
        for id in [ALICE_ID.clone(), address.subject_id()] {
            let account = original.world.accounts.view().get(&id).unwrap().clone();
            world.accounts.insert(id, account);
        }
        let source = &mut original.world;
        swap(&mut world.contract_code, &mut source.contract_code);
        swap(
            &mut world.contract_manifests,
            &mut source.contract_manifests,
        );
        swap(
            &mut world.contract_instances,
            &mut source.contract_instances,
        );
        swap(
            &mut world.contract_subject_bindings,
            &mut source.contract_subject_bindings,
        );
        swap(
            &mut world.contract_subject_addresses,
            &mut source.contract_subject_addresses,
        );
        swap(
            &mut world.smart_contract_state,
            &mut source.smart_contract_state,
        );
        let policy = *world.parameters.view().get().pipeline_policy();
        let mut chain =
            CertifiedTestChain::start(output_fixture_config(component, policy)).unwrap();
        let restored = restore(&mut chain);
        let tx = transaction(chain.state(), Executable::ContractCall(invocation));
        let source = chain.proposal(None, vec![tx]);
        let expected = execute_once(chain.state(), &source);
        assert!(!expected.ok);
        assert_eq!(
            expected.rejection,
            Some(TransactionRejectionReason::Validation(
                ValidationFail::IvmAdmission(expected_admission(format)),
            ))
        );
        assert_eq!((expected.events, &expected.applied), (0, &rows));
        assert_eq!(execute_once(&restored, &source), expected);
    }
}

#[test]
fn the_owner_replaces_a_retained_original_and_the_new_code_reads_its_state() {
    for format in Format::ALL {
        let (state, old, rows) = retained(format);
        let address = old.contract_address.clone();
        let original = old.expected_code_hash;
        let evidence = {
            let view = state.view();
            let world = view.world();
            (
                world
                    .contract_code()
                    .get(&artifact(original))
                    .unwrap()
                    .clone(),
                world
                    .contract_manifests()
                    .get(&artifact(original))
                    .unwrap()
                    .clone(),
            )
        };
        let (code, manifest) = compiled(REPLACEMENT);
        let replacement = ivm::contract_code_hash(&code);
        let new = ContractInvocation {
            expected_code_hash: replacement,
            ..old.clone()
        };
        // Neither the original nor its future replacement runs before the rebind.
        for invocation in [&old, &new] {
            assert!(!execute_once(&state, &call(&state, invocation)).ok);
        }

        apply(
            &state,
            RegisterSmartContractBytes {
                artifact_id: artifact(replacement),
                code,
            },
        )
        .expect("upload");
        apply(
            &state,
            RegisterSmartContractCode {
                artifact_id: artifact(replacement),
                manifest,
            },
        )
        .expect("register the signed manifest");
        let activate = |code_hash, expected_revision| ActivateContractInstance {
            contract_address: address.clone(),
            expected_revision,
            code_hash,
        };
        let (_, revision) = binding(&state, &address);
        apply(&state, activate(replacement, revision)).expect("the ordinary rebind");
        assert_eq!(binding(&state, &address), (Some(replacement), revision + 1));

        let observed = execute_once(&state, &call(&state, &new));
        assert!(observed.ok, "{format:?}: {}", observed.reason);
        assert_eq!(observed.events, 1);
        // The replacement read the carried count of one run and wrote two beside it.
        let two = {
            let (code, manifest) = compiled(SOURCE);
            let (reference, invocation) = install(code, manifest);
            let first = rows_after_run(&reference, &invocation);
            assert_eq!(first[0].1, rows[0].1);
            write(&reference, &first);
            rows_after_run(&reference, &invocation)[0].1.clone()
        };
        assert_ne!(two, rows[0].1);
        assert_eq!(observed.applied.len(), 2);
        assert!(
            observed.applied.contains(&rows[0]),
            "the carried row is unchanged"
        );
        let written = observed
            .applied
            .iter()
            .find(|row| **row != rows[0])
            .unwrap();
        assert_eq!(written.1, two);
        // A call that still names the original is refused, and the original never returns.
        assert!(!execute_once(&state, &call(&state, &old)).ok);
        let error = apply(&state, activate(original, revision + 1)).unwrap_err();
        format.assert_activation_refusal(error);

        apply(
            &state,
            DeactivateContractInstance {
                contract_address: address.clone(),
                expected_revision: revision + 1,
                reason: None,
            },
        )
        .expect("a later unbind");
        assert_eq!(binding(&state, &address), (None, revision + 2));
        assert!(!execute_once(&state, &call(&state, &new)).ok);

        // The original's bytes, manifest and state are still there.
        let view = state.view();
        let world = view.world();
        assert_eq!(
            world.contract_code().get(&artifact(original)),
            Some(&evidence.0)
        );
        assert_eq!(
            world.contract_manifests().get(&artifact(original)),
            Some(&evidence.1)
        );
        assert_eq!(
            world
                .smart_contract_state()
                .get(&rows[0].0.parse::<StatePath>().unwrap()),
            Some(&rows[0].1)
        );
    }
}

#[test]
fn an_unbound_original_can_be_replaced_but_never_bound_again() {
    for format in Format::ALL {
        let (state, invocation, _) = retained(format);
        let address = invocation.contract_address;
        let original = invocation.expected_code_hash;
        let (_, revision) = binding(&state, &address);
        apply(
            &state,
            DeactivateContractInstance {
                contract_address: address.clone(),
                expected_revision: revision,
                reason: None,
            },
        )
        .expect("the owner unbinds the original itself");
        let activate = |code_hash| ActivateContractInstance {
            contract_address: address.clone(),
            expected_revision: revision + 1,
            code_hash,
        };
        let error = apply(&state, activate(original)).unwrap_err();
        format.assert_activation_refusal(error);
        let (code, manifest) = compiled(REPLACEMENT);
        let replacement = ivm::contract_code_hash(&code);
        {
            let mut world = state.world.block();
            world.contract_code.insert(artifact(replacement), code);
            world
                .contract_manifests
                .insert(artifact(replacement), manifest);
            world.commit();
        }
        apply(&state, activate(replacement)).expect("replace after the unbind");
        assert_eq!(binding(&state, &address), (Some(replacement), revision + 2));
    }
}

#[test]
fn replacing_or_unbinding_a_retained_original_removes_its_triggers() {
    use crate::smartcontracts::code::registered_manifest::RegisteredManifest;

    for (format, replace) in [(Format::Original, true), (Format::Later, false)] {
        let (state, invocation, rows) = retained_from(TRIGGERED, format);
        let address = invocation.contract_address.clone();
        let ids = {
            let view = state.view();
            RegisteredManifest::get(view.world(), &artifact(invocation.expected_code_hash))
                .unwrap()
                .trigger_ids()
        };
        assert_eq!(ids.len(), 1);
        let action = Action::new(
            Executable::ContractCall(invocation.clone()),
            Repeats::Indefinitely,
            ALICE_ID.clone(),
            TimeEventFilter::new(ExecutionTime::PreCommit),
        )
        .unwrap();
        apply(
            &state,
            Register::trigger(Trigger::new(ids[0].clone(), action)),
        )
        .expect("the trigger the original had registered");
        // Carried over, it is refused in every block and changes nothing.
        let quiet = || instructions(&state, Log::new(Level::DEBUG, "root".into()).into());
        let observed = execute_once(&state, &quiet());
        assert!(!observed.ok);
        assert!(
            observed.reason.contains(&format.refusal()),
            "{}",
            observed.reason
        );
        assert_eq!((observed.events, &observed.applied), (0, &rows));

        let (_, revision) = binding(&state, &address);
        if replace {
            let (code, manifest) = compiled(REPLACEMENT);
            let code_hash = ivm::contract_code_hash(&code);
            let mut world = state.world.block();
            world.contract_code.insert(artifact(code_hash), code);
            world
                .contract_manifests
                .insert(artifact(code_hash), manifest);
            world.commit();
            apply(
                &state,
                ActivateContractInstance {
                    contract_address: address,
                    expected_revision: revision,
                    code_hash,
                },
            )
            .expect("replace");
        } else {
            apply(
                &state,
                DeactivateContractInstance {
                    contract_address: address,
                    expected_revision: revision,
                    reason: None,
                },
            )
            .expect("unbind");
        }
        let observed = execute_once(&state, &quiet());
        assert!(observed.ok, "{}", observed.reason);
        assert_eq!((observed.events, &observed.applied), (0, &rows));
    }
}
