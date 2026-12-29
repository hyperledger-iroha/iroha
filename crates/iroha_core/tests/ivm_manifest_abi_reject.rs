//! Admission-time rejection when on-chain manifest `abi_hash` mismatches node policy.
#![allow(clippy::all, clippy::pedantic, clippy::nursery, clippy::restriction)]

use std::{borrow::Cow, num::NonZeroU64, sync::Arc};

use iroha_core::smartcontracts::Execute; // bring trait for `.execute()` on ISIs
use iroha_core::{
    governance::manifest::LaneManifestRegistry, kura::Kura, prelude::World,
    query::store::LiveQueryStore, smartcontracts::ivm::cache::IvmCache, state::State,
    tx::TransactionRejectionReason,
};
use iroha_crypto::{Algorithm, KeyPair};
use iroha_data_model::{
    executor::{IvmAdmissionError, ValidationFail},
    prelude::*,
    smart_contract::manifest,
};
use ivm::{ProgramMetadata, encoding};

const TEST_GAS_LIMIT: u64 = 1_000_000;

fn checked_random_ivm_manifest_keypair() -> KeyPair {
    KeyPair::try_random().expect("generate checked IVM manifest keypair")
}

#[test]
fn ivm_manifest_fixture_uses_checked_randomness() {
    let key_pair = checked_random_ivm_manifest_keypair();
    assert_eq!(key_pair.public_key().algorithm(), Algorithm::Ed25519);
}

fn minimal_contract_interface() -> ivm::EmbeddedContractInterfaceV1 {
    ivm::EmbeddedContractInterfaceV1 {
        seiyaku_name: "ManifestAdmissionFixture".to_owned(),
        compiler_fingerprint: "iroha-core-manifest-admission-test".to_owned(),
        abi_hash: ivm::syscalls::compute_abi_hash(ivm::SyscallPolicy::AbiV1),
        features_bitmap: 0,
        access_set_hints: None,
        kotoba: Vec::new(),
        entrypoints: vec![ivm::EmbeddedEntrypointDescriptor {
            name: "main".to_owned(),
            kind: iroha_data_model::smart_contract::manifest::EntryPointKind::Kotoage,
            params: Vec::new(),
            argument_schema: None,
            return_type: None,
            return_schema: None,
            permission: Some("CanRegisterSmartContractCode".to_owned()),
            read_keys: Vec::new(),
            write_keys: Vec::new(),
            access_hints_complete: Some(true),
            access_hints_skipped: Vec::new(),
            triggers: Vec::new(),
            entry_pc: 0,
        }],
        error_codes: Vec::new(),
        states: Vec::new(),
    }
}

fn minimal_contract_artifact(abi_version: u8) -> (Vec<u8>, manifest::ContractManifest) {
    let meta = ProgramMetadata {
        version_major: 1,
        version_minor: 1,
        mode: 0,
        vector_length: 0,
        max_cycles: 1,
        abi_version,
    };
    let mut artifact = meta.encode();
    artifact.extend_from_slice(&minimal_contract_interface().encode_section());
    artifact.extend_from_slice(&encoding::wide::encode_halt().to_le_bytes());
    let verified =
        ivm::verify_contract_artifact(&artifact).expect("canonical manifest test contract");
    (artifact, verified.manifest)
}

fn minimal_contract_artifact_with_syscall(abi_version: u8, syscall: u8) -> Vec<u8> {
    let mut code = Vec::new();
    code.extend_from_slice(
        &encoding::wide::encode_sys(ivm::instruction::wide::system::SCALL, syscall).to_le_bytes(),
    );
    code.extend_from_slice(&encoding::wide::encode_halt().to_le_bytes());
    let meta = ProgramMetadata {
        version_major: 1,
        version_minor: 1,
        mode: 0,
        vector_length: 0,
        max_cycles: 1,
        abi_version,
    };
    let mut out = meta.encode();
    out.extend_from_slice(&minimal_contract_interface().encode_section());
    out.extend_from_slice(&code);
    out
}

