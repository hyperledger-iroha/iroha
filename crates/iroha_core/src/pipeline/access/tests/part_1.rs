use iroha_data_model::{
    isi::Log,
    level::Level,
    transaction::{Executable, ExecutableBatchItem, IvmBytecode, TransactionBuilder},
};

use super::*;
use crate::smartcontracts::Execute;
use crate::state::{State, World};

const LITERAL_SECTION_MAGIC: [u8; 4] = *b"LTLB";
const TEST_GAS_LIMIT: u64 = 50_000_000;

fn canonical_test_sccp_payload_bytes(payload: &iroha_sccp::SccpPayloadV1) -> Vec<u8> {
    iroha_sccp::canonical_sccp_payload_bytes(payload)
        .expect("valid SCCP access-set fixture payload encodes")
}

fn wonderland_domain_id() -> DomainId {
    DomainId::try_new("wonderland", "universal").expect("static domain id")
}

fn new_wonderland_account(account_id: &AccountId) -> iroha_data_model::account::NewAccount {
    Account::new(account_id.clone())
}

fn build_wonderland_account(account_id: &AccountId) -> Account {
    new_wonderland_account(account_id).build(account_id)
}

fn sccp_transfer_payload(
    nonce: u64,
    source_domain: u32,
    target_domain: u32,
) -> iroha_sccp::SccpPayloadV1 {
    iroha_sccp::SccpPayloadV1::Transfer(iroha_sccp::TransferPayloadV1 {
        version: 1,
        source_domain,
        dest_domain: target_domain,
        nonce,
        route_revision: 1,
        asset_home_domain: source_domain,
        asset_id_codec: iroha_sccp::SCCP_CODEC_CANONICAL_TEXT,
        asset_id: b"xor".to_vec(),
        amount: 5,
        sender_codec: iroha_sccp::SCCP_CODEC_CANONICAL_TEXT,
        sender: b"sora:bridge".to_vec(),
        recipient_codec: iroha_sccp::SCCP_CODEC_EVM_ADDRESS20,
        recipient: vec![0x22; 20],
        route_id_codec: iroha_sccp::SCCP_CODEC_CANONICAL_TEXT,
        route_id: iroha_sccp::SCCP_TAIRA_ETH_XOR_ROUTE_ID_V1
            .as_bytes()
            .to_vec(),
    })
}

fn bridge_proof_fixture(seed: u8) -> iroha_data_model::bridge::BridgeProof {
    iroha_data_model::bridge::BridgeProof {
        range: iroha_data_model::bridge::BridgeProofRange {
            start_height: 20 + u64::from(seed),
            end_height: 20 + u64::from(seed),
        },
        payload: iroha_data_model::bridge::BridgeProofPayload::TransparentZk(
            iroha_data_model::bridge::BridgeTransparentProof {
                verifier_manifest_hash: [0xB0 | (seed & 0x0F); 32],
                proof: iroha_data_model::proof::ProofBox::new(
                    format!("halo2/mock/{seed}").into(),
                    vec![0xCA, 0xFE, seed],
                ),
                recursion_depth: Some(1),
            },
        ),
    }
}

fn bridge_receipt_fixture(proof_hash: [u8; 32]) -> iroha_data_model::bridge::BridgeReceipt {
    iroha_data_model::bridge::BridgeReceipt {
        lane: LaneId::SINGLE,
        direction: b"mint".to_vec(),
        source_tx: [0x11; 32],
        dest_tx: None,
        proof_hash,
        amount: 1_u64.into(),
        asset_id: b"wBTC#btc".to_vec(),
        recipient: b"alice@main".to_vec(),
    }
}

fn sccp_bridge_proof_fixture(_nonce: u64, proof_seed: u8) -> iroha_data_model::bridge::BridgeProof {
    let fixture = iroha_sccp::sccp_exact_outbound_test_fixture_v1();
    iroha_data_model::bridge::BridgeProof {
        range: iroha_data_model::bridge::BridgeProofRange {
            start_height: fixture.request.public_inputs.finality_height,
            // Vary only the outer wrapper. Scheduler derivation must stay
            // conservative without inspecting either nested artifact.
            end_height: fixture
                .request
                .public_inputs
                .finality_height
                .saturating_add(u64::from(proof_seed)),
        },
        payload: iroha_data_model::bridge::BridgeProofPayload::SccpDestination(
            fixture.bridge_proof,
        ),
    }
}
fn native_sccp_bridge_proof_fixture() -> (
    iroha_data_model::bridge::BridgeProof,
    iroha_data_model::bridge::SccpLaneIdV1,
    [u8; 32],
    AccessKey,
) {
    let (native, identity, anchor) = iroha_sccp::sccp_native_ethereum_inbound_test_fixture_v1();
    let validated =
        iroha_sccp::verify_sccp_native_inbound_message_proof_v1(&native, &identity, anchor)
            .expect("native access fixture must validate");
    let backend = native.source.proof.backend();
    let encoded = iroha_sccp::encode_sccp_native_inbound_message_proof_v1(&native)
        .expect("native access fixture must encode");
    let route = iroha_sccp::sccp_exact_evm_governed_route_test_fixture_v1(
        iroha_data_model::bridge::SccpNetworkV1::EthereumMainnet,
        iroha_data_model::bridge::SccpRouteActivationV1::Staged,
    );
    let route_configuration_hash = route
        .route_configuration_hash()
        .expect("exact native access route configuration");
    let proof = iroha_data_model::bridge::BridgeProof {
        range: iroha_data_model::bridge::BridgeProofRange {
            start_height: validated.source_finality.height,
            end_height: validated.source_finality.height,
        },
        payload: iroha_data_model::bridge::BridgeProofPayload::NativeProtocol(
            iroha_data_model::bridge::BridgeNativeProtocolProofV1 {
                backend,
                route_configuration_hash,
                encoded_envelope: encoded,
            },
        ),
    };
    let key = key_sccp_native_bridge_message(
        validated.message_key.lane,
        validated.message_key.message_id,
    );
    (
        proof,
        validated.message_key.lane,
        validated.message_key.message_id,
        key,
    )
}

fn test_contract_artifact(
    code: Vec<u8>,
    access_set_hints: Option<iroha_data_model::smart_contract::manifest::AccessSetHints>,
    entrypoints: Vec<EntrypointDescriptor>,
) -> (Vec<u8>, IrohaHash, ContractManifest) {
    test_contract_artifact_with_literals(code, access_set_hints, entrypoints, &[])
}

fn test_contract_artifact_with_literals(
    code: Vec<u8>,
    access_set_hints: Option<iroha_data_model::smart_contract::manifest::AccessSetHints>,
    entrypoints: Vec<EntrypointDescriptor>,
    literals: &[Vec<u8>],
) -> (Vec<u8>, IrohaHash, ContractManifest) {
    let meta = ivm::ProgramMetadata {
        version_major: 1,
        version_minor: 1,
        mode: 0,
        vector_length: 0,
        max_cycles: 10_000,
        abi_version: 1,
    };
    let embedded_entrypoints = entrypoints
        .iter()
        .map(|entrypoint| ivm::EmbeddedEntrypointDescriptor {
            name: entrypoint.name.clone(),
            kind: entrypoint.kind,
            params: entrypoint.params.clone(),
            argument_schema: entrypoint.argument_schema.clone(),
            return_type: entrypoint.return_type.clone(),
            return_schema: entrypoint.return_schema.clone(),
            permission: entrypoint.permission.clone(),
            read_keys: entrypoint.read_keys.clone(),
            write_keys: entrypoint.write_keys.clone(),
            access_hints_complete: entrypoint.access_hints_complete,
            access_hints_skipped: entrypoint.access_hints_skipped.clone(),
            triggers: entrypoint.triggers.clone(),
            entry_pc: 0,
        })
        .collect();
    let interface = ivm::EmbeddedContractInterfaceV1 {
        seiyaku_name: "TestContract".to_owned(),
        compiler_fingerprint: "access-test".to_owned(),
        abi_hash: ivm::syscalls::compute_abi_hash(ivm::SyscallPolicy::AbiV1),
        features_bitmap: 0,
        access_set_hints,
        kotoba: Vec::new(),
        entrypoints: embedded_entrypoints,
        error_codes: Vec::new(),
        states: Vec::new(),
    };
    let mut artifact = meta.encode();
    let interface = interface.encode_section();
    artifact.extend_from_slice(&interface);
    if !literals.is_empty() {
        let descriptor_bytes = literals
            .len()
            .checked_mul(core::mem::size_of::<u64>())
            .expect("test literal descriptor length");
        let literal_data_len = literals
            .iter()
            .try_fold(0_usize, |total, literal| total.checked_add(literal.len()))
            .expect("test literal data length");
        let prefix_without_padding = interface
            .len()
            .checked_add(16)
            .and_then(|len| len.checked_add(descriptor_bytes))
            .and_then(|len| len.checked_add(literal_data_len))
            .expect("test literal prefix length");
        let post_padding = (4 - (prefix_without_padding % 4)) % 4;

        artifact.extend_from_slice(&LITERAL_SECTION_MAGIC);
        artifact.extend_from_slice(
            &u32::try_from(literals.len())
                .expect("test literal count")
                .to_le_bytes(),
        );
        artifact.extend_from_slice(
            &u32::try_from(post_padding)
                .expect("test literal padding")
                .to_le_bytes(),
        );
        artifact.extend_from_slice(
            &u32::try_from(literal_data_len)
                .expect("test literal data length")
                .to_le_bytes(),
        );
        let mut relative_offset = 16_usize
            .checked_add(descriptor_bytes)
            .expect("test literal data offset");
        for literal in literals {
            let descriptor = ivm::encode_literal_descriptor(
                ivm::LiteralKindV1::PointerTlv,
                u64::try_from(relative_offset).expect("test literal offset"),
            )
            .expect("test literal descriptor");
            artifact.extend_from_slice(&descriptor.to_le_bytes());
            relative_offset = relative_offset
                .checked_add(literal.len())
                .expect("next test literal offset");
        }
        for literal in literals {
            artifact.extend_from_slice(literal);
        }
        artifact.extend(std::iter::repeat_n(0, post_padding));
    }
    artifact.extend_from_slice(&code);
    let verified = ivm::verify_contract_artifact(&artifact).expect("valid test artifact");
    (artifact, verified.code_hash, verified.manifest)
}

fn default_test_entrypoint() -> EntrypointDescriptor {
    EntrypointDescriptor {
        name: "main".to_owned(),
        kind: iroha_data_model::smart_contract::manifest::EntryPointKind::Kotoage,
        params: Vec::new(),
        argument_schema: None,
        return_type: None,
        return_schema: None,
        permission: Some("ExecuteContract".to_owned()),
        read_keys: Vec::new(),
        write_keys: Vec::new(),
        access_hints_complete: Some(true),
        access_hints_skipped: Vec::new(),
        triggers: Vec::new(),
    }
}

fn test_entrypoint_with_keys(
    name: &str,
    read_keys: Vec<String>,
    write_keys: Vec<String>,
) -> EntrypointDescriptor {
    let mut entrypoint = default_test_entrypoint();
    entrypoint.name = name.to_owned();
    entrypoint.read_keys = read_keys;
    entrypoint.write_keys = write_keys;
    entrypoint
}

fn test_manifest(
    code_hash: IrohaHash,
    access_set_hints: Option<iroha_data_model::smart_contract::manifest::AccessSetHints>,
    entrypoints: Option<Vec<EntrypointDescriptor>>,
) -> ContractManifest {
    ContractManifest {
        seiyaku_name: None,
        code_hash: Some(code_hash),
        abi_hash: None,
        compiler_fingerprint: None,
        features_bitmap: None,
        access_set_hints,
        entrypoints,
        states: None,
        kotoba: None,
        error_codes: None,
        provenance: None,
    }
}

fn static_access_hints(
    read_keys: Vec<String>,
    write_keys: Vec<String>,
) -> iroha_data_model::smart_contract::manifest::AccessSetHints {
    iroha_data_model::smart_contract::manifest::AccessSetHints {
        read_keys,
        write_keys,
        dynamic_reads: Vec::new(),
        dynamic_writes: Vec::new(),
    }
}

