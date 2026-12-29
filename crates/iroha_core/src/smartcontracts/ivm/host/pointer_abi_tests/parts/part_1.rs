use core::{num::NonZeroU16, str::FromStr};

use super::{
    tests::{
        begin_axt_envelope, contract_test_state, fixture_public_key_from_seed,
        grant_named_permission_to_account, install_contract, make_policy_snapshot, norito_blob,
        proof_blob_for, quantity_frame, store_quantity, store_tlv,
    },
    *,
};
use crate::{
    kura::Kura,
    query::store::LiveQueryStore,
    smartcontracts::isi::triggers::specialized::SpecializedAction,
    state::{State, World},
};
use iroha_crypto::{Algorithm, Hash as IrohaHash, KeyPair, PublicKey};
use iroha_data_model::{
    events::execute_trigger::ExecuteTriggerEventFilter, proof::ProofAttachment,
    smart_contract::manifest::ContractManifest,
};
use iroha_primitives::json::Json;
use iroha_test_samples::{ALICE_ID, BOB_ID};
use ivm::{
    axt::{GroupBinding, HandleBudget, HandleSubject, SpendOp},
    syscalls as ivm_sys,
};

pub(super) fn make_tlv(type_id: u16, payload: &[u8]) -> Vec<u8> {
    let mut v = Vec::with_capacity(2 + 1 + 4 + payload.len() + 32);
    v.extend_from_slice(&type_id.to_be_bytes());
    v.push(1u8); // version
    let payload_len =
        u32::try_from(payload.len()).expect("payload length must fit into u32 for TLV");
    v.extend_from_slice(&payload_len.to_be_bytes());
    v.extend_from_slice(payload);
    let h = IrohaHash::new(payload);
    v.extend_from_slice(h.as_ref());
    v
}

fn store_state_path_tlv(vm: &mut IVM, path: &impl AsRef<str>) -> u64 {
    let path: StatePath = path.as_ref().parse().expect("valid durable-state path");
    store_tlv(vm, PointerType::NoritoBytes, &norito_blob(&path))
}

