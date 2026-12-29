use std::{collections::BTreeMap, sync::Arc};

use iroha_crypto::{Algorithm, Hash, KeyPair};
#[cfg(not(feature = "fast_dsl"))]
use iroha_data_model::query::account::prelude::FindAccounts;
use iroha_data_model::{
    parameter::{CustomParameter, Parameter, SmartContractParameter},
    privacy::{PRIVACY_RETIRED_PROTOCOL_LABELS_V1, PrivacyProtocolIdV1},
    proof::{ProofAttachment, VerifyingKeyBox, VerifyingKeyId},
    query::{QueryRequest, QueryResponse, SingularQueryBox, prelude::FindParameters},
    zk::BackendTag,
};
use iroha_data_model::{
    prelude::*,
    query::{
        QueryBox, QueryWithFilter, QueryWithParams,
        dsl::prelude::{CompoundPredicate, SelectorTuple},
        parameters::{FetchSize, ForwardCursor, Pagination, QueryParams, Sorting},
    },
};
use iroha_executor_data_model::permission::account::{
    AccountAliasPermissionScope, CanManageAccountAlias, CanResolveAccountAlias,
};
use iroha_test_samples::{ALICE_ID, ALICE_KEYPAIR, BOB_ID, BOB_KEYPAIR};
use ivm::{IVM, encoding, instruction, syscalls as ivm_sys};
use nonzero_ext::nonzero;

use super::*;
use crate::{
    kura::Kura,
    query::store::LiveQueryStore,
    smartcontracts::code::{activate_instance, register_code_bytes, register_manifest},
    smartcontracts::{
        Execute,
        isi::triggers::specialized::{SpecializedAction, SpecializedTrigger},
        ivm::host::pointer_abi_tests::make_tlv,
    },
    state::{ElectionState, State, World, ZkAssetState},
};

#[cfg(feature = "zk-halo2-ipa")]
fn sample_open_verify_envelope() -> iroha_data_model::zk::OpenVerifyEnvelope {
    let fixture = crate::zk::test_utils::halo2_fixture_envelope("halo2/ipa:tiny-add", [0u8; 32]);
    iroha_data_model::zk::OpenVerifyEnvelope {
        backend: iroha_data_model::zk::BackendTag::Halo2IpaPasta,
        circuit_id: "halo2/ipa:tiny-add".to_string(),
        vk_hash: [1u8; 32],
        public_inputs: fixture.public_inputs,
        proof_bytes: fixture.proof_bytes,
        aux: Vec::new(),
    }
}

pub(super) fn norito_blob<T: NoritoSerialize>(val: &T) -> Vec<u8> {
    norito::to_bytes(val).expect("encode Norito payload")
}

fn state_path_for_test(path: &StatePath) -> StatePath {
    path.as_ref().parse().expect("valid durable-state path")
}

fn store_state_path_tlv(vm: &mut IVM, path: &StatePath) -> u64 {
    store_tlv(
        vm,
        PointerType::NoritoBytes,
        &norito_blob(&state_path_for_test(path)),
    )
}

fn test_state_path_gas(path: &StatePath) -> u64 {
    ivm::host::state_path_gas(norito_blob(&state_path_for_test(path)).len())
}

fn test_state_value_gas(path: &StatePath, value_len: usize) -> u64 {
    ivm::host::state_value_gas(norito_blob(&state_path_for_test(path)).len(), value_len)
}

fn u64_state_bytes(value: u64, expectation: &str) -> Vec<u8> {
    norito::to_bytes(&value).expect(expectation)
}

fn test_u64_state_value_gas(path: &StatePath, value: u64, expectation: &str) -> u64 {
    test_state_value_gas(path, u64_state_bytes(value, expectation).len())
}

fn store_u64_state_tlv(vm: &mut IVM, value: u64, expectation: &str) -> u64 {
    store_tlv(
        vm,
        PointerType::NoritoBytes,
        &u64_state_bytes(value, expectation),
    )
}

fn set_state_write_registers(vm: &mut IVM, path: u64, value: u64) {
    vm.set_register(10, path);
    vm.set_register(11, value);
}

fn set_state_page_registers(vm: &mut IVM, prefix: u64, offset: u64, limit: u64) {
    vm.set_register(10, prefix);
    vm.set_register(11, offset);
    vm.set_register(12, limit);
}

fn fill_vm_input(vm: &mut IVM) {
    let filler = make_tlv(PointerType::Blob as u16, b"");
    while vm.alloc_input_tlv(&filler).is_ok() {}
}

fn decode_u64_state_output(vm: &IVM, tlv_expectation: &str, decode_expectation: &str) -> u64 {
    let tlv = vm
        .memory
        .validate_tlv(vm.register(10))
        .expect(tlv_expectation);
    assert_eq!(tlv.type_id, PointerType::NoritoBytes);
    norito::decode_from_bytes(tlv.payload).expect(decode_expectation)
}

fn syscall_then_halt(syscall: u32, expectation: &str) -> Vec<u8> {
    [
        encoding::wide::encode_sys(
            instruction::wide::system::SCALL,
            u8::try_from(syscall).expect(expectation),
        )
        .to_le_bytes(),
        encoding::wide::encode_halt().to_le_bytes(),
    ]
    .concat()
}

#[test]
fn host_codec_bytes_hash_gas_and_lengths_ignore_ambient_layout() {
    let value = vec!["first".to_owned(), "second".to_owned()];
    let canonical = CoreHost::encode_norito_payload(&value).expect("encode canonical host payload");
    let canonical_hash = Hash::new(&canonical);
    let canonical_gas = CoreHost::state_query_gas(canonical.len());
    assert_eq!(
        CoreHost::norito_encoded_len_exact(&value),
        Some(u64::try_from(canonical.len()).expect("fixture length fits u64"))
    );
    let canonical_retained_bytes = {
        let mut host = CoreHost::new(ALICE_ID.clone());
        host.restrict_output_limits(HostOutputLimits::new(1, u64::MAX));
        assert!(host.try_reserve_serialized_output(&value, 1));
        host.retained_output_bytes()
    };

    let name: Name = "state_input".parse().expect("valid public-input name");
    let canonical_name = CoreHost::encode_norito_payload(&name).expect("encode canonical Name");
    let path: StatePath = "state/first".parse().expect("valid state path");
    let canonical_path =
        CoreHost::encode_norito_payload(&path).expect("encode canonical StatePath");
    let alternate_flags =
        norito::core::default_encode_flags() ^ norito::core::header_flags::COMPACT_LEN;
    let ambient = norito::core::DecodeFlagsGuard::enter(alternate_flags);
    let ambient_before = norito::to_bytes(&value).expect("encode payload under ambient layout");
    assert_ne!(ambient_before, canonical);
    let alternate_name = norito::to_bytes(&name).expect("encode Name under alternate layout");
    assert_ne!(alternate_name, canonical_name);
    let alternate_path = norito::to_bytes(&path).expect("encode StatePath under alternate layout");
    assert_ne!(alternate_path, canonical_path);

    let encoded_under_ambient =
        CoreHost::encode_norito_payload(&value).expect("encode host payload canonically");
    assert_eq!(encoded_under_ambient, canonical);
    assert_eq!(Hash::new(&encoded_under_ambient), canonical_hash);
    assert_eq!(
        CoreHost::state_query_gas(encoded_under_ambient.len()),
        canonical_gas
    );
    assert_eq!(
        CoreHost::norito_encoded_len_exact(&value),
        Some(u64::try_from(canonical.len()).expect("fixture length fits u64"))
    );
    let retained_under_ambient = {
        let mut host = CoreHost::new(ALICE_ID.clone());
        host.restrict_output_limits(HostOutputLimits::new(1, u64::MAX));
        assert!(host.try_reserve_serialized_output(&value, 1));
        host.retained_output_bytes()
    };
    assert_eq!(retained_under_ambient, canonical_retained_bytes);
    assert_eq!(
        CoreHost::decode_name_payload(&canonical_name)
            .expect("decode canonical Name under ambient layout"),
        name
    );
    assert_eq!(
        CoreHost::decode_name_payload(&alternate_name),
        Err(ivm::VMError::DecodeError)
    );
    assert_eq!(
        decode_canonical_norito::<StatePath>(&canonical_path)
            .expect("decode canonical StatePath under ambient layout"),
        path
    );
    assert!(
        decode_canonical_norito::<StatePath>(&alternate_path).is_err(),
        "ambient StatePath framing must not pass canonical decoding"
    );
    assert_eq!(
        norito::to_bytes(&value).expect("re-encode payload under ambient layout"),
        ambient_before,
        "canonical helpers must restore the caller's ambient layout"
    );

    drop(ambient);
    assert_eq!(
        norito::to_bytes(&value).expect("encode payload after ambient guard"),
        canonical
    );
}

fn exact_return_type(
    kind: iroha_data_model::smart_contract::entrypoint::EntrypointValueKindV1,
) -> iroha_data_model::smart_contract::entrypoint::EntrypointValueTypeV1 {
    iroha_data_model::smart_contract::entrypoint::EntrypointValueTypeV1 {
        nodes: vec![
            iroha_data_model::smart_contract::entrypoint::EntrypointValueTypeNodeV1::Leaf(kind),
        ],
    }
}

fn decode_nested_return(
    payload: &[u8],
    kind: iroha_data_model::smart_contract::entrypoint::EntrypointValueKindV1,
) -> norito::json::Value {
    let schema = exact_return_type(kind);
    let record =
        crate::smartcontracts::ivm::return_value::decode_entrypoint_return_record(&schema, payload)
            .expect("decode canonical schema-bound nested return record");
    crate::smartcontracts::ivm::return_value::render_entrypoint_return_record(&schema, &record)
        .expect("render typed nested return record")
}

fn decode_nested_int(payload: &[u8]) -> i64 {
    decode_nested_return(
        payload,
        iroha_data_model::smart_contract::entrypoint::EntrypointValueKindV1::Int,
    )
    .as_str()
    .expect("nested int renders as a canonical string")
    .parse()
    .expect("fixture nested int fits i64")
}

pub(super) fn store_tlv(vm: &mut IVM, ty: PointerType, payload: &[u8]) -> u64 {
    let tlv = make_tlv(ty as u16, payload);
    vm.alloc_input_tlv(&tlv).expect("allocate TLV input")
}

pub(super) fn quantity_frame(value: &Quantity) -> Vec<u8> {
    QuantityValueV1::new(value.clone())
        .encode_frame()
        .expect("encode quantity frame")
}

pub(super) fn store_quantity(vm: &mut IVM, value: &Quantity) -> u64 {
    store_tlv(vm, PointerType::Quantity, &quantity_frame(value))
}

fn read_option_words(vm: &IVM, handle: u64, some_words: u64) -> (bool, Vec<u64>) {
    let layout = ivm::sum::SumLayoutV1::option(some_words).expect("option layout");
    ivm::sum::read_words(vm, handle, layout).expect("read option handle")
}

fn read_option_int(vm: &IVM, handle: u64) -> Option<i64> {
    let (present, words) = read_option_words(vm, handle, 1);
    if !present {
        assert!(words.is_empty(), "Option::none cannot carry inactive words");
        return None;
    }
    let [pointer] = words.as_slice() else {
        panic!("Option<int>::some must carry exactly one pointer")
    };
    let tlv = vm
        .memory
        .validate_tlv(*pointer)
        .expect("next-offset int TLV");
    assert_eq!(tlv.type_id, PointerType::Int);
    Some(
        IntValueV1::decode_frame(tlv.payload)
            .expect("decode next-offset int")
            .into_int()
            .try_to_i64()
            .expect("query next offset fits i64"),
    )
}

fn decode_typed_leaf<T>(vm: &IVM, pointer: u64, expected: PointerType) -> T
where
    for<'de> T: NoritoDeserialize<'de>,
{
    let tlv = vm.memory.validate_tlv(pointer).expect("typed leaf TLV");
    assert_eq!(tlv.type_id, expected);
    norito::decode_from_bytes(tlv.payload).expect("decode typed leaf")
}

fn decode_quantity_leaf(vm: &IVM, pointer: u64) -> Quantity {
    let tlv = vm.memory.validate_tlv(pointer).expect("quantity leaf TLV");
    assert_eq!(tlv.type_id, PointerType::Quantity);
    QuantityValueV1::decode_frame(tlv.payload)
        .expect("decode quantity leaf")
        .into_quantity()
}

fn seed_test_call_hash(tx: &mut StateTransaction<'_, '_>, byte: u8) {
    tx.tx_call_hash = Some(Hash::prehashed([byte; Hash::LENGTH]));
}

fn fixture_domain_id() -> DomainId {
    DomainId::try_new("wonderland", "universal").expect("fixture domain id")
}