fn dynamic_access_hint(
    base_key: &str,
    key_type: &str,
    bound_kind: &str,
    max_keys: u32,
) -> iroha_data_model::smart_contract::manifest::DynamicAccessHint {
    iroha_data_model::smart_contract::manifest::DynamicAccessHint {
        base_key: base_key.to_owned(),
        key_type: key_type.to_owned(),
        bound_kind: bound_kind.to_owned(),
        max_keys,
    }
}

fn wonderland_test_state(authority: &AccountId) -> State {
    let domain =
        Domain::new(DomainId::try_new("wonderland", "universal").unwrap()).build(authority);
    let account = build_wonderland_account(authority);
    State::new(
        World::with([domain], [account], []),
        crate::kura::Kura::blank_kura_for_testing(),
        crate::query::store::LiveQueryStore::start_test(),
    )
}

fn test_program_with_syscall(syscall: u32) -> Vec<u8> {
    let mut program = ivm::ProgramMetadata::default().encode();
    program.extend_from_slice(
        &ivm::encoding::wide::encode_sys(
            ivm::instruction::wide::system::SCALL,
            u8::try_from(syscall).expect("syscall identifier fits in 8 bits"),
        )
        .to_le_bytes(),
    );
    program.extend_from_slice(&ivm::encoding::wide::encode_halt().to_le_bytes());
    program
}

fn parsed_test_program_with_syscall(syscall: u32) -> Vec<u8> {
    let program = test_program_with_syscall(syscall);
    ivm::ProgramMetadata::parse(&program).expect("header parse");
    program
}

fn halt_test_code() -> Vec<u8> {
    ivm::encoding::wide::encode_halt().to_le_bytes().to_vec()
}

fn test_block_header(height: u64) -> iroha_data_model::block::BlockHeader {
    iroha_data_model::block::BlockHeader::new(
        core::num::NonZeroU64::new(height).unwrap(),
        None,
        None,
        None,
        0,
        0,
    )
}

struct IvmAccessTestFixture {
    authority: AccountId,
    keypair: iroha_crypto::KeyPair,
    state: State,
}

impl IvmAccessTestFixture {
    fn new() -> Self {
        let (authority, keypair) = iroha_test_samples::gen_account_in("wonderland");
        let state = wonderland_test_state(&authority);
        Self {
            authority,
            keypair,
            state,
        }
    }

    fn install_manifest(&self, height: u64, code_hash: IrohaHash, manifest: ContractManifest) {
        let mut state_block = self.state.block(test_block_header(height));
        let mut state_transaction = state_block.transaction();
        state_transaction
            .world
            .contract_manifests
            .insert(code_hash, manifest);
        state_transaction.apply();
        let _ = state_block.commit();
    }

    fn transaction(&self, program: Vec<u8>, metadata: Option<Metadata>) -> SignedTransaction {
        let builder = TransactionBuilder::new(
            "chain".parse().unwrap(),
            self.authority.clone(),
            iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
        );
        let builder = if let Some(metadata) = metadata {
            builder.with_metadata(metadata)
        } else {
            builder
        };
        builder
            .with_executable(Executable::Ivm(IvmBytecode::from_compiled(program)))
            .sign(self.keypair.private_key())
    }

    fn derive(
        &self,
        transaction: &SignedTransaction,
        strategy: IvmStrategy,
    ) -> (AccessSet, Option<AccessSetSource>) {
        derive_for_transaction_with_source(transaction, Some(&self.state.view()), strategy)
    }
}

fn manifest_hint_artifact(
    fixture: &IvmAccessTestFixture,
) -> (
    Vec<u8>,
    IrohaHash,
    ContractManifest,
    iroha_data_model::smart_contract::manifest::AccessSetHints,
) {
    let asset_definition = iroha_data_model::asset::AssetDefinitionId::new(
        DomainId::try_new("wonderland", "universal").unwrap(),
        "rose".parse().unwrap(),
    );
    let asset = AssetId::of(asset_definition, fixture.authority.clone());
    let authority = &fixture.authority;
    let hints = static_access_hints(
        vec![format!("account:{authority}")],
        vec![format!("asset:{asset}")],
    );
    let entrypoint =
        test_entrypoint_with_keys("main", hints.read_keys.clone(), hints.write_keys.clone());
    let (program, code_hash, manifest) =
        test_contract_artifact(halt_test_code(), Some(hints.clone()), vec![entrypoint]);
    (program, code_hash, manifest.signed(&fixture.keypair), hints)
}

fn derive_test_instruction(instruction: &InstructionBox) -> AccessSet {
    let mut visited_triggers = BTreeSet::new();
    derive_from_instruction(
        instruction,
        None::<&crate::state::StateView<'_>>,
        &mut visited_triggers,
        0,
        0,
    )
}

fn signed_test_transaction(
    authority: &AccountId,
    keypair: &iroha_crypto::KeyPair,
    executable: Executable,
) -> SignedTransaction {
    TransactionBuilder::new(
        "chain".parse().unwrap(),
        authority.clone(),
        iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
    )
    .with_executable(executable)
    .sign(keypair.private_key())
}

fn alice_execute_trigger_transaction(trigger_id: TriggerId) -> SignedTransaction {
    signed_test_transaction(
        &iroha_test_samples::ALICE_ID,
        &iroha_test_samples::ALICE_KEYPAIR,
        Executable::from_iter([InstructionBox::from(ExecuteTrigger::new(trigger_id))]),
    )
}

fn alice_trigger_action(trigger_id: &TriggerId, executable: Executable) -> Action {
    Action::new(
        executable,
        Repeats::Exactly(1),
        iroha_test_samples::ALICE_ID.clone(),
        iroha_data_model::events::execute_trigger::ExecuteTriggerEventFilter::new()
            .for_trigger(trigger_id.clone())
            .under_authority(iroha_test_samples::ALICE_ID.clone()),
    )
}

enum TriggerEntrypointSelector {
    Retained,
    Missing,
}

struct IvmTriggerAccessTestFixture {
    state: State,
    authority: AccountId,
    code_hash: IrohaHash,
    trigger_id: TriggerId,
    hints: iroha_data_model::smart_contract::manifest::AccessSetHints,
    transaction: SignedTransaction,
}

impl IvmTriggerAccessTestFixture {
    fn new(selector: TriggerEntrypointSelector) -> Self {
        let state = State::new(
            World::default(),
            crate::kura::Kura::blank_kura_for_testing(),
            crate::query::store::LiveQueryStore::start_test(),
        );
        let authority = iroha_test_samples::ALICE_ID.clone();
        let mut state_block = state.block(test_block_header(1));
        let (code_hash, trigger_id, hints) = {
            let mut state_transaction = state_block.transaction();
            Register::domain(Domain::new(
                DomainId::try_new("wonderland", "universal").unwrap(),
            ))
            .execute(&authority, &mut state_transaction)
            .unwrap();
            Register::account(new_wonderland_account(&authority))
                .execute(&authority, &mut state_transaction)
                .unwrap();

            let hints = static_access_hints(
                vec!["state:trigger_hint_read".to_owned()],
                vec!["state:trigger_hint".to_owned()],
            );
            let code = ivm::encoding::wide::encode_halt().to_le_bytes().to_vec();
            let entrypoint = test_entrypoint_with_keys(
                "main",
                hints.read_keys.clone(),
                hints.write_keys.clone(),
            );
            let (program, code_hash, manifest) =
                test_contract_artifact(code, Some(hints.clone()), vec![entrypoint]);
            state_transaction.world.contract_manifests.insert(
                code_hash,
                manifest.signed(&iroha_test_samples::ALICE_KEYPAIR),
            );

            let trigger_id: TriggerId = match &selector {
                TriggerEntrypointSelector::Retained => "ivm_trigger",
                TriggerEntrypointSelector::Missing => "ivm_trigger_without_selector",
            }
            .parse()
            .unwrap();
            let action = alice_trigger_action(
                &trigger_id,
                Executable::Ivm(IvmBytecode::from_compiled(program)),
            );
            let action = match &selector {
                TriggerEntrypointSelector::Retained => {
                    let mut metadata = Metadata::default();
                    metadata.insert(
                        "contract_entrypoint".parse().expect("entrypoint key"),
                        iroha_primitives::json::Json::new("main"),
                    );
                    action.with_metadata(metadata)
                }
                TriggerEntrypointSelector::Missing => action,
            };
            Register::trigger(Trigger::new(trigger_id.clone(), action))
                .execute(&authority, &mut state_transaction)
                .unwrap();
            state_transaction.apply();
            (code_hash, trigger_id, hints)
        };
        state_block.commit().unwrap();

        let transaction = alice_execute_trigger_transaction(trigger_id.clone());
        Self {
            state,
            authority,
            code_hash,
            trigger_id,
            hints,
            transaction,
        }
    }

    fn derive(&self) -> AccessSet {
        derive_for_transaction(
            &self.transaction,
            Some(&self.state.view()),
            IvmStrategy::Conservative,
        )
    }
}

#[test]
fn select_entrypoint_requires_an_explicit_selector() {
    let mut main = default_test_entrypoint();
    main.read_keys = vec!["state:main".to_owned()];
    let mut run = default_test_entrypoint();
    run.name = "run".to_owned();
    run.read_keys = vec!["state:run".to_owned()];
    let mut hajimari = default_test_entrypoint();
    hajimari.name = "hajimari".to_owned();
    hajimari.kind = iroha_data_model::smart_contract::manifest::EntryPointKind::Hajimari;
    hajimari.read_keys = vec!["state:hajimari".to_owned()];
    let mut view_main = default_test_entrypoint();
    view_main.kind = iroha_data_model::smart_contract::manifest::EntryPointKind::View;

    let entrypoints = vec![run.clone(), hajimari.clone(), main.clone()];
    assert!(select_entrypoint(&entrypoints, None).is_none());
    assert_eq!(
        select_entrypoint(&entrypoints, Some("run")).map(|entrypoint| entrypoint.name.as_str()),
        Some("run")
    );

    let non_main_entrypoints = vec![run, hajimari];
    assert!(select_entrypoint(&non_main_entrypoints, None).is_none());
    assert!(select_entrypoint(&[view_main], None).is_none());
}

#[test]
fn lifecycle_calls_write_the_instance_marker_scheduler_key() {
    let (authority, keypair) = iroha_test_samples::gen_account_in("wonderland");
    let contract_address = iroha_data_model::smart_contract::ContractAddress::derive(
        iroha_data_model::account::address::chain_discriminant(),
        &authority,
        91,
        DataSpaceId::UNIVERSAL,
    )
    .expect("derive contract address");
    let marker_key = access_key_from_state_log(
        crate::smartcontracts::code::contract_lifecycle_state_key(&contract_address).as_ref(),
    );

    for (entrypoint, writes_marker) in [
        ("run", false),
        ("hajimari", true),
        ("始まり", true),
        ("kaizen", true),
        ("改善", true),
    ] {
        let transaction = signed_test_transaction(
            &authority,
            &keypair,
            Executable::ContractCall(ContractInvocation {
                contract_address: contract_address.clone(),
                expected_code_hash: iroha_crypto::Hash::new(entrypoint.as_bytes()),
                entrypoint: entrypoint.to_owned(),
                arguments: None,
            }),
        );
        let (set, _) = with_stateful_admission_keys(&transaction, AccessSet::new(), None);
        assert!(set.read_keys.contains(&marker_key));
        assert_eq!(
            set.write_keys.contains(&marker_key),
            writes_marker,
            "unexpected lifecycle marker mode for `{entrypoint}`"
        );
    }
}