fn unlisted_syscall_number() -> u8 {
    (0u8..=u8::MAX)
        .find(|number| {
            !ivm::syscalls::is_syscall_allowed(ivm::SyscallPolicy::AbiV1, u32::from(*number))
        })
        .expect("ABI v1 should leave at least one u8 syscall number unmapped")
}

fn fee_payment_with_gas_limit(limit: u64) -> FeePaymentIntent {
    FeePaymentIntent::authority(Vec::new(), NonZeroU64::new(limit))
}

fn contract_entrypoint_metadata(entrypoint: &str) -> Metadata {
    let mut metadata = Metadata::default();
    metadata.insert(
        "contract_entrypoint"
            .parse()
            .expect("static contract entrypoint metadata key"),
        Json::new(entrypoint.to_owned()),
    );
    metadata
}

fn contract_dispatch_metadata(entrypoint: &str, contract_address: &ContractAddress) -> Metadata {
    let mut metadata = contract_entrypoint_metadata(entrypoint);
    metadata.insert(
        "contract_address"
            .parse()
            .expect("static contract address metadata key"),
        Json::new(contract_address.to_string()),
    );
    metadata
}

fn install_current_lane_manifest_registry(state: &State) {
    let nexus = state.nexus_snapshot();
    state.install_lane_manifests(&Arc::new(
        LaneManifestRegistry::empty().rebind(&nexus.lane_catalog, &nexus.governance),
    ));
}

struct ManifestAdmissionFixture {
    state: State,
    account_id: AccountId,
    chain: ChainId,
    keypair: KeyPair,
}

fn manifest_admission_fixture() -> ManifestAdmissionFixture {
    let keypair = checked_random_ivm_manifest_keypair();
    let account_id = AccountId::of(keypair.public_key().clone());
    let domain_id = DomainId::try_new("wonderland", "universal").unwrap();
    let world = World::with(
        [Domain::new(domain_id).build(&account_id)],
        [Account::new(account_id.clone()).build(&account_id)],
        std::iter::empty::<AssetDefinition>(),
    );
    let chain: ChainId = "chain".parse().unwrap();
    let state = State::new_with_chain_for_testing(
        world,
        Kura::blank_kura_for_testing(),
        LiveQueryStore::start_test(),
        chain.clone(),
    );
    install_current_lane_manifest_registry(&state);
    ManifestAdmissionFixture {
        state,
        account_id,
        chain,
        keypair,
    }
}

fn manifest_block_header(height: u64) -> iroha_data_model::block::BlockHeader {
    iroha_data_model::block::BlockHeader::new(
        NonZeroU64::new(height).expect("nonzero manifest admission height"),
        None,
        None,
        None,
        0,
        0,
    )
}

fn install_manifest_directly(
    fixture: &ManifestAdmissionFixture,
    code_hash: iroha_crypto::Hash,
    manifest: manifest::ContractManifest,
) {
    let mut block = fixture.state.block(manifest_block_header(1));
    let mut transaction = block.transaction();
    let permission: iroha_data_model::permission::Permission =
        iroha_executor_data_model::permission::smart_contract::CanRegisterSmartContractCode.into();
    Grant::account_permission(permission, fixture.account_id.clone())
        .execute(&fixture.account_id, &mut transaction)
        .expect("grant permission");
    transaction
        .world
        .contract_manifests_mut_for_testing()
        .insert(code_hash, manifest.signed(&fixture.keypair));
    transaction.apply();
    let _ = block.commit();
}

