//! Admission-time rejection when on-chain manifest `abi_hash` mismatches node policy.

use iroha_core::smartcontracts::Execute; // bring trait for `.execute()` on ISIs
use iroha_core::{
    governance::manifest::LaneManifestRegistry,
    prelude::World,
    smartcontracts::ivm::cache::IvmCache,
    state::{State, StateTransaction, WorldReadOnly},
    tx::TransactionRejectionReason,
};
use iroha_crypto::{Algorithm, KeyPair};
use iroha_data_model::{
    executor::{IvmAdmissionError, ValidationFail},
    prelude::*,
    smart_contract::{ContractArtifactId, manifest},
};
use iroha_model_base::chain::ChainId;
use iroha_model_base::domain::DomainId;
use iroha_model_base::metadata::Metadata;
use iroha_model_base::topology::DataSpaceId;
use iroha_primitives::nonzero;
use ivm::ProgramMetadata;
// Contract registration and raw IVM dispatch are live ABI V1 paths, which admit only baseline
// artifacts: the 49-byte baseline header with a positive cycle bound and the baseline encodings.
use ivm_abi::baseline::{
    encoding::wide,
    instruction::wide::{arithmetic, control, memory, system},
};
use mv::storage::StorageReadOnly;
use std::{borrow::Cow, num::NonZeroU64, sync::Arc};
const TEST_GAS_LIMIT: u64 = 1_000_000;
fn checked_random_ivm_manifest_keypair() -> KeyPair {
    KeyPair::try_random().expect("generate checked IVM manifest keypair")
}
#[test]
fn ivm_manifest_fixture_uses_checked_randomness() {
    // The signer's transactions are executed unchecked on a testing State, where no rule
    // restricts the algorithm, so it keeps the default.
    let key_pair = checked_random_ivm_manifest_keypair();
    assert_eq!(key_pair.public_key().algorithm(), Algorithm::default());
}
fn minimal_contract_interface() -> ivm::EmbeddedContractInterfaceV1 {
    ivm::EmbeddedContractInterfaceV1 {
        events: Vec::new(),
        enum_types: Vec::new(),
        permissions: vec![iroha_data_model::smart_contract::manifest::ContractPermissionDescriptorV1 { name: "CanManageSmartContractCode".parse().unwrap(), scope: iroha_data_model::smart_contract::manifest::ContractPermissionScopeV1::Chain { permission_name: "CanManageSmartContractCode".parse().unwrap() } }],
        callables: vec![ivm::call::EmbeddedCallableV1 {
            entry_pc: 0,
            frame_bytes: 0,
            arguments: ivm::call::CallSchemaV1::empty(),
            results: ivm::call::CallSchemaV1::unit(),
        }],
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
            return_type: Some("()".to_owned()),
            return_schema: Some(iroha_data_model::smart_contract::entrypoint::EntrypointValueTypeV1 {
                nodes: vec![iroha_data_model::smart_contract::entrypoint::EntrypointValueTypeNodeV1::Unit],
            }),
            authorization: iroha_data_model::smart_contract::manifest::EntrypointAuthorizationV1::Permission("CanManageSmartContractCode".parse().unwrap()),
            read_keys: Vec::new(),
            write_keys: Vec::new(),
            access_hints_complete: Some(true),
            access_hints_skipped: Vec::new(),
            triggers: Vec::new(),
            entry_pc: 0,
        }],
        error_messages: Vec::new(),
        error_types: Vec::new(),
        states: Vec::new(),
    }
}
/// The baseline fixed header of the fixture contracts, with a positive cycle bound.
fn baseline_header(abi_version: u8) -> Vec<u8> {
    ProgramMetadata {
        version_major: 1,
        version_minor: 1,
        mode: 0,
        max_cycles: 1_000,
        abi_version,
    }
    .encode_for_profile(ivm::IvmProfileId::BASELINE_ABI_V1, 0)
}
/// A complete baseline Unit return through the caller-owned result table and the protected
/// return address (the register form of `JALR`).
fn baseline_unit_return() -> [u32; 4] {
    [
        wide::encode_store(memory::STORE64, 12, 0, 0),
        wide::encode_ri(arithmetic::ADDI, 10, 12, 0),
        wide::encode_ri(arithmetic::ADDI, 11, 0, 1),
        wide::encode_rr(control::JALR, 0, 1, 0),
    ]
}
fn minimal_contract_artifact(abi_version: u8) -> (Vec<u8>, manifest::ContractManifest) {
    let mut artifact = baseline_header(abi_version);
    artifact.extend_from_slice(&minimal_contract_interface().encode_section());
    for instruction in baseline_unit_return() {
        artifact.extend_from_slice(&instruction.to_le_bytes());
    }
    let verified = ivm::verify_contract_artifact_with_declared_profile(&artifact)
        .expect("canonical manifest test contract");
    (artifact, verified.manifest)
}
/// [`minimal_contract_artifact`] whose body first invokes `syscall` through the baseline 8-bit
/// `SCALL`.
fn minimal_contract_artifact_with_syscall(abi_version: u8, syscall: u32) -> Vec<u8> {
    let mut code = Vec::new();
    code.extend_from_slice(
        &wide::encode_sys(
            system::SCALL,
            u8::try_from(syscall).expect("the 8-bit SCALL carries numbers up to 0xFF"),
        )
        .to_le_bytes(),
    );
    for instruction in baseline_unit_return() {
        code.extend_from_slice(&instruction.to_le_bytes());
    }
    let mut out = baseline_header(abi_version);
    out.extend_from_slice(&minimal_contract_interface().encode_section());
    out.extend_from_slice(&code);
    out
}
fn unlisted_syscall_number() -> u32 {
    (0u32..=0xff)
        .find(|number| !ivm::syscalls::is_syscall_allowed(ivm::SyscallPolicy::AbiV1, *number))
        .expect("ABI v1 should leave at least one low syscall number unmapped")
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
/// A contract lifecycle binding owns its protocol subject after genesis.
fn bind_inactive_subject(
    stx: &mut StateTransaction<'_, '_>,
    address: &ContractAddress,
    owner: &AccountId,
) {
    stx.world
        .bind_inactive_contract_subject_for_testing(address.clone(), owner.clone());
    let subject = address.subject_id();
    assert!(stx.world.accounts().get(&subject).is_some());
    assert!(stx.world.account_controller(&subject).is_none());
}
fn install_current_lane_manifest_registry(state: &State) {
    let nexus = state.nexus_snapshot();
    state.install_lane_manifests_for_testing(&Arc::new(
        LaneManifestRegistry::empty().rebind(&nexus.lane_catalog, &nexus.governance),
    ));
}
// This component World/height overlay uses synthetic Global scope metadata.
// It does not apply signed genesis or establish an authenticated root or Network finality.
fn manifest_admission_root_parameter() -> iroha_data_model::parameter::Parameter {
    use iroha_data_model::{
        block::consensus::{SumeragiGenesisContextParameters, SumeragiRootScope},
        parameter::{
            Parameter,
            custom::CustomParameter,
            system::{
                ConsensusFingerprint, ConsensusHandshakeMetadata, SumeragiConsensusMode,
                consensus_metadata,
            },
        },
    };
    let context = SumeragiGenesisContextParameters::recommended();
    assert_eq!(context.root_scope, SumeragiRootScope::Global);
    let metadata = ConsensusHandshakeMetadata {
        mode: SumeragiConsensusMode::Permissioned,
        block_cadence_ms: NonZeroU64::new(1_000).unwrap(),
        wire_protocol_version: u32::from(iroha_data_model::sumeragi::PROTOCOL_VERSION),
        consensus_fingerprint: ConsensusFingerprint::new([0xA5; 32]),
        sumeragi_context: context,
    };
    metadata
        .validate()
        .expect("valid global manifest fixture metadata");
    Parameter::Custom(CustomParameter::new(
        consensus_metadata::handshake_meta_id(),
        Json::new(metadata),
    ))
}
#[test]
fn ivm_manifest_mismatched_abi_hash_rejected_at_admission() {
    let mut wrong_abi = ivm::syscalls::compute_abi_hash(ivm::SyscallPolicy::AbiV1);
    wrong_abi[0] ^= 0x5A; // flip a byte to make it wrong
    assert_manifest_abi_hash_rejected_at_admission(wrong_abi);
}
/// The ABI V1 hash before `ACCOUNT_RECOVERY_PROPOSE` took `r11=&NoritoBytes(AccountController)`
/// (`specs/account_id_commitment.md` §6.6). Contracts compiled against it are recompiled;
/// there is no alias for a former hash.
fn pre_commitment_abi_v1_hash() -> [u8; 32] {
    let mut hash = [0; 32];
    hex::decode_to_slice(
        "7531b45dd9d79aabc3a0f64ab30a053af847dfe248078cff839ab2e14e3261a7",
        &mut hash,
    )
    .expect("canonical former ABI hash");
    hash
}
#[test]
fn ivm_manifest_with_pre_commitment_abi_hash_rejected_at_admission() {
    let former = pre_commitment_abi_v1_hash();
    assert_ne!(
        former,
        ivm::syscalls::compute_abi_hash(ivm::SyscallPolicy::AbiV1),
        "the recovery controller argument moved the ABI V1 hash"
    );
    assert_manifest_abi_hash_rejected_at_admission(former);
}
/// Register a manifest that carries `wrong_abi` for a baseline artifact, then submit the
/// artifact: admission refuses it with the structured mismatch before execution.
fn assert_manifest_abi_hash_rejected_at_admission(wrong_abi: [u8; 32]) {
    use iroha_core::{kura::Kura, query::store::LiveQueryStore};
    use iroha_data_model::{
        permission,
        transaction::{Executable, TransactionBuilder},
    };
    let manifest_signing = crate::manifest_signing_test_support::ManifestSigningFixture::new();
    // Build world with a domain and an authority account
    let kura = Kura::blank_kura_for_testing();
    let query_handle = LiveQueryStore::start_test();
    let kp = checked_random_ivm_manifest_keypair();
    let (pubkey, _) = kp.clone().into_parts();
    let domain_id: DomainId = DomainId::try_new("wonderland", "universal").unwrap();
    let account_id = AccountId::of(pubkey);
    let domain = Domain::new(domain_id.clone()).build(&account_id);
    let account = Account::new(account_id.clone()).build(&account_id);
    let world = World::with([domain], [account], std::iter::empty::<AssetDefinition>());
    let chain: ChainId = "chain".parse().unwrap();
    let state = State::new_with_chain_for_testing(world, kura, query_handle, chain.clone());
    install_current_lane_manifest_registry(&state);
    let network_id = *state.network_id_ref();
    // Prepare a minimal IVM program and its hashes
    let (prog, mut manifest) = minimal_contract_artifact(1);
    let code_hash = manifest
        .code_hash
        .expect("verified contract manifest must bind its artifact hash");
    let policy = ivm::SyscallPolicy::AbiV1;
    let correct_abi = ivm::syscalls::compute_abi_hash(policy);
    // Block 1: grant permission and register a manifest with wrong abi_hash under the code_hash
    let header1 = iroha_data_model::block::BlockHeader::new(nonzero!(1_u64), None, None, 0, 0);
    let mut block1 = state.block(header1);
    let mut stx1 = block1.transaction();
    stx1.world
        .set_parameter_for_testing(manifest_admission_root_parameter())
        .expect("valid fixture parameters");
    // Grant CanManageSmartContractCode to the authority
    let token = iroha_executor_data_model::permission::smart_contract::CanManageSmartContractCode;
    let perm: permission::Permission = token.into();
    Grant::account_permission(perm, account_id.clone())
        .execute(&account_id, &mut stx1)
        .expect("grant permission");
    // Register manifest with wrong abi_hash
    manifest.abi_hash = Some(iroha_crypto::Hash::prehashed(wrong_abi));
    let manifest = manifest
        .try_signed(
            manifest_signing.context(),
            manifest_signing.max_frame_bytes(),
            &kp,
        )
        .expect("sign bounded fixture manifest");
    stx1.world.contract_manifests_mut_for_testing().insert(
        ContractArtifactId::new(DataSpaceId::UNIVERSAL, code_hash),
        manifest,
    );
    stx1.apply();
    let _ = block1.commit_world_overlay_for_testing();
    // Block 2: submit the IVM program; admission should reject due to abi_hash mismatch
    let header2 = iroha_data_model::block::BlockHeader::new(nonzero!(2_u64), None, None, 0, 0);
    let mut block2 = state.block(header2);
    assert_eq!(
        iroha_core::sumeragi::lanes::routing::committed_root_scope(block2.world()),
        Some(iroha_data_model::block::consensus::SumeragiRootScope::Global)
    );
    let tx = TransactionBuilder::new(
        network_id,
        account_id.clone(),
        fee_payment_with_gas_limit(TEST_GAS_LIMIT),
    )
    .with_metadata(contract_entrypoint_metadata("main"))
    .with_executable(Executable::Ivm(IvmBytecode::from_compiled(prog)))
    .sign(kp.private_key());
    let mut ivm_cache = IvmCache::new();
    let accepted = iroha_core::tx::AcceptedTransaction::new_unchecked(Cow::Owned(tx));
    let result = iroha_core::tx::execute_component_transaction_for_testing(
        &mut block2,
        accepted,
        &mut ivm_cache,
        None,
    );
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
    use iroha_data_model::{
        permission,
        transaction::{Executable, TransactionBuilder},
    };
    let manifest_signing = crate::manifest_signing_test_support::ManifestSigningFixture::new();
    // Build world with a domain and an authority account
    let kp = checked_random_ivm_manifest_keypair();
    let (pubkey, _) = kp.clone().into_parts();
    let domain_id: DomainId = DomainId::try_new("wonderland", "universal").unwrap();
    let account_id = AccountId::of(pubkey);
    let domain = Domain::new(domain_id.clone()).build(&account_id);
    let account = Account::new(account_id.clone()).build(&account_id);
    let world = World::with([domain], [account], std::iter::empty::<AssetDefinition>());
    // The authenticated signed genesis commits the Global root scope and crypto policy.
    let state = crate::native_genesis::certified_state(world);
    let network_id = *state.network_id_ref();
    // Prepare a minimal IVM program and its hashes
    let (prog, manifest) = minimal_contract_artifact(1);
    let code_hash = manifest
        .code_hash
        .expect("verified contract manifest must bind its artifact hash");
    let contract_address =
        ContractAddress::derive(&network_id, &account_id, 1, DataSpaceId::UNIVERSAL)
            .expect("derive manifest admission contract address");
    let policy = ivm::SyscallPolicy::AbiV1;
    let correct_abi = ivm::syscalls::compute_abi_hash(policy);
    // Block 1: grant permission and register a manifest with correct abi_hash under the code_hash
    let header1 = iroha_data_model::block::BlockHeader::new(
        nonzero!(2_u64),
        state.view().latest_block_hash(),
        None,
        0,
        0,
    );
    let mut block1 = state.block(header1);
    let mut stx1 = block1.transaction();
    // Grant permission
    let token = iroha_executor_data_model::permission::smart_contract::CanManageSmartContractCode;
    let perm: permission::Permission = token.into();
    Grant::account_permission(perm, account_id.clone())
        .execute(&account_id, &mut stx1)
        .expect("grant permission");
    // Register and activate the exact artifact in the synthetic scoped component
    // World so raw dispatch exercises the canonical local identity lookup.
    iroha_data_model::isi::smart_contract_code::RegisterSmartContractBytes {
        artifact_id: iroha_data_model::smart_contract::ContractArtifactId::new(
            iroha_model_base::topology::DataSpaceId::UNIVERSAL,
            code_hash,
        ),
        code: prog.clone(),
    }
    .execute(&account_id, &mut stx1)
    .expect("register exact contract artifact");
    assert_eq!(
        manifest.abi_hash,
        Some(iroha_crypto::Hash::prehashed(correct_abi)),
        "verified contract manifest must bind the canonical ABI"
    );
    let manifest = manifest
        .try_signed(
            manifest_signing.context(),
            manifest_signing.max_frame_bytes(),
            &kp,
        )
        .expect("sign bounded fixture manifest");
    {
        let scoped_manifest = manifest;
        iroha_data_model::isi::smart_contract_code::RegisterSmartContractCode {
            artifact_id: iroha_data_model::smart_contract::ContractArtifactId::new(
                iroha_model_base::topology::DataSpaceId::UNIVERSAL,
                scoped_manifest
                    .code_hash
                    .unwrap_or_else(|| iroha_crypto::Hash::new(b"missing test manifest hash")),
            ),
            manifest: scoped_manifest,
        }
    }
    .execute(&account_id, &mut stx1)
    .expect("register exact contract manifest");
    bind_inactive_subject(&mut stx1, &contract_address, &account_id);
    iroha_data_model::isi::smart_contract_code::ActivateContractInstance {
        contract_address: contract_address.clone(),
        expected_revision: 1,
        code_hash,
    }
    .execute(&account_id, &mut stx1)
    .expect("activate manifest admission contract");
    stx1.apply();
    let _ = block1.commit_world_overlay_for_testing();
    // Block 2: submit the IVM program; admission should accept due to matching abi_hash
    // The overlay above published no block: the schedule admits height two next.
    let header2 = iroha_data_model::block::BlockHeader::new(
        nonzero!(2_u64),
        state.view().latest_block_hash(),
        None,
        0,
        0,
    );
    let mut block2 = state.block(header2);
    assert_eq!(
        iroha_core::sumeragi::lanes::routing::committed_root_scope(block2.world()),
        Some(iroha_data_model::block::consensus::SumeragiRootScope::Global)
    );
    let tx = TransactionBuilder::new(
        network_id,
        account_id.clone(),
        fee_payment_with_gas_limit(TEST_GAS_LIMIT),
    )
    .with_metadata(contract_dispatch_metadata("main", &contract_address))
    .with_executable(Executable::Ivm(IvmBytecode::from_compiled(prog)))
    .sign(kp.private_key());
    let mut ivm_cache = IvmCache::new();
    let accepted = iroha_core::tx::AcceptedTransaction::new_unchecked(Cow::Owned(tx));
    let result = iroha_core::tx::execute_component_transaction_for_testing(
        &mut block2,
        accepted,
        &mut ivm_cache,
        None,
    );
    assert!(
        result.is_ok(),
        "matching manifest abi_hash should allow admission, got {result:?}"
    );
}
#[test]
fn ivm_manifest_without_abi_hash_is_rejected_at_admission() {
    use iroha_core::{kura::Kura, query::store::LiveQueryStore};
    use iroha_data_model::{
        permission,
        transaction::{Executable, TransactionBuilder},
    };
    let manifest_signing = crate::manifest_signing_test_support::ManifestSigningFixture::new();
    // Build world with a domain and an authority account
    let kura = Kura::blank_kura_for_testing();
    let query_handle = LiveQueryStore::start_test();
    let kp = checked_random_ivm_manifest_keypair();
    let (pubkey, _) = kp.clone().into_parts();
    let domain_id: DomainId = DomainId::try_new("wonderland", "universal").unwrap();
    let account_id = AccountId::of(pubkey);
    let domain = Domain::new(domain_id.clone()).build(&account_id);
    let account = Account::new(account_id.clone()).build(&account_id);
    let world = World::with([domain], [account], std::iter::empty::<AssetDefinition>());
    let chain: ChainId = "chain".parse().unwrap();
    let state = State::new_with_chain_for_testing(world, kura, query_handle, chain.clone());
    install_current_lane_manifest_registry(&state);
    let network_id = *state.network_id_ref();
    // Prepare a minimal IVM program (v1) and its hashes
    let (prog, mut manifest) = minimal_contract_artifact(1);
    let code_hash = manifest
        .code_hash
        .expect("verified contract manifest must bind its artifact hash");
    // Block 1: grant permission and register a manifest with only code_hash (no abi_hash)
    let header1 = iroha_data_model::block::BlockHeader::new(nonzero!(1_u64), None, None, 0, 0);
    let mut block1 = state.block(header1);
    let mut stx1 = block1.transaction();
    stx1.world
        .set_parameter_for_testing(manifest_admission_root_parameter())
        .expect("valid fixture parameters");
    // Grant permission
    let token = iroha_executor_data_model::permission::smart_contract::CanManageSmartContractCode;
    let perm: permission::Permission = token.into();
    Grant::account_permission(perm, account_id.clone())
        .execute(&account_id, &mut stx1)
        .expect("grant permission");
    // Register manifest with code_hash only
    manifest.abi_hash = None;
    let manifest = manifest
        .try_signed(
            manifest_signing.context(),
            manifest_signing.max_frame_bytes(),
            &kp,
        )
        .expect("sign bounded fixture manifest");
    stx1.world.contract_manifests_mut_for_testing().insert(
        ContractArtifactId::new(DataSpaceId::UNIVERSAL, code_hash),
        manifest,
    );
    stx1.apply();
    let _ = block1.commit_world_overlay_for_testing();
    // Block 2: a present V1 manifest is incomplete without its ABI binding.
    let header2 = iroha_data_model::block::BlockHeader::new(nonzero!(2_u64), None, None, 0, 0);
    let mut block2 = state.block(header2);
    assert_eq!(
        iroha_core::sumeragi::lanes::routing::committed_root_scope(block2.world()),
        Some(iroha_data_model::block::consensus::SumeragiRootScope::Global)
    );
    let tx = TransactionBuilder::new(
        network_id,
        account_id.clone(),
        fee_payment_with_gas_limit(TEST_GAS_LIMIT),
    )
    .with_metadata(contract_entrypoint_metadata("main"))
    .with_executable(Executable::Ivm(IvmBytecode::from_compiled(prog)))
    .sign(kp.private_key());
    let mut ivm_cache = IvmCache::new();
    let accepted = iroha_core::tx::AcceptedTransaction::new_unchecked(Cow::Owned(tx));
    let result = iroha_core::tx::execute_component_transaction_for_testing(
        &mut block2,
        accepted,
        &mut ivm_cache,
        None,
    );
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
    use iroha_data_model::{
        permission,
        transaction::{Executable, TransactionBuilder},
    };
    let manifest_signing = crate::manifest_signing_test_support::ManifestSigningFixture::new();
    let kp = checked_random_ivm_manifest_keypair();
    let (pubkey, _) = kp.clone().into_parts();
    let domain_id: DomainId = DomainId::try_new("wonderland", "universal").unwrap();
    let account_id = AccountId::of(pubkey);
    let domain = Domain::new(domain_id.clone()).build(&account_id);
    let account = Account::new(account_id.clone()).build(&account_id);
    let world = World::with([domain], [account], std::iter::empty::<AssetDefinition>());
    // The authenticated signed genesis commits the Global root scope and crypto policy.
    let state = crate::native_genesis::certified_state(world);
    let network_id = *state.network_id_ref();
    let (prog, manifest) = minimal_contract_artifact(1);
    let code_hash = manifest
        .code_hash
        .expect("verified contract manifest must bind its artifact hash");
    let contract_address =
        ContractAddress::derive(&network_id, &account_id, 2, DataSpaceId::UNIVERSAL)
            .expect("derive manifest admission contract address");
    let abi_current = ivm::syscalls::compute_abi_hash(ivm::SyscallPolicy::AbiV1);
    // Block 1: grant permission and register manifest with v1 abi_hash
    let header1 = iroha_data_model::block::BlockHeader::new(
        nonzero!(2_u64),
        state.view().latest_block_hash(),
        None,
        0,
        0,
    );
    let mut block1 = state.block(header1);
    let mut stx1 = block1.transaction();
    let token = iroha_executor_data_model::permission::smart_contract::CanManageSmartContractCode;
    let perm: permission::Permission = token.into();
    Grant::account_permission(perm, account_id.clone())
        .execute(&account_id, &mut stx1)
        .expect("grant permission");
    iroha_data_model::isi::smart_contract_code::RegisterSmartContractBytes {
        artifact_id: iroha_data_model::smart_contract::ContractArtifactId::new(
            iroha_model_base::topology::DataSpaceId::UNIVERSAL,
            code_hash,
        ),
        code: prog.clone(),
    }
    .execute(&account_id, &mut stx1)
    .expect("register exact V1 contract artifact");
    assert_eq!(
        manifest.abi_hash,
        Some(iroha_crypto::Hash::prehashed(abi_current)),
        "verified V1 contract manifest must bind the canonical ABI"
    );
    let manifest = manifest
        .try_signed(
            manifest_signing.context(),
            manifest_signing.max_frame_bytes(),
            &kp,
        )
        .expect("sign bounded fixture manifest");
    {
        let scoped_manifest = manifest;
        iroha_data_model::isi::smart_contract_code::RegisterSmartContractCode {
            artifact_id: iroha_data_model::smart_contract::ContractArtifactId::new(
                iroha_model_base::topology::DataSpaceId::UNIVERSAL,
                scoped_manifest
                    .code_hash
                    .unwrap_or_else(|| iroha_crypto::Hash::new(b"missing test manifest hash")),
            ),
            manifest: scoped_manifest,
        }
    }
    .execute(&account_id, &mut stx1)
    .expect("register exact V1 contract manifest");
    bind_inactive_subject(&mut stx1, &contract_address, &account_id);
    iroha_data_model::isi::smart_contract_code::ActivateContractInstance {
        contract_address: contract_address.clone(),
        expected_revision: 1,
        code_hash,
    }
    .execute(&account_id, &mut stx1)
    .expect("activate V1 manifest admission contract");
    stx1.apply();
    let _ = block1.commit_world_overlay_for_testing();
    // Block 2: submit program; admission should accept
    // The overlay above published no block: the schedule admits height two next.
    let header2 = iroha_data_model::block::BlockHeader::new(
        nonzero!(2_u64),
        state.view().latest_block_hash(),
        None,
        0,
        0,
    );
    let mut block2 = state.block(header2);
    assert_eq!(
        iroha_core::sumeragi::lanes::routing::committed_root_scope(block2.world()),
        Some(iroha_data_model::block::consensus::SumeragiRootScope::Global)
    );
    let tx = TransactionBuilder::new(
        network_id,
        account_id.clone(),
        fee_payment_with_gas_limit(TEST_GAS_LIMIT),
    )
    .with_metadata(contract_dispatch_metadata("main", &contract_address))
    .with_executable(Executable::Ivm(IvmBytecode::from_compiled(prog)))
    .sign(kp.private_key());
    let mut ivm_cache = IvmCache::new();
    let accepted = iroha_core::tx::AcceptedTransaction::new_unchecked(Cow::Owned(tx));
    let result = iroha_core::tx::execute_component_transaction_for_testing(
        &mut block2,
        accepted,
        &mut ivm_cache,
        None,
    );
    assert!(
        result.is_ok(),
        "v1 abi_hash should allow admission, got {result:?}"
    );
}
#[test]
fn ivm_manifest_unknown_syscall_rejected_before_execution() {
    use iroha_core::{kura::Kura, query::store::LiveQueryStore};
    use iroha_data_model::{
        permission,
        transaction::{Executable, TransactionBuilder},
    };
    let manifest_signing = crate::manifest_signing_test_support::ManifestSigningFixture::new();
    let kura = Kura::blank_kura_for_testing();
    let query_handle = LiveQueryStore::start_test();
    let kp = checked_random_ivm_manifest_keypair();
    let (pubkey, _) = kp.clone().into_parts();
    let domain_id: DomainId = DomainId::try_new("wonderland", "universal").unwrap();
    let account_id = AccountId::of(pubkey);
    let domain = Domain::new(domain_id.clone()).build(&account_id);
    let account = Account::new(account_id.clone()).build(&account_id);
    let world = World::with([domain], [account], std::iter::empty::<AssetDefinition>());
    let chain: ChainId = "chain".parse().unwrap();
    let state = State::new_with_chain_for_testing(world, kura, query_handle, chain.clone());
    install_current_lane_manifest_registry(&state);
    let network_id = *state.network_id_ref();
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
    // Block 1: grant permission and register the manifest with the correct abi_hash.
    let header1 = iroha_data_model::block::BlockHeader::new(nonzero!(1_u64), None, None, 0, 0);
    let mut block1 = state.block(header1);
    let mut stx1 = block1.transaction();
    stx1.world
        .set_parameter_for_testing(manifest_admission_root_parameter())
        .expect("valid fixture parameters");
    let token = iroha_executor_data_model::permission::smart_contract::CanManageSmartContractCode;
    let perm: permission::Permission = token.into();
    Grant::account_permission(perm, account_id.clone())
        .execute(&account_id, &mut stx1)
        .expect("grant permission");
    manifest.code_hash = Some(code_hash);
    manifest.abi_hash = Some(iroha_crypto::Hash::prehashed(abi_hash));
    let manifest = manifest
        .try_signed(
            manifest_signing.context(),
            manifest_signing.max_frame_bytes(),
            &kp,
        )
        .expect("sign bounded fixture manifest");
    stx1.world.contract_manifests_mut_for_testing().insert(
        ContractArtifactId::new(DataSpaceId::UNIVERSAL, code_hash),
        manifest,
    );
    stx1.apply();
    let _ = block1.commit_world_overlay_for_testing();
    // Block 2: submit the program with an unknown syscall; admission should reject before execution.
    let header2 = iroha_data_model::block::BlockHeader::new(nonzero!(2_u64), None, None, 0, 0);
    let mut block2 = state.block(header2);
    assert_eq!(
        iroha_core::sumeragi::lanes::routing::committed_root_scope(block2.world()),
        Some(iroha_data_model::block::consensus::SumeragiRootScope::Global)
    );
    let tx = TransactionBuilder::new(
        network_id,
        account_id.clone(),
        fee_payment_with_gas_limit(TEST_GAS_LIMIT),
    )
    .with_metadata(contract_entrypoint_metadata("main"))
    .with_executable(Executable::Ivm(IvmBytecode::from_compiled(prog)))
    .sign(kp.private_key());
    let mut ivm_cache = IvmCache::new();
    let accepted = iroha_core::tx::AcceptedTransaction::new_unchecked(Cow::Owned(tx));
    let result = iroha_core::tx::execute_component_transaction_for_testing(
        &mut block2,
        accepted,
        &mut ivm_cache,
        None,
    );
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