#[test]
fn mixed_executable_batch_forces_a_global_scheduler_barrier() {
    let (authority, keypair) = iroha_test_samples::gen_account_in("wonderland");
    let contract_address = iroha_data_model::smart_contract::ContractAddress::derive(
        iroha_data_model::account::address::chain_discriminant(),
        &authority,
        92,
        DataSpaceId::UNIVERSAL,
    )
    .expect("derive contract address");
    let transaction = signed_test_transaction(
        &authority,
        &keypair,
        Executable::Batch(
            vec![
                ExecutableBatchItem::Instruction(InstructionBox::from(Log::new(
                    Level::INFO,
                    "before call".to_owned(),
                ))),
                ExecutableBatchItem::ContractCall(ContractInvocation {
                    contract_address,
                    expected_code_hash: iroha_crypto::Hash::new(b"mixed-batch"),
                    entrypoint: "main".to_owned(),
                    arguments: None,
                }),
            ]
            .into(),
        ),
    );

    let (set, source) = derive_for_transaction_with_source::<crate::state::StateView<'_>>(
        &transaction,
        None,
        IvmStrategy::Conservative,
    );

    assert!(set.write_keys.contains("*"));
    assert_eq!(source, Some(AccessSetSource::ConservativeFallback));
}

fn state_get_test_program() -> Vec<u8> {
    let mut code = Vec::new();
    code.extend_from_slice(
        &ivm::encoding::wide::encode_sys(
            ivm::instruction::wide::system::SCALL,
            u8::try_from(ivm::syscalls::SYSCALL_STATE_GET)
                .expect("syscall identifier fits in 8 bits"),
        )
        .to_le_bytes(),
    );
    code.extend_from_slice(&ivm::encoding::wide::encode_halt().to_le_bytes());
    let mut entrypoint = default_test_entrypoint();
    entrypoint.read_keys = vec!["state:*".to_owned()];
    test_contract_artifact(code, None, vec![entrypoint]).0
}

#[test]
fn dynamic_generic_prepass_enforces_contract_only_syscall_profile() {
    let (alice, _) = iroha_test_samples::gen_account_in("wonderland");
    let state = wonderland_test_state(&alice);
    let metadata = Metadata::default();

    let error = derive_from_ivm_dynamic(
        &test_program_with_syscall(ivm::syscalls::SYSCALL_STATE_GET),
        &alice,
        &metadata,
        &state.view(),
        TEST_GAS_LIMIT,
    )
    .expect_err("generic prepass must reject contract-owned durable-state access");

    assert!(
        error.contains("not allowed in a generic IVM program"),
        "unexpected generic prepass rejection: {error}"
    );
}

#[test]
fn dynamic_generic_prepass_rejects_reserved_metadata_before_vm_execution() {
    let (alice, _) = iroha_test_samples::gen_account_in("wonderland");
    let state = wonderland_test_state(&alice);
    let mut halt = ivm::ProgramMetadata::default().encode();
    halt.extend_from_slice(&ivm::encoding::wide::encode_halt().to_le_bytes());

    for reserved_key in ["contract_payload", "contract_address", "contract_alias"] {
        let mut metadata = Metadata::default();
        metadata.insert(
            reserved_key.parse().expect("reserved metadata key"),
            iroha_primitives::json::Json::new("forged"),
        );
        let error =
            derive_from_ivm_dynamic(&halt, &alice, &metadata, &state.view(), TEST_GAS_LIMIT)
                .expect_err("generic prepass must reject contract provenance metadata");
        assert!(
            error.contains("generic IVM programs cannot carry") && error.contains(reserved_key),
            "unexpected rejection for `{reserved_key}`: {error}"
        );
    }
}

#[test]
fn dynamic_generic_prepass_still_accepts_stateless_programs() {
    let (alice, _) = iroha_test_samples::gen_account_in("wonderland");
    let state = wonderland_test_state(&alice);
    let mut halt = ivm::ProgramMetadata::default().encode();
    halt.extend_from_slice(&ivm::encoding::wide::encode_halt().to_le_bytes());

    let set = derive_from_ivm_dynamic(
        &halt,
        &alice,
        &Metadata::default(),
        &state.view(),
        TEST_GAS_LIMIT,
    )
    .expect("stateless generic prepass must remain executable");
    assert!(set.write_keys.contains("*"));
}

#[test]
fn entrypoint_hints_require_explicit_complete_unskipped_attestation() {
    let program = state_get_test_program();
    let mut entrypoint = default_test_entrypoint();
    entrypoint.read_keys = vec!["state:alpha".to_owned()];
    entrypoint.write_keys = vec!["state:beta".to_owned()];

    assert!(
        entrypoint_access_set_from_bytecode_if_safe(&program, &entrypoint).is_none(),
        "exact CNTR keys are not a bytecode proof of the runtime state path"
    );

    entrypoint.read_keys = vec!["state:*".to_owned()];
    entrypoint.write_keys.clear();
    assert!(entrypoint_access_set_from_bytecode_if_safe(&program, &entrypoint).is_some());

    for completion in [None, Some(false)] {
        entrypoint.access_hints_complete = completion;
        assert!(entrypoint_access_set_from_bytecode_if_safe(&program, &entrypoint).is_none());
    }

    entrypoint.access_hints_complete = Some(true);
    entrypoint.access_hints_skipped = vec!["dynamic state path".to_owned()];
    assert!(entrypoint_access_set_from_bytecode_if_safe(&program, &entrypoint).is_none());
}

#[test]
fn verified_empty_entrypoint_access_is_distinct_from_missing_or_incomplete_metadata() {
    let program = test_contract_artifact(
        ivm::encoding::wide::encode_halt().to_le_bytes().to_vec(),
        None,
        vec![default_test_entrypoint()],
    )
    .0;
    let mut entrypoint = default_test_entrypoint();
    entrypoint.permission = None;

    let empty = entrypoint_access_set_from_bytecode_if_safe(&program, &entrypoint)
        .expect("complete empty hints over effect-free bytecode are verified");
    assert!(empty.read_keys.is_empty());
    assert!(empty.write_keys.is_empty());

    for completion in [None, Some(false)] {
        entrypoint.access_hints_complete = completion;
        assert!(
            entrypoint_access_set_from_bytecode_if_safe(&program, &entrypoint).is_none(),
            "missing or incomplete metadata must not certify an empty access set"
        );
    }
    entrypoint.access_hints_complete = Some(true);
    entrypoint.access_hints_skipped = vec!["unresolved access".to_owned()];
    assert!(entrypoint_access_set_from_bytecode_if_safe(&program, &entrypoint).is_none());

    entrypoint.access_hints_skipped.clear();
    assert!(
        entrypoint_access_set_from_bytecode_if_safe(&state_get_test_program(), &entrypoint,)
            .is_none(),
        "an empty claim must not hide a bytecode-derived state access"
    );
}

#[test]
fn state_hint_coverage_distinguishes_exact_and_wildcard_keys() {
    assert!(state_claim_covers_key(
        "state:Counters/01",
        "state:Counters/01"
    ));
    assert!(!state_claim_covers_key(
        "state:Counters/01",
        "state:Counters/02"
    ));
    assert!(state_claim_covers_key(
        "state:Counters[*]",
        "state:Counters/02"
    ));
    assert!(!state_claim_covers_key(
        "state:Other[*]",
        "state:Counters/02"
    ));
    assert!(state_claim_covers_key("state:*", "state:Counters/02"));
}

#[test]
fn protected_entrypoint_reads_the_authorization_scheduler_epoch() {
    let program = test_contract_artifact(
        ivm::encoding::wide::encode_halt().to_le_bytes().to_vec(),
        None,
        vec![default_test_entrypoint()],
    )
    .0;
    let mut entrypoint = default_test_entrypoint();
    entrypoint.permission = Some("CanRunGuardedEntrypoint".to_owned());
    entrypoint.read_keys = vec!["state:guard".to_owned()];

    let set = entrypoint_access_set_from_bytecode_if_safe(&program, &entrypoint)
        .expect("a complete local entrypoint has a static access set");
    assert!(
        set.read_keys.contains(AUTHORIZATION_EPOCH_KEY),
        "permission checks must conflict with every grant, revoke, and role mutation"
    );
}

#[test]
fn dynamic_raw_contract_prepass_rejects_identityless_dispatch_before_argument_decode() {
    let (alice, _) = iroha_test_samples::gen_account_in("wonderland");
    let state = wonderland_test_state(&alice);
    let entrypoint = default_test_entrypoint();
    let code = ivm::encoding::wide::encode_halt().to_le_bytes().to_vec();
    let (artifact, _, _) = test_contract_artifact(code, None, vec![entrypoint]);
    let mut metadata = Metadata::default();
    metadata.insert(
        "contract_entrypoint".parse().unwrap(),
        iroha_primitives::json::Json::new("main"),
    );
    metadata.insert(
        "contract_payload".parse().unwrap(),
        iroha_primitives::json::Json::new(1_u64),
    );

    ivm::reset_argument_record_decode_count();
    let error =
        derive_from_ivm_dynamic(&artifact, &alice, &metadata, &state.view(), TEST_GAS_LIMIT)
            .expect_err("selected raw contract entrypoints require a live instance identity");

    assert!(
        error.contains("requires a live contract_address or contract_alias binding"),
        "unexpected prepass rejection: {error}"
    );
    assert_eq!(
        ivm::argument_record_decode_count(),
        0,
        "authorization must fail before canonical argument decoding"
    );
}

#[test]
fn incomplete_entrypoint_hints_do_not_fall_through_to_contract_hints() {
    let program = state_get_test_program();
    let code_hash = ivm::contract_code_hash(&program);
    let contract_hints = static_access_hints(
        vec!["state:contract-read".to_owned()],
        vec!["state:contract-write".to_owned()],
    );

    for (completion, skipped) in [
        (None, Vec::new()),
        (Some(false), Vec::new()),
        (Some(true), vec!["dynamic state path".to_owned()]),
    ] {
        let mut entrypoint = default_test_entrypoint();
        entrypoint.read_keys = vec!["state:entry-read".to_owned()];
        entrypoint.write_keys = vec!["state:entry-write".to_owned()];
        entrypoint.access_hints_complete = completion;
        entrypoint.access_hints_skipped = skipped;
        let manifest = test_manifest(
            code_hash,
            Some(contract_hints.clone()),
            Some(vec![entrypoint]),
        );

        assert!(
            manifest_access_set_from_bytecode(&manifest, code_hash, &program, false, Some("main"))
                .is_none()
        );
    }
}

#[test]
fn dynamic_manifest_hints_are_not_scheduler_authoritative() {
    let program = state_get_test_program();
    let code_hash = ivm::contract_code_hash(&program);
    let empty = String::new();
    for dynamic_hint in [
        dynamic_access_hint("state:Orders", "int", "take", 1),
        dynamic_access_hint("state:Victim", "forged-key-type", "forged-exact-bound", 1),
        dynamic_access_hint("state:Unrelated/forged-child", &empty, &empty, u32::MAX),
    ] {
        let mut read_hints = static_access_hints(Vec::new(), Vec::new());
        read_hints.dynamic_reads = vec![dynamic_hint.clone()];
        let mut write_hints = static_access_hints(Vec::new(), Vec::new());
        write_hints.dynamic_writes = vec![dynamic_hint.clone()];
        for hints in [read_hints, write_hints] {
            assert!(manifest_hint_access_set_from_bytecode_if_safe(&program, &hints).is_none());

            let mut manifest = test_manifest(code_hash, Some(hints), None);
            manifest.seiyaku_name = Some("DynamicHintsAreAdvisory".to_owned());
            manifest.compiler_fingerprint = Some("malicious-cntr".to_owned());
            manifest.features_bitmap = Some(0);
            assert!(
                manifest_access_set_from_bytecode(&manifest, code_hash, &program, false, None)
                    .is_none(),
                "dynamic base/key/bound claims must never become a scheduler access set"
            );
        }
    }
}