fn derive_fixture_contract_address(
    authority: &AccountId,
    nonce: u64,
) -> Result<ContractAddress, iroha_data_model::smart_contract::ContractAddressError> {
    ContractAddress::derive(
        iroha_data_model::account::address::chain_discriminant(),
        authority,
        nonce,
        DataSpaceId::UNIVERSAL,
    )
}

fn fixture_contract_context(
    contract_address: ContractAddress,
    alias: Option<&str>,
    entrypoint: &str,
) -> ContractRuntimeExecutionContext {
    ContractRuntimeExecutionContext {
        contract_subject: contract_address.subject_id(),
        contract_address,
        contract_alias: alias.map(|alias| alias.parse().expect("fixture contract alias")),
        entrypoint: entrypoint.to_owned(),
    }
}

fn fixture_account(label: &str) -> AccountId {
    match label {
        "alice" => ALICE_ID.clone(),
        "bob" => BOB_ID.clone(),
        "carol" | "charlie" => {
            let seed: Vec<u8> = label.as_bytes().iter().copied().cycle().take(32).collect();
            AccountId::new(fixture_public_key_from_seed(seed))
        }
        other => panic!("unsupported fixture account label: {other}"),
    }
}

fn local_contract_host(authority: AccountId) -> CoreHost {
    let mut host = CoreHost::new(authority);
    host.set_local_contract_debug_execution();
    host
}

fn local_contract_host_from_state(authority: AccountId, state: &State) -> CoreHost {
    let mut host = CoreHost::from_state(authority, state).expect("canonical state snapshots");
    host.set_local_contract_debug_execution();
    host
}

fn local_alice_state_host(world: World, gas_limit: u64) -> (CoreHost, IVM) {
    let state = test_state(world);
    (
        local_contract_host_from_state(fixture_account("alice"), &state),
        IVM::new(gas_limit),
    )
}

fn scoped_test_state_path(
    authority: &AccountId,
    context: &ContractRuntimeExecutionContext,
    path: &StatePath,
) -> StatePath {
    let mut host = local_contract_host(authority.clone());
    host.set_contract_runtime_context(Some(context.clone()));
    host.scoped_durable_state_path(path)
        .expect("build scoped path")
        .expect("contract runtime context must scope state")
}

fn metadata_only_vm(gas_limit: u64) -> IVM {
    let mut vm = IVM::new(gas_limit);
    vm.load_program(&ivm::ProgramMetadata::default().encode())
        .expect("load metadata-only program");
    vm
}

fn test_state(world: World) -> State {
    State::new_for_testing(
        world,
        Kura::blank_kura_for_testing(),
        LiveQueryStore::start_test(),
    )
}

fn build_authenticated_test_contract_program(
    code: &[u8],
    vector_length: u8,
    zk_mode: bool,
) -> Vec<u8> {
    build_authenticated_test_contract_program_with_states(code, vector_length, zk_mode, Vec::new())
}

fn build_authenticated_test_contract_program_with_states(
    code: &[u8],
    vector_length: u8,
    zk_mode: bool,
    states: Vec<ivm::EmbeddedStateDescriptor>,
) -> Vec<u8> {
    let contract_interface = ivm::EmbeddedContractInterfaceV1 {
        seiyaku_name: "CoreHostHarness".to_owned(),
        compiler_fingerprint: "iroha-core-host-tests".to_owned(),
        abi_hash: ivm_sys::compute_abi_hash(ivm::SyscallPolicy::AbiV1),
        features_bitmap: if zk_mode {
            ivm::CONTRACT_FEATURE_BIT_ZK
        } else {
            0
        },
        access_set_hints: None,
        kotoba: Vec::new(),
        entrypoints: vec![ivm::EmbeddedEntrypointDescriptor {
            name: "main".to_owned(),
            kind: iroha_data_model::smart_contract::manifest::EntryPointKind::Kotoage,
            params: Vec::new(),
            argument_schema: None,
            return_type: None,
            return_schema: None,
            permission: Some("CanRunCoreHostHarness".to_owned()),
            read_keys: Vec::new(),
            write_keys: Vec::new(),
            access_hints_complete: None,
            access_hints_skipped: Vec::new(),
            triggers: Vec::new(),
            entry_pc: 0,
        }],
        states,
        error_codes: Vec::new(),
    };
    let mut program = ivm::ProgramMetadata {
        version_major: 1,
        version_minor: 1,
        mode: if zk_mode { ivm::ivm_mode::ZK } else { 0 },
        vector_length,
        max_cycles: 1_000_000,
        abi_version: 1,
    }
    .encode();
    program.extend_from_slice(&contract_interface.encode_section());
    program.extend_from_slice(code);
    program
}

fn test_contract_entry_pc(program: &[u8], entrypoint: &str) -> u64 {
    let metadata = ivm::ProgramMetadata::parse(program).expect("parse contract metadata");
    metadata.prefix_len() as u64
        + metadata
            .contract_interface
            .as_ref()
            .expect("CNTR interface")
            .entrypoints
            .iter()
            .find(|candidate| candidate.name == entrypoint)
            .unwrap_or_else(|| panic!("missing `{entrypoint}` entrypoint"))
            .entry_pc
}

fn fixture_account_in_domain(label: &str, domain_label: &str) -> AccountId {
    let seed: Vec<u8> = format!("{label}@{domain_label}")
        .as_bytes()
        .iter()
        .copied()
        .cycle()
        .take(32)
        .collect();
    AccountId::new(fixture_public_key_from_seed(seed))
}

pub(super) fn fixture_public_key_from_seed(seed: Vec<u8>) -> iroha_crypto::PublicKey {
    let (public_key, _) = KeyPair::try_from_seed(seed, Algorithm::Ed25519)
        .expect("fixture seed must derive a valid keypair")
        .into_parts();
    public_key
}

#[test]
fn fixture_public_key_from_seed_uses_checked_seed_derivation() {
    assert_eq!(
        fixture_public_key_from_seed(vec![0x61; 32])
            .try_algorithm()
            .expect("fixture public key algorithm"),
        Algorithm::Ed25519
    );
    assert!(
        KeyPair::try_from_seed(vec![0; 32], Algorithm::Ed25519).is_err(),
        "checked Ed25519 seed derivation must reject weak all-zero fixture seeds"
    );
}

#[test]
fn contract_subject_sysvar_returns_bound_subject_and_fails_outside_contract_scope() {
    let authority = fixture_account("alice");
    let contract_address =
        derive_fixture_contract_address(&authority, 7).expect("derive contract address");
    let subject = contract_address.subject_id();
    let mut host = CoreHost::new(authority.clone());
    host.set_contract_runtime_context(Some(fixture_contract_context(
        contract_address,
        None,
        "main",
    )));
    let mut vm = IVM::new(100_000);

    host.syscall(ivm_sys::SYSCALL_SYSVAR_CONTRACT_SUBJECT, &mut vm)
        .expect("read contract subject");
    let observed: AccountId =
        CoreHost::decode_tlv_typed(&vm, vm.register(10), PointerType::AccountId)
            .expect("decode contract subject");
    assert_eq!(observed, subject);

    let mut host = local_contract_host(authority);
    assert_eq!(
        host.syscall(ivm_sys::SYSCALL_SYSVAR_CONTRACT_SUBJECT, &mut vm),
        Err(ivm::VMError::PermissionDenied)
    );
}

fn build_fixture_account(id: &AccountId, authority: &AccountId) -> Account {
    Account::new(id.clone()).build(authority)
}

fn retail_dataspace_catalog() -> (
    iroha_data_model::nexus::DataSpaceId,
    iroha_data_model::nexus::DataSpaceCatalog,
) {
    let paynet = iroha_data_model::nexus::DataSpaceId::new(12);
    let catalog = iroha_data_model::nexus::DataSpaceCatalog::new(vec![
        iroha_data_model::nexus::DataSpaceMetadata::default(),
        iroha_data_model::nexus::DataSpaceMetadata {
            id: paynet,
            alias: "paynet".to_owned(),
            description: None,
            fault_tolerance: 1,
        },
    ])
    .expect("retail dataspace catalog");
    (paynet, catalog)
}

fn resolved_test_account_alias(
    tx: &StateTransaction<'_, '_>,
    alias: &AccountAlias,
) -> iroha_data_model::alias_setup::ResolvedAccountAliasV1 {
    iroha_data_model::alias_setup::ResolvedAccountAliasV1::new(
        alias
            .to_literal(&tx.nexus.dataspace_catalog)
            .expect("fixture alias must resolve through the live catalog")
            .parse()
            .expect("fixture alias literal must be canonical"),
        alias.dataspace,
    )
}

fn seed_test_account_alias_lease_record(
    tx: &mut StateTransaction<'_, '_>,
    alias: &AccountAlias,
    owner: &AccountId,
) {
    let dataspace_name = tx
        .nexus
        .dataspace_catalog
        .by_id(alias.dataspace)
        .expect("fixture alias dataspace must be catalogued")
        .alias
        .clone();
    let dataspace_selector =
        crate::sns::selector_for_dataspace_alias(&dataspace_name).expect("dataspace selector");
    let dataspace_key = crate::sns::record_storage_key(&dataspace_selector);
    if tx.world.smart_contract_state.get(&dataspace_key).is_none() {
        let address = AccountAddress::from_account_id(owner).expect("fixture owner address");
        let mut metadata = Metadata::default();
        metadata.insert(
            crate::sns::SNS_DATASPACE_ID_METADATA_KEY
                .parse()
                .expect("dataspace metadata key"),
            iroha_primitives::json::Json::new(alias.dataspace.as_u64()),
        );
        let record = iroha_data_model::sns::NameRecordV1::new(
            dataspace_selector,
            owner.clone(),
            vec![iroha_data_model::sns::NameControllerV1::account(&address)],
            0,
            0,
            u64::MAX,
            u64::MAX,
            u64::MAX,
            metadata,
        );
        tx.world
            .smart_contract_state
            .insert(dataspace_key, norito::codec::Encode::encode(&record));
    }

    if let Some(domain_id) = alias
        .domain_id(&tx.nexus.dataspace_catalog)
        .expect("fixture alias domain")
    {
        let domain_owner = tx
            .world
            .domains
            .get(&domain_id)
            .map(|domain| domain.owned_by().clone())
            .unwrap_or_else(|| owner.clone());
        if tx.world.domains.get(&domain_id).is_none() {
            let domain = Domain::new(domain_id.clone()).build(&domain_owner);
            tx.world.insert_domain_entry(domain_id.clone(), domain);
            tx.world.track_domain_owner(&domain_id, &domain_owner);
        }
        let domain_selector =
            AccountDomainSelector::from_domain(&domain_id).expect("fixture domain selector");
        tx.world
            .domain_selectors
            .insert(domain_selector, domain_id.clone());
        let selector = crate::sns::selector_for_domain(&domain_id).expect("SNS domain selector");
        let storage_key = crate::sns::record_storage_key(&selector);
        if tx.world.smart_contract_state.get(&storage_key).is_none() {
            let address =
                AccountAddress::from_account_id(&domain_owner).expect("domain owner address");
            let record = iroha_data_model::sns::NameRecordV1::new(
                selector,
                domain_owner,
                vec![iroha_data_model::sns::NameControllerV1::account(&address)],
                0,
                0,
                u64::MAX,
                u64::MAX,
                u64::MAX,
                Metadata::default(),
            );
            tx.world
                .smart_contract_state
                .insert(storage_key, norito::codec::Encode::encode(&record));
        }
    }

    let selector = crate::sns::selector_for_account_alias(alias, &tx.nexus.dataspace_catalog)
        .expect("fixture alias selector");
    let storage_key = crate::sns::record_storage_key(&selector);
    if tx.world.smart_contract_state.get(&storage_key).is_some() {
        return;
    }
    let address = AccountAddress::from_account_id(owner).expect("fixture owner address");
    let record = iroha_data_model::sns::NameRecordV1::new(
        selector,
        owner.clone(),
        vec![iroha_data_model::sns::NameControllerV1::account(&address)],
        0,
        0,
        u64::MAX,
        u64::MAX,
        u64::MAX,
        Metadata::default(),
    );
    tx.world
        .smart_contract_state
        .insert(storage_key, norito::codec::Encode::encode(&record));
}

/// Lease-only state fixture for alias-resolution tests.
struct SeedTestAccountAliasLease {
    alias: AccountAlias,
    owner: AccountId,
}

impl SeedTestAccountAliasLease {
    fn new(
        alias: AccountAlias,
        owner: AccountId,
        _payer: AccountId,
        _term_years: u8,
        _pricing_class_hint: Option<u8>,
    ) -> Self {
        Self { alias, owner }
    }
}