fn register_and_activate_contract(
    fixture: &ManifestAdmissionFixture,
    program: Vec<u8>,
    manifest: manifest::ContractManifest,
    deploy_nonce: u64,
) -> ContractAddress {
    let code_hash = manifest
        .code_hash
        .expect("verified contract manifest must bind its artifact hash");
    let contract_address = ContractAddress::derive(
        iroha_data_model::account::address::chain_discriminant(),
        &fixture.account_id,
        deploy_nonce,
        DataSpaceId::UNIVERSAL,
    )
    .expect("derive manifest admission contract address");
    let mut block = fixture.state.block(manifest_block_header(1));
    let mut transaction = block.transaction();
    let permission: iroha_data_model::permission::Permission =
        iroha_executor_data_model::permission::smart_contract::CanRegisterSmartContractCode.into();
    Grant::account_permission(permission, fixture.account_id.clone())
        .execute(&fixture.account_id, &mut transaction)
        .expect("grant permission");
    iroha_data_model::isi::smart_contract_code::RegisterSmartContractBytes {
        code_hash,
        code: program,
    }
    .execute(&fixture.account_id, &mut transaction)
    .expect("register exact contract artifact");
    iroha_data_model::isi::smart_contract_code::RegisterSmartContractCode {
        manifest: manifest.signed(&fixture.keypair),
    }
    .execute(&fixture.account_id, &mut transaction)
    .expect("register exact contract manifest");
    Register::account(Account::new(contract_address.subject_id()))
        .execute(&fixture.account_id, &mut transaction)
        .expect("register non-signable contract-subject account");
    iroha_data_model::isi::smart_contract_code::ActivateContractInstance {
        contract_address: contract_address.clone(),
        code_hash,
    }
    .execute(&fixture.account_id, &mut transaction)
    .expect("activate manifest admission contract");
    transaction.apply();
    let _ = block.commit();
    contract_address
}

fn validate_manifest_program(
    fixture: &ManifestAdmissionFixture,
    program: Vec<u8>,
    metadata: Metadata,
) -> iroha_data_model::transaction::signed::TransactionResultInner {
    let mut block = fixture.state.block(manifest_block_header(2));
    let transaction = iroha_data_model::transaction::TransactionBuilder::new(
        fixture.chain.clone(),
        fixture.account_id.clone(),
        fee_payment_with_gas_limit(TEST_GAS_LIMIT),
    )
    .with_metadata(metadata)
    .with_executable(Executable::Ivm(IvmBytecode::from_compiled(program)))
    .sign(fixture.keypair.private_key());
    let accepted = iroha_core::tx::AcceptedTransaction::new_unchecked(Cow::Owned(transaction));
    block.validate_transaction(accepted, &mut IvmCache::new()).1
}

#[test]
fn ivm_manifest_mismatched_abi_hash_rejected_at_admission() {
    let fixture = manifest_admission_fixture();

    // Prepare a minimal IVM program and its hashes
    let (prog, mut manifest) = minimal_contract_artifact(1);
    let code_hash = manifest
        .code_hash
        .expect("verified contract manifest must bind its artifact hash");
    let policy = ivm::SyscallPolicy::AbiV1;
    let correct_abi = ivm::syscalls::compute_abi_hash(policy);
    let mut wrong_abi = correct_abi;
    wrong_abi[0] ^= 0x5A; // flip a byte to make it wrong

    // Register manifest with wrong abi_hash
    manifest.abi_hash = Some(iroha_crypto::Hash::prehashed(wrong_abi));
    install_manifest_directly(&fixture, code_hash, manifest);

    // Block 2: submit the IVM program; admission should reject due to abi_hash mismatch
    let result = validate_manifest_program(&fixture, prog, contract_entrypoint_metadata("main"));
    match result {
        Err(TransactionRejectionReason::Validation(ValidationFail::IvmAdmission(
            IvmAdmissionError::ManifestAbiHashMismatch(info),
        ))) => {
            assert_eq!(info.expected, iroha_crypto::Hash::prehashed(wrong_abi));
            assert_eq!(info.actual, iroha_crypto::Hash::prehashed(correct_abi));
        }
        other => panic!(
            "abi_hash mismatch must be rejected at admission with structured error, got {other:?}"
        ),
    }
}