#[test]
fn compiler_static_state_map_keys_are_bytecode_verified_and_exact() {
    let source = r#"
seiyaku StaticAccessCounter {
  state StateMap<int, int> Counters;

  kotoage fn write_one() authorize("CanWrite") { Counters[1] = 10; }
  kotoage fn write_two() authorize("CanWrite") { Counters[2] = 20; }
  kotoage fn write_one_again() authorize("CanWrite") { Counters[1] = 30; }
}
"#;
    let (program, manifest) = ivm::KotodamaCompiler::new()
        .compile_source_with_manifest(source)
        .expect("compile static-access contract");
    let code_hash = ivm::contract_code_hash(&program);
    let entrypoints = manifest
        .entrypoints
        .as_deref()
        .expect("compiler manifest entrypoints");

    let derive = |name: &str| {
        let descriptor = entrypoints
            .iter()
            .find(|entrypoint| entrypoint.name == name)
            .unwrap_or_else(|| panic!("missing `{name}` entrypoint"));
        assert_eq!(descriptor.access_hints_complete, Some(true));
        assert!(descriptor.access_hints_skipped.is_empty());
        assert_eq!(descriptor.write_keys.len(), 1);
        assert!(descriptor.write_keys[0].starts_with("state:Counters/"));
        assert_ne!(descriptor.write_keys[0], "state:Counters");
        assert_ne!(descriptor.write_keys[0], "state:*");

        manifest_access_set_from_bytecode(&manifest, code_hash, &program, false, Some(name))
            .unwrap_or_else(|| {
                let prepared = ivm::prepare_contract(Arc::<[u8]>::from(program.clone()))
                    .expect("prepare static-access contract for failure diagnostics");
                let analysis =
                    ivm::analysis::analyze_prepared_static_state_accesses(&prepared, Some(name));
                panic!("static bytecode proof rejected `{name}`: {analysis:?}")
            })
            .0
    };

    let one = derive("write_one");
    let two = derive("write_two");
    let one_again = derive("write_one_again");
    let one_key = one
        .write_keys
        .iter()
        .find(|key| key.starts_with("state:Counters/"))
        .expect("first exact StateMap key");
    let two_key = two
        .write_keys
        .iter()
        .find(|key| key.starts_with("state:Counters/"))
        .expect("second exact StateMap key");
    let one_again_key = one_again
        .write_keys
        .iter()
        .find(|key| key.starts_with("state:Counters/"))
        .expect("repeated exact StateMap key");
    assert_ne!(one_key, two_key, "distinct static keys were collapsed");
    assert_eq!(one_key, one_again_key, "the same key must canonicalize");
    for set in [&one, &two, &one_again] {
        assert!(!set.write_keys.contains("state:*"));
        assert!(!set.write_keys.contains("state:Counters"));
    }
}

#[test]
fn repeated_prepared_manifest_access_does_not_reprepare_the_artifact() {
    use crate::smartcontracts::ivm::cache::IvmCache;

    let source = r#"
seiyaku WarmAccessCounter {
  state StateMap<int, int> Counters;

  kotoage fn write_one() authorize("CanWrite") { Counters[1] = 10; }
}
"#;
    let (program, manifest) = ivm::KotodamaCompiler::new()
        .compile_source_with_manifest(source)
        .expect("compile warm-access contract");
    let mut cache = IvmCache::with_capacity(2);
    let summary = cache
        .summarize_program(&program)
        .expect("prepare warm-access contract once");
    let artifact_allocation = summary.prepared_contract().artifact().as_ptr();
    let cache_before = cache.stats();
    let prepared_cache = cache.prepared_contract_cache();
    let prepared_before = prepared_cache.stats();

    let first = manifest_access_set(
        &manifest,
        summary.code_hash,
        summary.prepared_contract(),
        false,
        Some("write_one"),
    )
    .expect("first prepared access derivation");
    let second = manifest_access_set(
        &manifest,
        summary.code_hash,
        summary.prepared_contract(),
        false,
        Some("write_one"),
    )
    .expect("second prepared access derivation");

    assert_eq!(first, second);
    assert_eq!(
        summary.prepared_contract().artifact().as_ptr(),
        artifact_allocation,
        "access derivation must keep borrowing the shared artifact image"
    );
    assert_eq!(
        cache.stats(),
        cache_before,
        "prepared access derivation must not hash, parse, decode, load, or build a runtime template"
    );
    assert_eq!(
        prepared_cache.stats(),
        prepared_before,
        "prepared access derivation must not touch the artifact or runtime caches"
    );
}

#[test]
fn helper_hidden_static_state_access_retains_state_wildcard_fence() {
    let source = r#"
seiyaku HelperStaticAccess {
  state StateMap<int, int> Counters;

  fn hidden_write() { Counters[1] = 10; }
  kotoage fn direct_write() authorize("CanWrite") { Counters[1] = 20; }
  kotoage fn helper_write() authorize("CanWrite") { hidden_write(); }
}
"#;
    let (program, manifest) = ivm::KotodamaCompiler::new()
        .compile_source_with_manifest(source)
        .expect("compile helper-static contract");
    let code_hash = ivm::contract_code_hash(&program);
    assert!(
        manifest_access_set_from_bytecode(
            &manifest,
            code_hash,
            &program,
            false,
            Some("direct_write"),
        )
        .is_some(),
        "direct literal access should retain its exact key"
    );
    assert!(
        manifest_access_set_from_bytecode(
            &manifest,
            code_hash,
            &program,
            false,
            Some("helper_write"),
        )
        .is_none(),
        "helper-hidden access must not be narrowed by transitive CNTR hints"
    );

    let mut fallback = AccessSet::new();
    assert!(apply_unverified_ivm_access_fence(&program, &mut fallback));
    assert!(fallback.write_keys.contains("state:*"));
    assert!(!fallback.write_keys.contains("*"));
}

#[test]
fn helper_call_clobber_cannot_reuse_pre_call_literal_state_provenance() {
    let claimed_path: StatePath = "claimed".parse().expect("claimed state path");
    let runtime_path: StatePath = "runtime".parse().expect("runtime state path");
    let literals = [
        make_tlv(
            ivm::PointerType::NoritoBytes as u16,
            &norito::to_bytes(&claimed_path).expect("encode claimed path"),
        ),
        make_tlv(
            ivm::PointerType::NoritoBytes as u16,
            &norito::to_bytes(&runtime_path).expect("encode runtime path"),
        ),
    ];

    for (label, call) in [
        (
            "JALS",
            ivm::encoding::wide::encode_offset24(ivm::instruction::wide::control::JALS, 3),
        ),
        (
            "JAL r1",
            ivm::encoding::wide::encode_jump(ivm::instruction::wide::control::JAL, 1, 3),
        ),
    ] {
        // The helper overwrites r10 with a different authenticated StatePath and
        // returns. Trusting the literal loaded before the call would let a
        // forged exact CNTR key omit the path actually used by STATE_SET.
        let code = [
            ivm::encoding::wide::encode_literal(ivm::instruction::wide::memory::LDLIT, 10, 0),
            call,
            ivm::encoding::wide::encode_syscallx(ivm::syscalls::SYSCALL_STATE_SET),
            ivm::encoding::wide::encode_halt(),
            ivm::encoding::wide::encode_literal(ivm::instruction::wide::memory::LDLIT, 10, 1),
            ivm::encoding::wide::encode_rr(ivm::instruction::wide::control::JALR, 0, 1, 0),
        ]
        .into_iter()
        .flat_map(u32::to_le_bytes)
        .collect::<Vec<_>>();
        let mut entrypoint = default_test_entrypoint();
        entrypoint.write_keys = vec!["state:claimed".to_owned()];
        let (program, code_hash, manifest) =
            test_contract_artifact_with_literals(code, None, vec![entrypoint], &literals);

        assert!(
            manifest_access_set_from_bytecode(&manifest, code_hash, &program, false, Some("main"),)
                .is_none(),
            "{label} retained pre-call literal provenance and trusted a forged exact key"
        );

        let mut fallback = AccessSet::new();
        assert!(apply_unverified_ivm_access_fence(&program, &mut fallback));
        assert!(fallback.write_keys.contains("state:*"));
        assert!(!fallback.write_keys.contains("*"));
    }
}

#[test]
fn fresh_authenticated_literal_after_helper_recovers_exact_state_provenance() {
    let claimed_path: StatePath = "claimed".parse().expect("claimed state path");
    let runtime_path: StatePath = "runtime".parse().expect("runtime state path");
    let literals = [
        make_tlv(
            ivm::PointerType::NoritoBytes as u16,
            &norito::to_bytes(&claimed_path).expect("encode claimed path"),
        ),
        make_tlv(
            ivm::PointerType::NoritoBytes as u16,
            &norito::to_bytes(&runtime_path).expect("encode runtime path"),
        ),
    ];

    for (label, call) in [
        (
            "JALS",
            ivm::encoding::wide::encode_offset24(ivm::instruction::wide::control::JALS, 4),
        ),
        (
            "JAL r1",
            ivm::encoding::wide::encode_jump(ivm::instruction::wide::control::JAL, 1, 4),
        ),
    ] {
        // The helper clobbers r10 but performs no state access. A fresh
        // authenticated load in the caller is sufficient to prove the
        // subsequent STATE_SET target exactly.
        let code = [
            ivm::encoding::wide::encode_literal(ivm::instruction::wide::memory::LDLIT, 10, 0),
            call,
            ivm::encoding::wide::encode_literal(ivm::instruction::wide::memory::LDLIT, 10, 0),
            ivm::encoding::wide::encode_syscallx(ivm::syscalls::SYSCALL_STATE_SET),
            ivm::encoding::wide::encode_halt(),
            ivm::encoding::wide::encode_literal(ivm::instruction::wide::memory::LDLIT, 10, 1),
            ivm::encoding::wide::encode_rr(ivm::instruction::wide::control::JALR, 0, 1, 0),
        ]
        .into_iter()
        .flat_map(u32::to_le_bytes)
        .collect::<Vec<_>>();
        let mut entrypoint = default_test_entrypoint();
        entrypoint.write_keys = vec!["state:claimed".to_owned()];
        let (program, code_hash, manifest) =
            test_contract_artifact_with_literals(code, None, vec![entrypoint], &literals);

        let (set, _) =
            manifest_access_set_from_bytecode(&manifest, code_hash, &program, false, Some("main"))
                .unwrap_or_else(|| {
                    panic!("{label} failed to recover exact provenance after a fresh literal")
                });
        assert!(set.write_keys.contains("state:claimed"));
        assert!(!set.write_keys.contains("state:runtime"));
        assert!(!set.write_keys.contains("state:*"));
        assert!(!set.write_keys.contains("*"));
    }
}