impl Execute for SeedTestAccountAliasLease {
    fn execute(
        self,
        _authority: &AccountId,
        tx: &mut StateTransaction<'_, '_>,
    ) -> Result<(), iroha_data_model::isi::error::InstructionExecutionError> {
        seed_test_account_alias_lease_record(tx, &self.alias, &self.owner);
        Ok(())
    }
}

/// Declarative repair/CAS adapter used to build alias-resolution fixtures.
struct EnsureTestAccountAliasBinding {
    account: AccountId,
    alias: AccountAlias,
}

impl EnsureTestAccountAliasBinding {
    fn bind(account: AccountId, alias: AccountAlias, _lease_expiry_ms: Option<u64>) -> Self {
        Self { account, alias }
    }
}

impl Execute for EnsureTestAccountAliasBinding {
    fn execute(
        self,
        authority: &AccountId,
        tx: &mut StateTransaction<'_, '_>,
    ) -> Result<(), iroha_data_model::isi::error::InstructionExecutionError> {
        let resolved = resolved_test_account_alias(tx, &self.alias);
        if let Some(expected_target) = tx.world.account_aliases.get(&self.alias).cloned()
            && expected_target != self.account
        {
            // Alias resolution deliberately fails closed unless the SNS lease,
            // forward binding, and rekey record agree. Model the lease transfer
            // that accompanies this test-only cross-account rebind before
            // applying the binding CAS.
            let selector =
                crate::sns::selector_for_account_alias(&self.alias, &tx.nexus.dataspace_catalog)
                    .expect("fixture alias selector");
            tx.world
                .smart_contract_state
                .remove(crate::sns::record_storage_key(&selector));
            seed_test_account_alias_lease_record(tx, &self.alias, &self.account);
            return iroha_data_model::isi::alias_setup::RebindAccountAlias::new(
                resolved,
                expected_target,
                self.account,
            )
            .execute(authority, tx);
        }
        seed_test_account_alias_lease_record(tx, &self.alias, &self.account);
        iroha_data_model::isi::alias_setup::EnsureAlias::new(
            iroha_data_model::alias_setup::AliasIntentV1::AccountAlias(
                iroha_data_model::alias_setup::AliasAccountIntentV1 {
                    alias: resolved,
                    target_account: self.account,
                    provision: iroha_data_model::alias_setup::AccountProvisionV1::Existing,
                    role: iroha_data_model::alias_setup::AccountAliasRoleV1::Additional,
                },
            ),
            iroha_data_model::alias_setup::AliasLeaseAcquisitionV1::new(1, None),
            iroha_data_model::alias_setup::AliasQuoteGuardV1 {
                expected_policy_version: 0,
                expected_payment_asset: AssetDefinitionId::new(
                    DomainId::try_new("assets", "universal").expect("fixture asset domain"),
                    "xor".parse().expect("fixture asset name"),
                ),
                max_amount: Quantity::zero(),
                valid_until_ms: 0,
            },
        )
        .execute(authority, tx)
    }
}

fn fixture_signing_keypair(authority: &AccountId) -> KeyPair {
    if authority == &*ALICE_ID {
        return (*ALICE_KEYPAIR).clone();
    }
    if authority == &*BOB_ID {
        return (*BOB_KEYPAIR).clone();
    }
    panic!("unsupported fixture signing authority: {authority}");
}

pub(super) fn contract_test_state(authority: &AccountId) -> State {
    let domain = Domain::new(fixture_domain_id()).build(authority);
    let account = build_fixture_account(authority, authority);
    let world = World::with([domain], [account], []);
    let state = test_state(world);
    grant_named_permission_to_account(
        &state,
        authority,
        authority.clone(),
        "CanRegisterSmartContractCode",
    );
    grant_named_permission_to_account(
        &state,
        authority,
        authority.clone(),
        iroha_data_model::smart_contract::CONTRACT_HAJIMARI_PERMISSION_NAME,
    );
    state
}

pub(super) fn install_contract(
    state: &State,
    authority: &AccountId,
    source: &str,
    nonce: u64,
) -> ContractAddress {
    install_contract_with_interface_and_lifecycle(state, authority, source, nonce, false, |_| {})
}

fn install_contract_with_pending_lifecycle(
    state: &State,
    authority: &AccountId,
    source: &str,
    nonce: u64,
) -> ContractAddress {
    install_contract_with_interface_and_lifecycle(state, authority, source, nonce, true, |_| {})
}

fn install_contract_with_interface(
    state: &State,
    authority: &AccountId,
    source: &str,
    nonce: u64,
    customize_interface: impl FnOnce(&mut ivm::EmbeddedContractInterfaceV1),
) -> ContractAddress {
    install_contract_with_interface_and_lifecycle(
        state,
        authority,
        source,
        nonce,
        false,
        customize_interface,
    )
}

fn install_contract_with_interface_and_lifecycle(
    state: &State,
    authority: &AccountId,
    source: &str,
    nonce: u64,
    leave_lifecycle_pending: bool,
    customize_interface: impl FnOnce(&mut ivm::EmbeddedContractInterfaceV1),
) -> ContractAddress {
    let compiler =
        ivm::KotodamaCompiler::new_with_options(ivm::kotodama::compiler::CompilerOptions {
            mode: ivm::kotodama::compiler::CompilerMode::Production,
            ..ivm::kotodama::compiler::CompilerOptions::default()
        });
    let (mut code, _manifest) = compiler
        .compile_source_with_manifest(source)
        .expect("compile contract with manifest");
    sanitize_test_contract_artifact_wildcards(&mut code);
    rewrite_test_contract_interface(&mut code, customize_interface);
    let mut manifest = ivm::verify_contract_artifact(&code)
        .expect("test contract artifact must verify after wildcard sanitization")
        .manifest;
    let next_height = u64::try_from(state.view().height() + 1)
        .ok()
        .and_then(core::num::NonZeroU64::new)
        .expect("next block height must fit in u64 and be non-zero");
    let mut block = state.block(BlockHeader::new(next_height, None, None, None, 0, 0));
    let mut tx = block.transaction();
    tx.world.add_account_permission(
        authority,
        iroha_executor_data_model::permission::smart_contract::CanRegisterSmartContractCode.into(),
    );
    let code_hash =
        register_code_bytes(authority, code, &mut tx).expect("register contract bytecode");
    manifest.code_hash = Some(code_hash);
    manifest = manifest.signed(&fixture_signing_keypair(authority));
    register_manifest(authority, manifest, &mut tx).expect("register contract manifest");
    let contract_address =
        derive_fixture_contract_address(authority, nonce).expect("derive contract address");
    activate_instance(authority, contract_address.clone(), code_hash, &mut tx)
        .expect("activate contract");
    // Most host tests exercise an isolated syscall and use a fixture that represents a
    // contract after its lifecycle transition. Lifecycle-specific tests opt into retaining
    // the real pending marker through `install_contract_with_pending_lifecycle`.
    if !leave_lifecycle_pending {
        crate::smartcontracts::code::set_pending_contract_lifecycle(
            &mut tx,
            &contract_address,
            None,
        );
    }
    tx.apply();
    block.commit().expect("commit contract registration block");
    contract_address
}

#[test]
fn deployed_contract_runtime_binding_uses_live_identity_and_exact_artifact() {
    let authority = ALICE_ID.clone();
    let state = contract_test_state(&authority);
    let contract_address = install_contract(
        &state,
        &authority,
        include_str!("../../../../../../../fixtures/kotodama/ivm_host/runtime_binding_e10f371b.ko"),
        0,
    );
    let stale_contract_address = install_contract(
        &state,
        &authority,
        include_str!(
            "../../../../../../../fixtures/kotodama/ivm_host/stale_runtime_binding_67abf6bc.ko"
        ),
        1,
    );
    grant_named_permission_to_account(&state, &authority, authority.clone(), "CanUpdateContract");
    let view = state.view();
    let identity =
        crate::smartcontracts::code::fetch_bound_contract_identity(&view, &contract_address)
            .expect("installed contract identity");
    let stale_identity =
        crate::smartcontracts::code::fetch_bound_contract_identity(&view, &stale_contract_address)
            .expect("stale contract identity");
    let code = view
        .world()
        .contract_code()
        .get(&identity.code_hash)
        .expect("installed contract bytecode");
    let stale_code = view
        .world()
        .contract_code()
        .get(&stale_identity.code_hash)
        .expect("stale contract bytecode");
    let mut cache = crate::smartcontracts::ivm::cache::IvmCache::new();
    let summary = cache
        .summarize_program_with_hash(identity.code_hash, code.as_ref())
        .expect("prepare installed contract");
    let stale_summary = cache
        .summarize_program_with_hash(stale_identity.code_hash, stale_code.as_ref())
        .expect("prepare stale contract");
    let expected_subject =
        crate::smartcontracts::code::fetch_bound_contract_subject(&view, &contract_address)
            .expect("installed contract subject");
    let mut host = CoreHost::new(authority.clone());

    host.bind_authorized_deployed_contract_runtime_context(
        &view,
        &contract_address,
        identity.contract_alias.as_ref(),
        summary.prepared_contract(),
        "update",
    )
    .expect("bind callable entrypoint");
    let call_context = host
        .current_contract_runtime_context
        .as_ref()
        .expect("call context");
    assert_eq!(call_context.contract_subject, expected_subject);
    assert_eq!(call_context.entrypoint, "update");
    assert_eq!(
        host.current_entrypoint_authorization
            .as_ref()
            .expect("call authorization")
            .code_hash,
        identity.code_hash
    );
    assert_eq!(
        host.current_entrypoint_authorization
            .as_ref()
            .expect("call authorization")
            .permission
            .as_deref(),
        Some("CanUpdateContract")
    );

    host.bind_authorized_deployed_contract_view_runtime_context(
        &view,
        &contract_address,
        identity.contract_alias.as_ref(),
        summary.prepared_contract(),
        "inspect",
    )
    .expect("bind view entrypoint");
    assert_eq!(
        host.current_contract_runtime_context
            .as_ref()
            .expect("view context")
            .entrypoint,
        "inspect"
    );

    let error = host
        .bind_authorized_deployed_contract_runtime_context(
            &view,
            &contract_address,
            identity.contract_alias.as_ref(),
            stale_summary.prepared_contract(),
            "update",
        )
        .expect_err("stale prepared code must fail closed");
    assert!(
        matches!(error, ValidationFail::NotPermitted(_)),
        "a cross-artifact substitution must be rejected as unauthorized"
    );
    assert!(host.current_contract_runtime_context.is_none());
    assert!(host.current_entrypoint_authorization.is_none());
}

pub(super) fn grant_named_permission_to_account(
    state: &State,
    authority: &AccountId,
    account_id: AccountId,
    permission_name: &str,
) {
    let next_height = u64::try_from(state.view().height() + 1)
        .ok()
        .and_then(core::num::NonZeroU64::new)
        .expect("next block height must fit in u64 and be non-zero");
    let mut block = state.block(BlockHeader::new(next_height, None, None, None, 0, 0));
    let mut tx = block.transaction();
    if tx.world.account(&account_id).is_err() {
        Register::account(Account::new(account_id.clone()))
            .execute(authority, &mut tx)
            .expect("register permission holder account");
    }
    if !tx
        .world
        .account_permissions
        .get(&account_id)
        .is_some_and(|permissions| {
            permissions
                .iter()
                .any(|permission| permission.name() == permission_name)
        })
    {
        Grant::account_permission(
            Permission::new(permission_name.to_owned(), Json::new(())),
            account_id,
        )
        .execute(authority, &mut tx)
        .expect("grant named contract permission");
    }
    tx.apply();
    block
        .commit()
        .expect("commit contract permission grant block");
}

fn grant_asset_ops_to_account(state: &State, authority: &AccountId, account_id: AccountId) {
    grant_named_permission_to_account(state, authority, account_id, "AssetOps");
}

fn sanitize_test_contract_artifact_wildcards(code: &mut [u8]) {
    let parsed = ivm::ProgramMetadata::parse(code).expect("parse compiled test contract");
    let section = test_contract_interface_section(code, parsed.header_len);

    let mut contract_interface = parsed
        .contract_interface
        .expect("compiled test contract must decode CNTR metadata");
    if let Some(hints) = contract_interface.access_set_hints.as_mut() {
        sanitize_test_access_keys(&mut hints.read_keys);
        sanitize_test_access_keys(&mut hints.write_keys);
        for hint in &mut hints.dynamic_reads {
            sanitize_test_dynamic_access_base(&mut hint.base_key);
        }
        for hint in &mut hints.dynamic_writes {
            sanitize_test_dynamic_access_base(&mut hint.base_key);
        }
    }
    for entrypoint in &mut contract_interface.entrypoints {
        sanitize_test_access_keys(&mut entrypoint.read_keys);
        sanitize_test_access_keys(&mut entrypoint.write_keys);
    }
    let sanitized_section = contract_interface.encode_section();
    assert_eq!(
        sanitized_section.len(),
        section.len(),
        "sanitized CNTR metadata must preserve section length"
    );
    code[section].copy_from_slice(&sanitized_section);
}