#[test]
fn ivm_manifest_matching_abi_hash_accepted_at_admission() {
    let fixture = manifest_admission_fixture();

    // Prepare a minimal IVM program and its hashes
    let (prog, manifest) = minimal_contract_artifact(1);
    let policy = ivm::SyscallPolicy::AbiV1;
    let correct_abi = ivm::syscalls::compute_abi_hash(policy);

    // Register and activate the exact self-describing artifact so raw dispatch
    // resolves through a live production contract identity.
    assert_eq!(
        manifest.abi_hash,
        Some(iroha_crypto::Hash::prehashed(correct_abi)),
        "verified contract manifest must bind the canonical ABI"
    );
    let contract_address = register_and_activate_contract(&fixture, prog.clone(), manifest, 1);

    // Block 2: submit the IVM program; admission should accept due to matching abi_hash
    let result = validate_manifest_program(
        &fixture,
        prog,
        contract_dispatch_metadata("main", &contract_address),
    );
    assert!(
        result.is_ok(),
        "matching manifest abi_hash should allow admission, got {result:?}"
    );
}

#[test]
fn ivm_manifest_without_abi_hash_is_rejected_at_admission() {
    let fixture = manifest_admission_fixture();

    // Prepare a minimal IVM program (v1) and its hashes
    let (prog, mut manifest) = minimal_contract_artifact(1);
    let code_hash = manifest
        .code_hash
        .expect("verified contract manifest must bind its artifact hash");

    // Register manifest with code_hash only
    manifest.abi_hash = None;
    install_manifest_directly(&fixture, code_hash, manifest);

    // Block 2: a present V1 manifest is incomplete without its ABI binding.
    let result = validate_manifest_program(&fixture, prog, contract_entrypoint_metadata("main"));
    assert!(
        matches!(
            result,
            Err(TransactionRejectionReason::Validation(
                ValidationFail::IvmAdmission(IvmAdmissionError::ManifestAbiHashMissing)
            ))
        ),
        "manifest with no abi_hash must fail closed, got {result:?}"
    );
}

#[test]
fn ivm_manifest_matching_abi_hash_v1_accepted_at_admission() {
    let fixture = manifest_admission_fixture();

    let (prog, manifest) = minimal_contract_artifact(1);
    let abi_current = ivm::syscalls::compute_abi_hash(ivm::SyscallPolicy::AbiV1);

    // Block 1: grant permission and register manifest with v1 abi_hash
    assert_eq!(
        manifest.abi_hash,
        Some(iroha_crypto::Hash::prehashed(abi_current)),
        "verified V1 contract manifest must bind the canonical ABI"
    );
    let contract_address = register_and_activate_contract(&fixture, prog.clone(), manifest, 2);

    // Block 2: submit program; admission should accept
    let result = validate_manifest_program(
        &fixture,
        prog,
        contract_dispatch_metadata("main", &contract_address),
    );
    assert!(
        result.is_ok(),
        "v1 abi_hash should allow admission, got {result:?}"
    );
}

#[test]
fn ivm_manifest_unknown_syscall_rejected_before_execution() {
    let fixture = manifest_admission_fixture();

    let unknown_syscall = unlisted_syscall_number();
    let (valid_artifact, mut manifest) = minimal_contract_artifact(1);
    let prog = minimal_contract_artifact_with_syscall(1, unknown_syscall);
    let code_hash = ivm::contract_code_hash(&prog);
    let abi_hash = ivm::syscalls::compute_abi_hash(ivm::SyscallPolicy::AbiV1);
    assert_ne!(
        code_hash,
        ivm::contract_code_hash(&valid_artifact),
        "unknown-syscall artifact must have a distinct content hash"
    );

    manifest.code_hash = Some(code_hash);
    manifest.abi_hash = Some(iroha_crypto::Hash::prehashed(abi_hash));
    install_manifest_directly(&fixture, code_hash, manifest);

    // Block 2: submit the program with an unknown syscall; admission should reject before execution.
    let result = validate_manifest_program(&fixture, prog, contract_entrypoint_metadata("main"));
    assert!(
        matches!(
            result,
            Err(TransactionRejectionReason::Validation(
                ValidationFail::IvmAdmission(IvmAdmissionError::BytecodeDecodingFailed(ref message))
            )) if message == "invalid program metadata"
        ),
        "contract verification must reject the unknown syscall before host execution, got {result:?}"
    );
}