#[test]
fn compiler_dynamic_state_writes_and_helper_writes_fall_back_to_global() {
    let source = r#"
seiyaku DynamicAccessCounter {
  state StateMap<int, int> Counters;

  fn bump_hidden(int key, int delta) {
    let current = Counters.get(key).unwrap_or(0);
    Counters[key] = current + delta;
  }

  kotoage fn bump_direct(int key, int delta) authorize("CanEnactGovernance") {
    let current = Counters.get(key).unwrap_or(0);
    Counters[key] = current + delta;
  }

  kotoage fn bump_via_helper(int key, int delta) authorize("CanEnactGovernance") {
    bump_hidden(key: key, delta: delta);
  }
}
"#;
    let (program, manifest) = ivm::KotodamaCompiler::new()
        .compile_source_with_manifest(source)
        .expect("compile dynamic-access contract");
    let code_hash = ivm::contract_code_hash(&program);
    let entrypoints = manifest
        .entrypoints
        .as_deref()
        .expect("compiler manifest entrypoints");

    for entrypoint_name in ["bump_direct", "bump_via_helper"] {
        let mut forged = manifest.clone();
        let forged_entrypoint = forged
            .entrypoints
            .as_mut()
            .and_then(|entrypoints| {
                entrypoints
                    .iter_mut()
                    .find(|entrypoint| entrypoint.name == entrypoint_name)
            })
            .expect("forged entrypoint");
        forged_entrypoint.read_keys = vec!["state:Counters/forged".to_owned()];
        forged_entrypoint.write_keys = vec!["state:Counters/forged".to_owned()];
        forged_entrypoint.access_hints_complete = Some(true);
        forged_entrypoint.access_hints_skipped.clear();
        assert!(
            manifest_access_set_from_bytecode(
                &forged,
                code_hash,
                &program,
                false,
                Some(entrypoint_name),
            )
            .is_none(),
            "forged exact hints narrowed dynamic `{entrypoint_name}` bytecode"
        );
    }

    for entrypoint_name in ["bump_direct", "bump_via_helper"] {
        let entrypoint = entrypoints
            .iter()
            .find(|entrypoint| entrypoint.name == entrypoint_name)
            .unwrap_or_else(|| panic!("missing `{entrypoint_name}` entrypoint"));
        assert_eq!(entrypoint.access_hints_complete, Some(false));
        assert_eq!(
            entrypoint.access_hints_skipped,
            vec!["dynamic state path is not compiler-resolved".to_owned()]
        );
        assert!(entrypoint.read_keys.contains(&"state:*".to_owned()));
        assert!(entrypoint.write_keys.contains(&"state:*".to_owned()));
        assert!(
            manifest_access_set_from_bytecode(
                &manifest,
                code_hash,
                &program,
                false,
                Some(entrypoint_name),
            )
            .is_none(),
            "dynamic StateMap base hints must not be trusted as exact scheduler keys"
        );
    }

    let (alice, key_pair) = iroha_test_samples::gen_account_in("wonderland");
    for entrypoint_name in ["bump_direct", "bump_via_helper"] {
        let mut metadata = Metadata::default();
        metadata.insert(
            MANIFEST_METADATA_KEY
                .parse()
                .expect("manifest metadata key"),
            iroha_primitives::json::Json::new(manifest.clone()),
        );
        metadata.insert(
            "contract_entrypoint"
                .parse()
                .expect("contract entrypoint metadata key"),
            iroha_primitives::json::Json::new(entrypoint_name.to_owned()),
        );
        let transaction = TransactionBuilder::new(
            "chain".parse().unwrap(),
            alice.clone(),
            iroha_data_model::transaction::FeePaymentIntent::authority(
                Vec::new(),
                core::num::NonZeroU64::new(TEST_GAS_LIMIT),
            ),
        )
        .with_metadata(metadata)
        .with_executable(Executable::Ivm(IvmBytecode::from_compiled(program.clone())))
        .sign(key_pair.private_key());

        let (set, source) = derive_for_transaction_with_source::<crate::state::StateView<'_>>(
            &transaction,
            None,
            IvmStrategy::Conservative,
        );
        assert!(set.write_keys.contains("*"));
        assert!(!set.write_keys.contains("state:Counters"));
        assert_eq!(source, Some(AccessSetSource::ConservativeFallback));
    }
}

fn make_tlv(type_id: u16, payload: &[u8]) -> Vec<u8> {
    let mut v = Vec::with_capacity(2 + 1 + 4 + payload.len() + 32);
    v.extend_from_slice(&type_id.to_be_bytes());
    v.push(1u8); // version
    let payload_len =
        u32::try_from(payload.len()).expect("payload length must fit into u32 for TLV");
    v.extend_from_slice(&payload_len.to_be_bytes());
    v.extend_from_slice(payload);
    let h: [u8; 32] = IrohaHash::new(payload).into();
    v.extend_from_slice(&h);
    v
}

#[test]
fn isi_access_transfer_and_mint() {
    let (alice, alice_keypair) = iroha_test_samples::gen_account_in("wonderland");
    let (bob, _) = iroha_test_samples::gen_account_in("wonderland");
    let domain_id = wonderland_domain_id();
    let ad: AssetDefinitionId = iroha_data_model::asset::AssetDefinitionId::new(
        DomainId::try_new("wonderland", "universal").unwrap(),
        "coin".parse().unwrap(),
    );
    let src = AssetId::of(ad.clone(), alice.clone());

    let isis: Vec<iroha_data_model::isi::InstructionBox> = vec![
        Mint::asset_quantity(10u32, src.clone()).into(),
        Transfer::asset_quantity(src.clone(), 5u32, bob.clone()).into(),
    ];
    let exec = Executable::from_iter(isis);
    let tx = signed_test_transaction(&alice, &alice_keypair, exec);

    let set =
        derive_for_transaction::<crate::state::StateView<'_>>(&tx, None, IvmStrategy::Conservative);
    let a_src = key_asset(&src);
    let a_dst = key_asset(&AssetId::of(ad, bob.clone()));
    let k_account_alice = key_account(&alice);
    let k_account_bob = key_account(&bob);
    let k_asset_def = key_asset_def(src.definition());
    let k_domain = key_domain(&domain_id);
    assert!(set.read_keys.contains(&a_src));
    assert!(set.write_keys.contains(&a_src));
    assert!(set.read_keys.contains(&a_dst));
    assert!(set.write_keys.contains(&a_dst));
    assert!(set.read_keys.contains(&k_account_alice));
    assert!(set.read_keys.contains(&k_account_bob));
    assert!(set.read_keys.contains(&k_asset_def));
    assert!(set.write_keys.contains(&k_asset_def));
    assert!(set.read_keys.contains(&k_domain));
}

#[test]
fn simple_asset_transfer_batch_fast_path_matches_generic_walker() {
    let (alice, _) = iroha_test_samples::gen_account_in("wonderland");
    let (bob, _) = iroha_test_samples::gen_account_in("wonderland");
    let (carol, _) = iroha_test_samples::gen_account_in("wonderland");
    let asset_definition = iroha_data_model::asset::AssetDefinitionId::new(
        DomainId::try_new("wonderland", "universal").unwrap(),
        "coin".parse().unwrap(),
    );
    let alice_asset = AssetId::of(asset_definition.clone(), alice.clone());
    let bob_asset = AssetId::of(asset_definition, bob.clone());
    let batch: Vec<InstructionBox> = vec![
        Transfer::asset_quantity(alice_asset, 5_u32, bob).into(),
        Transfer::asset_quantity(bob_asset, 2_u32, carol).into(),
    ];

    let fast = derive_simple_asset_transfer_batch(&batch)
        .expect("simple asset transfers should use the fast path");
    let mut generic = AccessSet::new();
    let mut visited_triggers = BTreeSet::new();
    for instruction in &batch {
        generic.union_with(derive_from_instruction(
            instruction,
            None::<&crate::state::StateView<'_>>,
            &mut visited_triggers,
            0,
            0,
        ));
    }

    assert_eq!(fast, generic);
    assert!(
        derive_simple_asset_transfer_batch(&[Log::new(Level::INFO, "noop".into()).into()])
            .is_none()
    );
}

#[test]
fn log_instruction_has_no_access_keys() {
    let (alice, alice_keypair) = iroha_test_samples::gen_account_in("wonderland");
    let tx = signed_test_transaction(
        &alice,
        &alice_keypair,
        Executable::from_iter([InstructionBox::from(Log::new(
            Level::INFO,
            "hello".to_owned(),
        ))]),
    );
    let authority = tx.authority().clone();

    let set =
        derive_for_transaction::<crate::state::StateView<'_>>(&tx, None, IvmStrategy::Conservative);

    assert_eq!(set.read_keys, [format!("account:{authority}")].into());
    assert_eq!(set.write_keys, [format!("tx.sequence:{authority}")].into());
}

#[test]
fn record_sccp_message_access_uses_outbound_message_key() {
    let payload =
        sccp_transfer_payload(1, iroha_sccp::SCCP_DOMAIN_SORA, iroha_sccp::SCCP_DOMAIN_ETH);
    let instruction = InstructionBox::from(crate::bridge::test_record_sccp_message(
        canonical_test_sccp_payload_bytes(&payload),
    ));
    let set = derive_test_instruction(&instruction);

    let expected =
        key_sccp_outbound_message(&crate::bridge::test_sccp_outbound_message_key(&payload));
    assert_eq!(
        set.read_keys,
        BTreeSet::from([
            NEXUS_ACTIVE_LANE_CATALOG_KEY.to_owned(),
            SCCP_ON_CHAIN_REGISTRY_KEY.to_owned(),
        ])
    );
    assert_eq!(set.write_keys, BTreeSet::from([expected]));
}

#[test]
fn record_sccp_message_access_separates_profiles_but_not_binding_rotations() {
    use iroha_data_model::bridge::{SccpLaneIdV1, SccpNetworkV1, SccpOutboundMessageContextV1};

    let payload =
        sccp_transfer_payload(9, iroha_sccp::SCCP_DOMAIN_SORA, iroha_sccp::SCCP_DOMAIN_ETH);
    let payload_bytes = canonical_test_sccp_payload_bytes(&payload);
    let mainnet = SccpOutboundMessageContextV1::new(
        SccpLaneIdV1 {
            source: SccpNetworkV1::SoraTaira,
            target: SccpNetworkV1::EthereumMainnet,
        },
        [0x31; 32],
        [0x41; 32],
    )
    .expect("mainnet context");
    let sepolia = SccpOutboundMessageContextV1::new(
        SccpLaneIdV1 {
            source: SccpNetworkV1::SoraTaira,
            target: SccpNetworkV1::EthereumSepolia,
        },
        [0x32; 32],
        [0x42; 32],
    )
    .expect("Sepolia context");
    let rotated = SccpOutboundMessageContextV1::new(
        mainnet.lane,
        [0x33; 32],
        mainnet.route_configuration_hash,
    )
    .expect("rotated mainnet binding");

    let access_for = |context| {
        let instruction = InstructionBox::from(
            iroha_data_model::isi::bridge::RecordSccpMessage::new(context, payload_bytes.clone()),
        );
        derive_test_instruction(&instruction)
    };

    let mainnet_access = access_for(mainnet);
    let sepolia_access = access_for(sepolia);
    let rotated_access = access_for(rotated);
    assert_ne!(
        mainnet_access.write_keys, sepolia_access.write_keys,
        "same-domain exact profiles must not alias one scheduler key"
    );
    assert_eq!(
        mainnet_access.write_keys, rotated_access.write_keys,
        "binding rotation must not create a replay-distinct scheduler key"
    );
}

#[test]
fn record_sccp_message_access_serializes_canonical_payload_only() {
    let payload =
        sccp_transfer_payload(3, iroha_sccp::SCCP_DOMAIN_SORA, iroha_sccp::SCCP_DOMAIN_ETH);
    let canonical_payload = canonical_test_sccp_payload_bytes(&payload);
    let binary = InstructionBox::from(crate::bridge::test_record_sccp_message(canonical_payload));
    let expected =
        key_sccp_outbound_message(&crate::bridge::test_sccp_outbound_message_key(&payload));

    let set = derive_test_instruction(&binary);
    assert_eq!(
        set.read_keys,
        BTreeSet::from([
            NEXUS_ACTIVE_LANE_CATALOG_KEY.to_owned(),
            SCCP_ON_CHAIN_REGISTRY_KEY.to_owned(),
        ])
    );
    assert_eq!(set.write_keys, BTreeSet::from([expected]));
}

#[test]
fn record_sccp_message_access_serializes_invalid_or_non_sora_payloads() {
    let invalid = InstructionBox::from(crate::bridge::test_record_sccp_message(vec![0xFF]));
    let inbound_payload =
        sccp_transfer_payload(2, iroha_sccp::SCCP_DOMAIN_ETH, iroha_sccp::SCCP_DOMAIN_SORA);
    let inbound = InstructionBox::from(crate::bridge::test_record_sccp_message(
        canonical_test_sccp_payload_bytes(&inbound_payload),
    ));
    let hex_alias_payload =
        sccp_transfer_payload(4, iroha_sccp::SCCP_DOMAIN_SORA, iroha_sccp::SCCP_DOMAIN_ETH);
    let hex_alias = InstructionBox::from(crate::bridge::test_record_sccp_message(
        format!(
            "0x{}",
            hex::encode(canonical_test_sccp_payload_bytes(&hex_alias_payload))
        )
        .into_bytes(),
    ));

    for instruction in [&invalid, &inbound, &hex_alias] {
        let set = derive_test_instruction(instruction);
        assert_eq!(set, AccessSet::global());
    }
}