fn test_contract_interface_section(code: &[u8], section_start: usize) -> core::ops::Range<usize> {
    let header_end = section_start
        .checked_add(8)
        .expect("CNTR section header end must fit");
    assert!(
        code.len() >= header_end && &code[section_start..section_start + 4] == b"CNTR",
        "test contract artifacts must include a CNTR section"
    );
    let payload_len = u32::from_le_bytes(
        code[section_start + 4..header_end]
            .try_into()
            .expect("CNTR length field"),
    ) as usize;
    let section_end = header_end
        .checked_add(payload_len)
        .expect("CNTR payload end must fit");
    assert!(section_end <= code.len(), "CNTR payload must fit");
    section_start..section_end
}

fn rewrite_test_contract_interface(
    code: &mut Vec<u8>,
    customize: impl FnOnce(&mut ivm::EmbeddedContractInterfaceV1),
) {
    let parsed = ivm::ProgramMetadata::parse(code).expect("parse compiled test contract");
    let section = test_contract_interface_section(code, parsed.header_len);
    let mut contract_interface = parsed
        .contract_interface
        .expect("compiled test contract must decode CNTR metadata");
    customize(&mut contract_interface);
    let replacement = contract_interface.encode_section();
    let mut rewritten = code[..section.start].to_vec();
    rewritten.extend_from_slice(&replacement);

    if let Some(literal) = parsed.literal_section {
        assert!(
            literal.start >= section.end,
            "literal table must follow the CNTR section"
        );
        rewritten.extend_from_slice(&code[section.end..literal.start]);
        let new_literal_start = rewritten.len();
        // The LTLB post-padding count is canonical relative to the complete metadata prefix.
        // Re-encoding CNTR can change that prefix length even when the executable and literal
        // payloads are untouched, so carry the table without its old padding and recompute it.
        rewritten.extend_from_slice(&code[literal.start..literal.data_end]);
        let entries_len = literal
            .count
            .checked_mul(8)
            .expect("literal descriptor byte length must fit");
        let data_len = literal
            .data_end
            .checked_sub(literal.data_start)
            .expect("literal data range must be ordered");
        let unpadded_len_from_header = new_literal_start
            .checked_sub(parsed.header_len)
            .and_then(|prefix_len| prefix_len.checked_add(16))
            .and_then(|len| len.checked_add(entries_len))
            .and_then(|len| len.checked_add(data_len))
            .expect("rewritten literal prefix length must fit");
        let post_pad = (4 - (unpadded_len_from_header % 4)) % 4;
        let post_pad_field = new_literal_start
            .checked_add(8)
            .expect("rewritten LTLB padding field must fit");
        rewritten[post_pad_field..post_pad_field + 4].copy_from_slice(
            &u32::try_from(post_pad)
                .expect("LTLB padding is at most three bytes")
                .to_le_bytes(),
        );
        rewritten.resize(
            rewritten
                .len()
                .checked_add(post_pad)
                .expect("rewritten LTLB padding length must fit"),
            0,
        );
        rewritten.extend_from_slice(&code[literal.code_offset..]);
    } else {
        rewritten.extend_from_slice(&code[section.end..]);
    }

    *code = rewritten;
}

fn sanitize_test_access_keys(keys: &mut [String]) {
    for key in keys {
        sanitize_test_access_key(key);
    }
}

fn sanitize_test_access_key(key: &mut String) {
    if key == "*" {
        *key = "x".to_owned();
    } else {
        sanitize_test_dynamic_access_base(key);
    }
}

fn sanitize_test_dynamic_access_base(base_key: &mut String) {
    if base_key == "state:*" {
        *base_key = "state:x".to_owned();
    }
}

fn execute_contract_call_transaction_result(
    state: &State,
    authority: &AccountId,
    keypair: &KeyPair,
    invocation: iroha_data_model::transaction::executable::ContractInvocation,
    ivm_cache: &mut crate::smartcontracts::ivm::cache::IvmCache,
) -> Result<(), iroha_data_model::ValidationFail> {
    let next_height = u64::try_from(state.view().height() + 1)
        .ok()
        .and_then(core::num::NonZeroU64::new)
        .expect("next block height must fit in u64 and be non-zero");
    let tx = TransactionBuilder::new(
        ChainId::from("test-chain"),
        authority.clone(),
        iroha_data_model::transaction::FeePaymentIntent::authority(
            Vec::new(),
            core::num::NonZeroU64::new(1_000_000),
        ),
    )
    .with_executable(Executable::ContractCall(invocation))
    .sign(keypair.private_key());
    let mut block = state.block(BlockHeader::new(next_height, None, None, None, 0, 0));
    let mut stx = block.transaction();
    let result =
        crate::executor::Executor::Initial.execute_transaction(&mut stx, authority, tx, ivm_cache);
    if result.is_ok() {
        stx.apply();
        block
            .commit()
            .expect("commit contract call transaction block");
    }
    result
}

fn execute_contract_call_transaction(
    state: &State,
    authority: &AccountId,
    keypair: &KeyPair,
    invocation: iroha_data_model::transaction::executable::ContractInvocation,
    ivm_cache: &mut crate::smartcontracts::ivm::cache::IvmCache,
) {
    execute_contract_call_transaction_result(state, authority, keypair, invocation, ivm_cache)
        .expect("contract call transaction should execute");
}

fn encoded_contract_arguments_from_json(
    state: &State,
    contract_address: &ContractAddress,
    entrypoint: &str,
    payload: &Json,
) -> Option<Vec<u8>> {
    let view = state.view();
    let code_hash = view
        .world()
        .contract_instances()
        .get(contract_address)
        .copied()
        .expect("installed contract binding");
    let code = view
        .world()
        .contract_code()
        .get(&code_hash)
        .expect("installed contract code");
    let parsed = ivm::ProgramMetadata::parse(code).expect("parse installed contract");
    let descriptor = parsed
        .contract_interface
        .as_ref()
        .expect("installed contract interface")
        .entrypoints
        .iter()
        .find(|descriptor| descriptor.name == entrypoint)
        .expect("installed contract entrypoint");
    descriptor.argument_schema.as_ref().map(|schema| {
        ivm::encode_argument_record_from_json(schema, payload)
            .expect("encode test contract arguments")
    })
}

fn contract_invocation_from_json(
    state: &State,
    contract_address: ContractAddress,
    entrypoint: &str,
    payload: &Json,
) -> iroha_data_model::transaction::executable::ContractInvocation {
    let arguments =
        encoded_contract_arguments_from_json(state, &contract_address, entrypoint, payload);
    let expected_code_hash =
        crate::smartcontracts::code::fetch_instance_binding(&state.view(), &contract_address)
            .expect("installed test contract binding");
    iroha_data_model::transaction::executable::ContractInvocation {
        contract_address,
        expected_code_hash,
        entrypoint: entrypoint.to_owned(),
        arguments: arguments.map(|arguments| {
            iroha_data_model::transaction::executable::ContractArgumentRecord::try_new(arguments)
                .expect("bounded test contract arguments")
        }),
    }
}

fn store_contract_arguments_from_json(
    vm: &mut IVM,
    state: &State,
    contract_address: &ContractAddress,
    entrypoint: &str,
    payload: &Json,
) -> (u64, usize) {
    encoded_contract_arguments_from_json(state, contract_address, entrypoint, payload).map_or(
        (0, 0),
        |record| {
            let len = record.len();
            (store_tlv(vm, PointerType::NoritoBytes, &record), len)
        },
    )
}

fn install_alias_payout_contract(
    state: &State,
    authority: &AccountId,
    recipient_expr: &str,
    nonce: u64,
) -> ContractAddress {
    let source = format!(
        r#"
seiyaku AliasPayout {{
  state AssetDefinitionId SettlementAsset;

  hajimari(AssetDefinitionId settlement_asset) {{
    SettlementAsset = settlement_asset;
  }}

  kotoage fn bind(AssetDefinitionId settlement_asset) authorize("AssetOps") {{
    SettlementAsset = settlement_asset;
  }}

  kotoage fn pay(quantity amount) -> quantity authorize("AssetOps") {{
    let merchant = {recipient_expr};
    ledger::asset::transfer(source: context::authority(), destination: merchant, asset_definition: SettlementAsset, amount: amount, dataspace: DataSpaceId::parse("0"));
    return amount;
  }}
}}
"#
    );
    let contract = install_contract(state, authority, &source, nonce);
    grant_asset_ops_to_account(state, authority, authority.clone());
    contract
}

