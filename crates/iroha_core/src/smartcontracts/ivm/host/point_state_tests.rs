// Included in host::tests so the verifier exercises the real runtime and its fixtures.
#[test]
fn point_state_verifies_a_bound_compiled_contract_and_rejects_partial_runs() {
    use ExpectedPointState::{Get, Payment, Set};

    let authority = fixture_account("alice");
    let state = contract_test_state(&authority);
    let address = install_contract(
        &state,
        &authority,
        r"
seiyaku PointState {
  state int Counter;
  hajimari() { Counter = 0; }
  kotoage fn bump(int amount) authorize(anyone) { Counter = Counter + amount; }
  kotoage fn consume(AssetDefinitionId asset, quantity amount) authorize(anyone) {
    Counter = 9;
    ledger::asset::burn(account: context::authority(), asset_definition: asset, amount: amount);
  }
  kotoage fn cancel() authorize(anyone) -> Result<int, int> {
    Counter = 9;
    return Result::err(1);
  }
}
",
        802,
    );
    let view = state.view();
    let record = crate::smartcontracts::code::fetch_bound_contract_record(&view, &address)
        .unwrap()
        .unwrap();
    let contract =
        crate::ivm_test_support::prepare_declared(Arc::<[u8]>::from(record.code_bytes.clone()))
            .unwrap();
    let prepare = |selector: &str, args: Json| {
        let schema = contract
            .entrypoint_descriptor(selector)
            .unwrap()
            .argument_schema
            .as_ref()
            .unwrap();
        let bytes = ivm_abi::arguments::encode_argument_record_from_json(schema, &args).unwrap();
        ivm::prepare_argument_record_with_gas_limit(schema, Arc::from(bytes), 1_000_000).unwrap()
    };
    let bump = prepare("bump", Json::from(norito::json!({"amount": "2"})));
    let asset =
        AssetDefinitionId::derive_from_components(fixture_domain_id(), "rose".parse().unwrap())
            .canonical_address();
    let consume = prepare(
        "consume",
        Json::from(norito::json!({"asset": asset, "amount": "1"})),
    );
    let digest = hex::encode(Hash::new(address.to_string().as_bytes()).as_ref());
    let key: StatePath = format!("sc/{digest}/Counter").parse().unwrap();
    let host = |selector: &str| {
        let mut host = CoreHost::new(authority.clone());
        host.bind_authorized_deployed_contract_runtime_context(
            &view, &address, None, &contract, selector,
        )
        .map_err(crate::execution_attempt::expect_completed_rejection)
        .unwrap();
        host.set_entrypoint_argument_record(match selector {
            "bump" => Some(bump.clone()),
            "consume" => Some(consume.clone()),
            _ => None,
        });
        host.set_durable_state_snapshot(BTreeMap::from([(
            key.clone(),
            encode_fixture_int_map_key(7),
        )]));
        host
    };
    let get = || Get(key.clone(), Some(encode_fixture_int_map_key(7)));
    let set = || Set(key.clone(), encode_fixture_int_map_key(9));
    let run = |expected| host("bump").verify_point_state(&contract, 1_000_000, expected);
    assert!(run(vec![get(), set()]));
    assert!(!run(vec![get()]));
    assert!(!run(vec![get(), set(), set()]));
    assert!(!run(vec![set(), get()]));
    assert!(!run(vec![Get(key.clone(), None), set()]));
    assert!(!run(vec![
        get(),
        Set(key.clone(), encode_fixture_int_map_key(8))
    ]));
    assert!(!run(vec![
        get(),
        Set("Counter".parse().unwrap(), encode_fixture_int_map_key(9))
    ]));

    let pay = |expected| host("consume").verify_point_state(&contract, 1_000_000, expected);
    assert!(pay(vec![set(), Payment]));
    assert!(!pay(vec![Payment, set()]));
    assert!(!pay(vec![set()]));

    let mut limited = host("bump");
    limited.restrict_output_limits(HostOutputLimits::new(0, u64::MAX));
    assert!(!limited.verify_point_state(&contract, 1_000_000, vec![get()]));
    assert!(!host("bump").verify_point_state(&contract, 1, vec![]));
    assert!(!host("cancel").verify_point_state(&contract, 1_000_000, vec![set()]));
    let mut mismatch = host("bump");
    mismatch
        .current_entrypoint_authorization
        .as_mut()
        .unwrap()
        .code_hash = Hash::new(b"another artifact");
    assert!(!mismatch.verify_point_state(&contract, 1_000_000, vec![get(), set()]));
}