#[test]
fn submit_bridge_proof_access_uses_canonical_proof_hash() {
    let proof = bridge_proof_fixture(5);
    let expected_hash = bridge_proof_hash(&proof).expect("fixture proof should encode");
    let instruction =
        InstructionBox::from(iroha_data_model::isi::bridge::SubmitBridgeProof::new(proof));
    let set = derive_test_instruction(&instruction);

    assert!(set.read_keys.is_empty());
    assert_eq!(
        set.write_keys,
        BTreeSet::from([
            key_bridge_proof_hash(&expected_hash),
            key_bridge_backend(&bridge_proof_fixture(5).backend_label())
        ])
    );
}

#[test]
fn bridge_receipt_access_conflicts_with_submitted_proof_hash() {
    let proof = bridge_proof_fixture(6);
    let proof_hash = bridge_proof_hash(&proof).expect("fixture proof should encode");
    let submit = InstructionBox::from(iroha_data_model::isi::bridge::SubmitBridgeProof::new(proof));
    let receipt = InstructionBox::from(iroha_data_model::isi::bridge::RecordBridgeReceipt::new(
        bridge_receipt_fixture(proof_hash),
    ));
    let expected_key = key_bridge_proof_hash(&proof_hash);

    let submit_set = derive_test_instruction(&submit);
    assert!(!submit_set.read_keys.contains(NEXUS_ACTIVE_LANE_CATALOG_KEY));
    assert!(submit_set.write_keys.contains(&expected_key));

    let receipt_set = derive_test_instruction(&receipt);
    assert!(
        receipt_set
            .read_keys
            .contains(NEXUS_ACTIVE_LANE_CATALOG_KEY)
    );
    assert!(receipt_set.write_keys.contains(&expected_key));
}

#[test]
fn submit_sccp_bridge_proof_access_is_global_and_performs_zero_crypto() {
    let first_proof = sccp_bridge_proof_fixture(7, 1);
    let second_proof = sccp_bridge_proof_fixture(7, 2);
    assert_ne!(
        bridge_proof_hash(&first_proof),
        bridge_proof_hash(&second_proof)
    );
    iroha_sccp::reset_sccp_destination_proof_work_counters_v1();
    reset_bridge_proof_hash_attempts();

    for proof in [first_proof, second_proof] {
        let instruction =
            InstructionBox::from(iroha_data_model::isi::bridge::SubmitBridgeProof::new(proof));
        let set = derive_test_instruction(&instruction);
        assert_eq!(set, AccessSet::global());
    }
    assert_eq!(
        iroha_sccp::sccp_destination_proof_work_counters_v1(),
        iroha_sccp::SccpDestinationProofWorkCountersV1::default(),
    );
    assert_eq!(bridge_proof_hash_attempts(), 0);
}

#[test]
fn submit_sccp_bridge_proof_access_routes_malformed_artifacts_globally_without_work() {
    let valid_proof = sccp_bridge_proof_fixture(8, 1);
    iroha_sccp::reset_sccp_destination_proof_work_counters_v1();
    reset_bridge_proof_hash_attempts();
    for (index, mut proof) in [valid_proof.clone(), valid_proof].into_iter().enumerate() {
        let iroha_data_model::bridge::BridgeProofPayload::SccpDestination(destination) =
            &mut proof.payload
        else {
            panic!("SCCP fixture must use the closed destination variant");
        };
        if index == 0 {
            destination.encoded_artifact = vec![0xFF];
        } else {
            destination.backend =
                iroha_data_model::bridge::BridgeSccpDestinationProofBackendV1::TronGroth16Bn254;
        }
        let instruction =
            InstructionBox::from(iroha_data_model::isi::bridge::SubmitBridgeProof::new(proof));
        let set = derive_test_instruction(&instruction);
        assert_eq!(set, AccessSet::global());
    }
    assert_eq!(
        iroha_sccp::sccp_destination_proof_work_counters_v1(),
        iroha_sccp::SccpDestinationProofWorkCountersV1::default(),
    );
    assert_eq!(bridge_proof_hash_attempts(), 0);
}

#[test]
fn submit_native_sccp_proof_access_uses_exact_lane_and_message_id() {
    let (proof, lane, message_id, expected_key) = native_sccp_bridge_proof_fixture();
    let instruction = InstructionBox::from(iroha_data_model::isi::bridge::SubmitBridgeProof::new(
        proof.clone(),
    ));
    let set = derive_test_instruction(&instruction);

    assert_eq!(
        expected_key,
        format!(
            "sccp.bridge.native:{}:{}:{}",
            lane.source.profile_key(),
            lane.target.profile_key(),
            hex::encode(message_id)
        )
    );
    assert!(set.write_keys.contains(&expected_key));
    assert!(set.write_keys.contains(&key_bridge_proof_hash(
        &bridge_proof_hash(&proof).expect("native proof hash")
    )));
    assert!(
        set.write_keys
            .contains(&key_bridge_backend(&proof.backend_label()))
    );
}

#[test]
fn submit_native_sccp_access_serializes_alternate_wrappers_but_not_other_lanes() {
    let (proof, lane, message_id, expected_key) = native_sccp_bridge_proof_fixture();
    let mut alternate = proof.clone();
    alternate.range.start_height = alternate.range.start_height.saturating_add(1);
    alternate.range.end_height = alternate.range.end_height.saturating_add(1);
    for proof in [proof, alternate] {
        let instruction =
            InstructionBox::from(iroha_data_model::isi::bridge::SubmitBridgeProof::new(proof));
        let set = derive_test_instruction(&instruction);
        assert!(set.write_keys.contains(&expected_key));
    }

    let other_lane = iroha_data_model::bridge::SccpLaneIdV1 {
        source: iroha_data_model::bridge::SccpNetworkV1::EthereumSepolia,
        target: lane.target,
    };
    let other_key = key_sccp_native_bridge_message(other_lane, message_id);
    assert_ne!(expected_key, other_key);
}

#[test]
fn submit_malformed_native_sccp_proof_access_is_global() {
    let (mut proof, _, _, _) = native_sccp_bridge_proof_fixture();
    let iroha_data_model::bridge::BridgeProofPayload::NativeProtocol(native) = &mut proof.payload
    else {
        panic!("native fixture payload")
    };
    native.encoded_envelope.push(0x00);
    let instruction =
        InstructionBox::from(iroha_data_model::isi::bridge::SubmitBridgeProof::new(proof));
    let set = derive_test_instruction(&instruction);
    assert_eq!(set, AccessSet::global());
}

#[test]
fn register_access_includes_domain_reads() {
    let (alice, alice_keypair) = iroha_test_samples::gen_account_in("wonderland");
    let domain_id = wonderland_domain_id();
    let account = new_wonderland_account(&alice);
    let asset_def_id: AssetDefinitionId = iroha_data_model::asset::AssetDefinitionId::new(
        DomainId::try_new("wonderland", "universal").unwrap(),
        "coin".parse().unwrap(),
    );
    let asset_def = AssetDefinition::numeric(asset_def_id.clone());

    let isis: Vec<iroha_data_model::isi::InstructionBox> = vec![
        Register::account(account).into(),
        Register::asset_definition(asset_def).into(),
    ];
    let tx = signed_test_transaction(&alice, &alice_keypair, Executable::from_iter(isis));

    let set =
        derive_for_transaction::<crate::state::StateView<'_>>(&tx, None, IvmStrategy::Conservative);

    let k_domain = key_domain(&domain_id);
    let k_account = key_account(&alice);
    let k_asset_def = key_asset_def(&asset_def_id);
    assert!(set.read_keys.contains(&k_domain));
    assert!(set.read_keys.contains(&k_account));
    assert!(set.write_keys.contains(&k_account));
    assert!(set.read_keys.contains(&k_asset_def));
    assert!(set.write_keys.contains(&k_asset_def));
}

#[test]
fn ivm_access_dynamic_prepass_set_account_detail_sentinel() {
    // World and state for view
    let (alice, kp) = iroha_test_samples::gen_account_in("wonderland");
    let state = wonderland_test_state(&alice);
    let view = state.view();

    // Program: GET_AUTHORITY; INPUT_PUBLISH_TLV (key/value); SET_ACCOUNT_DETAIL; HALT
    let key: Name = "cursor".parse().expect("key name");
    let key_payload = norito::to_bytes(&key).expect("encode key");
    let value_json = iroha_primitives::json::Json::new(1u64);
    let value_payload = norito::to_bytes(&value_json).expect("encode value");
    let key_tlv = make_tlv(ivm::PointerType::Name as u16, &key_payload);
    let value_tlv = make_tlv(ivm::PointerType::Json as u16, &value_payload);

    let mut code = Vec::new();
    code.extend_from_slice(
        &ivm::encoding::wide::encode_sys(
            ivm::instruction::wide::system::SCALL,
            u8::try_from(ivm::syscalls::SYSCALL_GET_AUTHORITY)
                .expect("syscall identifier fits in 8 bits"),
        )
        .to_le_bytes(),
    );
    code.extend_from_slice(
        &ivm::kotodama::compiler::encode_addi(13, 10, 0)
            .expect("encode addi")
            .to_le_bytes(),
    ); // save account ptr
    code.extend_from_slice(
        &ivm::encoding::wide::encode_literal(ivm::instruction::wide::memory::LDLIT, 10, 0)
            .to_le_bytes(),
    );
    code.extend_from_slice(
        &ivm::encoding::wide::encode_sys(
            ivm::instruction::wide::system::SCALL,
            u8::try_from(ivm::syscalls::SYSCALL_INPUT_PUBLISH_TLV)
                .expect("syscall identifier fits in 8 bits"),
        )
        .to_le_bytes(),
    );
    code.extend_from_slice(
        &ivm::kotodama::compiler::encode_addi(11, 10, 0)
            .expect("encode addi")
            .to_le_bytes(),
    ); // r11 = key ptr
    code.extend_from_slice(
        &ivm::encoding::wide::encode_literal(ivm::instruction::wide::memory::LDLIT, 10, 1)
            .to_le_bytes(),
    );
    code.extend_from_slice(
        &ivm::encoding::wide::encode_sys(
            ivm::instruction::wide::system::SCALL,
            u8::try_from(ivm::syscalls::SYSCALL_INPUT_PUBLISH_TLV)
                .expect("syscall identifier fits in 8 bits"),
        )
        .to_le_bytes(),
    );
    code.extend_from_slice(
        &ivm::kotodama::compiler::encode_addi(12, 10, 0)
            .expect("encode addi")
            .to_le_bytes(),
    ); // r12 = value ptr
    code.extend_from_slice(
        &ivm::kotodama::compiler::encode_addi(10, 13, 0)
            .expect("encode addi")
            .to_le_bytes(),
    ); // r10 = account ptr
    code.extend_from_slice(
        &ivm::encoding::wide::encode_sys(
            ivm::instruction::wide::system::SCALL,
            u8::try_from(ivm::syscalls::SYSCALL_SET_ACCOUNT_DETAIL)
                .expect("syscall identifier fits in 8 bits"),
        )
        .to_le_bytes(),
    );
    code.extend_from_slice(&ivm::encoding::wide::encode_halt().to_le_bytes());
    let meta = ivm::ProgramMetadata {
        version_major: 1,
        version_minor: 0,
        mode: 0,
        vector_length: 0,
        max_cycles: 10_000,
        abi_version: 1,
    };
    let literals = [&key_tlv, &value_tlv];
    let descriptor_bytes = literals.len() * core::mem::size_of::<u64>();
    let literal_data_len = literals.iter().map(|literal| literal.len()).sum::<usize>();
    let post_pad = (4 - ((16 + descriptor_bytes + literal_data_len) % 4)) % 4;
    let mut prog = meta.encode();
    prog.extend_from_slice(&LITERAL_SECTION_MAGIC);
    prog.extend_from_slice(
        &u32::try_from(literals.len())
            .expect("literal count fits")
            .to_le_bytes(),
    );
    prog.extend_from_slice(
        &u32::try_from(post_pad)
            .expect("literal padding fits")
            .to_le_bytes(),
    );
    prog.extend_from_slice(
        &u32::try_from(literal_data_len)
            .expect("literal data length fits")
            .to_le_bytes(),
    );
    let mut relative_offset = 16 + descriptor_bytes;
    for literal in &literals {
        let descriptor = ivm::encode_literal_descriptor(
            ivm::LiteralKindV1::PointerTlv,
            u64::try_from(relative_offset).expect("literal offset fits"),
        )
        .expect("literal descriptor offset is representable");
        prog.extend_from_slice(&descriptor.to_le_bytes());
        relative_offset += literal.len();
    }
    for literal in literals {
        prog.extend_from_slice(literal);
    }
    prog.extend(std::iter::repeat_n(0_u8, post_pad));
    prog.extend_from_slice(&code);

    let tx = TransactionBuilder::new(
        "chain".parse().unwrap(),
        alice.clone(),
        iroha_data_model::transaction::FeePaymentIntent::authority(
            Vec::new(),
            core::num::NonZeroU64::new(TEST_GAS_LIMIT),
        ),
    )
    .with_executable(Executable::Ivm(IvmBytecode::from_compiled(prog)))
    .sign(kp.private_key());

    let Executable::Ivm(bytecode) = tx.instructions() else {
        panic!("fixture executable is raw IVM");
    };
    let prepass = derive_from_ivm_dynamic(
        bytecode.as_ref(),
        &alice,
        tx.metadata(),
        &view,
        TEST_GAS_LIMIT,
    )
    .expect("account-detail prepass must execute the current pointer-ownership fixture");
    let k = key_account_detail(&alice, &"cursor".parse().unwrap());
    assert!(prepass.read_keys.contains(&k) && prepass.write_keys.contains(&k));

    let (set, source) =
        derive_for_transaction_with_source(&tx, Some(&view), IvmStrategy::DynamicThenConservative);
    // Expect an account.detail access for the authority under key "cursor".
    assert!(set.read_keys.contains(&k) && set.write_keys.contains(&k));
    assert!(
        set.write_keys.contains("*"),
        "a concrete prepass target cannot prove that a ledger-write target is stable after re-execution"
    );
    assert_eq!(source, Some(AccessSetSource::ConservativeFallback));
}