#[derive(Clone, Copy)]
enum AliasPayoutScope {
    Domainless,
    DomainQualified,
}
struct AliasPayoutFixture {
    state: State,
    authority: AccountId,
    merchant: AccountId,
    replacement: AccountId,
    asset_definition: AssetDefinitionId,
    paynet: DataSpaceId,
    retail_domain: Option<DomainId>,
}
fn alias_payout_fixture(
    scope: AliasPayoutScope,
    include_merchant: bool,
    include_replacement: bool,
    governed_payment_policy: bool,
) -> AliasPayoutFixture {
    crate::test_alias::ensure();
    let authority = fixture_account("alice");
    let merchant = fixture_account("bob");
    let replacement = fixture_account("carol");
    let asset_definition =
        AssetDefinitionId::new(fixture_domain_id(), "rose".parse().expect("asset name"));
    let source_asset = AssetId::of(asset_definition.clone(), authority.clone());
    let mut accounts = vec![build_fixture_account(&authority, &authority)];
    if include_merchant {
        accounts.push(build_fixture_account(&merchant, &authority));
    }
    if include_replacement {
        accounts.push(build_fixture_account(&replacement, &authority));
    }
    let base_domain = Domain::new(fixture_domain_id()).build(&authority);
    let settlement_definition =
        AssetDefinition::numeric(asset_definition.clone()).build(&authority);
    let settlement_asset = Asset::new(source_asset.clone(), Quantity::from(5_u32));
    let (world, retail_domain) = match scope {
        AliasPayoutScope::Domainless => (
            World::with_assets(
                [base_domain],
                accounts,
                [settlement_definition],
                [settlement_asset],
                Vec::<Nft>::new(),
            ),
            None,
        ),
        AliasPayoutScope::DomainQualified => {
            let retail_domain = DomainId::try_new("bank", "paynet").expect("retail domain id");
            let payment_asset_definition: AssetDefinitionId = if governed_payment_policy {
                "6TEAJqbb8oEPmLncoNiMRbLEK6tw"
            } else {
                "61CtjvNd9T3THAR65GsMVHr82Bjc"
            }
            .parse()
            .expect("payment asset definition id");
            let payment_definition = AssetDefinition::numeric(payment_asset_definition.clone())
                .with_name("xor".to_owned())
                .build(&authority);
            let payment_asset = Asset::new(
                AssetId::of(payment_asset_definition.clone(), authority.clone()),
                Quantity::from(1_000_u32),
            );
            let mut world = World::with_assets(
                [
                    base_domain,
                    Domain::new(retail_domain.clone()).build(&authority),
                    Domain::new(
                        DomainId::try_new("genesis", "universal").expect("genesis domain id"),
                    )
                    .build(&authority),
                ],
                accounts,
                [settlement_definition, payment_definition],
                [settlement_asset, payment_asset],
                Vec::<Nft>::new(),
            );
            if governed_payment_policy {
                let mut permissions = Permissions::new();
                assert!(permissions.insert(
                    iroha_executor_data_model::permission::smart_contract::CanRegisterSmartContractCode
                        .into(),
                ));
                assert!(permissions.insert(Permission::new(
                    iroha_data_model::smart_contract::CONTRACT_HAJIMARI_PERMISSION_NAME.to_owned(),
                    Json::new(()),
                )));
                world
                    .account_permissions_mut_for_testing()
                    .insert(authority.clone(), permissions);
            }
            crate::sns::seed_default_namespace_policies(&mut world);
            if governed_payment_policy {
                assert!(crate::sns::sync_default_namespace_policy_payment_asset(
                    &mut world,
                    &payment_asset_definition.to_string(),
                ));
            }
            (world, Some(retail_domain))
        }
    };
    let state = State::new_with_chain(
        world,
        Kura::blank_kura_for_testing(),
        LiveQueryStore::start_test(),
        ChainId::from("test-chain"),
    );
    let (paynet, catalog) = retail_dataspace_catalog();
    state.nexus.write().dataspace_catalog = catalog;
    AliasPayoutFixture {
        state,
        authority,
        merchant,
        replacement,
        asset_definition,
        paynet,
        retail_domain,
    }
}
#[derive(Clone, Copy)]
enum AliasFixtureAccount {
    Authority,
    Merchant,
}
#[derive(Clone, Copy)]
enum AliasResolvePermissions {
    None,
    Dataspace,
    Domain,
    Both,
}
struct AliasPayoutSetup {
    call_hash: Option<u8>,
    transaction_hash: Option<u8>,
    lease_owner: Option<AliasFixtureAccount>,
    binding_owner: Option<AliasFixtureAccount>,
    resolve: AliasResolvePermissions,
    manage_dataspace: bool,
    manage_domain: bool,
    pregrant_domain_management: bool,
}
impl Default for AliasPayoutSetup {
    fn default() -> Self {
        Self {
            call_hash: None,
            transaction_hash: None,
            lease_owner: None,
            binding_owner: None,
            resolve: AliasResolvePermissions::None,
            manage_dataspace: false,
            manage_domain: false,
            pregrant_domain_management: false,
        }
    }
}
fn alias_fixture_account(fixture: &AliasPayoutFixture, account: AliasFixtureAccount) -> AccountId {
    match account {
        AliasFixtureAccount::Authority => fixture.authority.clone(),
        AliasFixtureAccount::Merchant => fixture.merchant.clone(),
    }
}
fn alias_payout_alias(fixture: &AliasPayoutFixture) -> AccountAlias {
    match &fixture.retail_domain {
        Some(_) => AccountAlias::new(
            "merchant".parse().expect("alias label"),
            Some(AccountAliasDomain::new(
                "bank".parse().expect("alias domain name"),
            )),
            fixture.paynet,
        ),
        None => AccountAlias::domainless("merchant".parse().expect("alias label"), fixture.paynet),
    }
}
fn add_alias_resolve_permission(
    tx: &mut StateTransaction<'_, '_>,
    authority: &AccountId,
    scope: AccountAliasPermissionScope,
) {
    tx.world.add_account_permission(
        authority,
        Permission::from(CanResolveAccountAlias { scope }),
    );
}
fn add_alias_manage_permission(
    tx: &mut StateTransaction<'_, '_>,
    authority: &AccountId,
    scope: AccountAliasPermissionScope,
) {
    tx.world
        .add_account_permission(authority, Permission::from(CanManageAccountAlias { scope }));
}
fn commit_alias_payout_setup(
    fixture: &AliasPayoutFixture,
    setup: AliasPayoutSetup,
) -> AccountAlias {
    let header = BlockHeader::new(nonzero!(1_u64), None, None, None, 0, 0);
    let mut block = fixture.state.block(header);
    let mut tx = block.transaction();
    if let Some(call_hash) = setup.call_hash {
        seed_test_call_hash(&mut tx, call_hash);
    }
    tx.nexus.dataspace_catalog = fixture.state.nexus.read().dataspace_catalog.clone();
    tx.world.dataspace_catalog = fixture.state.nexus.read().dataspace_catalog.clone();
    if let Some(transaction_hash) = setup.transaction_hash {
        tx.tx_call_hash = Some(Hash::prehashed([transaction_hash; Hash::LENGTH]));
    }
    let alias = alias_payout_alias(fixture);
    let domain_scope = fixture
        .retail_domain
        .as_ref()
        .map(|domain| AccountAliasPermissionScope::Domain(domain.clone()));
    if setup.pregrant_domain_management {
        add_alias_manage_permission(
            &mut tx,
            &fixture.authority,
            domain_scope.clone().expect("domain-qualified fixture"),
        );
    }
    if let Some(owner) = setup.lease_owner {
        SeedTestAccountAliasLease::new(
            alias.clone(),
            alias_fixture_account(fixture, owner),
            fixture.authority.clone(),
            1,
            None,
        )
        .execute(&fixture.authority, &mut tx)
        .expect("acquire fixture alias lease");
    }
    if matches!(
        setup.resolve,
        AliasResolvePermissions::Dataspace | AliasResolvePermissions::Both
    ) {
        add_alias_resolve_permission(
            &mut tx,
            &fixture.authority,
            AccountAliasPermissionScope::Dataspace(fixture.paynet),
        );
    }
    if matches!(
        setup.resolve,
        AliasResolvePermissions::Domain | AliasResolvePermissions::Both
    ) {
        add_alias_resolve_permission(
            &mut tx,
            &fixture.authority,
            domain_scope.clone().expect("domain-qualified fixture"),
        );
    }
    if setup.manage_dataspace {
        add_alias_manage_permission(
            &mut tx,
            &fixture.authority,
            AccountAliasPermissionScope::Dataspace(fixture.paynet),
        );
    }
    if setup.manage_domain {
        add_alias_manage_permission(
            &mut tx,
            &fixture.authority,
            domain_scope.expect("domain-qualified fixture"),
        );
    }
    if let Some(owner) = setup.binding_owner {
        EnsureTestAccountAliasBinding::bind(
            alias_fixture_account(fixture, owner),
            alias.clone(),
            None,
        )
        .execute(&fixture.authority, &mut tx)
        .expect("bind fixture alias");
    }
    tx.apply();
    block.commit().expect("commit alias fixture setup");
    alias
}
struct PreparedAliasPayout {
    contract: ContractAddress,
    cache: crate::smartcontracts::ivm::cache::IvmCache,
}
fn prepare_alias_payout(fixture: &AliasPayoutFixture, recipient_expr: &str) -> PreparedAliasPayout {
    let contract =
        install_alias_payout_contract(&fixture.state, &fixture.authority, recipient_expr, 0);
    let mut cache = crate::smartcontracts::ivm::cache::IvmCache::new();
    let bind_payload = Json::from_str_norito(&format!(
        r#"{{"settlement_asset":"{}"}}"#,
        fixture.asset_definition
    ))
    .expect("bind payload");
    execute_contract_call_transaction(
        &fixture.state,
        &fixture.authority,
        &fixture_signing_keypair(&fixture.authority),
        contract_invocation_from_json(&fixture.state, contract.clone(), "bind", &bind_payload),
        &mut cache,
    );
    PreparedAliasPayout { contract, cache }
}
fn execute_alias_payout(
    fixture: &AliasPayoutFixture,
    prepared: &mut PreparedAliasPayout,
    amount: u32,
) -> Result<(), iroha_data_model::ValidationFail> {
    let payload =
        Json::from_str_norito(&format!(r#"{{"amount":"{amount}"}}"#)).expect("pay payload");
    execute_contract_call_transaction_result(
        &fixture.state,
        &fixture.authority,
        &fixture_signing_keypair(&fixture.authority),
        contract_invocation_from_json(&fixture.state, prepared.contract.clone(), "pay", &payload),
        &mut prepared.cache,
    )
}
fn assert_alias_payout_balance(
    fixture: &AliasPayoutFixture,
    account: &AccountId,
    expected: Option<u32>,
    context: &str,
) {
    let view = fixture.state.view();
    let asset_id = AssetId::of(fixture.asset_definition.clone(), account.clone());
    let asset = view.world().asset(&asset_id);
    match expected {
        Some(expected) => assert_eq!(
            asset.expect(context).value().as_ref(),
            &Quantity::from(expected),
            "{context}",
        ),
        None => assert!(asset.is_err(), "{context}"),
    }
}
fn rebind_alias_fixture(fixture: &AliasPayoutFixture, alias: AccountAlias, call_hash: Option<u8>) {
    let next_height = u64::try_from(fixture.state.view().height() + 1)
        .ok()
        .and_then(core::num::NonZeroU64::new)
        .expect("next block height");
    let mut block = fixture
        .state
        .block(BlockHeader::new(next_height, None, None, None, 0, 0));
    let mut tx = block.transaction();
    if let Some(call_hash) = call_hash {
        seed_test_call_hash(&mut tx, call_hash);
    }
    EnsureTestAccountAliasBinding::bind(fixture.replacement.clone(), alias, None)
        .execute(&fixture.authority, &mut tx)
        .expect("rebind merchant alias");
    tx.apply();
    block.commit().expect("commit alias rebind");
}
fn resolve_alias_with_fixture(
    fixture: &AliasPayoutFixture,
    literal: &str,
) -> Result<(u64, AccountId), ivm::VMError> {
    let view = fixture.state.view();
    let mut host = CoreHostImpl::new(fixture.authority.clone());
    host.set_query_state(&view);
    let mut vm = IVM::new(1_000_000);
    let alias_ptr = store_tlv(&mut vm, PointerType::Blob, literal.as_bytes());
    vm.set_register(10, alias_ptr);
    let gas = host.syscall(ivm_sys::SYSCALL_RESOLVE_ACCOUNT_ALIAS, &mut vm)?;
    let resolved = CoreHost::decode_tlv_typed(&vm, vm.register(10), PointerType::AccountId)?;
    Ok((gas, resolved))
}
struct AliasSyscallCurrentBindingCase {
    scope: AliasPayoutScope,
    literal: &'static str,
    initial_call_hash: u8,
    rebind_call_hash: Option<u8>,
    assert_positive_gas: bool,
}
fn assert_alias_syscall_tracks_current_binding(case: AliasSyscallCurrentBindingCase) {
    let fixture = alias_payout_fixture(case.scope, true, true, false);
    let qualified = matches!(case.scope, AliasPayoutScope::DomainQualified);
    let alias = commit_alias_payout_setup(
        &fixture,
        AliasPayoutSetup {
            call_hash: Some(case.initial_call_hash),
            lease_owner: qualified.then_some(AliasFixtureAccount::Merchant),
            binding_owner: Some(AliasFixtureAccount::Merchant),
            resolve: if qualified {
                AliasResolvePermissions::Both
            } else {
                AliasResolvePermissions::Dataspace
            },
            manage_dataspace: true,
            manage_domain: qualified,
            ..AliasPayoutSetup::default()
        },
    );
    let first_view = fixture.state.view();
    let mut host = CoreHostImpl::new(fixture.authority.clone());
    host.set_query_state(&first_view);
    let mut vm = IVM::new(1_000_000);
    let alias_ptr = store_tlv(&mut vm, PointerType::Blob, case.literal.as_bytes());
    vm.set_register(10, alias_ptr);
    let gas = host
        .syscall(ivm_sys::SYSCALL_RESOLVE_ACCOUNT_ALIAS, &mut vm)
        .expect("resolve initial alias binding");
    if case.assert_positive_gas {
        assert!(gas > 0);
    }
    let resolved: AccountId =
        CoreHost::decode_tlv_typed(&vm, vm.register(10), PointerType::AccountId)
            .expect("resolved account id");
    assert_eq!(resolved, fixture.merchant);
    rebind_alias_fixture(&fixture, alias, case.rebind_call_hash);
    let rebound_view = fixture.state.view();
    host.set_query_state(&rebound_view);
    let alias_ptr = store_tlv(&mut vm, PointerType::Blob, case.literal.as_bytes());
    vm.set_register(10, alias_ptr);
    let gas = host
        .syscall(ivm_sys::SYSCALL_RESOLVE_ACCOUNT_ALIAS, &mut vm)
        .expect("resolve rebound alias binding");
    if case.assert_positive_gas {
        assert!(gas > 0);
    }
    let rebound: AccountId =
        CoreHost::decode_tlv_typed(&vm, vm.register(10), PointerType::AccountId)
            .expect("rebound account id");
    assert_eq!(rebound, fixture.replacement);
}
struct AliasCurrentBindingCase {
    scope: AliasPayoutScope,
    recipient_expr: &'static str,
    initial_call_hash: Option<u8>,
    initial_transaction_hash: Option<u8>,
    rebind_call_hash: Option<u8>,
}
fn assert_alias_payout_uses_current_binding(case: AliasCurrentBindingCase) {
    let fixture = alias_payout_fixture(case.scope, true, true, false);
    let qualified = matches!(case.scope, AliasPayoutScope::DomainQualified);
    let alias = commit_alias_payout_setup(
        &fixture,
        AliasPayoutSetup {
            call_hash: case.initial_call_hash,
            transaction_hash: case.initial_transaction_hash,
            lease_owner: qualified.then_some(AliasFixtureAccount::Merchant),
            binding_owner: Some(AliasFixtureAccount::Merchant),
            resolve: if qualified {
                AliasResolvePermissions::Both
            } else {
                AliasResolvePermissions::Dataspace
            },
            manage_dataspace: true,
            manage_domain: qualified,
            ..AliasPayoutSetup::default()
        },
    );
    let mut prepared = prepare_alias_payout(&fixture, case.recipient_expr);
    execute_alias_payout(&fixture, &mut prepared, 2).expect("initial alias payout");
    assert_alias_payout_balance(
        &fixture,
        &fixture.merchant,
        Some(2),
        "merchant asset exists after first payout",
    );
    assert_alias_payout_balance(
        &fixture,
        &fixture.replacement,
        None,
        "replacement account should not receive funds before the alias is rebound",
    );
    rebind_alias_fixture(&fixture, alias, case.rebind_call_hash);
    execute_alias_payout(&fixture, &mut prepared, 1).expect("rebound alias payout");
    assert_alias_payout_balance(
        &fixture,
        &fixture.authority,
        Some(2),
        "authority asset remains",
    );
    assert_alias_payout_balance(
        &fixture,
        &fixture.merchant,
        Some(2),
        "merchant asset remains",
    );
    assert_alias_payout_balance(
        &fixture,
        &fixture.replacement,
        Some(1),
        "replacement asset exists",
    );
}
fn assert_alias_payout_without_binding(
    scope: AliasPayoutScope,
    recipient_expr: &'static str,
    call_hash: Option<u8>,
    transaction_hash: Option<u8>,
) {
    let fixture = alias_payout_fixture(scope, true, false, false);
    let qualified = matches!(scope, AliasPayoutScope::DomainQualified);
    commit_alias_payout_setup(
        &fixture,
        AliasPayoutSetup {
            call_hash,
            transaction_hash,
            lease_owner: qualified.then_some(AliasFixtureAccount::Authority),
            resolve: if qualified {
                AliasResolvePermissions::Both
            } else {
                AliasResolvePermissions::Dataspace
            },
            ..AliasPayoutSetup::default()
        },
    );
    let mut prepared = prepare_alias_payout(&fixture, recipient_expr);
    assert!(
        execute_alias_payout(&fixture, &mut prepared, 2).is_err(),
        "missing alias binding should reject alias resolution",
    );
    assert_alias_payout_balance(
        &fixture,
        &fixture.authority,
        Some(5),
        "authority asset remains",
    );
    assert_alias_payout_balance(
        &fixture,
        &fixture.merchant,
        None,
        "missing binding must not transfer to the merchant account",
    );
}
fn assert_invalid_alias_payout_literal(recipient_expr: &'static str) {
    let fixture = alias_payout_fixture(AliasPayoutScope::Domainless, false, false, false);
    commit_alias_payout_setup(&fixture, AliasPayoutSetup::default());
    let mut prepared = prepare_alias_payout(&fixture, recipient_expr);
    assert!(
        execute_alias_payout(&fixture, &mut prepared, 2).is_err(),
        "malformed alias literal should reject the transaction",
    );
    assert_alias_payout_balance(
        &fixture,
        &fixture.authority,
        Some(5),
        "authority asset remains",
    );
}
fn assert_domain_alias_permission_case(
    recipient_expr: &'static str,
    permitted: bool,
    call_hash: u8,
    transaction_hash: u8,
) {
    let fixture = alias_payout_fixture(AliasPayoutScope::DomainQualified, true, false, true);
    commit_alias_payout_setup(
        &fixture,
        AliasPayoutSetup {
            call_hash: Some(call_hash),
            transaction_hash: Some(transaction_hash),
            lease_owner: Some(AliasFixtureAccount::Merchant),
            binding_owner: Some(AliasFixtureAccount::Merchant),
            resolve: if permitted {
                AliasResolvePermissions::Domain
            } else {
                AliasResolvePermissions::Dataspace
            },
            manage_dataspace: true,
            manage_domain: true,
            pregrant_domain_management: true,
        },
    );
    let mut prepared = prepare_alias_payout(&fixture, recipient_expr);
    let result = execute_alias_payout(&fixture, &mut prepared, 2);
    if permitted {
        result.expect("exact domain permission should resolve without dataspace permission");
        assert_alias_payout_balance(
            &fixture,
            &fixture.authority,
            Some(3),
            "authority asset remains",
        );
        assert_alias_payout_balance(
            &fixture,
            &fixture.merchant,
            Some(2),
            "domain-scoped recipient asset",
        );
    } else {
        assert!(
            matches!(
                result,
                Err(iroha_data_model::ValidationFail::NotPermitted(_))
            ),
            "domain-qualified alias resolution should require domain permission",
        );
        assert_alias_payout_balance(
            &fixture,
            &fixture.authority,
            Some(5),
            "authority asset remains",
        );
        assert_alias_payout_balance(
            &fixture,
            &fixture.merchant,
            None,
            "failed alias resolution must not transfer to the merchant account",
        );
    }
}
fn assert_domainless_alias_without_permission_is_rejected() {
    let fixture = alias_payout_fixture(AliasPayoutScope::Domainless, true, false, false);
    commit_alias_payout_setup(
        &fixture,
        AliasPayoutSetup {
            binding_owner: Some(AliasFixtureAccount::Merchant),
            manage_dataspace: true,
            ..AliasPayoutSetup::default()
        },
    );
    let mut prepared = prepare_alias_payout(
        &fixture,
        r#"ledger::account::resolve_alias("merchant@paynet")"#,
    );
    let result = execute_alias_payout(&fixture, &mut prepared, 2);
    assert!(
        matches!(
            result,
            Err(iroha_data_model::ValidationFail::NotPermitted(_))
        ),
        "alias resolution without permission should reject the transaction",
    );
    assert_alias_payout_balance(
        &fixture,
        &fixture.authority,
        Some(5),
        "authority asset remains",
    );
    assert_alias_payout_balance(
        &fixture,
        &fixture.merchant,
        None,
        "failed alias resolution must not transfer to the merchant account",
    );
}

fn fixture_contract_authorization(
    state: &State,
    outer_authority: &AccountId,
    caller_contract: &ContractAddress,
) -> ContractEntrypointAuthorizationSnapshot {
    fixture_contract_authorization_for_entrypoint(state, outer_authority, caller_contract, "invoke")
}

fn fixture_contract_authorization_for_entrypoint(
    state: &State,
    outer_authority: &AccountId,
    caller_contract: &ContractAddress,
    entrypoint: &str,
) -> ContractEntrypointAuthorizationSnapshot {
    let view = state.view();
    let code_hash = *view
        .world()
        .contract_instances()
        .get(caller_contract)
        .expect("installed caller contract binding");
    ContractEntrypointAuthorizationSnapshot::new(
        outer_authority.clone(),
        entrypoint.to_owned(),
        None,
        &crate::smartcontracts::code::BoundContractIdentity {
            contract_address: caller_contract.clone(),
            contract_alias: None,
            contract_alias_binding: None,
            code_hash,
        },
    )
}

fn prepare_contract_call_registers(
    vm: &mut IVM,
    state: &State,
    callee_contract: &ContractAddress,
    entrypoint: &str,
    payload: &Json,
) -> u64 {
    let target_ptr = store_tlv(vm, PointerType::Blob, callee_contract.as_ref().as_bytes());
    let entrypoint_ptr = store_tlv(vm, PointerType::Blob, entrypoint.as_bytes());
    let (payload_ptr, _) =
        store_contract_arguments_from_json(vm, state, callee_contract, entrypoint, payload);
    vm.set_register(10, target_ptr);
    vm.set_register(11, entrypoint_ptr);
    vm.set_register(12, payload_ptr);
    target_ptr
}

fn call_contract_syscall(
    state: &State,
    outer_authority: &AccountId,
    caller_contract: &ContractAddress,
    callee_contract: &ContractAddress,
    entrypoint: &str,
    payload: Json,
) -> (
    Result<u64, ivm::VMError>,
    IVM,
    BTreeMap<StatePath, Option<Vec<u8>>>,
) {
    call_contract_syscall_with_prepared_cache(
        state,
        outer_authority,
        caller_contract,
        callee_contract,
        entrypoint,
        payload,
        PreparedContractCache::default(),
    )
}

fn call_contract_syscall_with_prepared_cache(
    state: &State,
    outer_authority: &AccountId,
    caller_contract: &ContractAddress,
    callee_contract: &ContractAddress,
    entrypoint: &str,
    payload: Json,
    prepared_cache: PreparedContractCache,
) -> (
    Result<u64, ivm::VMError>,
    IVM,
    BTreeMap<StatePath, Option<Vec<u8>>>,
) {
    let view = state.view();
    let mut host = CoreHostImpl::new(outer_authority.clone());
    host.set_prepared_contract_cache(prepared_cache);
    host.set_query_state(&view);
    host.set_durable_state_snapshot_from_world(view.world());
    host.set_contract_runtime_context(Some(fixture_contract_context(
        caller_contract.clone(),
        None,
        "invoke",
    )));
    host.set_contract_entrypoint_authorization(Some(fixture_contract_authorization(
        state,
        outer_authority,
        caller_contract,
    )));
    let mut vm = metadata_only_vm(1_000_000);
    let _ = prepare_contract_call_registers(&mut vm, state, callee_contract, entrypoint, &payload);
    let result = host.syscall(ivm_sys::SYSCALL_CALL_CONTRACT, &mut vm);
    let durable_state_overlay = host.drain_durable_state_overlay();
    (result, vm, durable_state_overlay)
}

fn call_contract_quantity2_syscall(
    state: &State,
    outer_authority: &AccountId,
    caller_contract: &ContractAddress,
    callee_contract: &ContractAddress,
    entrypoint: &str,
    amount_in: &Quantity,
    min_out: &Quantity,
) -> (
    Result<u64, ivm::VMError>,
    IVM,
    BTreeMap<StatePath, Option<Vec<u8>>>,
    u64,
) {
    let view = state.view();
    let mut host = CoreHostImpl::new(outer_authority.clone());
    host.set_query_state(&view);
    host.set_durable_state_snapshot_from_world(view.world());
    host.set_contract_runtime_context(Some(fixture_contract_context(
        caller_contract.clone(),
        None,
        "invoke",
    )));
    host.set_contract_entrypoint_authorization(Some(fixture_contract_authorization(
        state,
        outer_authority,
        caller_contract,
    )));

    let mut vm = metadata_only_vm(1_000_000);
    let target_ptr = store_tlv(
        &mut vm,
        PointerType::Blob,
        callee_contract.as_ref().as_bytes(),
    );
    let entrypoint_ptr = store_tlv(&mut vm, PointerType::Blob, entrypoint.as_bytes());
    let amount_in_ptr = store_quantity(&mut vm, amount_in);
    let min_out_ptr = store_quantity(&mut vm, min_out);
    vm.set_register(10, target_ptr);
    vm.set_register(11, entrypoint_ptr);
    vm.set_register(12, amount_in_ptr);
    vm.set_register(13, min_out_ptr);

    let result = host.syscall(ivm_sys::SYSCALL_CALL_CONTRACT_QUANTITY2, &mut vm);
    let durable_state_overlay = host.drain_durable_state_overlay();
    (result, vm, durable_state_overlay, target_ptr)
}

fn call_contract_syscall_access_log(
    state: &State,
    outer_authority: &AccountId,
    caller_contract: &ContractAddress,
    callee_contract: &ContractAddress,
    entrypoint: &str,
    payload: Json,
) -> (Result<u64, ivm::VMError>, ivm::host::AccessLog) {
    let view = state.view();
    let mut host = CoreHostImpl::new(outer_authority.clone()).with_access_logging();
    host.set_query_state(&view);
    host.set_durable_state_snapshot_from_world(view.world());
    host.set_contract_runtime_context(Some(fixture_contract_context(
        caller_contract.clone(),
        None,
        "invoke",
    )));
    host.set_contract_entrypoint_authorization(Some(fixture_contract_authorization(
        state,
        outer_authority,
        caller_contract,
    )));
    host.begin_tx(&ivm::parallel::StateAccessSet::default())
        .expect("begin nested access log");
    let mut vm = metadata_only_vm(1_000_000);
    let _ = prepare_contract_call_registers(&mut vm, state, callee_contract, entrypoint, &payload);
    let result = host.syscall(ivm_sys::SYSCALL_CALL_CONTRACT, &mut vm);
    let access_log = host.finish_tx().expect("finish nested access log");
    (result, access_log)
}

fn dispatch_call_contract_syscall(
    state: &State,
    outer_authority: &AccountId,
    caller_contract: &ContractAddress,
    callee_contract: &ContractAddress,
    entrypoint: &str,
    payload: Json,
    gas_limit: u64,
) -> (
    Result<(), ivm::VMError>,
    IVM,
    BTreeMap<StatePath, Option<Vec<u8>>>,
    u64,
) {
    let view = state.view();
    let mut host = CoreHostImpl::new(outer_authority.clone());
    host.set_query_state(&view);
    host.set_durable_state_snapshot_from_world(view.world());
    host.set_contract_runtime_context(Some(fixture_contract_context(
        caller_contract.clone(),
        None,
        "invoke",
    )));
    host.set_contract_entrypoint_authorization(Some(fixture_contract_authorization(
        state,
        outer_authority,
        caller_contract,
    )));
    let code = syscall_then_halt(ivm_sys::SYSCALL_CALL_CONTRACT, "syscall id fits in u8");
    let mut vm = IVM::new(gas_limit);
    vm.load_program(&build_authenticated_test_contract_program(&code, 0, false))
        .expect("load CALL_CONTRACT program");
    let target_ptr =
        prepare_contract_call_registers(&mut vm, state, callee_contract, entrypoint, &payload);
    let result = vm.run_with_host(&mut host);
    let durable_state_overlay = host.drain_durable_state_overlay();
    (result, vm, durable_state_overlay, target_ptr)
}

fn install_typed_view_fixture(
    state: &State,
    authority: &AccountId,
    actual_asset: &AssetDefinitionId,
    actual_account: &AccountId,
) -> (ContractAddress, ContractAddress) {
    let pool_contract = install_contract(
        state,
        authority,
        include_str!(
            "../../../../../../../fixtures/kotodama/ivm_host/typed_pool_views_acbf3a92.ko"
        ),
        0,
    );
    let outer_caller = install_contract(
        state,
        authority,
        include_str!("../../../../../../../fixtures/kotodama/ivm_host/outer_caller_882cdf4d.ko"),
        1,
    );
    grant_asset_ops_to_account(state, authority, authority.clone());
    grant_asset_ops_to_account(state, authority, outer_caller.subject_id());

    let mut ivm_cache = crate::smartcontracts::ivm::cache::IvmCache::new();
    let pool_bind_payload = Json::from_str_norito(&format!(
        r#"{{"bound_quote_asset":"{}","bound_pool_account":"{}"}}"#,
        actual_asset, actual_account
    ))
    .expect("pool bind payload");
    execute_contract_call_transaction(
        state,
        authority,
        &fixture_signing_keypair(authority),
        contract_invocation_from_json(state, pool_contract.clone(), "bind", &pool_bind_payload),
        &mut ivm_cache,
    );

    let view = state.view();
    let persisted = |suffix: &str| {
        view.world()
            .smart_contract_state()
            .iter()
            .find(|(key, _)| key.as_ref().ends_with(suffix))
            .map(|(_, value)| value.clone())
            .unwrap_or_else(|| panic!("missing persisted typed binding state {suffix}"))
    };
    assert!(!persisted("/QuoteAsset").is_empty());
    assert!(!persisted("/PoolAccount").is_empty());

    (outer_caller, pool_contract)
}

#[test]
fn execute_query_syscall_returns_norito_response_and_gas() {
    crate::test_alias::ensure();
    let world = World::new();
    let state = test_state(world);
    let authority: AccountId = fixture_account("alice");
    let view = state.view();
    let mut host = CoreHostImpl::new(authority.clone());
    host.set_query_state(&view);
    let mut vm = IVM::new(1_000_000);

    let request = QueryRequest::Singular(SingularQueryBox::FindParameters(FindParameters));
    let gas_ctx = QueryGasContext::from_request(&request);
    let request_bytes = norito::to_bytes(&request).expect("encode query request");
    let expected_execution = execute_query_on_state_with_budget(
        &view,
        &authority,
        request,
        Some(
            CoreHost::query_execution_budget(&gas_ctx, 1_000_000).expect("query execution budget"),
        ),
    )
    .expect("measure query execution");
    let ptr = store_tlv(&mut vm, PointerType::NoritoBytes, &request_bytes);
    vm.set_register(10, ptr);

    let gas = host
        .syscall(ivm_sys::SYSCALL_SMARTCONTRACT_EXECUTE_QUERY, &mut vm)
        .expect("query syscall");
    let out_ptr = vm.register(10);
    let tlv = vm.memory.validate_tlv(out_ptr).expect("output tlv");
    assert_eq!(tlv.type_id, PointerType::NoritoBytes);
    let response: QueryResponse = norito::decode_from_bytes(tlv.payload).expect("decode response");
    assert!(matches!(response, QueryResponse::Singular(_)));

    let expected = CoreHost::query_gas_cost(
        &gas_ctx,
        expected_execution.processed_items,
        expected_execution.processed_bytes,
    );
    assert_eq!(gas, expected);
}

#[test]
fn execute_query_rejects_oversized_singular_response_before_output_allocation() {
    crate::test_alias::ensure();
    let authority: AccountId = fixture_account("alice");
    let mut metadata = Metadata::default();
    metadata.insert(
        "oversized".parse().expect("metadata key"),
        Json::new("x".repeat(128 * 1024)),
    );
    let account = Account::new(authority.clone())
        .with_metadata(metadata)
        .build(&authority);
    let state = test_state(World::with([], [account], []));
    let view = state.view();
    let mut host = CoreHostImpl::new(authority.clone());
    host.set_query_state(&view);
    let mut vm = IVM::new(
        CoreHost::QUERY_GAS_BASE_SINGULAR
            .saturating_add(CoreHost::QUERY_GAS_PER_ITEM)
            .saturating_add(512),
    );
    let request = QueryRequest::Singular(SingularQueryBox::FindAccountById(FindAccountById {
        id: authority.clone(),
    }));
    let request_bytes = norito::to_bytes(&request).expect("encode query request");
    let request_ptr = store_tlv(&mut vm, PointerType::NoritoBytes, &request_bytes);
    vm.set_register(10, request_ptr);

    let error = host
        .syscall(ivm_sys::SYSCALL_SMARTCONTRACT_EXECUTE_QUERY, &mut vm)
        .expect_err("oversized singular query must exhaust its byte budget");
    assert_eq!(error, ivm::VMError::OutOfGas);
    assert_eq!(
        vm.register(10),
        request_ptr,
        "the host must not publish an output pointer after admission fails"
    );
}

#[test]
fn get_account_balance_syscall_returns_canonical_quantity_pointer() {
    crate::test_alias::ensure();
    let authority: AccountId = fixture_account("alice");
    let domain =
        Domain::new(DomainId::try_new("wonderland", "universal").unwrap()).build(&authority);
    let account = build_fixture_account(&authority, &authority);
    let asset_def_id: AssetDefinitionId = iroha_data_model::asset::AssetDefinitionId::new(
        DomainId::try_new("wonderland", "universal").unwrap(),
        "rose".parse().unwrap(),
    );
    let asset_def = AssetDefinition::numeric(asset_def_id.clone()).build(&authority);
    let asset_id = AssetId::of(asset_def_id.clone(), authority.clone());
    let asset = Asset::new(asset_id.clone(), Quantity::from(42_u32));
    let world = World::with_assets([domain], [account], [asset_def], [asset], []);

    let state = test_state(world);
    let view = state.view();
    let mut host: CoreHostImpl<QueryStateSlot<_>> = CoreHostImpl::new(authority.clone());
    host.set_query_state(&view);
    let mut vm = IVM::new(10_000);
    let balance_request = QueryRequest::Singular(SingularQueryBox::FindAssetById(FindAssetById {
        id: asset_id,
    }));
    let gas_ctx = QueryGasContext::from_request(&balance_request);
    let expected_execution = execute_query_on_state_with_budget(
        &view,
        &authority,
        balance_request,
        Some(
            CoreHost::query_execution_budget(&gas_ctx, vm.remaining_gas())
                .expect("balance query execution budget"),
        ),
    )
    .expect("measure balance query execution");

    let account_ptr = store_tlv(&mut vm, PointerType::AccountId, &norito_blob(&authority));
    let asset_def_ptr = store_tlv(
        &mut vm,
        PointerType::AssetDefinitionId,
        &norito_blob(&asset_def_id),
    );
    vm.set_register(10, account_ptr);
    vm.set_register(11, asset_def_ptr);

    let balance_payload = quantity_frame(&Quantity::from(42_u32));
    let gas = host
        .syscall(ivm_sys::SYSCALL_GET_ACCOUNT_BALANCE, &mut vm)
        .expect("get balance");
    assert_eq!(
        gas,
        CoreHost::query_gas_cost(
            &gas_ctx,
            expected_execution.processed_items,
            expected_execution.processed_bytes.saturating_add(
                u64::try_from(balance_payload.len()).expect("balance payload length")
            ),
        )
    );
    let tlv = vm
        .memory
        .validate_tlv(vm.register(10))
        .expect("balance tlv");
    assert_eq!(tlv.type_id, PointerType::Quantity);
    let value = QuantityValueV1::decode_frame(tlv.payload)
        .expect("decode quantity balance")
        .into_quantity();
    assert_eq!(value, Quantity::from(42_u32));
}

#[test]
fn core_queries_return_typed_handles_and_specialists_remain_norito() {
    crate::test_alias::ensure();
    let authority: AccountId = fixture_account("alice");
    let domain_id = DomainId::try_new("wonderland", "universal").unwrap();
    let domain = Domain::new(domain_id.clone()).build(&authority);
    let account = build_fixture_account(&authority, &authority);
    let asset_def_id =
        AssetDefinitionId::new(domain_id.clone(), "rose".parse().expect("asset name"));
    let asset_def = AssetDefinition::numeric(asset_def_id.clone()).build(&authority);
    let full_asset_definition_bytes =
        norito::to_bytes(&asset_def).expect("encode full asset definition");
    let projected_asset_definition_bytes = norito::to_bytes(&Some(
        CoreHost::project_asset_definition(asset_def.clone()).expect("project definition"),
    ))
    .expect("encode projected asset definition");
    assert!(
        projected_asset_definition_bytes.len() < full_asset_definition_bytes.len(),
        "typed projection must be smaller than the full asset definition"
    );
    let asset_id = AssetId::of(asset_def_id.clone(), authority.clone());
    let asset = Asset::new(asset_id.clone(), Quantity::from(7_u32));
    let nft_id: NftId = "ticket$wonderland.universal".parse().expect("nft id");
    let nft = Nft::new(nft_id.clone(), Metadata::default()).build(&authority);
    let world = World::with_assets([domain], [account], [asset_def], [asset], [nft]);
    let state = test_state(world);
    let contract_address = install_contract(
        &state,
        &authority,
        include_str!(
            "../../../../../../../fixtures/kotodama/ivm_host/dedicated_query_contract_499bb752.ko"
        ),
        0,
    );
    let code_hash = *state
        .view()
        .world()
        .contract_instances()
        .get(&contract_address)
        .expect("installed query contract binding");
    let alias: ContractAlias = "router::universal".parse().expect("contract alias");
    let next_height = u64::try_from(state.view().height() + 1)
        .ok()
        .and_then(core::num::NonZeroU64::new)
        .expect("next block height");
    let mut block = state.block(BlockHeader::new(next_height, None, None, None, 0, 0));
    let mut tx = block.transaction();
    tx.world_mut_for_testing().add_account_permission(
        &authority,
        Permission::from(CanManageAccountAlias {
            scope: AccountAliasPermissionScope::Dataspace(DataSpaceId::UNIVERSAL),
        }),
    );
    iroha_data_model::isi::SetContractAlias::bind(contract_address.clone(), alias.clone(), None)
        .execute(&authority, &mut tx)
        .expect("bind contract alias");
    tx.apply();
    block.commit().expect("commit contract alias block");
    let view = state.view();
    let mut host = CoreHostImpl::new(authority.clone());
    host.set_query_state(&view);
    let mut vm = IVM::new(1_000_000);

    let account_ptr = store_tlv(&mut vm, PointerType::AccountId, &norito_blob(&authority));
    vm.set_register(10, CoreQueryEntityTagV1::Account.as_u64());
    vm.set_register(11, account_ptr);
    host.syscall(ivm_sys::SYSCALL_CORE_QUERY_GET, &mut vm)
        .expect("get account");
    let (is_some, account_words) =
        read_option_words(&vm, vm.register(10), CoreHost::ACCOUNT_VIEW_WORDS);
    assert!(is_some);
    assert_eq!(account_words.len(), 2);
    let account_out: AccountId = decode_typed_leaf(&vm, account_words[0], PointerType::AccountId);
    assert_eq!(account_out, authority);
    let _: Json = decode_typed_leaf(&vm, account_words[1], PointerType::Json);

    let asset_ptr = store_tlv(&mut vm, PointerType::AssetId, &norito_blob(&asset_id));
    vm.set_register(10, CoreQueryEntityTagV1::Asset.as_u64());
    vm.set_register(11, asset_ptr);
    host.syscall(ivm_sys::SYSCALL_CORE_QUERY_GET, &mut vm)
        .expect("get asset");
    let (is_some, asset_words) =
        read_option_words(&vm, vm.register(10), CoreHost::ASSET_VIEW_WORDS);
    assert!(is_some);
    let asset_out: AssetId = decode_typed_leaf(&vm, asset_words[0], PointerType::AssetId);
    assert_eq!(asset_out, asset_id);
    let asset_amount = decode_quantity_leaf(&vm, asset_words[1]);
    assert_eq!(asset_amount, Quantity::from(7_u32));

    let asset_def_ptr = store_tlv(
        &mut vm,
        PointerType::AssetDefinitionId,
        &norito_blob(&asset_def_id),
    );
    vm.set_register(10, CoreQueryEntityTagV1::AssetDefinition.as_u64());
    vm.set_register(11, asset_def_ptr);
    host.syscall(ivm_sys::SYSCALL_CORE_QUERY_GET, &mut vm)
        .expect("get asset definition");
    let (is_some, definition_words) =
        read_option_words(&vm, vm.register(10), CoreHost::ASSET_DEFINITION_VIEW_WORDS);
    assert!(is_some);
    assert_eq!(definition_words.len(), 6);
    let asset_def_out: AssetDefinitionId =
        decode_typed_leaf(&vm, definition_words[0], PointerType::AssetDefinitionId);
    assert_eq!(asset_def_out, asset_def_id);
    assert_eq!(
        vm.memory
            .validate_tlv(definition_words[1])
            .expect("name blob")
            .type_id,
        PointerType::Blob
    );
    assert_eq!(
        read_option_words(&vm, definition_words[2], 1),
        (false, vec![])
    );
    let _: AccountId = decode_typed_leaf(&vm, definition_words[3], PointerType::AccountId);
    let _ = decode_quantity_leaf(&vm, definition_words[4]);
    let _: Json = decode_typed_leaf(&vm, definition_words[5], PointerType::Json);

    let domain_ptr = store_tlv(&mut vm, PointerType::DomainId, &norito_blob(&domain_id));
    vm.set_register(10, CoreQueryEntityTagV1::Domain.as_u64());
    vm.set_register(11, domain_ptr);
    host.syscall(ivm_sys::SYSCALL_CORE_QUERY_GET, &mut vm)
        .expect("get domain");
    let (is_some, domain_words) =
        read_option_words(&vm, vm.register(10), CoreHost::DOMAIN_VIEW_WORDS);
    assert!(is_some);
    let domain_out: DomainId = decode_typed_leaf(&vm, domain_words[0], PointerType::DomainId);
    assert_eq!(domain_out, domain_id);
    let _: AccountId = decode_typed_leaf(&vm, domain_words[1], PointerType::AccountId);
    let _: Json = decode_typed_leaf(&vm, domain_words[2], PointerType::Json);

    let nft_ptr = store_tlv(&mut vm, PointerType::NftId, &norito_blob(&nft_id));
    vm.set_register(10, CoreQueryEntityTagV1::Nft.as_u64());
    vm.set_register(11, nft_ptr);
    host.syscall(ivm_sys::SYSCALL_CORE_QUERY_GET, &mut vm)
        .expect("get nft");
    let (is_some, nft_words) = read_option_words(&vm, vm.register(10), CoreHost::NFT_VIEW_WORDS);
    assert!(is_some);
    let nft_out: NftId = decode_typed_leaf(&vm, nft_words[0], PointerType::NftId);
    assert_eq!(nft_out, nft_id);
    let nft_owner: AccountId = decode_typed_leaf(&vm, nft_words[1], PointerType::AccountId);
    assert_eq!(nft_owner, authority);
    let _: Json = decode_typed_leaf(&vm, nft_words[2], PointerType::Json);

    let missing = fixture_account("bob");
    let missing_ptr = store_tlv(&mut vm, PointerType::AccountId, &norito_blob(&missing));
    vm.set_register(10, CoreQueryEntityTagV1::Account.as_u64());
    vm.set_register(11, missing_ptr);
    host.syscall(ivm_sys::SYSCALL_CORE_QUERY_GET, &mut vm)
        .expect("missing account is an Option::none result");
    assert_eq!(
        read_option_words(&vm, vm.register(10), CoreHost::ACCOUNT_VIEW_WORDS),
        (false, vec![])
    );

    let missing_nft: NftId = "missing$wonderland.universal".parse().expect("NFT id");
    let missing_nft_ptr = store_tlv(&mut vm, PointerType::NftId, &norito_blob(&missing_nft));
    vm.set_register(10, CoreQueryEntityTagV1::Nft.as_u64());
    vm.set_register(11, missing_nft_ptr);
    host.syscall(ivm_sys::SYSCALL_CORE_QUERY_GET, &mut vm)
        .expect("missing NFT is an Option::none result");
    assert_eq!(
        read_option_words(&vm, vm.register(10), CoreHost::NFT_VIEW_WORDS),
        (false, vec![])
    );

    vm.set_register(10, CoreQueryEntityTagV1::Account.as_u64());
    vm.set_register(11, domain_ptr);
    assert!(matches!(
        host.syscall(ivm_sys::SYSCALL_CORE_QUERY_GET, &mut vm),
        Err(ivm::VMError::NoritoInvalid)
    ));
    vm.set_register(10, 0);
    vm.set_register(11, account_ptr);
    assert!(matches!(
        host.syscall(ivm_sys::SYSCALL_CORE_QUERY_GET, &mut vm),
        Err(ivm::VMError::DecodeError)
    ));

    let parameter_name: Name = "block.max_transactions".parse().expect("parameter name");
    let parameter_ptr = store_tlv(&mut vm, PointerType::Name, &norito_blob(&parameter_name));
    vm.set_register(10, parameter_ptr);
    host.syscall(ivm_sys::SYSCALL_QUERY_GET_PARAMETER, &mut vm)
        .expect("get parameter");
    let parameter_tlv = vm
        .memory
        .validate_tlv(vm.register(10))
        .expect("parameter output");
    let parameter_out: Parameter =
        norito::decode_from_bytes(parameter_tlv.payload).expect("decode parameter");
    assert!(matches!(parameter_out, Parameter::Block(_)));

    let output_limit_name: Name = "smart_contract.max_output_items"
        .parse()
        .expect("parameter name");
    let output_limit_ptr = store_tlv(&mut vm, PointerType::Name, &norito_blob(&output_limit_name));
    vm.set_register(10, output_limit_ptr);
    host.syscall(ivm_sys::SYSCALL_QUERY_GET_PARAMETER, &mut vm)
        .expect("get smart-contract output limit");
    let output_limit_tlv = vm
        .memory
        .validate_tlv(vm.register(10))
        .expect("output-limit parameter");
    let output_limit: Parameter =
        norito::decode_from_bytes(output_limit_tlv.payload).expect("decode output limit");
    assert!(matches!(
        output_limit,
        Parameter::SmartContract(SmartContractParameter::MaxOutputItems(_))
    ));

    let retired_untyped_parameter_ptr = store_tlv(
        &mut vm,
        PointerType::NoritoBytes,
        &norito_blob(&parameter_name),
    );
    vm.set_register(10, retired_untyped_parameter_ptr);
    assert!(matches!(
        host.syscall(ivm_sys::SYSCALL_QUERY_GET_PARAMETER, &mut vm),
        Err(ivm::VMError::NoritoInvalid)
    ));
    assert_eq!(vm.register(10), retired_untyped_parameter_ptr);

    let contract_ptr = store_tlv(
        &mut vm,
        PointerType::NoritoBytes,
        &norito_blob(&contract_address),
    );
    vm.set_register(10, contract_ptr);
    host.syscall(ivm_sys::SYSCALL_QUERY_GET_CONTRACT_INSTANCE, &mut vm)
        .expect("get contract instance");
    let contract_tlv = vm
        .memory
        .validate_tlv(vm.register(10))
        .expect("contract instance output");
    let instance_out: ContractInstance =
        norito::decode_from_bytes(contract_tlv.payload).expect("decode contract instance");
    assert_eq!(instance_out.contract_address, contract_address);
    assert_eq!(instance_out.code_hash, code_hash);
    assert_eq!(instance_out.contract_alias, Some(alias.clone()));

    let alias_name: Name = alias.as_ref().parse().expect("alias name pointer");
    let alias_ptr = store_tlv(&mut vm, PointerType::Name, &norito_blob(&alias_name));
    vm.set_register(10, alias_ptr);
    host.syscall(ivm_sys::SYSCALL_QUERY_GET_CONTRACT_INSTANCE, &mut vm)
        .expect("get contract instance by alias");
    let alias_contract_tlv = vm
        .memory
        .validate_tlv(vm.register(10))
        .expect("contract alias output");
    let alias_instance_out: ContractInstance =
        norito::decode_from_bytes(alias_contract_tlv.payload)
            .expect("decode contract alias instance");
    assert_eq!(alias_instance_out.contract_address, contract_address);
    assert_eq!(alias_instance_out.code_hash, code_hash);
    assert_eq!(alias_instance_out.contract_alias, Some(alias));

    let retired_untyped_alias_ptr =
        store_tlv(&mut vm, PointerType::NoritoBytes, &norito_blob(&alias_name));
    vm.set_register(10, retired_untyped_alias_ptr);
    assert!(matches!(
        host.syscall(ivm_sys::SYSCALL_QUERY_GET_CONTRACT_INSTANCE, &mut vm),
        Err(ivm::VMError::NoritoInvalid)
    ));
    assert_eq!(vm.register(10), retired_untyped_alias_ptr);
}

#[test]
fn core_query_get_respects_user_executor_denial_for_every_entity() {
    crate::test_alias::ensure();
    let authority: AccountId = fixture_account("alice");
    let domain_id = DomainId::try_new("wonderland", "universal").expect("domain id");
    let domain = Domain::new(domain_id.clone()).build(&authority);
    let account = build_fixture_account(&authority, &authority);
    let asset_definition_id =
        AssetDefinitionId::new(domain_id.clone(), "rose".parse().expect("asset name"));
    let asset_definition = AssetDefinition::numeric(asset_definition_id.clone()).build(&authority);
    let asset_id = AssetId::of(asset_definition_id.clone(), authority.clone());
    let asset = Asset::new(asset_id.clone(), Quantity::from(7_u32));
    let nft_id: NftId = "ticket$wonderland.universal".parse().expect("NFT id");
    let nft = Nft::new(nft_id.clone(), Metadata::default()).build(&authority);
    let missing_account = fixture_account("bob");
    let missing_asset_id = AssetId::of(asset_definition_id.clone(), missing_account.clone());
    let missing_asset_definition_id =
        AssetDefinitionId::new(domain_id.clone(), "missing".parse().expect("asset name"));
    let missing_domain_id = DomainId::try_new("missing", "universal").expect("missing domain id");
    let missing_nft_id: NftId = "missing$wonderland.universal".parse().expect("NFT id");
    let world = World::with_assets([domain], [account], [asset_definition], [asset], [nft]);
    {
        let mut executor_block = world.executor.block();
        *executor_block.get_mut() =
            crate::executor::denying_executor_for_testing("queries disabled");
        executor_block.commit();
    }
    let state = test_state(world);
    let view = state.view();
    let mut host = CoreHostImpl::new(authority.clone());
    host.set_query_state(&view);

    let cases = [
        (
            CoreQueryEntityTagV1::Account,
            PointerType::AccountId,
            [norito_blob(&authority), norito_blob(&missing_account)],
        ),
        (
            CoreQueryEntityTagV1::Asset,
            PointerType::AssetId,
            [norito_blob(&asset_id), norito_blob(&missing_asset_id)],
        ),
        (
            CoreQueryEntityTagV1::AssetDefinition,
            PointerType::AssetDefinitionId,
            [
                norito_blob(&asset_definition_id),
                norito_blob(&missing_asset_definition_id),
            ],
        ),
        (
            CoreQueryEntityTagV1::Domain,
            PointerType::DomainId,
            [norito_blob(&domain_id), norito_blob(&missing_domain_id)],
        ),
        (
            CoreQueryEntityTagV1::Nft,
            PointerType::NftId,
            [norito_blob(&nft_id), norito_blob(&missing_nft_id)],
        ),
    ];

    for (tag, pointer_type, payloads) in cases {
        for (presence, payload) in ["present", "missing"].into_iter().zip(payloads) {
            let mut vm = IVM::new(1_000_000);
            let id_pointer = store_tlv(&mut vm, pointer_type, &payload);
            vm.set_register(10, tag.as_u64());
            vm.set_register(11, id_pointer);

            let error = host
                .syscall(ivm_sys::SYSCALL_CORE_QUERY_GET, &mut vm)
                .expect_err("deny-all executor must reject typed entity reads");

            assert_eq!(
                error,
                ivm::VMError::PermissionDenied,
                "{presence} entity {tag:?}",
            );
            assert_eq!(
                vm.register(10),
                tag.as_u64(),
                "denied {presence} {tag:?} query must not publish an output handle",
            );
            assert_eq!(
                vm.register(11),
                id_pointer,
                "denied {presence} {tag:?} query must preserve its input pointer",
            );
        }
    }
}