#[test]
fn point_state_distinguishes_absence_tombstones_and_present_empty_values() {
    use ExpectedPointState::{Delete, Get, Has, Len, Set};
    let key: StatePath = "Counter".parse().unwrap();
    let mut host = local_contract_host(fixture_account("alice"));
    host.point_state = Some(Box::new(point_state::Comparison::new(vec![
        Get(key.clone(), None),
        Set(key.clone(), vec![]),
        Has(key.clone(), true),
        Len(key.clone(), Some(0)),
        Get(key.clone(), Some(vec![])),
        Delete(key.clone()),
        Has(key.clone(), false),
        Len(key.clone(), None),
        Get(key.clone(), None),
    ])));
    let mut vm = IVM::new(1_000_000);
    let path = store_state_path_tlv(&mut vm, &key);
    let empty = store_tlv(&mut vm, PointerType::NoritoBytes, &[]);
    for syscall in [
        ivm_sys::SYSCALL_STATE_GET,
        ivm_sys::SYSCALL_STATE_SET,
        ivm_sys::SYSCALL_STATE_HAS,
        ivm_sys::SYSCALL_STATE_LEN,
        ivm_sys::SYSCALL_STATE_GET,
        ivm_sys::SYSCALL_STATE_DEL,
        ivm_sys::SYSCALL_STATE_HAS,
        ivm_sys::SYSCALL_STATE_LEN,
        ivm_sys::SYSCALL_STATE_GET,
    ] {
        vm.set_register(10, path);
        vm.set_register(11, empty);
        host.syscall(syscall, &mut vm).unwrap();
    }
    assert!(host.point_state.as_deref().unwrap().complete());
    assert_eq!(host.durable_state_overlay.get(&key), Some(&None));
}

#[test]
fn point_state_rejects_enumeration_and_nested_rollback_even_after_a_match() {
    // SCAN requires the map declaration even when the collection is empty.
    let program = kotodama_lang::compiler::Compiler::new()
        .compile_source("seiyaku Scan { state StateMap<int, int> Values; view fn main() authorize(anyone) -> int { return 0; } }")
        .unwrap();
    for syscall in [
        ivm_sys::SYSCALL_STATE_SCAN,
        ivm_sys::SYSCALL_STATE_COUNT,
        ivm_sys::SYSCALL_TRANSFER_V1_BATCH_BEGIN,
    ] {
        let mut host = local_contract_host(fixture_account("alice"));
        host.point_state = Some(Box::new(point_state::Comparison::new(vec![])));
        let mut vm = IVM::new(u64::MAX);
        vm.load_program_for_profile(
            &program,
            crate::ivm_test_support::declared_profile(&program),
        )
        .unwrap();
        let path = store_state_path_tlv(&mut vm, &"Values");
        vm.set_register(10, path);
        vm.set_register(12, ivm_sys::STATE_SCAN_MAX_ITEMS_V1);
        host.syscall(syscall, &mut vm)
            .unwrap_or_else(|error| panic!("expected syscall {syscall} to succeed: {error}"));
        assert!(!host.point_state.as_deref().unwrap().complete());
    }
    for outcome in [
        NestedContractCallOutcome::Rollback,
        NestedContractCallOutcome::RollbackPreservingReads,
    ] {
        let mut host = local_contract_host(fixture_account("alice"));
        host.point_state = Some(Box::new(point_state::Comparison::new(vec![])));
        let snapshot = host.snapshot_nested_contract_call();
        host.finish_nested_contract_call(snapshot, outcome).unwrap();
        assert!(!host.point_state.as_deref().unwrap().complete());
    }
}

#[test]
fn point_state_marks_only_admitted_principal_asset_instructions_in_order() {
    use ExpectedPointState::{Get, Payment};
    let authority = fixture_account("alice");
    let domain = fixture_domain_id();
    let definition =
        AssetDefinitionId::derive_from_components(domain.clone(), "issued".parse().unwrap());
    let id = AssetId::of(definition.clone(), authority.clone());
    let register = InstructionBox::from(Register::asset_definition(AssetDefinition::numeric(
        definition,
        "issued".to_owned(),
        AssetBalancePolicy::Global,
        Some(domain),
    )));
    let mint = InstructionBox::from(MintBox::from(Mint::asset_quantity(3_u32, id.clone())));
    let transfer = InstructionBox::from(TransferBox::from(Transfer::asset_quantity(
        id.clone(),
        1_u32,
        fixture_account("bob"),
    )));
    let burn = InstructionBox::from(BurnBox::from(Burn::asset_quantity(1_u32, id)));
    let key: StatePath = "Counter".parse().unwrap();
    let mut host = local_contract_host(authority.clone());
    host.point_state = Some(Box::new(point_state::Comparison::new(vec![
        Payment,
        Get(key.clone(), None),
        Payment,
        Payment,
        Payment,
    ])));
    host.queue_instruction(register.clone()).unwrap();
    let mut vm = IVM::new(1_000_000);
    let path = store_state_path_tlv(&mut vm, &key);
    vm.set_register(10, path);
    host.syscall(ivm_sys::SYSCALL_STATE_GET, &mut vm).unwrap();
    let snapshot = host.snapshot_nested_contract_call();
    host.queue_instruction(mint).unwrap();
    host.queue_instruction(transfer).unwrap();
    host.finish_nested_contract_call(snapshot, NestedContractCallOutcome::Commit)
        .unwrap();
    host.queue_instruction(burn).unwrap();
    assert!(host.point_state.as_deref().unwrap().complete());
    assert_eq!(host.queued.len(), 4);

    let mut limited = local_contract_host(authority);
    limited.restrict_output_limits(HostOutputLimits::new(0, u64::MAX));
    limited.point_state = Some(Box::new(point_state::Comparison::new(vec![Payment])));
    limited.queue_instruction(register).unwrap();
    assert!(limited.ensure_output_budget().is_err());
    assert!(!limited.point_state.as_deref().unwrap().complete());
}