#[test]
fn ivm_access_dynamic_prepass_honors_governed_heap_limit() {
    let (alice, _) = iroha_test_samples::gen_account_in("wonderland");
    let state = wonderland_test_state(&alice);
    {
        let mut parameters = state.world.parameters.block();
        parameters.set_parameter(iroha_data_model::parameter::Parameter::SmartContract(
            iroha_data_model::parameter::SmartContractParameter::Memory(
                core::num::NonZeroU64::new(64).expect("test heap limit is non-zero"),
            ),
        ));
        parameters.commit();
    }
    let view = state.view();

    let mut program = ivm::ProgramMetadata {
        version_major: 1,
        version_minor: 0,
        mode: 0,
        vector_length: 0,
        max_cycles: 10_000,
        abi_version: 1,
    }
    .encode();
    program.extend_from_slice(
        &ivm::kotodama::compiler::encode_addi(10, 0, 72)
            .expect("encode allocation size")
            .to_le_bytes(),
    );
    program.extend_from_slice(
        &ivm::encoding::wide::encode_sys(
            ivm::instruction::wide::system::SCALL,
            u8::try_from(ivm::syscalls::SYSCALL_ALLOC).expect("syscall identifier fits in 8 bits"),
        )
        .to_le_bytes(),
    );
    program.extend_from_slice(&ivm::encoding::wide::encode_halt().to_le_bytes());

    let error = derive_from_ivm_dynamic_with_context(&program, &alice, None, &view, TEST_GAS_LIMIT)
        .expect_err("access planning must use the live smart-contract heap ceiling");
    assert!(
        error.to_ascii_lowercase().contains("out of memory"),
        "unexpected governed-heap failure: {error}"
    );
}

#[test]
fn ivm_access_dynamic_prepass_requires_gas_limit() {
    let (alice, kp) = iroha_test_samples::gen_account_in("wonderland");
    let state = wonderland_test_state(&alice);
    let view = state.view();

    let mut code = Vec::new();
    for rd in [10_u8, 11, 12] {
        code.extend_from_slice(
            &ivm::encoding::wide::encode_ri(ivm::instruction::wide::arithmetic::ADDI, rd, 0, 0)
                .to_le_bytes(),
        );
    }
    code.extend_from_slice(
        &ivm::encoding::wide::encode_sys(
            ivm::instruction::wide::system::SCALL,
            u8::try_from(ivm::syscalls::SYSCALL_SET_ACCOUNT_DETAIL)
                .expect("syscall identifier fits in 8 bits"),
        )
        .to_le_bytes(),
    );
    code.extend_from_slice(&ivm::encoding::wide::encode_halt().to_le_bytes());
    let meta = ivm::ProgramMetadata {
        version_major: 1,
        version_minor: 0,
        mode: 0,
        vector_length: 0,
        max_cycles: 10_000,
        abi_version: 1,
    };
    let mut prog = meta.encode();
    prog.extend_from_slice(&LITERAL_SECTION_MAGIC);
    prog.extend_from_slice(&0u32.to_le_bytes()); // literal entries
    prog.extend_from_slice(&0u32.to_le_bytes()); // post-pad bytes
    prog.extend_from_slice(&0u32.to_le_bytes()); // literal size
    prog.extend_from_slice(&code);

    let tx = signed_test_transaction(
        &alice,
        &kp,
        Executable::Ivm(IvmBytecode::from_compiled(prog)),
    );
    let authority = tx.authority().clone();

    let (set, source) =
        derive_for_transaction_with_source(&tx, Some(&view), IvmStrategy::DynamicThenConservative);
    assert!(set.write_keys.contains("*"));
    assert!(set.read_keys.contains(&format!("account:{authority}")));
    assert!(
        set.write_keys.contains(&format!("tx.sequence:{authority}")),
        "stateful admission sequence key must serialize same-authority transactions"
    );
    assert_eq!(source, Some(AccessSetSource::ConservativeFallback));
}

#[test]
fn access_log_state_keys_are_prefixed() {
    let mut log = ivm::host::AccessLog::default();
    log.read_keys.insert("counter".to_owned());
    log.read_keys.insert("state:already".to_owned());
    log.write_keys.insert("items/1".to_owned());
    let mut set = AccessSet::new();
    merge_access_log(&mut set, &log);
    assert!(set.read_keys.contains("state:counter"));
    assert!(set.read_keys.contains("state:already"));
    assert!(set.write_keys.contains("state:items/1"));
}

#[test]
fn bytecode_access_fence_serializes_state_and_nested_targets_conservatively() {
    use iroha_data_model::transaction::IvmProved;

    fn program_with_syscall(number: u32) -> Vec<u8> {
        let mut program = ivm::ProgramMetadata::default().encode();
        program.extend_from_slice(
            &ivm::encoding::wide::encode_sys(
                ivm::instruction::wide::system::SCALL,
                u8::try_from(number).expect("test syscall fits in the encoded immediate"),
            )
            .to_le_bytes(),
        );
        program.extend_from_slice(&ivm::encoding::wide::encode_halt().to_le_bytes());
        program
    }

    let mut state_set = AccessSet::new();
    state_set.add_write("state:Map/01".to_owned());
    assert!(apply_unverified_ivm_access_fence(
        &program_with_syscall(ivm::syscalls::SYSCALL_STATE_SET),
        &mut state_set,
    ));
    assert!(state_set.write_keys.contains("state:*"));
    assert!(!state_set.write_keys.contains("*"));

    let mut nested_set = AccessSet::new();
    nested_set.add_write("state:Map/01".to_owned());
    assert!(apply_unverified_ivm_access_fence(
        &program_with_syscall(ivm::syscalls::SYSCALL_CALL_CONTRACT),
        &mut nested_set,
    ));
    assert!(nested_set.write_keys.contains("*"));

    let nested_program = program_with_syscall(ivm::syscalls::SYSCALL_CALL_CONTRACT);
    let (authority, key_pair) = iroha_test_samples::gen_account_in("wonderland");
    let proved = IvmProved {
        bytecode: IvmBytecode::from_compiled(nested_program),
        overlay: Vec::<InstructionBox>::new().into(),
        events_commitment: IrohaHash::new(b"proved-events"),
        gas_policy_commitment: IrohaHash::new(b"proved-gas-policy"),
    };
    let transaction = signed_test_transaction(&authority, &key_pair, Executable::IvmProved(proved));
    let (proved_set, source) = derive_for_transaction_with_source::<crate::state::StateView<'_>>(
        &transaction,
        None,
        IvmStrategy::Conservative,
    );
    assert!(
        proved_set.write_keys.contains("*"),
        "proved overlays must retain the bytecode-derived nested-call fence"
    );
    assert_eq!(source, Some(AccessSetSource::ConservativeFallback));

    let state = State::new(
        World::default(),
        crate::kura::Kura::blank_kura_for_testing(),
        crate::query::store::LiveQueryStore::start_test(),
    );
    let empty_overlay = crate::pipeline::overlay::TxOverlay::from_instructions(Vec::new());
    let (prepared_set, prepared_source) = derive_for_prepared_overlay_with_source(
        &transaction,
        &state.view(),
        &empty_overlay,
        None,
        None,
        false,
    );
    assert!(prepared_set.write_keys.contains("*"));
    assert_eq!(prepared_source, Some(AccessSetSource::ConservativeFallback));
}

#[test]
fn syscall_access_registry_fails_closed_for_unknown_numbers() {
    use ivm::syscalls::SyscallAccess;

    assert_eq!(
        ivm::syscalls::syscall_access(ivm::syscalls::SYSCALL_GET_REGISTER_MERKLE_COMPACT),
        SyscallAccess::None
    );
    assert_eq!(
        ivm::syscalls::syscall_access(ivm::syscalls::SYSCALL_STATE_GET),
        SyscallAccess::StateRead
    );
    assert_eq!(
        ivm::syscalls::syscall_access(ivm::syscalls::SYSCALL_TRANSFER_ASSET_SCOPED),
        SyscallAccess::LedgerWrite
    );
    assert_eq!(
        ivm::syscalls::syscall_access(0x00ff_fffe),
        SyscallAccess::Dynamic
    );
}

#[test]
fn helper_hidden_privileged_and_dynamic_syscalls_force_global_serialization() {
    use ivm::instruction::wide;

    for (label, syscall) in [
        ("ledger write", ivm::syscalls::SYSCALL_TRANSFER_ASSET_SCOPED),
        ("dynamic nested call", ivm::syscalls::SYSCALL_CALL_CONTRACT),
    ] {
        let code = [
            ivm::encoding::wide::encode_offset24(wide::control::JALS, 2),
            ivm::encoding::wide::encode_halt(),
            ivm::encoding::wide::encode_syscallx(syscall),
            ivm::encoding::wide::encode_rr(wide::control::JALR, 0, 1, 0),
        ];
        let mut program = ivm::ProgramMetadata::default().encode();
        program.extend(code.into_iter().flat_map(u32::to_le_bytes));

        assert!(
            hint_access_set_if_safe(
                &program,
                &["state:forged-read".to_owned()],
                &["state:forged-write".to_owned()],
            )
            .is_none(),
            "{label} hidden behind a helper trusted forged exact CNTR keys"
        );

        let mut dynamic_prepass_claim = AccessSet::new();
        dynamic_prepass_claim.add_read("state:forged-read".to_owned());
        assert!(
            apply_unverified_ivm_access_fence(&program, &mut dynamic_prepass_claim),
            "{label} did not activate the bytecode-derived access fence"
        );
        assert!(
            dynamic_prepass_claim.write_keys.contains("*"),
            "{label} did not force global serialization"
        );
    }
}