fn test_policy_snapshot(dsid: DataSpaceId, policy: AxtPolicyEntry) -> AxtPolicySnapshot {
    let binding = AxtPolicyBinding { dsid, policy };
    AxtPolicySnapshot {
        version: AxtPolicySnapshot::compute_version(&[binding]),
        entries: vec![binding],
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

fn test_host_vm(gas_limit: u64) -> (CoreHost, IVM) {
    (CoreHost::new(fixture_account("alice")), IVM::new(gas_limit))
}

fn local_contract_host_vm(gas_limit: u64) -> (CoreHost, IVM) {
    let (public_key, _) = checked_keypair().into_parts();
    (
        local_contract_host(AccountId::of(public_key)),
        IVM::new(gas_limit),
    )
}

fn preload_input_tlv(vm: &mut IVM, pointer_type: PointerType, payload: &[u8]) {
    let tlv = make_tlv(pointer_type as u16, payload);
    vm.memory.preload_input(0, &tlv).expect("preload tlv");
    vm.set_register(10, ivm::Memory::INPUT_START);
}

fn assert_queued(host: &mut CoreHost, vm: &mut IVM, syscall: u32, expected: InstructionBox) {
    let expected_gas = crate::gas::meter_instruction(&expected);
    assert_eq!(host.syscall(syscall, vm), Ok(expected_gas));
    assert_eq!(host.queued, vec![expected]);
}

fn assert_queued_then_clear(
    host: &mut CoreHost,
    vm: &mut IVM,
    syscall: u32,
    expected: InstructionBox,
) {
    assert_queued(host, vm, syscall, expected);
    host.queued.clear();
}

fn single_dataspace_descriptor(dsid: DataSpaceId) -> axt::AxtDescriptor {
    axt::AxtDescriptor {
        dsids: vec![dsid],
        touches: Vec::new(),
    }
}

fn begin_policy_axt(
    dsid: DataSpaceId,
    manifest_root: [u8; 32],
    current_slot: u64,
) -> (axt::AxtDescriptor, CoreHost, IVM) {
    let descriptor = single_dataspace_descriptor(dsid);
    let snapshot = make_policy_snapshot(dsid, manifest_root, current_slot);
    let mut host = CoreHost::new(fixture_account("alice"))
        .with_axt_policy_snapshot(&snapshot)
        .expect("canonical policy snapshot");
    let mut vm = IVM::new(10_000);
    begin_axt_envelope(&mut host, &mut vm, &descriptor);
    (descriptor, host, vm)
}

fn touch_empty_dataspace(host: &mut CoreHost, vm: &mut IVM, dsid: DataSpaceId) {
    let ds_bytes = norito_blob(&dsid);
    let manifest_bytes = norito_blob(&TouchManifest {
        read: Vec::new(),
        write: Vec::new(),
    });
    let ds_ptr = store_tlv(vm, PointerType::DataSpaceId, &ds_bytes);
    let manifest_ptr = store_tlv(vm, PointerType::NoritoBytes, &manifest_bytes);
    vm.set_register(10, ds_ptr);
    vm.set_register(11, manifest_ptr);
    assert_eq!(
        host.syscall(ivm_sys::SYSCALL_AXT_TOUCH, vm),
        Ok(CoreHost::axt_gas(
            ds_bytes.len().saturating_add(manifest_bytes.len())
        ))
    );
}

fn test_asset_handle(
    authority: &AccountId,
    dsid: DataSpaceId,
    target_lane: LaneId,
    axt_binding: &[u8],
    manifest_view_root: &[u8],
    sequence: (u64, u64, u8, u64),
) -> AssetHandle {
    let (handle_era, sub_nonce, group_byte, expiry_slot) = sequence;
    AssetHandle {
        scope: vec!["transfer".into()],
        subject: HandleSubject {
            account: authority.to_string(),
            origin_dsid: Some(dsid),
        },
        budget: HandleBudget {
            remaining: Quantity::from(10_u64),
            per_use: Some(Quantity::from(10_u64)),
        },
        handle_era,
        sub_nonce,
        group_binding: GroupBinding {
            composability_group_id: vec![group_byte; 32],
            epoch_id: 1,
        },
        target_lane,
        axt_binding: axt_binding.to_vec(),
        manifest_view_root: manifest_view_root.to_vec(),
        expiry_slot,
        max_clock_skew_ms: Some(0),
    }
}

fn transfer_intent(
    dsid: DataSpaceId,
    authority: &AccountId,
    recipient: &str,
    amount: u64,
) -> RemoteSpendIntent {
    RemoteSpendIntent {
        asset_dsid: dsid,
        op: SpendOp {
            kind: "transfer".into(),
            from: authority.to_string(),
            to: fixture_account_literal(recipient),
            amount: Some(Quantity::from(amount)),
        },
    }
}

fn use_asset_handle(
    host: &mut CoreHost,
    vm: &mut IVM,
    handle: &AssetHandle,
    intent: &RemoteSpendIntent,
) -> Result<u64, VMError> {
    let handle_ptr = store_tlv(vm, PointerType::AssetHandle, &norito_blob(handle));
    let intent_ptr = store_tlv(vm, PointerType::NoritoBytes, &norito_blob(intent));
    vm.set_register(10, handle_ptr);
    vm.set_register(11, intent_ptr);
    vm.set_register(12, 0);
    host.syscall(ivm_sys::SYSCALL_USE_ASSET_HANDLE, vm)
}

fn handle_usage(handle: AssetHandle, intent: RemoteSpendIntent, amount: u64) -> axt::HandleUsage {
    axt::HandleUsage {
        handle,
        intent,
        proof: None,
        amount: Quantity::from(amount),
        amount_commitment: None,
    }
}

fn object_trigger_fixture(
    authority: &AccountId,
    trigger_id: TriggerId,
    omit_metadata_and_narrow_filter: bool,
) -> (Json, InstructionBox) {
    let action = SpecializedAction::new(
        vec![InstructionBox::from(Log::new(
            Level::INFO,
            "object".to_owned(),
        ))],
        Repeats::Exactly(1),
        authority.clone(),
        EventFilterBox::Data(DataEventFilter::Any),
    );
    let mut action_value = norito::json::to_value(&action).expect("serialize specialized action");
    if omit_metadata_and_narrow_filter {
        let filter = norito::json::to_value(&DataEventFilter::Any).expect("serialize data filter");
        match &mut action_value {
            norito::json::Value::Object(map) => {
                map.insert("filter".to_string(), filter);
                map.remove("metadata");
            }
            _ => panic!("expected action object"),
        }
    }
    let mut map = BTreeMap::new();
    map.insert(
        "id".to_string(),
        norito::json::Value::String(trigger_id.to_string()),
    );
    map.insert("action".to_string(), action_value);
    let expected_action = Action::new(
        action.executable.clone(),
        action.repeats,
        action.authority.clone(),
        action.filter.clone(),
    )
    .with_metadata(action.metadata.clone());
    let expected =
        InstructionBox::from(Register::trigger(Trigger::new(trigger_id, expected_action)));
    (Json::from(&norito::json::Value::Object(map)), expected)
}

#[test]
fn call_contract_rejects_at_deterministic_nesting_depth_before_frame_growth() {
    let authority = ALICE_ID.clone();
    let contract = ContractAddress::derive(
        iroha_data_model::account::address::chain_discriminant(),
        &authority,
        42,
        DataSpaceId::UNIVERSAL,
    )
    .expect("derive contract address");
    let authorization = ContractEntrypointAuthorizationSnapshot::new(
        authority.clone(),
        "outer".to_owned(),
        None,
        &crate::smartcontracts::code::BoundContractIdentity {
            contract_address: contract.clone(),
            contract_alias: None,
            contract_alias_binding: None,
            code_hash: Hash::new(b"depth-guard caller contract"),
        },
    );
    let mut host = CoreHost::new(authority);
    host.bind_contract_runtime_context(contract.subject_id(), authorization);
    host.nested_contract_call_depth = MAX_NESTED_CONTRACT_CALL_DEPTH;
    let mut vm = IVM::new(1_000);

    let result = host.handle_call_contract(&mut vm);
    assert_eq!(
        result,
        Err(ivm::VMError::metered(
            ivm::gas::G_CALL_CONTRACT,
            ivm::VMError::PermissionDenied,
        ))
    );
    assert_eq!(
        host.nested_contract_call_depth, MAX_NESTED_CONTRACT_CALL_DEPTH,
        "rejection must not mutate the active-frame counter"
    );
}

#[test]
fn authorized_deployed_binders_capture_exact_state_backed_root_authorization() {
    crate::test_alias::ensure();
    let authority = ALICE_ID.clone();
    let state = contract_test_state(&authority);
    let contract_address = install_contract(
        &state,
        &authority,
        include_str!(
            "../../../../../../../../fixtures/kotodama/ivm_host/state_backed_binding_62dd907a.ko"
        ),
        43,
    );
    grant_named_permission_to_account(&state, &authority, authority.clone(), "CanExecuteContract");
    grant_named_permission_to_account(&state, &authority, authority.clone(), "CanInspectContract");
    let view = state.view();
    let record = crate::smartcontracts::code::fetch_bound_contract_record(&view, &contract_address)
        .expect("installed contract record");
    let prepared = ivm::prepare_contract(Arc::<[u8]>::from(record.code_bytes.clone()))
        .expect("prepare installed contract");
    let mut host = CoreHost::new(authority.clone());

    host.bind_authorized_deployed_contract_runtime_context(
        &view,
        &contract_address,
        None,
        &prepared,
        "execute",
    )
    .expect("bind authorized transaction entrypoint");
    assert_eq!(host.execution_class, HostExecutionClass::Contract);

    let context = host
        .current_contract_runtime_context
        .as_ref()
        .expect("runtime context");
    assert_eq!(context.contract_address, contract_address);
    assert_eq!(context.contract_subject, record.contract_subject);
    assert_eq!(context.contract_alias, record.contract_alias);
    assert_eq!(context.entrypoint, "execute");
    let authorization = host
        .current_entrypoint_authorization
        .as_ref()
        .expect("root authorization");
    assert!(authorization.is_root());
    assert_eq!(authorization.authority, authority);
    assert_eq!(authorization.contract_address, contract_address);
    assert_eq!(authorization.contract_alias, record.contract_alias);
    assert_eq!(authorization.code_hash, record.code_hash);
    assert_eq!(authorization.entrypoint, "execute");
    assert_eq!(
        authorization.permission.as_deref(),
        Some("CanExecuteContract")
    );

    host.bind_authorized_deployed_contract_view_runtime_context(
        &view,
        &contract_address,
        record.contract_alias.as_ref(),
        &prepared,
        "inspect",
    )
    .expect("bind authorized view entrypoint");
    assert_eq!(host.execution_class, HostExecutionClass::View);
    let context = host
        .current_contract_runtime_context
        .as_ref()
        .expect("view runtime context");
    assert_eq!(context.contract_address, contract_address);
    assert_eq!(context.contract_subject, record.contract_subject);
    assert_eq!(context.contract_alias, record.contract_alias);
    assert_eq!(context.entrypoint, "inspect");
    let authorization = host
        .current_entrypoint_authorization
        .as_ref()
        .expect("view root authorization");
    assert!(authorization.is_root());
    assert_eq!(authorization.authority, authority);
    assert_eq!(authorization.contract_address, contract_address);
    assert_eq!(authorization.contract_alias, record.contract_alias);
    assert_eq!(authorization.code_hash, record.code_hash);
    assert_eq!(authorization.entrypoint, "inspect");
    assert_eq!(
        authorization.permission.as_deref(),
        Some("CanInspectContract")
    );
}

#[test]
fn authorized_view_binding_rejects_effect_syscalls_before_input_decode() {
    crate::test_alias::ensure();
    let authority = ALICE_ID.clone();
    let state = contract_test_state(&authority);
    let contract_address = install_contract(
        &state,
        &authority,
        include_str!(
            "../../../../../../../../fixtures/kotodama/ivm_host/read_only_binding_cc19b79a.ko"
        ),
        46,
    );
    grant_named_permission_to_account(&state, &authority, authority.clone(), "CanInspectContract");
    let view = state.view();
    let record = crate::smartcontracts::code::fetch_bound_contract_record(&view, &contract_address)
        .expect("installed contract record");
    let prepared = ivm::prepare_contract(Arc::<[u8]>::from(record.code_bytes.clone()))
        .expect("prepare installed contract");
    let mut host = CoreHost::new(authority);
    host.bind_authorized_deployed_contract_view_runtime_context(
        &view,
        &contract_address,
        record.contract_alias.as_ref(),
        &prepared,
        "inspect",
    )
    .expect("bind authorized view entrypoint");

    let effect_syscalls = ivm_sys::abi_syscall_list()
        .iter()
        .copied()
        .filter(|syscall| {
            matches!(
                ivm_sys::syscall_access(*syscall),
                ivm_sys::SyscallAccess::StateWrite
                    | ivm_sys::SyscallAccess::LedgerWrite
                    | ivm_sys::SyscallAccess::Dynamic
            )
        })
        .collect::<Vec<_>>();
    assert!(
        effect_syscalls.len() > 4,
        "the ABI fixture must exercise the complete effect surface"
    );
    for syscall in effect_syscalls {
        let vm = IVM::new(1_000_000);
        assert_eq!(
            host.prepare_syscall(syscall, &vm),
            Err(ivm::VMError::PermissionDenied),
            "view preparation must reject effect syscall 0x{syscall:02x} before pointer decoding"
        );

        let mut vm = IVM::new(1_000_000);
        assert_eq!(
            host.syscall(syscall, &mut vm),
            Err(ivm::VMError::PermissionDenied),
            "direct view dispatch must reject effect syscall 0x{syscall:02x} before pointer decoding"
        );
    }

    let mut vm = IVM::new(1_000_000);
    vm.load_prepared(&prepared)
        .expect("load the authenticated view contract into the VM");
    let missing_path: StatePath = "missing".parse().expect("valid state path");
    let path_ptr = store_state_path_tlv(&mut vm, &missing_path);
    vm.set_register(10, path_ptr);
    host.prepare_syscall(ivm_sys::SYSCALL_STATE_GET, &vm)
        .expect("view preparation permits durable-state reads");
    host.syscall(ivm_sys::SYSCALL_STATE_GET, &mut vm)
        .expect("view dispatch permits durable-state reads");
    assert_eq!(vm.register(10), 0, "missing state returns a null pointer");
    assert!(host.queued.is_empty());
    assert!(host.durable_state_overlay.is_empty());
}

#[test]
fn reused_host_resets_view_and_contract_provenance_before_generic_execution() {
    let authority = ALICE_ID.clone();
    let contract_address = ContractAddress::derive(
        iroha_data_model::account::address::chain_discriminant(),
        &authority,
        47,
        DataSpaceId::UNIVERSAL,
    )
    .expect("derive contract address");
    let authorization = ContractEntrypointAuthorizationSnapshot::new(
        authority.clone(),
        "execute".to_owned(),
        None,
        &crate::smartcontracts::code::BoundContractIdentity {
            contract_address: contract_address.clone(),
            contract_alias: None,
            contract_alias_binding: None,
            code_hash: Hash::new(b"reused host execution class"),
        },
    );
    let mut host = CoreHost::new(authority.clone());
    host.bind_contract_runtime_context(contract_address.subject_id(), authorization.clone());
    assert_eq!(host.effect_authority(), contract_address.subject_id());
    assert_eq!(
        host.execution_class
            .ensure_syscall_allowed(ivm_sys::SYSCALL_STATE_SET),
        Ok(())
    );

    host.execution_class = HostExecutionClass::View;
    host.set_generic_execution();
    assert_eq!(host.execution_class, HostExecutionClass::Generic);
    assert!(host.current_contract_runtime_context.is_none());
    assert!(host.current_entrypoint_authorization.is_none());
    assert_eq!(host.effect_authority(), authority);
    assert_eq!(
        host.execution_class
            .ensure_syscall_allowed(ivm_sys::SYSCALL_STATE_SET),
        Err(ivm::VMError::GenericSyscallNotAllowed {
            syscall: ivm_sys::SYSCALL_STATE_SET,
        })
    );

    host.bind_contract_runtime_context(contract_address.subject_id(), authorization);
    assert_eq!(host.execution_class, HostExecutionClass::Contract);
    assert_eq!(
        host.execution_class
            .ensure_syscall_allowed(ivm_sys::SYSCALL_STATE_SET),
        Ok(()),
        "a prior view binding must not leave the host over-restricted"
    );
}

#[test]
fn local_debug_execution_classes_are_unbound_and_preserve_view_restrictions() {
    let authority = ALICE_ID.clone();
    let mut host = CoreHost::new(authority);

    host.set_local_contract_debug_execution();
    assert_eq!(host.execution_class, HostExecutionClass::LocalContractDebug);
    assert!(host.current_contract_runtime_context.is_none());
    assert!(host.current_entrypoint_authorization.is_none());
    assert!(host.ensure_execution_artifacts_are_committable().is_err());
    assert_eq!(
        host.execution_class
            .ensure_syscall_allowed(ivm_sys::SYSCALL_STATE_SET),
        Ok(())
    );
    assert_eq!(
        host.execution_class
            .ensure_syscall_allowed(ivm_sys::SYSCALL_REGISTER_DOMAIN),
        Ok(())
    );
    for syscall in [
        ivm_sys::SYSCALL_AXT_BEGIN,
        ivm_sys::SYSCALL_AXT_TOUCH,
        ivm_sys::SYSCALL_AXT_COMMIT,
        ivm_sys::SYSCALL_VERIFY_DS_PROOF,
        ivm_sys::SYSCALL_USE_ASSET_HANDLE,
    ] {
        assert_eq!(
            host.execution_class.ensure_syscall_allowed(syscall),
            Err(ivm::VMError::PermissionDenied),
            "state-free local debug calls must reject AXT syscall 0x{syscall:02x}"
        );
    }

    host.set_local_contract_debug_view_execution();
    assert_eq!(host.execution_class, HostExecutionClass::LocalViewDebug);
    assert!(host.current_contract_runtime_context.is_none());
    assert!(host.current_entrypoint_authorization.is_none());
    assert!(host.ensure_execution_artifacts_are_committable().is_err());
    assert_eq!(
        host.execution_class
            .ensure_syscall_allowed(ivm_sys::SYSCALL_STATE_GET),
        Ok(())
    );
    for syscall in [ivm_sys::SYSCALL_STATE_SET, ivm_sys::SYSCALL_REGISTER_DOMAIN] {
        assert_eq!(
            host.execution_class.ensure_syscall_allowed(syscall),
            Err(ivm::VMError::PermissionDenied),
            "local debug views must reject effect syscall 0x{syscall:02x}"
        );
    }
    host.durable_state_overlay.insert(
        "debug_view_effect"
            .parse()
            .expect("valid durable state path"),
        Some(vec![1]),
    );
    assert!(
        host.ensure_view_execution_has_no_effect_artifacts()
            .is_err(),
        "local debug views must fail closed if mutable artifacts survive dispatch"
    );
    host.set_generic_execution();
    assert_eq!(host.execution_class, HostExecutionClass::Generic);
    assert!(
        host.ensure_execution_artifacts_are_committable().is_err(),
        "changing execution class must not clear local-debug provenance"
    );
}

#[test]
fn state_free_generic_execution_rejects_axt_without_narrowing_generic_v1() {
    let mut host = CoreHost::new(ALICE_ID.clone());
    host.set_state_free_generic_execution();
    assert_eq!(host.execution_class, HostExecutionClass::StateFreeGeneric);
    assert_eq!(
        host.execution_class
            .ensure_syscall_allowed(ivm_sys::SYSCALL_REGISTER_DOMAIN),
        Ok(())
    );
    assert_eq!(
        host.execution_class
            .ensure_syscall_allowed(ivm_sys::SYSCALL_STATE_GET),
        Err(ivm::VMError::GenericSyscallNotAllowed {
            syscall: ivm_sys::SYSCALL_STATE_GET,
        })
    );
    for syscall in [
        ivm_sys::SYSCALL_AXT_BEGIN,
        ivm_sys::SYSCALL_AXT_TOUCH,
        ivm_sys::SYSCALL_AXT_COMMIT,
        ivm_sys::SYSCALL_VERIFY_DS_PROOF,
        ivm_sys::SYSCALL_USE_ASSET_HANDLE,
    ] {
        assert_eq!(
            host.execution_class.ensure_syscall_allowed(syscall),
            Err(ivm::VMError::PermissionDenied),
            "state-free generic execution must reject AXT syscall 0x{syscall:02x}"
        );
        assert!(
            ivm::syscalls::is_generic_program_syscall_allowed(ivm::SyscallPolicy::AbiV1, syscall),
            "live-state generic ABI V1 execution must retain AXT syscall 0x{syscall:02x}"
        );
    }
}

#[test]
fn local_contract_debug_artifacts_survive_runtime_rebinding_and_fail_closed() {
    let authority = ALICE_ID.clone();
    let mut host = CoreHost::new(authority.clone());
    host.set_local_contract_debug_execution();

    let attempted_domain =
        DomainId::try_new("local_debug_guard", "universal").expect("valid domain id");
    let attempted = InstructionBox::from(RegisterBox::from(Register::domain(Domain::new(
        attempted_domain.clone(),
    ))));
    host.queue_instruction(attempted.clone());

    let contract_address = ContractAddress::derive(
        iroha_data_model::account::address::chain_discriminant(),
        &authority,
        49,
        DataSpaceId::UNIVERSAL,
    )
    .expect("derive rebound contract address");
    let authorization = ContractEntrypointAuthorizationSnapshot::new(
        authority.clone(),
        "execute".to_owned(),
        None,
        &crate::smartcontracts::code::BoundContractIdentity {
            contract_address: contract_address.clone(),
            contract_alias: None,
            contract_alias_binding: None,
            code_hash: Hash::new(b"local debug rebound guard"),
        },
    );
    host.bind_contract_runtime_context(contract_address.subject_id(), authorization);
    assert_eq!(host.execution_class, HostExecutionClass::Contract);
    assert!(host.local_debug_artifacts);

    let world = World::new();
    let kura = Kura::blank_kura_for_testing();
    let query = LiveQueryStore::start_test();
    let state = State::new_for_testing(world, kura, query);
    let header = BlockHeader::new(nonzero_ext::nonzero!(1_u64), None, None, None, 0, 0);
    let mut block = state.block(header);
    let mut stx = block.transaction();
    let error = host
        .apply_queued(&mut stx, &authority)
        .expect_err("local debug artifacts must never be applied");
    assert!(matches!(
        error,
        ValidationFail::NotPermitted(message)
            if message == "local debug execution artifacts cannot be committed"
    ));
    assert!(stx.world.domain(&attempted_domain).is_err());
    assert!(
        stx.tx_call_hash.is_none(),
        "the local debug guard must run before execution identity is seeded"
    );
    assert_eq!(host.queued.len(), 1, "the guard must run before draining");
    assert_eq!(host.queued[0].instruction, attempted);

    let error = match host.into_execution_artifacts(None) {
        Err(error) => error,
        Ok(_) => panic!("local debug artifacts must never be exported"),
    };
    assert!(matches!(
        error,
        ValidationFail::NotPermitted(message)
            if message == "local debug execution artifacts cannot be committed"
    ));
}

#[test]
fn view_effect_artifacts_fail_closed_before_application_or_extraction() {
    let authority = ALICE_ID.clone();
    let contract_address = ContractAddress::derive(
        iroha_data_model::account::address::chain_discriminant(),
        &authority,
        48,
        DataSpaceId::UNIVERSAL,
    )
    .expect("derive contract address");
    let authorization = ContractEntrypointAuthorizationSnapshot::new(
        authority.clone(),
        "inspect".to_owned(),
        None,
        &crate::smartcontracts::code::BoundContractIdentity {
            contract_address: contract_address.clone(),
            contract_alias: None,
            contract_alias_binding: None,
            code_hash: Hash::new(b"view application guard"),
        },
    );
    let mut host = CoreHost::new(authority.clone());
    host.bind_contract_runtime_context(contract_address.subject_id(), authorization);
    host.execution_class = HostExecutionClass::View;

    let attempted_domain =
        DomainId::try_new("view_effect_guard", "universal").expect("valid domain id");
    let attempted = InstructionBox::from(RegisterBox::from(Register::domain(Domain::new(
        attempted_domain.clone(),
    ))));
    host.queue_instruction(attempted.clone());

    let world = World::new();
    let kura = Kura::blank_kura_for_testing();
    let query = LiveQueryStore::start_test();
    let state = State::new_for_testing(world, kura, query);
    let header = BlockHeader::new(nonzero_ext::nonzero!(1_u64), None, None, None, 0, 0);
    let mut block = state.block(header);
    let mut stx = block.transaction();
    let error = host
        .apply_queued(&mut stx, &authority)
        .expect_err("a view must never apply a retained effect");
    assert!(matches!(
        error,
        ValidationFail::NotPermitted(message)
            if message == "read-only view execution retained mutable host artifacts"
    ));
    assert!(stx.world.domain(&attempted_domain).is_err());
    assert!(
        stx.tx_call_hash.is_none(),
        "the view guard must run before execution identity is seeded"
    );
    assert_eq!(host.queued.len(), 1, "the guard must run before draining");
    assert_eq!(host.queued[0].instruction, attempted);

    let error = match host.into_execution_artifacts(None) {
        Err(error) => error,
        Ok(_) => panic!("a view must never export a retained effect"),
    };
    assert!(matches!(
        error,
        ValidationFail::NotPermitted(message)
            if message == "read-only view execution retained mutable host artifacts"
    ));
}

#[test]
fn prevalidated_runtime_binding_captures_exact_root_authorization() {
    let authority = ALICE_ID.clone();
    let contract = ContractAddress::derive(
        iroha_data_model::account::address::chain_discriminant(),
        &authority,
        43,
        DataSpaceId::UNIVERSAL,
    )
    .expect("derive contract address");
    let code_hash = Hash::new(b"Torii prevalidated runtime binding");
    let mut host = CoreHost::new(authority.clone());

    let authorization = ContractEntrypointAuthorizationSnapshot::new(
        authority.clone(),
        "inspect".to_owned(),
        Some("CanInspectContract".to_owned()),
        &crate::smartcontracts::code::BoundContractIdentity {
            contract_address: contract.clone(),
            contract_alias: None,
            contract_alias_binding: None,
            code_hash,
        },
    );
    host.bind_contract_runtime_context(contract.subject_id(), authorization);

    let context = host
        .current_contract_runtime_context
        .as_ref()
        .expect("runtime context");
    assert_eq!(context.contract_address, contract);
    assert_eq!(context.contract_subject, contract.subject_id());
    assert_eq!(context.entrypoint, "inspect");
    let authorization = host
        .current_entrypoint_authorization
        .as_ref()
        .expect("root authorization");
    assert!(authorization.is_root());
    assert_eq!(authorization.authority, authority);
    assert_eq!(authorization.contract_address, contract);
    assert_eq!(authorization.code_hash, code_hash);
    assert_eq!(authorization.entrypoint, "inspect");
    assert_eq!(
        authorization.permission.as_deref(),
        Some("CanInspectContract")
    );
}

#[test]
fn authorized_deployed_binders_reject_forgery_and_clear_stale_provenance() {
    crate::test_alias::ensure();
    let authority = ALICE_ID.clone();
    let state = contract_test_state(&authority);
    let legitimate_address = install_contract(
        &state,
        &authority,
        include_str!(
            "../../../../../../../../fixtures/kotodama/ivm_host/legitimate_binding_67e60282.ko"
        ),
        44,
    );
    let privileged_address = install_contract(
        &state,
        &authority,
        include_str!(
            "../../../../../../../../fixtures/kotodama/ivm_host/privileged_binding_d815e684.ko"
        ),
        45,
    );
    grant_named_permission_to_account(&state, &authority, authority.clone(), "CanExecuteContract");
    grant_named_permission_to_account(&state, &authority, authority.clone(), "CanInspectContract");
    let view = state.view();
    let legitimate =
        crate::smartcontracts::code::fetch_bound_contract_record(&view, &legitimate_address)
            .expect("legitimate contract record");
    let privileged =
        crate::smartcontracts::code::fetch_bound_contract_record(&view, &privileged_address)
            .expect("privileged contract record");
    let legitimate_prepared =
        ivm::prepare_contract(Arc::<[u8]>::from(legitimate.code_bytes.clone()))
            .expect("prepare legitimate contract");
    let privileged_prepared =
        ivm::prepare_contract(Arc::<[u8]>::from(privileged.code_bytes.clone()))
            .expect("prepare privileged contract");
    let mut host = CoreHost::new(authority.clone());

    let bind_legitimate = |host: &mut CoreHost| {
        host.bind_authorized_deployed_contract_runtime_context(
            &view,
            &legitimate_address,
            legitimate.contract_alias.as_ref(),
            &legitimate_prepared,
            "execute",
        )
        .expect("bind legitimate entrypoint");
    };
    let assert_cleared = |host: &CoreHost| {
        assert!(
            host.current_contract_runtime_context.is_none(),
            "a rejected rebind must remove stale runtime identity"
        );
        assert!(
            host.current_entrypoint_authorization.is_none(),
            "a rejected rebind must remove stale authorization"
        );
    };

    let forged_alias: ContractAlias = "forged::universal"
        .parse()
        .expect("syntactically valid forged alias");
    enum Forgery {
        Alias,
        Code,
        Address,
        TransactionEntrypoint,
        ViewEntrypoint,
        Selector,
    }
    for (label, forgery) in [
        ("forged alias", Forgery::Alias),
        ("mismatched code", Forgery::Code),
        ("privileged address", Forgery::Address),
        ("transaction entrypoint", Forgery::TransactionEntrypoint),
        ("view entrypoint", Forgery::ViewEntrypoint),
        ("forged selector", Forgery::Selector),
    ] {
        bind_legitimate(&mut host);
        let result = match forgery {
            Forgery::Alias => host.bind_authorized_deployed_contract_runtime_context(
                &view,
                &legitimate_address,
                Some(&forged_alias),
                &legitimate_prepared,
                "execute",
            ),
            Forgery::Code => host.bind_authorized_deployed_contract_runtime_context(
                &view,
                &legitimate_address,
                legitimate.contract_alias.as_ref(),
                &privileged_prepared,
                "administer",
            ),
            Forgery::Address => host.bind_authorized_deployed_contract_runtime_context(
                &view,
                &privileged_address,
                privileged.contract_alias.as_ref(),
                &privileged_prepared,
                "administer",
            ),
            Forgery::TransactionEntrypoint => host
                .bind_authorized_deployed_contract_runtime_context(
                    &view,
                    &legitimate_address,
                    legitimate.contract_alias.as_ref(),
                    &legitimate_prepared,
                    "inspect",
                ),
            Forgery::ViewEntrypoint => host.bind_authorized_deployed_contract_view_runtime_context(
                &view,
                &legitimate_address,
                legitimate.contract_alias.as_ref(),
                &legitimate_prepared,
                "execute",
            ),
            Forgery::Selector => host.bind_authorized_deployed_contract_runtime_context(
                &view,
                &legitimate_address,
                legitimate.contract_alias.as_ref(),
                &legitimate_prepared,
                "forged_selector",
            ),
        };
        assert!(
            matches!(result, Err(ValidationFail::NotPermitted(_))),
            "{label} must be rejected"
        );
        assert_cleared(&host);
    }
}

#[test]
fn contract_runtime_state_rejects_manifest_free_vm_image() {
    let authority = ALICE_ID.clone();
    let contract = ContractAddress::derive(
        iroha_data_model::account::address::chain_discriminant(),
        &authority,
        44,
        DataSpaceId::UNIVERSAL,
    )
    .expect("derive contract address");
    let mut host = CoreHost::new(authority.clone());
    let authorization = ContractEntrypointAuthorizationSnapshot::new(
        authority,
        "inspect".to_owned(),
        None,
        &crate::smartcontracts::code::BoundContractIdentity {
            contract_address: contract.clone(),
            contract_alias: None,
            contract_alias_binding: None,
            code_hash: Hash::new(b"manifest-free runtime fixture"),
        },
    );
    host.bind_contract_runtime_context(contract.subject_id(), authorization);

    let mut vm = IVM::new(u64::MAX);
    vm.load_program(&ivm::ProgramMetadata::default().encode())
        .expect("generic image parses outside deployable admission");
    let path: StatePath = "state".parse().expect("state path");
    let path_payload = norito::to_bytes(&path).expect("encode state path");
    let path_pointer = vm
        .alloc_input_tlv(&make_tlv(PointerType::NoritoBytes as u16, &path_payload))
        .expect("allocate state path");
    vm.set_register(10, path_pointer);

    assert_eq!(
        host.syscall(ivm::syscalls::SYSCALL_STATE_GET, &mut vm),
        Err(ivm::VMError::InvalidMetadata),
        "a contract runtime context must never fall back to untyped durable state"
    );
}

fn fixture_account_literal(label: &str) -> String {
    fixture_account(label).to_string()
}

fn checked_keypair() -> KeyPair {
    KeyPair::try_random().expect("IVM host fixture key generation should succeed")
}

fn checked_public_key() -> PublicKey {
    checked_keypair().public_key().clone()
}

fn checked_peer_id() -> PeerId {
    PeerId::new(checked_public_key())
}

#[test]
fn checked_keypair_preserves_default_algorithm() {
    assert_eq!(checked_keypair().algorithm(), Algorithm::default());
}

#[test]
fn strict_policy_accepts_domain_in_abi_current() {
    // Prepare VM with ABI v1 (baseline)
    let meta = ivm::ProgramMetadata {
        version_major: 1,
        version_minor: 0,
        mode: 0,
        vector_length: 0,
        max_cycles: 1,
        abi_version: 1,
    };
    let mut vm = ivm::IVM::new(50_000_000);
    vm.load_program(&meta.encode()).expect("load meta");
    // DomainId TLV payload
    let did: DomainId = DomainId::try_new("wonder", "universal").unwrap();
    let payload = norito::to_bytes(&did).expect("encode domain id");
    let tlv = make_tlv(8u16, &payload); // PointerType::DomainId = 0x0008
    vm.memory.preload_input(0, &tlv).expect("preload input");
    let decoded = CoreHost::decode_tlv_typed::<DomainId>(
        &vm,
        ivm::Memory::INPUT_START,
        PointerType::DomainId,
    )
    .expect("abi v1 should accept DomainId pointer type");
    assert_eq!(decoded, did);
}
#[test]
fn tlv_decode_valid_account_id() {
    crate::test_alias::ensure();
    let mut vm = ivm::IVM::new(50_000_000);
    // Prepare a valid TLV for a canonical encoded AccountId at INPUT_START.
    let acc: AccountId = fixture_account("alice");
    let payload = norito::to_bytes(&acc).expect("encode account id");
    let tlv = make_tlv(1u16, &payload);
    vm.memory.preload_input(0, &tlv).expect("preload input");

    let decoded: AccountId =
        CoreHost::decode_tlv_typed(&vm, ivm::Memory::INPUT_START, PointerType::AccountId)
            .expect("decode TLV");
    assert_eq!(decoded, acc);
}

#[test]
fn json_tlv_rejects_invalid_norito_payload() {
    crate::test_alias::ensure();
    let mut vm = ivm::IVM::new(1_000_000);
    let mut payload = norito_blob(&Json::new("hello"));
    if let Some(first) = payload.first_mut() {
        *first ^= 0xFF;
    }
    let tlv = make_tlv(PointerType::Json as u16, &payload);
    vm.memory.preload_input(0, &tlv).expect("preload json tlv");

    let err = CoreHost::decode_tlv_json(&vm, ivm::Memory::INPUT_START)
        .expect_err("invalid norito json payload should be rejected");
    assert!(matches!(
        err,
        ivm::VMError::DecodeError | ivm::VMError::NoritoInvalid
    ));
}

#[test]
fn json_tlv_decodes_norito_payload() {
    crate::test_alias::ensure();
    let mut vm = ivm::IVM::new(1_000_000);
    let expected = Json::new("hello");
    let payload = norito_blob(&expected);
    let tlv = make_tlv(PointerType::Json as u16, &payload);
    vm.memory.preload_input(0, &tlv).expect("preload json tlv");

    let decoded = CoreHost::decode_tlv_json(&vm, ivm::Memory::INPUT_START)
        .expect("norito json payload should decode");
    assert_eq!(decoded, expected);
}

#[test]
fn tlv_decode_invalid_hash_rejected() {
    crate::test_alias::ensure();
    let mut vm = ivm::IVM::new(1_000_000);
    let acc: AccountId = fixture_account("alice");
    let payload = norito::to_bytes(&acc).expect("encode account id");
    let mut tlv = make_tlv(1u16, &payload);
    // Corrupt one byte of the hash (last byte)
    let last = tlv.len() - 1;
    tlv[last] ^= 0xFF;
    vm.memory.preload_input(0, &tlv).expect("preload input");

    let err = CoreHost::decode_tlv_typed::<AccountId>(
        &vm,
        ivm::Memory::INPUT_START,
        PointerType::AccountId,
    )
    .expect_err("invalid hash must be rejected");
    assert!(matches!(err, ivm::VMError::NoritoInvalid));
}

#[test]
fn pointer_from_norito_wrong_type_is_rejected() {
    crate::test_alias::ensure();
    let mut vm = ivm::IVM::new(10_000);
    let authority = ALICE_ID.clone();
    let mut host = CoreHost::new(authority);

    let name_payload = norito::to_bytes(&Name::from_str("rose").unwrap()).expect("encode name");
    let inner = make_tlv(PointerType::Name as u16, &name_payload);
    let outer = make_tlv(PointerType::NoritoBytes as u16, &inner);
    vm.memory
        .preload_input(0, &outer)
        .expect("preload outer TLV");
    vm.set_register(10, ivm::Memory::INPUT_START);
    vm.set_register(11, u64::from(PointerType::AccountId as u16));

    let res = host.syscall(ivm::syscalls::SYSCALL_POINTER_FROM_NORITO, &mut vm);
    assert!(
        matches!(res, Err(ivm::VMError::NoritoInvalid)),
        "expected NoritoInvalid for mismatched pointer type, got {res:?}"
    );
}

#[test]
fn load_state_value_roundtrips_wrapped_account_pointer_via_pointer_from_norito() {
    crate::test_alias::ensure();
    let mut vm = ivm::IVM::new(10_000);
    let authority = ALICE_ID.clone();
    let mut host = CoreHost::new(authority);
    let account: AccountId = fixture_account("alice");
    let inner = make_tlv(
        PointerType::AccountId as u16,
        &norito::to_bytes(&account).expect("encode account"),
    );
    CoreHost::load_state_value(&mut vm, &inner).expect("load raw state value");
    vm.set_register(11, u64::from(PointerType::AccountId as u16));
    host.syscall(ivm::syscalls::SYSCALL_POINTER_FROM_NORITO, &mut vm)
        .expect("pointer_from_norito");

    let decoded: AccountId =
        CoreHost::decode_tlv_typed(&vm, vm.register(10), PointerType::AccountId)
            .expect("decode account pointer from state");
    assert_eq!(decoded, account);
}

#[test]
fn load_state_value_roundtrips_wrapped_asset_pointer_via_pointer_from_norito() {
    crate::test_alias::ensure();
    let mut vm = ivm::IVM::new(10_000);
    let authority = ALICE_ID.clone();
    let mut host = CoreHost::new(authority);
    let asset: AssetDefinitionId = "62Fk4FPcMuLvW5QjDGNF2a4jAmjM"
        .parse()
        .expect("asset definition literal");
    let inner = make_tlv(
        PointerType::AssetDefinitionId as u16,
        &norito::to_bytes(&asset).expect("encode asset definition"),
    );
    CoreHost::load_state_value(&mut vm, &inner).expect("load raw state value");
    vm.set_register(11, u64::from(PointerType::AssetDefinitionId as u16));
    host.syscall(ivm::syscalls::SYSCALL_POINTER_FROM_NORITO, &mut vm)
        .expect("pointer_from_norito");

    let decoded: AssetDefinitionId =
        CoreHost::decode_tlv_typed(&vm, vm.register(10), PointerType::AssetDefinitionId)
            .expect("decode asset definition pointer from state");
    assert_eq!(decoded, asset);
}

#[test]
fn load_state_value_rejects_oversized_raw_payload() {
    crate::test_alias::ensure();
    let mut vm = ivm::IVM::new(10_000);
    let stored = vec![0u8; ivm::syscalls::STATE_MAX_VALUE_BYTES + 1];

    let err =
        CoreHost::load_state_value(&mut vm, &stored).expect_err("oversized raw state payload");
    assert!(matches!(err, ivm::VMError::NoritoInvalid));
}

#[test]
fn load_state_value_wraps_raw_norito_payload_into_norito_bytes_tlv() {
    crate::test_alias::ensure();
    let mut vm = ivm::IVM::new(10_000);
    let expected = vec![1_u8, 2, 3, 4, 5];
    let stored = norito::to_bytes(&expected).expect("encode raw state value");

    CoreHost::load_state_value(&mut vm, &stored).expect("load raw state value");
    let tlv = vm
        .validate_tlv(vm.register(10))
        .expect("wrapped raw state tlv");
    assert_eq!(tlv.type_id, PointerType::NoritoBytes);
    let decoded: Vec<u8> =
        norito::decode_from_bytes(tlv.payload).expect("decode wrapped raw state value");
    assert_eq!(decoded, expected);
}

#[test]
fn axt_verify_ds_proof_enforces_manifest_root() {
    crate::test_alias::ensure();
    let dsid = DataSpaceId::new(3);
    let manifest_root = [0xAB; 32];
    let (_, mut host, mut vm) = begin_policy_axt(dsid, manifest_root, 5);

    let ds_ptr = store_tlv(&mut vm, PointerType::DataSpaceId, &norito_blob(&dsid));
    vm.set_register(10, ds_ptr);

    let mismatched_envelope = axt::AxtProofEnvelope {
        dsid,
        manifest_root: [0xFE; 32],
        da_commitment: None,
        proof: vec![0x01, 0x02, 0x03],
        fastpq_binding: None,
        committed_amount: None,
        amount_commitment: None,
    };
    let mismatched_proof = ProofBlob {
        payload: norito::to_bytes(&mismatched_envelope).expect("encode mismatched envelope"),
        expiry_slot: Some(20),
    };
    let proof_bytes = norito_blob(&mismatched_proof);
    let decoded: ProofBlob = norito::decode_from_bytes(&proof_bytes).expect("decode proof blob");
    assert_eq!(decoded.payload, mismatched_proof.payload);
    let proof_ptr = store_tlv(&mut vm, PointerType::ProofBlob, &proof_bytes);
    let proof_tlv = vm
        .memory
        .validate_tlv(proof_ptr)
        .expect("proof TLV should decode");
    assert!(
        norito::decode_from_bytes::<ProofBlob>(proof_tlv.payload).is_ok(),
        "proof payload must decode"
    );
    vm.set_register(11, proof_ptr);
    let res = host.syscall(ivm::syscalls::SYSCALL_VERIFY_DS_PROOF, &mut vm);
    assert!(
        matches!(res, Err(VMError::PermissionDenied)),
        "manifest root mismatch must be rejected, got {res:?}"
    );
    assert!(host.axt_proof_cache.is_empty(), "cache must stay empty");

    let aligned_proof = proof_blob_for(dsid, manifest_root, b"aligned-proof", 20);
    let aligned_proof_bytes = norito_blob(&aligned_proof);
    let proof_ptr = store_tlv(&mut vm, PointerType::ProofBlob, &aligned_proof_bytes);
    vm.set_register(11, proof_ptr);
    assert_eq!(
        host.syscall(ivm::syscalls::SYSCALL_VERIFY_DS_PROOF, &mut vm),
        Ok(CoreHost::axt_verify_gas(aligned_proof_bytes.len()))
    );
    let entry = host
        .axt_proof_cache
        .get(&dsid)
        .expect("cache populated on accept");
    let expected_digest: [u8; 32] = Hash::new(&aligned_proof.payload).into();
    assert_eq!(entry.digest, expected_digest);
    assert_eq!(entry.manifest_root, Some(manifest_root));
}

#[test]
fn axt_verify_ds_proof_rejects_undeclared_dataspace() {
    crate::test_alias::ensure();
    let dsid = DataSpaceId::new(3);
    let other = DataSpaceId::new(4);
    let manifest_root = [0xAB; 32];
    let (_, mut host, mut vm) = begin_policy_axt(dsid, manifest_root, 5);

    let ds_ptr = store_tlv(&mut vm, PointerType::DataSpaceId, &norito_blob(&other));
    let proof = proof_blob_for(dsid, manifest_root, b"undeclared-dataspace", 20);
    let proof_ptr = store_tlv(&mut vm, PointerType::ProofBlob, &norito_blob(&proof));
    vm.set_register(10, ds_ptr);
    vm.set_register(11, proof_ptr);

    let err = host
        .syscall(ivm::syscalls::SYSCALL_VERIFY_DS_PROOF, &mut vm)
        .expect_err("undeclared dataspace should be rejected");
    assert!(matches!(err, VMError::PermissionDenied));
    let ctx = host
        .take_axt_reject_for_tests()
        .expect("reject context recorded");
    assert_eq!(ctx.reason, AxtRejectReason::Descriptor);
    assert_eq!(ctx.dataspace, Some(other));
    assert!(ctx.lane.is_none());
}

#[test]
fn axt_verify_ds_proof_records_raw_expiry() {
    crate::test_alias::ensure();
    let dsid = DataSpaceId::new(8);
    let manifest_root = [0x21; 32];
    let descriptor = single_dataspace_descriptor(dsid);
    let snapshot = make_policy_snapshot(dsid, manifest_root, 12);
    let timing = iroha_config::parameters::actual::NexusAxt {
        max_clock_skew_ms: 1,
        ..Default::default()
    };
    let authority: AccountId = fixture_account("alice");
    let mut host = CoreHost::new(authority)
        .with_axt_policy_snapshot(&snapshot)
        .and_then(|host| host.with_axt_timing(timing))
        .expect("canonical policy snapshot");
    let mut vm = IVM::new(10_000);
    begin_axt_envelope(&mut host, &mut vm, &descriptor);

    let ds_ptr = store_tlv(&mut vm, PointerType::DataSpaceId, &norito_blob(&dsid));
    let proof = proof_blob_for(dsid, manifest_root, b"raw-expiry", 11);
    let proof_bytes = norito_blob(&proof);
    let proof_ptr = store_tlv(&mut vm, PointerType::ProofBlob, &proof_bytes);
    vm.set_register(10, ds_ptr);
    vm.set_register(11, proof_ptr);

    assert_eq!(
        host.syscall(ivm::syscalls::SYSCALL_VERIFY_DS_PROOF, &mut vm),
        Ok(CoreHost::axt_verify_gas(proof_bytes.len()))
    );
    let recorded = host
        .axt_state
        .as_ref()
        .expect("axt_state present")
        .proofs()
        .get(&dsid)
        .expect("proof recorded");
    assert_eq!(recorded.expiry_slot, Some(11));
}

#[test]
fn axt_verify_ds_proof_cache_tracks_slot_and_manifest_root() {
    crate::test_alias::ensure();
    let dsid = DataSpaceId::new(7);
    let manifest_root = [0x11; 32];
    let mut current_slot = 9;
    let (_, mut host, mut vm) = begin_policy_axt(dsid, manifest_root, current_slot);

    let ds_ptr = store_tlv(&mut vm, PointerType::DataSpaceId, &norito_blob(&dsid));
    vm.set_register(10, ds_ptr);
    let proof = proof_blob_for(dsid, manifest_root, b"cache-slot", 30);
    let proof_bytes = norito_blob(&proof);
    let proof_ptr = store_tlv(&mut vm, PointerType::ProofBlob, &proof_bytes);
    vm.set_register(11, proof_ptr);
    assert_eq!(
        host.syscall(ivm::syscalls::SYSCALL_VERIFY_DS_PROOF, &mut vm),
        Ok(CoreHost::axt_verify_gas(proof_bytes.len()))
    );
    let entry = host.axt_proof_cache.get(&dsid).expect("cache populated");
    assert_eq!(entry.verified_slot, current_slot);
    assert_eq!(entry.manifest_root, Some(manifest_root));

    current_slot += 1;
    if let Some(snapshot) = host.axt_policy_snapshot.as_mut() {
        snapshot.entries[0].policy.current_slot = current_slot;
    }
    assert_eq!(
        host.syscall(ivm::syscalls::SYSCALL_VERIFY_DS_PROOF, &mut vm),
        Ok(CoreHost::axt_verify_gas(proof_bytes.len())),
        "slot change should re-verify and refresh cache"
    );
    let entry = host
        .axt_proof_cache
        .get(&dsid)
        .expect("cache refreshed after slot change");
    assert_eq!(entry.verified_slot, current_slot);

    let new_manifest_root = [0x22; 32];
    if let Some(snapshot) = host.axt_policy_snapshot.as_mut() {
        snapshot.entries[0].policy.manifest_root = new_manifest_root;
    }
    let new_proof = proof_blob_for(dsid, new_manifest_root, b"cache-rotated-root", 30);
    let new_proof_bytes = norito_blob(&new_proof);
    let proof_ptr = store_tlv(&mut vm, PointerType::ProofBlob, &new_proof_bytes);
    vm.set_register(11, proof_ptr);
    assert_eq!(
        host.syscall(ivm::syscalls::SYSCALL_VERIFY_DS_PROOF, &mut vm),
        Ok(CoreHost::axt_verify_gas(new_proof_bytes.len())),
        "manifest rotation must invalidate prior cache entry"
    );
    let entry = host
        .axt_proof_cache
        .get(&dsid)
        .expect("cache updated after manifest change");
    assert_eq!(entry.manifest_root, Some(new_manifest_root));
    let expected_digest: [u8; 32] = Hash::new(&new_proof.payload).into();
    assert_eq!(entry.digest, expected_digest);
}

#[test]
fn axt_touch_rejects_manifest_prefix_violation_with_context() {
    crate::test_alias::ensure();
    let dsid = DataSpaceId::new(5);
    let manifest_root = [0x22; 32];
    let descriptor = axt::AxtDescriptor {
        dsids: vec![dsid],
        touches: vec![axt::AxtTouchSpec {
            dsid,
            read: vec!["orders/".into()],
            write: vec!["ledger/".into()],
        }],
    };
    let snapshot = make_policy_snapshot(dsid, manifest_root, 5);
    let authority: AccountId = fixture_account("alice");
    let mut host = CoreHost::new(authority)
        .with_axt_policy_snapshot(&snapshot)
        .expect("canonical policy snapshot");
    let mut vm = IVM::new(10_000);
    begin_axt_envelope(&mut host, &mut vm, &descriptor);

    let ds_ptr = store_tlv(&mut vm, PointerType::DataSpaceId, &norito_blob(&dsid));
    let manifest = TouchManifest {
        read: vec!["payments/1".into()],
        write: Vec::new(),
    };
    let manifest_ptr = store_tlv(&mut vm, PointerType::NoritoBytes, &norito_blob(&manifest));
    vm.set_register(10, ds_ptr);
    vm.set_register(11, manifest_ptr);

    let err = host
        .syscall(ivm_sys::SYSCALL_AXT_TOUCH, &mut vm)
        .expect_err("prefix violation must be rejected");
    assert!(matches!(err, VMError::PermissionDenied));
    let ctx = host
        .take_axt_reject_for_tests()
        .expect("reject context recorded");
    assert_eq!(ctx.reason, AxtRejectReason::Descriptor);
    assert_eq!(ctx.dataspace, Some(dsid));
    assert_eq!(ctx.lane, Some(LaneId::new(1)));
}

#[test]
fn axt_use_asset_handle_rejects_zero_handle_era() {
    crate::test_alias::ensure();
    let dsid = DataSpaceId::new(12);
    let manifest_root = [0x44; 32];
    let descriptor = single_dataspace_descriptor(dsid);
    let mut snapshot = make_policy_snapshot(dsid, manifest_root, 5);
    snapshot.entries[0].policy.min_handle_era = 0;
    snapshot.entries[0].policy.min_sub_nonce = 0;
    snapshot.version = AxtPolicySnapshot::compute_version(&snapshot.entries);
    let authority: AccountId = fixture_account("alice");
    let mut host = CoreHost::new(authority.clone())
        .with_axt_policy_snapshot(&snapshot)
        .expect("canonical policy snapshot");
    let mut vm = IVM::new(10_000);
    begin_axt_envelope(&mut host, &mut vm, &descriptor);

    touch_empty_dataspace(&mut host, &mut vm, dsid);

    let binding = axt::compute_binding(&descriptor).expect("binding");
    let handle = test_asset_handle(
        &authority,
        dsid,
        LaneId::new(1),
        &binding,
        &manifest_root,
        (0, 1, 0xAA, 40),
    );
    let intent = transfer_intent(dsid, &authority, "bob", 5);

    let err = use_asset_handle(&mut host, &mut vm, &handle, &intent)
        .expect_err("zero handle era must be rejected");
    assert!(matches!(err, VMError::PermissionDenied));
    let ctx = host
        .take_axt_reject_for_tests()
        .expect("reject context captured");
    assert_eq!(ctx.reason, AxtRejectReason::HandleEra);
    assert_eq!(ctx.dataspace, Some(dsid));
    assert_eq!(ctx.lane, Some(LaneId::new(1)));
}

#[test]
fn axt_use_asset_handle_rejects_invalid_manifest_root_length() {
    crate::test_alias::ensure();
    let dsid = DataSpaceId::new(13);
    let manifest_root = [0x45; 32];
    let (descriptor, mut host, mut vm) = begin_policy_axt(dsid, manifest_root, 5);
    let authority = host.authority.clone();
    touch_empty_dataspace(&mut host, &mut vm, dsid);

    let binding = axt::compute_binding(&descriptor).expect("binding");
    let handle = test_asset_handle(
        &authority,
        dsid,
        LaneId::new(1),
        &binding,
        &[0x11; 31],
        (1, 1, 0xAA, 40),
    );
    let intent = transfer_intent(dsid, &authority, "bob", 5);

    let err = use_asset_handle(&mut host, &mut vm, &handle, &intent)
        .expect_err("invalid manifest root length must be rejected");
    assert!(matches!(err, VMError::PermissionDenied));
    let ctx = host
        .take_axt_reject_for_tests()
        .expect("reject context captured");
    assert_eq!(ctx.reason, AxtRejectReason::Manifest);
    assert!(ctx.dataspace.is_none());
    assert_eq!(ctx.lane, Some(LaneId::new(1)));
}

#[test]
fn axt_use_asset_handle_rejects_invalid_binding_length() {
    crate::test_alias::ensure();
    let dsid = DataSpaceId::new(14);
    let manifest_root = [0x46; 32];
    let (_, mut host, mut vm) = begin_policy_axt(dsid, manifest_root, 5);
    let authority = host.authority.clone();
    touch_empty_dataspace(&mut host, &mut vm, dsid);

    let handle = test_asset_handle(
        &authority,
        dsid,
        LaneId::new(1),
        &[0xAA; 31],
        &manifest_root,
        (1, 1, 0xAA, 40),
    );
    let intent = transfer_intent(dsid, &authority, "bob", 5);

    let err = use_asset_handle(&mut host, &mut vm, &handle, &intent)
        .expect_err("invalid binding length must be rejected");
    assert!(matches!(err, VMError::NoritoInvalid));
    let ctx = host
        .take_axt_reject_for_tests()
        .expect("reject context captured");
    assert_eq!(ctx.reason, AxtRejectReason::Descriptor);
    assert!(ctx.dataspace.is_none());
    assert_eq!(ctx.lane, Some(LaneId::new(1)));
}

#[cfg(feature = "telemetry")]
#[test]
fn axt_proof_cache_metrics_refresh_on_manifest_rotation() {
    crate::test_alias::ensure();
    let dsid = DataSpaceId::new(27);
    let manifest_root = [0x10; 32];
    let descriptor = single_dataspace_descriptor(dsid);
    let mut current_slot = 9;
    let snapshot = make_policy_snapshot(dsid, manifest_root, current_slot);
    let authority: AccountId = fixture_account("alice");
    let metrics = Arc::new(iroha_telemetry::metrics::Metrics::default());
    let telemetry = StateTelemetry::new(Arc::clone(&metrics), true);
    let mut host = CoreHost::new(authority)
        .with_axt_policy_snapshot(&snapshot)
        .and_then(|host| {
            host.with_axt_timing(iroha_config::parameters::actual::NexusAxt::default())
        })
        .expect("canonical policy snapshot");
    host.set_telemetry(telemetry.clone());
    let mut vm = IVM::new(10_000);
    begin_axt_envelope(&mut host, &mut vm, &descriptor);

    let ds_ptr = store_tlv(&mut vm, PointerType::DataSpaceId, &norito_blob(&dsid));
    vm.set_register(10, ds_ptr);
    let proof = proof_blob_for(dsid, manifest_root, b"telemetry-cache", 30);
    let proof_bytes = norito_blob(&proof);
    let proof_ptr = store_tlv(&mut vm, PointerType::ProofBlob, &proof_bytes);
    vm.set_register(11, proof_ptr);
    assert_eq!(
        host.syscall(ivm::syscalls::SYSCALL_VERIFY_DS_PROOF, &mut vm),
        Ok(CoreHost::axt_verify_gas(proof_bytes.len()))
    );
    let snapshot = telemetry.axt_proof_cache_status_snapshot();
    assert_eq!(snapshot.len(), 1);
    let entry = &snapshot[0];
    assert_eq!(entry.status, AXT_PROOF_CACHE_MISS);
    assert_eq!(entry.verified_slot, current_slot);
    assert_eq!(entry.expiry_slot, Some(30));

    current_slot += 1;
    let rotated_root = [0x22; 32];
    let rotated_snapshot = make_policy_snapshot(dsid, rotated_root, current_slot);
    host.refresh_axt_policy_snapshot(&rotated_snapshot)
        .expect("canonical rotated snapshot");
    let cleared_snapshot = telemetry.axt_proof_cache_status_snapshot();
    assert_eq!(cleared_snapshot.len(), 1);
    let cleared = &cleared_snapshot[0];
    assert_eq!(cleared.status, "cleared");
    assert_eq!(cleared.manifest_root, Some(manifest_root));
    assert_eq!(cleared.verified_slot, 9);

    begin_axt_envelope(&mut host, &mut vm, &descriptor);
    let rotated_proof = proof_blob_for(dsid, rotated_root, b"telemetry-cache-rotated", 40);
    let rotated_proof_bytes = norito_blob(&rotated_proof);
    let proof_ptr = store_tlv(&mut vm, PointerType::ProofBlob, &rotated_proof_bytes);
    vm.set_register(11, proof_ptr);
    vm.set_register(10, ds_ptr);
    assert_eq!(
        host.syscall(ivm::syscalls::SYSCALL_VERIFY_DS_PROOF, &mut vm),
        Ok(CoreHost::axt_verify_gas(rotated_proof_bytes.len()))
    );
    let refreshed_snapshot = telemetry.axt_proof_cache_status_snapshot();
    assert_eq!(refreshed_snapshot.len(), 1);
    let entry = &refreshed_snapshot[0];
    assert_eq!(entry.status, AXT_PROOF_CACHE_MISS);
    assert_eq!(entry.manifest_root, Some(rotated_root));
    assert_eq!(entry.verified_slot, current_slot);
    assert_eq!(entry.expiry_slot, Some(40));

    let metrics_text = metrics.try_to_string().expect("encode metrics");
    assert!(
        metrics_text.contains("iroha_axt_proof_cache_state"),
        "axt cache metric should be exported"
    );
}

#[cfg(feature = "telemetry")]
#[test]
fn axt_handle_reject_hints_exposed_via_telemetry() {
    crate::test_alias::ensure();
    let dsid = DataSpaceId::new(31);
    let manifest_root = [0xCC; 32];
    let descriptor = single_dataspace_descriptor(dsid);
    let binding = axt::compute_binding(&descriptor).expect("binding");
    let mut snapshot = make_policy_snapshot(dsid, manifest_root, 12);
    snapshot.entries[0].policy.min_handle_era = 5;
    snapshot.entries[0].policy.min_sub_nonce = 3;
    snapshot.version = AxtPolicySnapshot::compute_version(&snapshot.entries);
    let authority: AccountId = fixture_account("alice");
    let metrics = Arc::new(iroha_telemetry::metrics::Metrics::default());
    let telemetry = StateTelemetry::new(Arc::clone(&metrics), true);
    let mut host = CoreHost::new(authority.clone())
        .with_axt_policy_snapshot(&snapshot)
        .and_then(|host| {
            host.with_axt_timing(iroha_config::parameters::actual::NexusAxt::default())
        })
        .expect("canonical policy snapshot");
    host.set_telemetry(telemetry.clone());
    let mut vm = IVM::new(10_000);
    begin_axt_envelope(&mut host, &mut vm, &descriptor);

    touch_empty_dataspace(&mut host, &mut vm, dsid);
    let handle = test_asset_handle(
        &authority,
        dsid,
        LaneId::new(1),
        &binding,
        &manifest_root,
        (1, 1, 0xAA, 40),
    );
    let intent = transfer_intent(dsid, &authority, "bob", 5);

    let err = use_asset_handle(&mut host, &mut vm, &handle, &intent)
        .expect_err("handle with stale era must be rejected");
    assert!(matches!(err, VMError::PermissionDenied));

    let hints = telemetry.axt_reject_hints_snapshot();
    assert_eq!(hints.len(), 1);
    let hint = &hints[0];
    assert_eq!(hint.dataspace, dsid);
    assert_eq!(hint.target_lane, LaneId::new(1));
    assert_eq!(hint.next_min_handle_era, 5);
    assert_eq!(hint.next_min_sub_nonce, 3);
    assert_eq!(hint.reason, AxtRejectReason::HandleEra);

    let ctx = host
        .take_axt_reject_for_tests()
        .expect("reject context captured");
    assert_eq!(ctx.reason, AxtRejectReason::HandleEra);
    assert_eq!(ctx.dataspace, Some(dsid));
    assert_eq!(ctx.lane, Some(LaneId::new(1)));
    assert_eq!(
        ctx.snapshot_version,
        Some(AxtPolicySnapshot::compute_version(&snapshot.entries))
    );
    assert_eq!(ctx.next_min_handle_era, Some(5));
    assert_eq!(ctx.next_min_sub_nonce, Some(3));
}

#[test]
fn axt_reject_context_refreshes_minima_after_policy_update() {
    crate::test_alias::ensure();
    let dsid = DataSpaceId::new(37);
    let manifest_root = [0xDD; 32];
    let descriptor = single_dataspace_descriptor(dsid);
    let binding = axt::compute_binding(&descriptor).expect("binding");
    let mut snapshot = make_policy_snapshot(dsid, manifest_root, 12);
    snapshot.entries[0].policy.min_handle_era = 5;
    snapshot.entries[0].policy.min_sub_nonce = 2;
    snapshot.version = AxtPolicySnapshot::compute_version(&snapshot.entries);
    let authority: AccountId = fixture_account("alice");
    let mut host = CoreHost::new(authority.clone())
        .with_axt_policy_snapshot(&snapshot)
        .and_then(|host| {
            host.with_axt_timing(iroha_config::parameters::actual::NexusAxt::default())
        })
        .expect("canonical policy snapshot");

    let intent = transfer_intent(dsid, &authority, "bob", 5);
    let failing_handle = test_asset_handle(
        &authority,
        dsid,
        LaneId::new(1),
        &binding,
        &manifest_root,
        (1, 1, 0xAA, 40),
    );

    let mut vm = IVM::new(10_000);
    begin_axt_envelope(&mut host, &mut vm, &descriptor);
    touch_empty_dataspace(&mut host, &mut vm, dsid);
    use_asset_handle(&mut host, &mut vm, &failing_handle, &intent)
        .expect_err("stale handle must be rejected");
    let ctx = host
        .take_axt_reject_for_tests()
        .expect("reject context captured");
    assert_eq!(ctx.next_min_handle_era, Some(5));
    assert_eq!(ctx.next_min_sub_nonce, Some(2));
    assert_eq!(ctx.snapshot_version, Some(snapshot.version));

    let mut refreshed = snapshot.clone();
    refreshed.entries[0].policy.min_handle_era = 9;
    refreshed.entries[0].policy.min_sub_nonce = 4;
    refreshed.version = AxtPolicySnapshot::compute_version(&refreshed.entries);
    host.refresh_axt_policy_snapshot(&refreshed)
        .expect("canonical refreshed snapshot");

    let mut vm = IVM::new(10_000);
    begin_axt_envelope(&mut host, &mut vm, &descriptor);
    touch_empty_dataspace(&mut host, &mut vm, dsid);
    use_asset_handle(&mut host, &mut vm, &failing_handle, &intent)
        .expect_err("stale handle must still be rejected");
    let refreshed_ctx = host
        .take_axt_reject_for_tests()
        .expect("refreshed reject context captured");
    assert_eq!(refreshed_ctx.next_min_handle_era, Some(9));
    assert_eq!(refreshed_ctx.next_min_sub_nonce, Some(4));
    assert_eq!(refreshed_ctx.snapshot_version, Some(refreshed.version));
}

#[test]
fn axt_verify_ds_proof_rejects_expired_and_supports_clear() {
    crate::test_alias::ensure();
    let dsid = DataSpaceId::new(11);
    let manifest_root = [0x33; 32];
    let (_, mut host, mut vm) = begin_policy_axt(dsid, manifest_root, 12);

    let ds_ptr = store_tlv(&mut vm, PointerType::DataSpaceId, &norito_blob(&dsid));
    vm.set_register(10, ds_ptr);

    let expired_proof = proof_blob_for(dsid, manifest_root, b"expired-proof", 10);
    let proof_ptr = store_tlv(
        &mut vm,
        PointerType::ProofBlob,
        &norito_blob(&expired_proof),
    );
    vm.set_register(11, proof_ptr);
    assert!(
        matches!(
            host.syscall(ivm::syscalls::SYSCALL_VERIFY_DS_PROOF, &mut vm),
            Err(VMError::PermissionDenied)
        ),
        "expired proof must be rejected"
    );
    assert!(host.axt_proof_cache.is_empty());

    let live_proof = proof_blob_for(dsid, manifest_root, b"live-proof", 50);
    let live_proof_bytes = norito_blob(&live_proof);
    let proof_ptr = store_tlv(&mut vm, PointerType::ProofBlob, &live_proof_bytes);
    vm.set_register(11, proof_ptr);
    assert_eq!(
        host.syscall(ivm::syscalls::SYSCALL_VERIFY_DS_PROOF, &mut vm),
        Ok(CoreHost::axt_verify_gas(live_proof_bytes.len()))
    );
    assert!(host.axt_proof_cache.contains_key(&dsid));

    vm.set_register(11, 0);
    assert_eq!(
        host.syscall(ivm::syscalls::SYSCALL_VERIFY_DS_PROOF, &mut vm),
        Ok(CoreHost::axt_verify_gas(0)),
        "proof clear should drop cache entry"
    );
    assert!(host.axt_proof_cache.is_empty());
}

#[test]
fn axt_proof_cache_reused_across_envelopes_in_same_slot() {
    crate::test_alias::ensure();
    let dsid = DataSpaceId::new(12);
    let manifest_root = [0x44; 32];
    let snapshot = make_policy_snapshot(dsid, manifest_root, 20);
    let authority: AccountId = fixture_account("alice");
    let mut host = CoreHost::new(authority)
        .with_axt_policy_snapshot(&snapshot)
        .expect("canonical policy snapshot");
    let digest: [u8; 32] = Hash::new(manifest_root).into();

    host.cache_proof_entry(
        dsid,
        digest,
        Some(50),
        Some(20),
        Some(manifest_root),
        true,
        AXT_PROOF_CACHE_MISS,
    );
    assert_eq!(host.axt_proof_cache_slot, Some(20));

    host.reset_axt_proof_cache_for_slot(Some(20));
    assert!(
        host.axt_proof_cache.contains_key(&dsid),
        "cache should persist across envelopes within the same slot"
    );
    host.reset_axt_proof_cache_for_slot(Some(20));
    assert_eq!(host.axt_proof_cache_slot, Some(20));
    assert!(host.axt_proof_cache.contains_key(&dsid));
}

#[test]
fn axt_timing_change_without_snapshot_clears_defensive_cache_state() {
    crate::test_alias::ensure();
    let dsid = DataSpaceId::new(22);
    let descriptor = single_dataspace_descriptor(dsid);
    let binding = axt::compute_binding(&descriptor).expect("axt binding");
    let authority: AccountId = fixture_account("alice");
    let mut host = CoreHost::new(authority);
    host.axt_state = Some(Arc::new(axt::HostAxtState::new(descriptor, binding)));
    host.cache_proof_entry(
        dsid,
        [0x22; 32],
        Some(30),
        Some(20),
        Some([0x44; 32]),
        true,
        AXT_PROOF_CACHE_MISS,
    );
    assert!(host.axt_policy_snapshot.is_none());
    assert_eq!(host.axt_proof_cache_slot, Some(20));

    let timing = iroha_config::parameters::actual::NexusAxt {
        max_clock_skew_ms: host.axt_timing.max_clock_skew_ms.saturating_add(1),
        ..host.axt_timing
    };
    host.set_axt_timing(timing)
        .expect("timing without a snapshot is valid");

    assert!(host.axt_state.is_none());
    assert!(host.axt_proof_cache.is_empty());
    assert!(host.axt_proof_cache_slot.is_none());
}

#[test]
fn rejected_axt_timing_change_is_fully_non_mutating() {
    crate::test_alias::ensure();
    let dsid = DataSpaceId::new(23);
    let mut snapshot = make_policy_snapshot(dsid, [0x23; 32], 20);
    let expected_version = snapshot.version;
    snapshot.version = expected_version.wrapping_add(1);
    let advertised_version = snapshot.version;
    let descriptor = single_dataspace_descriptor(dsid);
    let binding = axt::compute_binding(&descriptor).expect("axt binding");
    let authority: AccountId = fixture_account("alice");
    let mut host = CoreHost::new(authority);
    host.axt_policy_snapshot = Some(snapshot);
    host.axt_state = Some(Arc::new(axt::HostAxtState::new(descriptor, binding)));
    host.cache_proof_entry(
        dsid,
        [0x23; 32],
        Some(30),
        Some(20),
        Some([0x23; 32]),
        true,
        AXT_PROOF_CACHE_MISS,
    );
    let timing_before = host.axt_timing;
    let state_before = Arc::clone(host.axt_state.as_ref().expect("active AXT envelope"));
    let cache_before = Arc::clone(&host.axt_proof_cache);
    let slot_before = host.axt_proof_cache_slot;
    let replacement = iroha_config::parameters::actual::NexusAxt {
        max_clock_skew_ms: timing_before.max_clock_skew_ms.saturating_add(1),
        ..timing_before
    };

    assert!(matches!(
        host.set_axt_timing(replacement),
        Err(AxtPolicySnapshotValidationError::VersionMismatch {
            expected,
            actual,
        }) if expected == expected_version && actual == advertised_version
    ));
    assert_eq!(host.axt_timing, timing_before);
    assert!(Arc::ptr_eq(
        host.axt_state.as_ref().expect("active envelope preserved"),
        &state_before
    ));
    assert!(Arc::ptr_eq(&host.axt_proof_cache, &cache_before));
    assert_eq!(host.axt_proof_cache_slot, slot_before);
}

#[test]
fn axt_proof_cache_snapshot_exposes_entries() {
    crate::test_alias::ensure();
    let dsid = DataSpaceId::new(21);
    let manifest_root = [0x77; 32];
    let snapshot = make_policy_snapshot(dsid, manifest_root, 15);
    let authority: AccountId = fixture_account("alice");
    let mut host = CoreHost::new(authority)
        .with_axt_policy_snapshot(&snapshot)
        .expect("canonical policy snapshot");
    let descriptor = single_dataspace_descriptor(dsid);
    let binding = axt::compute_binding(&descriptor).expect("axt binding");
    host.axt_state = Some(Arc::new(axt::HostAxtState::new(descriptor, binding)));

    let proof = proof_blob_for(dsid, manifest_root, b"cache-snapshot", 30);
    let policy = host.policy_entry_for(dsid).expect("policy entry");
    assert_eq!(host.validate_axt_proof(dsid, &proof, policy), Ok(()));

    let snapshot = host.axt_proof_cache_snapshot();
    assert_eq!(snapshot.len(), 1);
    let entry = &snapshot[0];
    assert_eq!(entry.dsid, dsid);
    assert_eq!(entry.manifest_root, Some(manifest_root));
    assert_eq!(entry.expiry_slot, Some(30));
    assert_eq!(entry.verified_slot, 15);
    assert!(entry.valid);
    assert_eq!(entry.status, AXT_PROOF_CACHE_MISS);
}

#[test]
fn axt_proof_cache_evicted_when_slot_changes_between_envelopes() {
    crate::test_alias::ensure();
    let dsid = DataSpaceId::new(13);
    let manifest_root = [0x55; 32];
    let snapshot = make_policy_snapshot(dsid, manifest_root, 30);
    let authority: AccountId = fixture_account("alice");
    let mut host = CoreHost::new(authority)
        .with_axt_policy_snapshot(&snapshot)
        .expect("canonical policy snapshot");
    let digest: [u8; 32] = Hash::new(manifest_root).into();

    host.cache_proof_entry(
        dsid,
        digest,
        Some(80),
        Some(30),
        Some(manifest_root),
        true,
        AXT_PROOF_CACHE_MISS,
    );
    assert_eq!(host.axt_proof_cache_slot, Some(30));
    assert!(host.axt_proof_cache.contains_key(&dsid));

    host.reset_axt_proof_cache_for_slot(Some(31));
    assert!(
        host.axt_proof_cache.is_empty(),
        "slot change should clear cached proofs"
    );
    assert_eq!(host.axt_proof_cache_slot, Some(31));
}

#[test]
fn axt_proof_cache_respects_ttl_slots() {
    crate::test_alias::ensure();
    let dsid = DataSpaceId::new(14);
    let manifest_root = [0x66; 32];
    let snapshot = make_policy_snapshot(dsid, manifest_root, 5);
    let timing = iroha_config::parameters::actual::NexusAxt {
        slot_length_ms: nonzero_ext::nonzero!(1_u64),
        max_clock_skew_ms: 0,
        proof_cache_ttl_slots: NonZeroU64::new(2).expect("non-zero ttl"),
        replay_retention_slots: NonZeroU64::new(
            iroha_config::parameters::defaults::nexus::axt::REPLAY_RETENTION_SLOTS,
        )
        .expect("non-zero replay retention"),
    };
    let authority: AccountId = fixture_account("alice");
    let mut host = CoreHost::new(authority)
        .with_axt_policy_snapshot(&snapshot)
        .and_then(|host| host.with_axt_timing(timing))
        .expect("canonical policy snapshot");
    let digest: [u8; 32] = Hash::new(manifest_root).into();

    host.cache_proof_entry(
        dsid,
        digest,
        Some(10),
        Some(5),
        Some(manifest_root),
        true,
        AXT_PROOF_CACHE_MISS,
    );
    host.reset_axt_proof_cache_for_slot(Some(6));
    assert!(
        host.axt_proof_cache.contains_key(&dsid),
        "cache should survive within the configured TTL window"
    );

    host.reset_axt_proof_cache_for_slot(Some(7));
    assert!(
        host.axt_proof_cache.is_empty(),
        "cache should expire once the TTL window elapses"
    );
}

#[test]
fn hydrate_axt_state_installs_one_consistent_state_snapshot() {
    crate::test_alias::ensure();
    let dsid = DataSpaceId::UNIVERSAL;
    let lane = LaneId::new(0);
    let manifest_root = [0x6A; 32];
    let timing = iroha_config::parameters::actual::NexusAxt {
        slot_length_ms: NonZeroU64::new(7).expect("slot length"),
        max_clock_skew_ms: 3,
        proof_cache_ttl_slots: NonZeroU64::new(2).expect("proof cache ttl"),
        replay_retention_slots: NonZeroU64::new(4).expect("replay retention"),
    };
    let mut nexus = iroha_config::parameters::actual::Nexus::default();
    nexus.axt = timing;
    let state =
        State::new_with_nexus_for_testing(World::new(), nexus, LiveQueryStore::start_test());
    let leader = crate::state::checked_keypair_with_algorithm(Algorithm::BlsNormal);
    let committed =
        crate::block::ValidBlock::new_dummy_and_modify_header(leader.private_key(), |header| {
            header.set_height(nonzero_ext::nonzero!(1_u64));
            header.set_prev_block_hash(None);
            header.creation_time_ms = 7;
        })
        .commit_unchecked()
        .unpack(|_| {});
    {
        let mut state_block = state.block(committed.as_ref().header());
        let _events = state_block.apply_without_execution(&committed, Vec::new());
        state_block
            .commit()
            .expect("commit one block to establish AXT slot one");
    }
    state
        .kura()
        .store_block(committed)
        .expect("store AXT slot fixture block");

    let live_key = AxtHandleReplayKey::from_parts([0x11; 32], 1, 1, lane);
    let expired_key = AxtHandleReplayKey::from_parts([0x22; 32], 1, 2, lane);
    let live_record = AxtReplayRecord {
        dataspace: dsid,
        used_slot: 1,
        retain_until_slot: 9,
    };
    let expired_record = AxtReplayRecord {
        dataspace: dsid,
        used_slot: 0,
        retain_until_slot: 0,
    };
    {
        let mut world = state.world.block();
        world.axt_policies.insert(
            dsid,
            AxtPolicyEntry {
                manifest_root,
                target_lane: lane,
                min_handle_era: 3,
                min_sub_nonce: 5,
                current_slot: u64::MAX,
            },
        );
        world.axt_replay_ledger.insert(live_key, live_record);
        world.axt_replay_ledger.insert(expired_key, expired_record);
        world.commit();
    }
    let view = state.view();
    assert_eq!(
        view.world().axt_replay_ledger().get(&expired_key),
        Some(&expired_record),
        "the source view must retain the expired control so host-side filtering is tested"
    );
    let expected_snapshot = view.axt_policy_snapshot();
    assert_eq!(expected_snapshot.entries.len(), 1);
    assert_eq!(expected_snapshot.entries[0].policy.current_slot, 1);

    let authority: AccountId = fixture_account("alice");
    let (descriptor, binding) = axt::AxtDescriptor::builder()
        .dataspace(dsid)
        .build_with_binding()
        .expect("active AXT descriptor");
    let mut host = CoreHost::new(authority);
    host.axt_state = Some(Arc::new(axt::HostAxtState::new(descriptor, binding)));
    host.cache_proof_entry(
        dsid,
        Hash::new(b"stale proof cache").into(),
        Some(20),
        Some(1),
        Some(manifest_root),
        true,
        AXT_PROOF_CACHE_HIT,
    );
    assert!(!host.axt_proof_cache.is_empty());

    host.hydrate_axt_state(&view)
        .expect("hydrate canonical AXT state");

    assert_eq!(host.axt_timing, timing);
    assert_eq!(host.axt_policy_snapshot.as_ref(), Some(&expected_snapshot));
    assert_eq!(
        host.current_axt_policy_version(),
        Some(expected_snapshot.version)
    );
    assert_eq!(host.axt_replay_ledger.get(&live_key), Some(&live_record));
    assert!(!host.axt_replay_ledger.contains_key(&expired_key));
    assert!(
        host.axt_state.is_none(),
        "hydration must abort an active envelope"
    );
    assert!(
        host.axt_proof_cache.is_empty(),
        "hydration must clear proofs admitted under the prior snapshot"
    );
    assert_eq!(
        host.axt_proof_cache_slot,
        Some(1),
        "the cleared cache must be rebound to the installed policy slot"
    );
}

#[test]
fn axt_replay_ledger_from_state_rejects_reuse() {
    crate::test_alias::ensure();
    let dsid = DataSpaceId::new(21);
    let lane = LaneId::new(2);
    let manifest_root = [0x99; 32];
    let binding_bytes = [0xAB; 32];
    let binding = AxtBinding::new(binding_bytes);
    let policy = AxtPolicyEntry {
        manifest_root,
        target_lane: lane,
        min_handle_era: 2,
        min_sub_nonce: 3,
        current_slot: 10,
    };
    let replay_key = AxtHandleReplayKey {
        binding,
        handle_era: 2,
        sub_nonce: 5,
        target_lane: lane,
    };
    let replay_entry = AxtReplayRecord {
        dataspace: dsid,
        used_slot: 5,
        retain_until_slot: 50,
    };

    let world = World::new();
    {
        let mut block = world.block();
        block.axt_policies.insert(dsid, policy);
        block.axt_replay_ledger.insert(replay_key, replay_entry);
        block.commit();
    }
    let kura = Kura::blank_kura_for_testing();
    let query = LiveQueryStore::start_test();
    let state = State::new_for_testing(world, kura, query);
    let authority: AccountId = fixture_account("alice");
    let snapshot = test_policy_snapshot(dsid, policy);
    let host = CoreHost::from_state(authority.clone(), &state).expect("canonical state snapshots");
    let mut host = host
        .with_axt_policy_snapshot(&snapshot)
        .expect("canonical policy snapshot");

    let handle = test_asset_handle(
        &authority,
        dsid,
        lane,
        binding.as_bytes(),
        &manifest_root,
        (2, 5, 0, 60),
    );
    let usage = handle_usage(handle, transfer_intent(dsid, &authority, "bob", 5), 5);

    let err = host
        .enforce_axt_policy(&usage)
        .expect_err("replay guard must reject reused handle");
    assert_eq!(err, VMError::PermissionDenied);
    let ctx = host
        .take_axt_reject_for_tests()
        .expect("reject context recorded");
    assert_eq!(ctx.reason, AxtRejectReason::ReplayCache);
}

#[test]
fn axt_replay_ledger_records_retention_floor() {
    crate::test_alias::ensure();
    let dsid = DataSpaceId::new(23);
    let lane = LaneId::new(1);
    let manifest_root = [0x44; 32];
    let current_slot = 10;
    let retention_slots = 10;
    let timing = iroha_config::parameters::actual::NexusAxt {
        slot_length_ms: NonZeroU64::new(1).expect("slot length"),
        max_clock_skew_ms: 0,
        proof_cache_ttl_slots: NonZeroU64::new(1).expect("ttl slots"),
        replay_retention_slots: NonZeroU64::new(retention_slots)
            .expect("non-zero retention window"),
    };
    let snapshot = make_policy_snapshot(dsid, manifest_root, current_slot);
    let authority: AccountId = fixture_account("alice");
    let mut host = CoreHost::new(authority.clone())
        .with_axt_policy_snapshot(&snapshot)
        .and_then(|host| host.with_axt_timing(timing))
        .expect("canonical policy snapshot");

    let binding = AxtBinding::new([0xAB; 32]);
    let handle = test_asset_handle(
        &authority,
        dsid,
        lane,
        binding.as_bytes(),
        &manifest_root,
        (1, 1, 0, current_slot + 2),
    );
    let usage = handle_usage(handle, transfer_intent(dsid, &authority, "bob", 5), 5);

    host.enforce_axt_policy(&usage)
        .expect("policy should accept handle");
    let key = AxtHandleReplayKey {
        binding,
        handle_era: 1,
        sub_nonce: 1,
        target_lane: lane,
    };
    let entry = host
        .axt_replay_ledger
        .get(&key)
        .copied()
        .expect("replay entry recorded");
    let retention_cap = current_slot.saturating_add(retention_slots);
    assert_eq!(entry.retain_until_slot, retention_cap);
}

#[test]
fn axt_replay_ledger_rejects_reuse_with_short_retain_until_slot() {
    crate::test_alias::ensure();
    let dsid = DataSpaceId::new(24);
    let lane = LaneId::new(1);
    let manifest_root = [0x33; 32];
    let current_slot = 5;
    let retention_slots = 10;
    let timing = iroha_config::parameters::actual::NexusAxt {
        slot_length_ms: NonZeroU64::new(1).expect("slot length"),
        max_clock_skew_ms: 0,
        proof_cache_ttl_slots: NonZeroU64::new(1).expect("ttl slots"),
        replay_retention_slots: NonZeroU64::new(retention_slots)
            .expect("non-zero retention window"),
    };
    let snapshot = make_policy_snapshot(dsid, manifest_root, current_slot);
    let authority: AccountId = fixture_account("alice");
    let mut host = CoreHost::new(authority.clone())
        .with_axt_policy_snapshot(&snapshot)
        .and_then(|host| host.with_axt_timing(timing))
        .expect("canonical policy snapshot");

    let binding_bytes = [0xCD; 32];
    let replay_key = AxtHandleReplayKey {
        binding: AxtBinding::new(binding_bytes),
        handle_era: 1,
        sub_nonce: 1,
        target_lane: lane,
    };
    Arc::make_mut(&mut host.axt_replay_ledger).insert(
        replay_key,
        AxtReplayRecord {
            dataspace: dsid,
            used_slot: 1,
            retain_until_slot: 2,
        },
    );

    let handle = test_asset_handle(
        &authority,
        dsid,
        lane,
        &binding_bytes,
        &manifest_root,
        (1, 1, 0, current_slot + 20),
    );
    let usage = handle_usage(handle, transfer_intent(dsid, &authority, "bob", 5), 5);

    let err = host
        .enforce_axt_policy(&usage)
        .expect_err("replay should be rejected within retention window");
    assert_eq!(err, VMError::PermissionDenied);
    let ctx = host
        .take_axt_reject_for_tests()
        .expect("reject context recorded");
    assert_eq!(ctx.reason, AxtRejectReason::ReplayCache);
}

#[test]
fn axt_replay_ledger_prunes_stale_entries_on_hydrate() {
    crate::test_alias::ensure();
    let dsid = DataSpaceId::new(22);
    let lane = LaneId::new(3);
    let manifest_root = [0x77; 32];
    let binding_bytes = [0xBC; 32];
    let binding = AxtBinding::new(binding_bytes);
    let policy = AxtPolicyEntry {
        manifest_root,
        target_lane: lane,
        min_handle_era: 1,
        min_sub_nonce: 1,
        current_slot: 2,
    };
    let stale_entry = AxtReplayRecord {
        dataspace: dsid,
        used_slot: 0,
        retain_until_slot: 0,
    };
    let world = World::new();
    {
        let mut block = world.block();
        block.axt_policies.insert(dsid, policy);
        block.axt_replay_ledger.insert(
            AxtHandleReplayKey {
                binding,
                handle_era: 1,
                sub_nonce: 1,
                target_lane: lane,
            },
            stale_entry,
        );
        block.commit();
    }
    let kura = Kura::blank_kura_for_testing();
    let query = LiveQueryStore::start_test();
    let mut state = State::new_for_testing(world, kura, query);
    let retention_slots = {
        state.nexus.get_mut().axt.replay_retention_slots =
            NonZeroU64::new(1).expect("non-zero retention window");
        state.nexus.get_mut().axt.replay_retention_slots.get()
    };
    state.prune_axt_replay_ledger_for_tests(retention_slots, retention_slots);
    let authority: AccountId = fixture_account("alice");
    let snapshot = test_policy_snapshot(dsid, policy);
    let host = CoreHost::from_state(authority.clone(), &state).expect("canonical state snapshots");
    let mut host = host
        .with_axt_policy_snapshot(&snapshot)
        .expect("canonical policy snapshot");

    let handle = test_asset_handle(
        &authority,
        dsid,
        lane,
        binding.as_bytes(),
        &manifest_root,
        (1, 1, 0, 10),
    );
    let usage = handle_usage(handle, transfer_intent(dsid, &authority, "charlie", 3), 3);

    assert_eq!(
        host.enforce_axt_policy(&usage),
        Ok(()),
        "stale replay entries should be pruned on hydrate"
    );
    assert!(
        host.take_axt_reject_for_tests().is_none(),
        "no reject context should be recorded for pruned entries"
    );
}

#[test]
fn register_contract_manifest_syscall_queues_instruction() {
    let mut vm = ivm::IVM::new(1_000);
    let kp = checked_keypair();
    let authority = AccountId::of(kp.public_key().clone());
    let mut host = local_contract_host(authority);

    let code_hash = IrohaHash::new(b"contract-code");
    let abi_hash = IrohaHash::new(b"contract-abi");
    let request = scode::RegisterSmartContractCode {
        manifest: ContractManifest {
            seiyaku_name: None,
            code_hash: Some(code_hash),
            abi_hash: Some(abi_hash),
            compiler_fingerprint: None,
            features_bitmap: None,
            access_set_hints: None,
            entrypoints: None,
            states: None,
            kotoba: None,
            error_codes: None,
            provenance: None,
        }
        .signed(&kp),
    };
    let payload = norito::to_bytes(&request).expect("encode request to Norito");
    let decoded: scode::RegisterSmartContractCode =
        norito::decode_from_bytes(&payload).expect("decode ok");
    assert_eq!(
        decoded.manifest, request.manifest,
        "roundtrip manifest must match"
    );
    let tlv = make_tlv(PointerType::NoritoBytes as u16, &payload);
    vm.memory.preload_input(0, &tlv).expect("preload tlv");
    vm.set_register(10, ivm::Memory::INPUT_START);

    let expected = InstructionBox::from(request.clone());
    assert_queued(
        &mut host,
        &mut vm,
        ivm_sys::SYSCALL_REGISTER_SMART_CONTRACT_CODE,
        expected,
    );
}

#[test]
fn register_contract_bytes_syscall_queues_instruction() {
    let (mut host, mut vm) = local_contract_host_vm(1_000);

    let code_hash = IrohaHash::new(b"bytecode");
    let request = scode::RegisterSmartContractBytes {
        code_hash,
        code: vec![0xAA, 0xBB, 0xCC],
    };
    let payload = norito::to_bytes(&request).expect("encode request");
    preload_input_tlv(&mut vm, PointerType::NoritoBytes, &payload);

    let expected = InstructionBox::from(request.clone());
    assert_queued(
        &mut host,
        &mut vm,
        ivm_sys::SYSCALL_REGISTER_SMART_CONTRACT_BYTES,
        expected,
    );
}