#[test]
fn access_set_hints_accept_state_and_canonical_keys() {
    let alice = iroha_test_samples::ALICE_ID.clone();
    let reads = vec![
        "state:alpha".to_owned(),
        format!("account:{alice}"),
        format!("account.detail:{alice}:cursor"),
    ];
    let writes = vec![
        "state:beta".to_owned(),
        "asset_def:62Fk4FPcMuLvW5QjDGNF2a4jAmjM".to_owned(),
    ];
    let set = access_set_from_hint_keys(&reads, &writes, &[], &[])
        .expect("expected valid access set hints");
    assert!(set.read_keys.contains("state:alpha"));
    assert!(set.read_keys.contains(&format!("account:{alice}")));
    assert!(
        set.read_keys
            .contains(&format!("account.detail:{alice}:cursor"))
    );
    assert!(set.write_keys.contains("state:beta"));
    assert!(
        set.write_keys
            .contains("asset_def:62Fk4FPcMuLvW5QjDGNF2a4jAmjM")
    );
}

#[test]
fn access_set_hints_accept_zk_state_keys() {
    let asset_def = AssetDefinitionId::parse_address_literal("6pEP9RjNoZ7beWkT3pLfKoM1dyfi")
        .expect("asset definition");
    let reads = vec![format!("zk_asset:{asset_def}")];
    let writes = vec![
        "zk:election:election-1:ciphertexts".to_owned(),
        "zk:election:election-1:nullifiers".to_owned(),
    ];
    let set = access_set_from_hint_keys(&reads, &writes, &[], &[])
        .expect("expected zk access set hints to normalize");
    assert!(set.read_keys.contains(&format!("zk_asset:{asset_def}")));
    assert!(
        set.write_keys
            .contains("zk:election:election-1:ciphertexts")
    );
    assert!(set.write_keys.contains("zk:election:election-1:nullifiers"));
}

#[test]
fn access_set_hints_accept_and_expand_authority_placeholders() {
    let authority = iroha_test_samples::ALICE_ID.clone();
    let mut set = AccessSet {
        read_keys: [
            AUTHORITY_ACCOUNT_KEY.to_owned(),
            "asset:62Fk4FPcMuLvW5QjDGNF2a4jAmjM:$authority".to_owned(),
            "account.detail:$authority:cursor".to_owned(),
        ]
        .into(),
        write_keys: [
            "role.binding:$authority:minter".to_owned(),
            "perm.account:$authority:BenefitSpend".to_owned(),
        ]
        .into(),
    };
    expand_authority_placeholders(&mut set, &authority);
    let asset_def =
        AssetDefinitionId::parse_address_literal("62Fk4FPcMuLvW5QjDGNF2a4jAmjM").unwrap();
    let asset = AssetId::of(asset_def, authority.clone());
    assert!(set.read_keys.contains(&format!("account:{authority}")));
    assert!(set.read_keys.contains(&format!("asset:{asset}")));
    assert!(
        set.read_keys
            .contains(&format!("account.detail:{authority}:cursor"))
    );
    assert!(
        set.write_keys
            .contains(&format!("role.binding:{authority}:minter"))
    );
    assert!(
        set.write_keys
            .contains(&format!("perm.account:{authority}:BenefitSpend"))
    );

    let reads = vec![AUTHORITY_ACCOUNT_KEY.to_owned()];
    let writes = vec!["role.binding:$authority:minter".to_owned()];
    assert!(access_set_from_hint_keys(&reads, &writes, &[], &[]).is_some());
}

#[test]
fn access_set_hints_accept_dynamic_state_hints() {
    let dynamic_reads = vec![dynamic_access_hint("state:Orders", "int", "range", 64)];
    let set = access_set_from_hint_keys(&[], &[], &dynamic_reads, &[])
        .expect("expected dynamic read hint to normalize");
    assert!(set.read_keys.contains("state:Orders"));
    assert!(!set.write_keys.contains("state:Orders"));

    let dynamic_writes = vec![dynamic_access_hint("state:Balances", "int", "take", 64)];
    let set = access_set_from_hint_keys(&[], &[], &[], &dynamic_writes)
        .expect("expected dynamic write hint to normalize");
    assert!(set.read_keys.contains("state:Balances"));
    assert!(set.write_keys.contains("state:Balances"));
}

#[test]
fn access_set_hints_accept_coarse_dynamic_account_key() {
    let reads = vec![ACCOUNT_WILDCARD_KEY.to_owned()];
    let set = access_set_from_hint_keys(&reads, &[], &[], &[])
        .expect("expected account wildcard hint to normalize");
    assert!(set.read_keys.contains(ACCOUNT_WILDCARD_KEY));
    assert!(!set.write_keys.contains(ACCOUNT_WILDCARD_KEY));

    let writes = vec![ACCOUNT_WILDCARD_KEY.to_owned()];
    let set = access_set_from_hint_keys(&[], &writes, &[], &[])
        .expect("expected account wildcard write hint to normalize");
    assert!(set.write_keys.contains(ACCOUNT_WILDCARD_KEY));
}

#[test]
fn access_set_hints_accept_coarse_dynamic_asset_keys() {
    let reads = vec![
        ASSET_WILDCARD_KEY.to_owned(),
        ASSET_DEF_WILDCARD_KEY.to_owned(),
    ];
    let writes = reads.clone();
    let set = access_set_from_hint_keys(&reads, &writes, &[], &[])
        .expect("expected asset wildcard hints to normalize");
    assert!(set.read_keys.contains(ASSET_WILDCARD_KEY));
    assert!(set.write_keys.contains(ASSET_WILDCARD_KEY));
    assert!(set.read_keys.contains(ASSET_DEF_WILDCARD_KEY));
    assert!(set.write_keys.contains(ASSET_DEF_WILDCARD_KEY));
}

#[test]
fn access_set_hints_reject_invalid_dynamic_state_hints() {
    let invalid = [
        dynamic_access_hint("state:Orders", "int", "range", 0),
        dynamic_access_hint("state:Orders", "int", "range", 65),
        dynamic_access_hint("state:*", "int", "range", 1),
        dynamic_access_hint("state:Orders/child", "int", "range", 1),
        dynamic_access_hint("state:", "int", "range", 1),
        dynamic_access_hint("state:state", "int", "range", 1),
        dynamic_access_hint("state:int", "int", "range", 1),
        dynamic_access_hint("state:__kotodama_link_private", "int", "range", 1),
        dynamic_access_hint("state:Orders", "Numeric", "range", 1),
        dynamic_access_hint("state:Orders", "int", "bounded", 1),
    ];

    for hint in invalid {
        assert!(
            access_set_from_hint_keys(&[], &[], &[hint.clone()], &[]).is_none(),
            "invalid dynamic read hint must reject: {hint:?}"
        );
        assert!(
            access_set_from_hint_keys(&[], &[], &[], &[hint.clone()]).is_none(),
            "invalid dynamic write hint must reject: {hint:?}"
        );
    }

    let upper_bound = vec![dynamic_access_hint(
        "state:Orders",
        "int",
        "take",
        ivm::access_hints::DYNAMIC_ACCESS_HINT_MAX_KEYS_V1,
    )];
    assert!(access_set_from_hint_keys(&[], &[], &upper_bound, &[]).is_some());
}

#[test]
fn access_set_hints_reject_unknown_keys() {
    let reads = vec!["perm.account:historical-scoped-literal:can_transfer".to_owned()];
    assert!(access_set_from_hint_keys(&reads, &[], &[], &[]).is_none());
}

#[test]
fn access_set_hints_accept_wildcards() {
    let reads = vec!["*".to_owned()];
    let set = access_set_from_hint_keys(&reads, &[], &[], &[]).expect("global wildcard hint");
    assert!(set.read_keys.contains("*"));

    let writes = vec!["state:*".to_owned()];
    let set = access_set_from_hint_keys(&[], &writes, &[], &[]).expect("state wildcard hint");
    assert!(set.write_keys.contains("state:*"));
}

#[test]
fn ivm_access_uses_manifest_hints_when_present() {
    use iroha_data_model::smart_contract::manifest::MANIFEST_METADATA_KEY;
    use iroha_primitives::json::Json;

    let fixture = IvmAccessTestFixture::new();

    // Insert manifest with access-set hints into WSV
    let (prog, code_hash, manifest, hints) = manifest_hint_artifact(&fixture);
    fixture.install_manifest(1, code_hash, manifest.clone());

    // Build a tx carrying this program; add manifest copy into metadata as well (optional)
    let mut md = iroha_data_model::metadata::Metadata::default();
    md.insert(MANIFEST_METADATA_KEY.parse().unwrap(), Json::new(manifest));
    md.insert("contract_entrypoint".parse().unwrap(), Json::new("main"));
    let transaction = fixture.transaction(prog, Some(md));
    let (set, source) = fixture.derive(&transaction, IvmStrategy::DynamicThenConservative);
    // Expect keys exactly from hints
    assert!(set.read_keys.contains(&hints.read_keys[0]));
    assert!(set.write_keys.contains(&hints.write_keys[0]));
    assert_eq!(source, Some(AccessSetSource::EntrypointHints));
}

#[test]
fn ivm_access_uses_manifest_hints_from_metadata_when_missing_in_wsv() {
    use iroha_data_model::smart_contract::manifest::MANIFEST_METADATA_KEY;
    use iroha_primitives::json::Json;

    access_set_cache_clear();

    let fixture = IvmAccessTestFixture::new();
    let (prog, _code_hash, manifest, hints) = manifest_hint_artifact(&fixture);

    let mut md = iroha_data_model::metadata::Metadata::default();
    md.insert(MANIFEST_METADATA_KEY.parse().unwrap(), Json::new(manifest));
    md.insert("contract_entrypoint".parse().unwrap(), Json::new("main"));
    let transaction = fixture.transaction(prog, Some(md));
    let (set, source) = fixture.derive(&transaction, IvmStrategy::DynamicThenConservative);
    assert!(set.read_keys.contains(&hints.read_keys[0]));
    assert!(set.write_keys.contains(&hints.write_keys[0]));
    assert_eq!(source, Some(AccessSetSource::EntrypointHints));
}

#[test]
fn access_set_cache_invalidates_on_manifest_update() {
    access_set_cache_clear();

    let fixture = IvmAccessTestFixture::new();

    let (prog, code_hash, _) = test_contract_artifact(
        ivm::encoding::wide::encode_halt().to_le_bytes().to_vec(),
        None,
        vec![default_test_entrypoint()],
    );

    let hints_a = static_access_hints(vec!["state:alpha".to_owned()], Vec::new());
    let manifest_a = test_manifest(code_hash, Some(hints_a), None).signed(&fixture.keypair);
    fixture.install_manifest(1, code_hash, manifest_a);
    let transaction = fixture.transaction(prog, None);

    let set_a = derive_for_transaction(
        &transaction,
        Some(&fixture.state.view()),
        IvmStrategy::Conservative,
    );
    assert!(set_a.read_keys.contains("state:alpha"));
    assert!(!set_a.read_keys.contains("state:beta"));

    let hints_b = static_access_hints(vec!["state:beta".to_owned()], Vec::new());
    let manifest_b = test_manifest(code_hash, Some(hints_b), None).signed(&fixture.keypair);
    fixture.install_manifest(2_u64, code_hash, manifest_b);

    let set_b = derive_for_transaction(
        &transaction,
        Some(&fixture.state.view()),
        IvmStrategy::Conservative,
    );
    assert!(set_b.read_keys.contains("state:beta"));
    assert!(!set_b.read_keys.contains("state:alpha"));
}

#[test]
fn ivm_access_falls_back_when_manifest_hints_invalid() {
    let fixture = IvmAccessTestFixture::new();

    let mut prog = ivm::ProgramMetadata::default().encode();
    prog.extend_from_slice(&[0x01, 0x00]); // dummy body
    ivm::ProgramMetadata::parse(&prog).expect("header parse");
    let code_hash = ivm::contract_code_hash(&prog);

    let hints = static_access_hints(
        vec!["perm.account:historical-scoped-literal:can_transfer".to_owned()],
        Vec::new(),
    );
    let manifest = test_manifest(code_hash, Some(hints), None).signed(&fixture.keypair);
    fixture.install_manifest(1, code_hash, manifest);

    let transaction = fixture.transaction(prog, None);
    let (set, source) = fixture.derive(&transaction, IvmStrategy::Conservative);
    assert!(set.write_keys.contains("*"));
    assert_eq!(source, Some(AccessSetSource::ConservativeFallback));
}
