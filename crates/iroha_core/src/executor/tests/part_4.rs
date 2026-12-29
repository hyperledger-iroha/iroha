#[test]
fn identityless_raw_and_proved_dispatch_reject_before_argument_decode_or_proof_work() {
    let program =
        ivm::KotodamaCompiler::new_with_options(ivm::kotodama::compiler::CompilerOptions {
            force_zk: true,
            max_cycles: 10_000,
            ..ivm::kotodama::compiler::CompilerOptions::default()
        })
        .compile_source(
            r#"
seiyaku IdentityRequired {
  view fn write(int value) -> int {
    return value;
  }
}
"#,
        )
        .expect("compile identity-required raw contract");
    let chain_id = ChainId::from("identity-required-direct");
    let authority = ALICE_ID.clone();
    let state = alice_domain_state_with_chain(chain_id.clone());
    let mut metadata = Metadata::default();
    metadata.insert(
        "contract_entrypoint".parse().expect("entrypoint key"),
        Json::new("write"),
    );
    metadata.insert(
        "contract_payload".parse().expect("payload key"),
        Json::from(norito::json!({ "value": "7" })),
    );
    let bytecode = IvmBytecode::from_compiled(program);
    let raw = TransactionBuilder::new(
        chain_id.clone(),
        authority.clone(),
        iroha_data_model::transaction::FeePaymentIntent::authority(
            Vec::new(),
            core::num::NonZeroU64::new(1_000_000),
        ),
    )
    .with_metadata(metadata.clone())
    .with_executable(Executable::Ivm(bytecode.clone()))
    .sign(ALICE_KEYPAIR.private_key());
    let proved = TransactionBuilder::new(
        chain_id,
        authority.clone(),
        iroha_data_model::transaction::FeePaymentIntent::authority(
            Vec::new(),
            core::num::NonZeroU64::new(1_000_000),
        ),
    )
    .with_metadata(metadata)
    .with_executable(Executable::IvmProved(
        iroha_data_model::transaction::IvmProved {
            bytecode,
            overlay: Vec::<InstructionBox>::new().into(),
            events_commitment: Hash::new(b"identityless-events"),
            gas_policy_commitment: Hash::new(b"identityless-gas"),
        },
    ))
    .sign(ALICE_KEYPAIR.private_key());
    let initial_durable_state = {
        let view = state.view();
        view.world()
            .smart_contract_state()
            .iter()
            .map(|(key, value)| (key.clone(), value.clone()))
            .collect::<Vec<_>>()
    };

    for (label, transaction) in [("raw", raw), ("proved", proved)] {
        let mut block = state.block(BlockHeader::new(nonzero!(1_u64), None, None, None, 0, 0));
        let mut state_tx = block.transaction();
        let mut ivm_cache = IvmCache::new();
        ivm::reset_argument_record_decode_count();
        let error = super::Executor::Initial
            .execute_transaction(&mut state_tx, &authority, transaction, &mut ivm_cache)
            .expect_err("identity-less raw contract dispatch must fail closed");
        assert!(
            error
                .to_string()
                .contains("requires a live contract_address or contract_alias"),
            "unexpected identity-less {label} dispatch error: {error}"
        );
        assert_eq!(
            ivm::argument_record_decode_count(),
            0,
            "identity-less {label} dispatch must not decode its argument record"
        );
        let observed_durable_state = state_tx
            .world
            .smart_contract_state
            .iter()
            .map(|(key, value)| (key.clone(), value.clone()))
            .collect::<Vec<_>>();
        assert_eq!(
            observed_durable_state, initial_durable_state,
            "identity-less {label} dispatch must not change durable state"
        );
    }
}

fn contract_permission_context(
    contract_address: ContractAddress,
    entrypoint: &str,
) -> ContractCallExecutionContext {
    ContractCallExecutionContext {
        contract_subject: Some(contract_address.subject_id()),
        contract_address: Some(contract_address),
        contract_alias: None,
        entrypoint: Some(entrypoint.to_owned()),
        entrypoint_pc: Some(0),
        entrypoint_permission: Some("CanInvokeContractEntrypoint".to_owned()),
        args: Json::new(()),
        argument_record: None,
    }
}

#[test]
fn contract_invocation_rejects_a_live_code_rebind() {
    let contract_address = mainnet_contract_address(&ALICE_ID, 77);
    let signed_hash = iroha_crypto::Hash::new(b"signed-contract-code");
    let live_hash = iroha_crypto::Hash::new(b"rebound-contract-code");
    let invocation = ContractInvocation {
        contract_address,
        expected_code_hash: signed_hash,
        entrypoint: "run".to_owned(),
        arguments: None,
    };

    let error = ensure_contract_invocation_code_hash(&invocation, live_hash)
        .expect_err("a signed call must not cross a live code rebind");
    assert!(
        matches!(error, ValidationFail::NotPermitted(ref message)
            if message.contains(&signed_hash.to_string())
                && message.contains(&live_hash.to_string())),
        "unexpected binding error: {error}"
    );
}

#[test]
fn contract_dispatch_context_carries_entrypoint_permission() {
    let (program, expected_entrypoint_pc) =
        contract_program_with_entrypoint("admin", Some("ContractAdmin"));
    let mut metadata = Metadata::default();
    metadata.insert(
        Name::from_str("contract_entrypoint").expect("static name"),
        Json::new("admin".to_owned()),
    );

    let metadata_context = parse_contract_call_execution_context(&metadata, &program)
        .expect("parse metadata dispatch")
        .expect("metadata dispatch context");
    assert_eq!(metadata_context.entrypoint.as_deref(), Some("admin"));
    assert_eq!(
        metadata_context.entrypoint_pc(),
        Some(expected_entrypoint_pc)
    );
    assert_eq!(
        metadata_context.entrypoint_permission(),
        Some("ContractAdmin")
    );

    let contract_address = mainnet_contract_address(&ALICE_ID, 1);
    let invocation = ContractInvocation {
        contract_address: contract_address.clone(),
        expected_code_hash: iroha_crypto::Hash::new(b"admin-contract-code"),
        entrypoint: "admin".to_owned(),
        arguments: None,
    };
    let invocation_context = parse_contract_invocation_execution_context(
        &invocation,
        &program,
        None,
        contract_address.subject_id(),
    )
    .expect("parse contract invocation");
    assert_eq!(
        invocation_context.entrypoint_pc(),
        Some(expected_entrypoint_pc)
    );
    assert_eq!(
        invocation_context.entrypoint_permission(),
        Some("ContractAdmin")
    );
}

#[test]
fn nested_contract_dispatch_accepts_view_without_relaxing_top_level_calls() {
    use iroha_data_model::smart_contract::manifest::EntryPointKind;

    let (program, expected_entrypoint_pc) = contract_program_with_entrypoint_kind(
        "configuration",
        EntryPointKind::View,
        Some("CanInspectConfiguration"),
    );
    let prepared =
        ivm::prepare_contract(Arc::<[u8]>::from(program)).expect("prepare nested-view contract");
    let contract_address = mainnet_contract_address(&ALICE_ID, 2);
    let invocation = ContractInvocation {
        contract_address: contract_address.clone(),
        expected_code_hash: iroha_crypto::Hash::new(b"configuration-contract-code"),
        entrypoint: "configuration".to_owned(),
        arguments: None,
    };

    let top_level_err = parse_prepared_contract_invocation_execution_context(
        &invocation,
        &prepared,
        None,
        contract_address.subject_id(),
        u64::MAX,
    )
    .expect_err("top-level transaction dispatch must remain public-only");
    assert!(matches!(
        top_level_err,
        ValidationFail::NotPermitted(message) if message.contains("read-only")
    ));

    let nested = parse_prepared_nested_contract_invocation_execution_context(
        &invocation,
        &prepared,
        None,
        contract_address.subject_id(),
        u64::MAX,
    )
    .expect("nested dispatch should accept a declared view");
    assert_eq!(nested.entrypoint.as_deref(), Some("configuration"));
    assert_eq!(nested.entrypoint_pc(), Some(expected_entrypoint_pc));
    assert_eq!(
        nested.entrypoint_permission(),
        Some("CanInspectConfiguration")
    );

    for (selector, kind) in [
        ("hajimari", EntryPointKind::Hajimari),
        ("始まり", EntryPointKind::Hajimari),
        ("kaizen", EntryPointKind::Kaizen),
        ("改善", EntryPointKind::Kaizen),
    ] {
        let (program, _) = contract_program_with_entrypoint_kind(selector, kind, None);
        let prepared =
            ivm::prepare_contract(Arc::<[u8]>::from(program)).expect("prepare lifecycle contract");
        let invocation = ContractInvocation {
            contract_address: contract_address.clone(),
            expected_code_hash: iroha_crypto::Hash::new(selector.as_bytes()),
            entrypoint: selector.to_owned(),
            arguments: None,
        };
        let error = parse_prepared_nested_contract_invocation_execution_context(
            &invocation,
            &prepared,
            None,
            contract_address.subject_id(),
            u64::MAX,
        )
        .expect_err("nested dispatch must reject lifecycle entrypoints");
        assert!(
            matches!(error, ValidationFail::NotPermitted(ref message) if message.contains("cannot be invoked by a nested call")),
            "unexpected {kind:?} nested-dispatch error: {error}"
        );
    }
}

#[test]
fn prepared_view_resolver_accepts_only_views_and_preserves_exact_permission() {
    use iroha_data_model::smart_contract::manifest::EntryPointKind;

    let (program, expected_pc) = contract_program_with_entrypoint_kind(
        "inspect",
        EntryPointKind::View,
        Some("CanInspectContract"),
    );
    let prepared =
        ivm::prepare_contract(Arc::<[u8]>::from(program)).expect("prepare view contract");
    let (pc, permission, arguments) =
        resolve_prepared_contract_view_entrypoint(&prepared, "inspect")
            .expect("declared view resolves");
    assert_eq!(pc, expected_pc);
    assert_eq!(permission.as_deref(), Some("CanInspectContract"));
    assert!(arguments.is_none());
    assert!(
        resolve_prepared_contract_entrypoint(&prepared, "inspect").is_err(),
        "transaction resolution must continue to reject read-only views"
    );

    for (selector, kind) in [
        ("write", EntryPointKind::Kotoage),
        ("hajimari", EntryPointKind::Hajimari),
        ("始まり", EntryPointKind::Hajimari),
        ("kaizen", EntryPointKind::Kaizen),
        ("改善", EntryPointKind::Kaizen),
    ] {
        let permission = (kind == EntryPointKind::Kotoage).then_some("CanInvokeContractEntrypoint");
        let (program, _) = contract_program_with_entrypoint_kind(selector, kind, permission);
        let prepared =
            ivm::prepare_contract(Arc::<[u8]>::from(program)).expect("prepare non-view contract");
        let error = resolve_prepared_contract_view_entrypoint(&prepared, selector)
            .expect_err("the view boundary must reject every non-view entrypoint kind");
        assert!(
            matches!(error, ValidationFail::NotPermitted(ref message) if message.contains("not a read-only view")),
            "unexpected {kind:?} view-resolution error: {error}"
        );
    }
}

#[test]
fn prepared_resolvers_reject_private_witness_entrypoints_before_host_execution() {
    use iroha_data_model::smart_contract::manifest::EntryPointKind;

    let transaction_program =
        contract_program_with_private_input_entrypoint("commit", EntryPointKind::Kotoage);
    let transaction_contract = ivm::prepare_contract(Arc::<[u8]>::from(transaction_program))
        .expect("prepare ZK private-input contract");
    for error in [
        resolve_prepared_contract_entrypoint(&transaction_contract, "commit")
            .expect_err("top-level transaction resolver must reject raw private witnesses"),
        resolve_prepared_nested_contract_entrypoint(&transaction_contract, "commit")
            .expect_err("nested resolver must reject raw private witnesses"),
        resolve_prepared_raw_contract_entrypoint(&transaction_contract, "commit")
            .expect_err("raw contract resolver must reject raw private witnesses"),
    ] {
        assert!(
            matches!(error, ValidationFail::NotPermitted(ref message)
                if message.contains("complete proof-carrying invocation statement")
                    && message.contains("Secret<T>")
                    && message.contains("seiyaku declaration")),
            "unexpected private-input admission error: {error}"
        );
    }

    let view_program =
        contract_program_with_private_input_entrypoint("inspect", EntryPointKind::View);
    let view_contract = ivm::prepare_contract(Arc::<[u8]>::from(view_program))
        .expect("prepare ZK private-input view");
    let error = resolve_prepared_contract_view_entrypoint(&view_contract, "inspect")
        .expect_err("view resolver must reject raw private witnesses");
    assert!(
        matches!(error, ValidationFail::NotPermitted(ref message)
            if message.contains("complete proof-carrying invocation statement")
                && message.contains("Secret<T>")
                && message.contains("seiyaku declaration")),
        "unexpected private-input view error: {error}"
    );
}

#[test]
fn raw_contract_dispatch_rejects_lifecycle_entrypoints() {
    use iroha_data_model::smart_contract::manifest::EntryPointKind;

    for (selector, kind) in [
        ("hajimari", EntryPointKind::Hajimari),
        ("kaizen", EntryPointKind::Kaizen),
    ] {
        let (program, _) = contract_program_with_entrypoint_kind(selector, kind, None);
        let mut metadata = Metadata::default();
        metadata.insert(
            Name::from_str("contract_entrypoint").expect("static name"),
            Json::new(selector.to_owned()),
        );

        let error = parse_contract_call_execution_context(&metadata, &program)
            .expect_err("raw transaction dispatch must not invoke lifecycle hooks");
        assert!(
            matches!(error, ValidationFail::NotPermitted(message) if message.contains("top-level deployed ContractCall") && message.contains(selector))
        );
    }
}

#[test]
fn top_level_contract_invocation_uses_branded_lifecycle_permissions() {
    use iroha_data_model::smart_contract::manifest::EntryPointKind;

    let contract_address = universal_contract_address(&ALICE_ID, 44);
    for (selector, kind, expected_permission) in [
        (
            "hajimari",
            EntryPointKind::Hajimari,
            iroha_data_model::smart_contract::CONTRACT_HAJIMARI_PERMISSION_NAME,
        ),
        (
            "kaizen",
            EntryPointKind::Kaizen,
            iroha_data_model::smart_contract::CONTRACT_KAIZEN_PERMISSION_NAME,
        ),
    ] {
        let (program, _) = contract_program_with_entrypoint_kind(selector, kind, None);
        let invocation = ContractInvocation {
            contract_address: contract_address.clone(),
            expected_code_hash: iroha_crypto::Hash::new(selector.as_bytes()),
            entrypoint: selector.to_owned(),
            arguments: None,
        };
        let context = parse_contract_invocation_execution_context(
            &invocation,
            &program,
            None,
            contract_address.subject_id(),
        )
        .expect("top-level lifecycle invocation resolves");
        assert_eq!(
            context.entrypoint_permission(),
            Some(expected_permission),
            "{selector} must use its runtime-defined branded lifecycle permission"
        );
    }
}

#[test]
fn contract_transaction_dispatch_rejects_view_entrypoints() {
    use iroha_data_model::smart_contract::manifest::EntryPointKind;

    let (program, _) = contract_program_with_entrypoint_kind("inspect", EntryPointKind::View, None);
    let mut metadata = Metadata::default();
    metadata.insert(
        Name::from_str("contract_entrypoint").expect("static name"),
        Json::new("inspect".to_owned()),
    );

    let err = parse_contract_call_execution_context(&metadata, &program)
        .expect_err("view transaction dispatch must reject");
    assert!(matches!(
        err,
        ValidationFail::NotPermitted(message)
            if message.contains("read-only")
    ));
}

#[test]
fn contract_dispatch_context_rejects_implicit_main_for_self_describing_artifact() {
    let (program, _) = contract_program_with_entrypoint("main", Some("ContractAdmin"));
    let metadata = Metadata::default();

    let err = parse_contract_call_execution_context(&metadata, &program)
        .expect_err("implicit main dispatch must reject");
    assert!(matches!(
        err,
        ValidationFail::NotPermitted(message)
            if message.contains("require explicit contract_entrypoint")
    ));
}

#[test]
fn contract_dispatch_context_keeps_generic_raw_ivm_without_selector_unclassified() {
    let metadata = Metadata::default();
    let context = parse_contract_call_execution_context(&metadata, &generate_ok_program())
        .expect("parse generic raw ivm context");

    assert!(context.is_none());
}

#[test]
fn direct_generic_ivm_remains_reachable_and_rejects_contract_metadata() {
    let chain_id = ChainId::from("generic-direct-ivm");
    let authority = ALICE_ID.clone();
    let state = alice_domain_state_with_chain(chain_id.clone());
    let mut program = ivm::ProgramMetadata {
        max_cycles: 100,
        ..ivm::ProgramMetadata::default()
    }
    .encode();
    program.extend_from_slice(&ivm::encoding::wide::encode_halt().to_le_bytes());
    let generic_code_hash = ivm::contract_code_hash(&program);
    let executable = Executable::Ivm(IvmBytecode::from_compiled(program));
    let transaction = |metadata: Metadata| {
        TransactionBuilder::new(
            chain_id.clone(),
            authority.clone(),
            iroha_data_model::transaction::FeePaymentIntent::authority(
                Vec::new(),
                core::num::NonZeroU64::new(1_000_000),
            ),
        )
        .with_metadata(metadata)
        .with_executable(executable.clone())
        .sign(ALICE_KEYPAIR.private_key())
    };
    let generic_metadata = Metadata::default();
    let mut block = state.block(BlockHeader::new(nonzero!(1_u64), None, None, None, 0, 0));
    let mut state_transaction = block.transaction();
    let mut ivm_cache = IvmCache::new();

    super::Executor::Initial
        .execute_transaction(
            &mut state_transaction,
            &authority,
            transaction(generic_metadata.clone()),
            &mut ivm_cache,
        )
        .expect("contract-less generic IVM must execute at pc zero");

    let mut reserved_metadata = generic_metadata;
    reserved_metadata.insert(
        "contract_manifest"
            .parse()
            .expect("contract-manifest metadata key"),
        Json::new("malformed-reserved-value"),
    );
    let error = super::Executor::Initial
        .execute_transaction(
            &mut state_transaction,
            &authority,
            transaction(reserved_metadata),
            &mut ivm_cache,
        )
        .expect_err("generic IVM must not accept contract metadata");
    assert!(
        error.to_string().contains("reserved `contract_manifest`"),
        "unexpected generic-metadata rejection: {error}"
    );

    state_transaction.world.contract_manifests.insert(
        generic_code_hash,
        iroha_data_model::smart_contract::manifest::ContractManifest {
            seiyaku_name: None,
            code_hash: Some(generic_code_hash),
            abi_hash: Some(Hash::prehashed(ivm::syscalls::compute_abi_hash(
                ivm::SyscallPolicy::AbiV1,
            ))),
            compiler_fingerprint: None,
            features_bitmap: None,
            access_set_hints: None,
            entrypoints: None,
            states: None,
            kotoba: None,
            error_codes: None,
            provenance: None,
        },
    );
    let error = super::Executor::Initial
        .execute_transaction(
            &mut state_transaction,
            &authority,
            transaction(Metadata::default()),
            &mut ivm_cache,
        )
        .expect_err("a manifest-bound hash must not execute as generic IVM");
    assert!(error.to_string().contains("contract manifest"));
    state_transaction
        .world
        .contract_manifests
        .remove(generic_code_hash);

    state_transaction.pipeline.ivm_max_cycles_upper_bound = nonzero!(50_u64);
    let error = super::Executor::Initial
        .execute_transaction(
            &mut state_transaction,
            &authority,
            transaction(Metadata::default()),
            &mut ivm_cache,
        )
        .expect_err("direct generic IVM must honor the live cycle ceiling");
    assert!(matches!(
        error,
        ValidationFail::IvmAdmission(
            iroha_data_model::executor::IvmAdmissionError::MaxCyclesExceedsUpperBound(_)
        )
    ));
}

#[test]
fn contract_dispatch_context_rejects_no_selector_self_describing_artifact_without_main() {
    let (program, expected_entrypoint_pc) =
        contract_program_with_entrypoint("run", Some("RunPermission"));
    let metadata = Metadata::default();

    let err = parse_contract_call_execution_context(&metadata, &program)
        .expect_err("self-describing default dispatch without main should reject");
    assert!(matches!(
        err,
        ValidationFail::NotPermitted(message)
            if message.contains("require explicit contract_entrypoint")
    ));

    let mut metadata = Metadata::default();
    metadata.insert(
        Name::from_str("contract_entrypoint").expect("static name"),
        Json::new("run".to_owned()),
    );
    let context = parse_contract_call_execution_context(&metadata, &program)
        .expect("explicit run dispatch parses")
        .expect("explicit run context");
    assert_eq!(context.entrypoint.as_deref(), Some("run"));
    assert_eq!(context.entrypoint_pc(), Some(expected_entrypoint_pc));
    assert_eq!(context.entrypoint_permission(), Some("RunPermission"));
}

#[test]
fn trigger_dispatch_encodes_event_args_as_one_canonical_record() {
    let contract = prepared_parameterized_trigger_contract();
    let mut metadata = Metadata::default();
    metadata.insert(
        Name::from_str("contract_entrypoint").expect("static name"),
        Json::new("run".to_owned()),
    );
    let event_args = Json::from(norito::json!({"val": "1.25"}));

    validate_trigger_call_execution_context(&metadata, contract.artifact())
        .expect("registration validates the typed callback without a fabricated payload");

    let context =
        parse_prepared_trigger_call_execution_context(&metadata, &contract, &event_args, u64::MAX)
            .expect("bind typed trigger arguments");
    let descriptor = contract
        .entrypoint_descriptor("run")
        .expect("run descriptor");
    let schema = descriptor
        .argument_schema
        .as_ref()
        .expect("run argument schema");
    let expected = ivm::encode_argument_record_from_json(schema, &event_args)
        .expect("encode expected canonical record");

    assert_eq!(context.argument_record(), Some(expected.as_slice()));
    ivm::validate_argument_record(
        schema,
        context.argument_record().expect("trigger argument record"),
    )
    .expect("roundtrip canonical trigger argument record");
}

#[test]
#[cfg(debug_assertions)]
fn malformed_invocation_arguments_fail_during_context_preparation() {
    let contract = prepared_parameterized_trigger_contract();
    let schema = contract
        .entrypoint_descriptor("run")
        .and_then(|descriptor| descriptor.argument_schema.as_ref())
        .expect("run argument schema");
    let mut malformed =
        ivm::encode_argument_record_from_json(schema, &Json::from(norito::json!({"val": "1.25"})))
            .expect("encode valid argument fixture");
    *malformed.last_mut().expect("record hash byte") ^= 0x80;
    let contract_address = mainnet_contract_address(&ALICE_ID, 19);
    let invocation = ContractInvocation {
        contract_address,
        expected_code_hash: iroha_crypto::Hash::new(b"malformed-argument-contract-code"),
        entrypoint: "run".to_owned(),
        arguments: Some(
            iroha_data_model::transaction::executable::ContractArgumentRecord::try_new(malformed)
                .expect("bounded malformed fixture"),
        ),
    };

    ivm::reset_argument_record_decode_count();
    let error = parse_prepared_contract_invocation_execution_context(
        &invocation,
        &contract,
        None,
        invocation.contract_address.subject_id(),
        u64::MAX,
    )
    .expect_err("malformed arguments must fail before a VM is constructed or entered");

    assert!(matches!(
        error,
        ValidationFail::NotPermitted(message)
            if message.contains("invalid contract argument record")
    ));
    assert_eq!(ivm::argument_record_decode_count(), 1);
}

#[test]
fn trigger_dispatch_rejects_static_payload_and_implicit_entrypoint() {
    let contract = prepared_parameterized_trigger_contract();
    let event_args = Json::from(norito::json!({"val": "7"}));

    let err = parse_prepared_trigger_call_execution_context(
        &Metadata::default(),
        &contract,
        &event_args,
        u64::MAX,
    )
    .expect_err("trigger callback selection must be explicit");
    assert!(matches!(
        err,
        ValidationFail::NotPermitted(message)
            if message.contains("explicit contract_entrypoint")
    ));

    let mut metadata = Metadata::default();
    metadata.insert(
        Name::from_str("contract_entrypoint").expect("static name"),
        Json::new("run".to_owned()),
    );
    metadata.insert(
        Name::from_str("contract_payload").expect("static name"),
        Json::from(norito::json!({"val": "99"})),
    );
    let err =
        parse_prepared_trigger_call_execution_context(&metadata, &contract, &event_args, u64::MAX)
            .expect_err("fixed metadata payload must not shadow event arguments");
    assert!(matches!(
        err,
        ValidationFail::NotPermitted(message)
            if message.contains("triggering event")
    ));
}

#[test]
fn contract_entrypoint_permission_accepts_direct_and_role_grants() {
    let authority = ALICE_ID.clone();
    let account = Account::new(authority.clone()).build(&authority);
    let world = World::with([], [account], []);
    let state = state_with_blank_stores(world);
    let header = BlockHeader::new(nonzero!(1_u64), None, None, None, 0, 0);
    let mut block = state.block(header);
    let mut tx = block.transaction();

    let contract_address = mainnet_contract_address(&authority, 91);
    let direct_context = contract_permission_context(contract_address.clone(), "admin");
    let err = enforce_contract_entrypoint_permission(&tx.world, &authority, &direct_context)
        .expect_err("missing permission should reject contract entrypoint");
    assert!(matches!(
        err,
        ValidationFail::NotPermitted(message)
            if message.contains("requires an exact `CanInvokeContractEntrypoint` grant")
    ));

    let direct_permission: Permission =
        iroha_executor_data_model::permission::smart_contract::CanInvokeContractEntrypoint {
            contract: contract_address.clone(),
            entrypoint: "admin".to_owned(),
        }
        .into();
    Grant::account_permission(direct_permission, authority.clone())
        .execute(&authority, &mut tx)
        .expect("grant direct contract permission");
    enforce_contract_entrypoint_permission(&tx.world, &authority, &direct_context)
        .expect("direct permission should allow contract entrypoint");

    let role_context = contract_permission_context(contract_address.clone(), "role_admin");
    let role_id: RoleId = "contract_admin_role".parse().expect("role id");
    let role: iroha_data_model::role::NewRole = Role::new(role_id.clone(), authority.clone())
        .add_permission(Permission::from(
            iroha_executor_data_model::permission::smart_contract::CanInvokeContractEntrypoint {
                contract: contract_address.clone(),
                entrypoint: "role_admin".to_owned(),
            },
        ));
    Register::role(role)
        .execute(&authority, &mut tx)
        .expect("register contract role");
    enforce_contract_entrypoint_permission(&tx.world, &authority, &role_context)
        .expect("role permission should allow contract entrypoint");

    for denied_context in [
        contract_permission_context(contract_address.clone(), "wrong_entrypoint"),
        contract_permission_context(
            ContractAddress::derive(
                iroha_data_model::smart_contract::CHAIN_DISCRIMINANT_MAINNET,
                &authority,
                92,
                DataSpaceId::UNIVERSAL,
            )
            .expect("derive distinct contract address"),
            "admin",
        ),
    ] {
        enforce_contract_entrypoint_permission(&tx.world, &authority, &denied_context)
            .expect_err("a grant for another contract or selector must fail closed");
    }

    Grant::account_permission(
        Permission::new("CanInvokeContractEntrypoint".to_owned(), Json::new(())),
        authority.clone(),
    )
    .execute(&authority, &mut tx)
    .expect("store malformed name-only compatibility fixture");
    let malformed_only = contract_permission_context(contract_address.clone(), "malformed_only");
    enforce_contract_entrypoint_permission(&tx.world, &authority, &malformed_only)
        .expect_err("a name-only permission must never bypass exact payload matching");

    let custom_name = "ContractOperations";
    let noncanonical_custom = Permission::new(
        custom_name.to_owned(),
        Json::from(norito::json!({ "scope": "different-contract" })),
    );
    Grant::account_permission(noncanonical_custom.clone(), authority.clone())
        .execute(&authority, &mut tx)
        .expect("store same-name custom permission with a noncanonical payload");
    enforce_named_contract_entrypoint_permission(
        &tx.world,
        &authority,
        &contract_address,
        "custom_admin",
        Some(custom_name),
    )
    .expect_err("a same-name custom payload must not authorize an entrypoint");
    Revoke::account_permission(noncanonical_custom, authority.clone())
        .execute(&authority, &mut tx)
        .expect("remove noncanonical custom permission");
    Grant::account_permission(
        Permission::new(custom_name.to_owned(), Json::new(())),
        authority.clone(),
    )
    .execute(&authority, &mut tx)
    .expect("grant canonical custom entrypoint permission");
    enforce_named_contract_entrypoint_permission(
        &tx.world,
        &authority,
        &contract_address,
        "custom_admin",
        Some(custom_name),
    )
    .expect("the exact empty-payload custom permission must authorize its marker");
}

fn generate_denied_program(message: &str) -> Vec<u8> {
    let verdict = Err(iroha_data_model::ValidationFail::NotPermitted(
        message.to_owned(),
    ));
    generate_verdict_program(&verdict)
}

#[test]
fn execute_instruction_with_ivm() {
    let bytecode = read_default_bytecode().unwrap_or_else(generate_ok_program);
    let executor = user_provided_test_executor(bytecode);

    let state = alice_domain_test_state();
    let block_header = BlockHeader::new(nonzero!(1_u64), None, None, None, 0, 0);
    let mut block = state.block(block_header);
    let mut state_tx = block.transaction();

    let domain_id: DomainId = DomainId::try_new("test", "universal").expect("domain id");
    let instruction = Register::domain(Domain::new(domain_id.clone())).into();
    executor
        .execute_instruction(&mut state_tx, &ALICE_ID.clone(), instruction)
        .expect("execution");
    assert!(state_tx.world.domains.get(&domain_id).is_some());
}

#[test]
fn loaded_executor_stack_limit_tracks_gas_limit() {
    let loaded = load_test_executor(generate_ok_program());

    let small_limit = 10_000;
    let large_limit = 50_000;

    {
        let vm_small = loaded
            .checkout_runtime_for_gas_limit(small_limit, Memory::HEAP_MAX_SIZE)
            .expect("checkout small");
        assert_eq!(
            vm_small.memory.stack_limit(),
            super::stack_limit_for_gas(small_limit)
        );
        assert_eq!(vm_small.remaining_gas(), small_limit);
    }

    {
        let vm_large = loaded
            .checkout_runtime_for_gas_limit(large_limit, Memory::HEAP_MAX_SIZE)
            .expect("checkout large");
        assert_eq!(
            vm_large.memory.stack_limit(),
            super::stack_limit_for_gas(large_limit)
        );
        assert_eq!(vm_large.remaining_gas(), large_limit);
    }
}

#[test]
fn loaded_executor_runtime_tracks_governed_heap_limit() {
    const GAS_LIMIT: u64 = 10_000;
    const SMALL_HEAP_LIMIT: u64 = 64;
    const LARGE_HEAP_LIMIT: u64 = 128;
    let loaded = load_test_executor(generate_ok_program());

    {
        let mut runtime = loaded
            .checkout_runtime_for_gas_limit(GAS_LIMIT, SMALL_HEAP_LIMIT)
            .expect("small heap runtime");
        assert_eq!(runtime.memory.heap_max_limit(), SMALL_HEAP_LIMIT);
        assert_eq!(
            runtime.memory.alloc(SMALL_HEAP_LIMIT + 8),
            Err(VMError::OutOfMemory)
        );
    }
    {
        let runtime = loaded
            .checkout_runtime_for_gas_limit(GAS_LIMIT, LARGE_HEAP_LIMIT)
            .expect("large heap runtime");
        assert_eq!(runtime.memory.heap_max_limit(), LARGE_HEAP_LIMIT);
    }
    let (after_distinct_limits, _) = loaded.runtime_pool_snapshot();

    let runtime = loaded
        .checkout_runtime_for_gas_limit(GAS_LIMIT, SMALL_HEAP_LIMIT)
        .expect("warm small heap runtime");
    assert_eq!(runtime.memory.heap_max_limit(), SMALL_HEAP_LIMIT);
    drop(runtime);
    let (after_reuse, _) = loaded.runtime_pool_snapshot();
    assert_eq!(after_reuse.hits, after_distinct_limits.hits + 1);
}

#[test]
fn loaded_executor_reuses_and_resets_runtime_after_error_return() {
    const GAS_LIMIT: u64 = 10_000;

    fn dirty_then_fail(loaded: &super::LoadedExecutor) -> Result<(), *const u8> {
        let mut runtime = loaded
            .checkout_runtime_for_gas_limit(GAS_LIMIT, Memory::HEAP_MAX_SIZE)
            .expect("checkout runtime");
        let allocation = runtime
            .memory
            .load_region(0, 1)
            .expect("code memory")
            .as_ptr();
        runtime.set_register(7, 99);
        runtime
            .memory
            .preload_input(0, &[0xA5])
            .expect("dirty input memory");
        Err(allocation)
    }

    let loaded = load_test_executor(generate_ok_program());
    let (before, _) = loaded.runtime_pool_snapshot();

    let allocation = dirty_then_fail(&loaded).expect_err("synthetic validation failure");
    let (after_error, _) = loaded.runtime_pool_snapshot();
    assert_eq!(after_error.dirty_resets, before.dirty_resets + 1);

    let runtime = loaded
        .checkout_runtime_for_gas_limit(GAS_LIMIT, Memory::HEAP_MAX_SIZE)
        .expect("warm checkout");
    assert_eq!(runtime.register(7), 0);
    assert_eq!(runtime.remaining_gas(), GAS_LIMIT);
    assert_eq!(
        runtime
            .memory
            .load_region(0, 1)
            .expect("code memory")
            .as_ptr(),
        allocation,
        "warm executor validation must reuse the same memory allocation"
    );
    assert_eq!(
        runtime
            .memory
            .load_region(Memory::INPUT_START, 1)
            .expect("input memory"),
        &[0],
        "dirty input must be restored before reuse"
    );
    let (after_reuse, _) = loaded.runtime_pool_snapshot();
    assert_eq!(after_reuse.hits, after_error.hits + 1);
    assert_eq!(after_reuse.program_loads, after_error.program_loads);
    assert_eq!(after_reuse.template_builds, after_error.template_builds);
}

#[test]
fn loaded_executor_runtime_variants_are_bounded() {
    let loaded = load_test_executor(generate_ok_program());
    let capacity = loaded.runtime_variant_capacity();
    let (before, _) = loaded.runtime_pool_snapshot();
    let multiplier = ivm::gas_to_stack_multiplier().max(1);
    let mut observed_keys = BTreeSet::new();
    for index in 0..capacity.saturating_add(3) {
        let target_stack = 64_u64
            .saturating_mul(1024)
            .saturating_mul(u64::try_from(index).unwrap_or(u64::MAX).saturating_add(1));
        let gas_limit = target_stack.saturating_add(multiplier.saturating_sub(1)) / multiplier;
        let key = super::ExecutorRuntimeKey::for_limits(gas_limit, Memory::HEAP_MAX_SIZE);
        assert!(
            observed_keys.insert(key),
            "test gas limits must resolve to distinct stack variants"
        );
        let runtime = loaded
            .checkout_runtime_for_gas_limit(gas_limit, Memory::HEAP_MAX_SIZE)
            .expect("checkout gas/stack variant");
        assert_eq!(runtime.memory.stack_limit(), key.stack_limit);
    }

    let (after, variant_count) = loaded.runtime_pool_snapshot();
    assert_eq!(variant_count, capacity);
    assert!(after.evictions > before.evictions);
}

#[test]
fn execute_transaction_rejects_authority_argument_mismatch() {
    let domain_id = DomainId::try_new("wonderland", "universal").expect("valid fixture domain");
    let world = World::with(
        [Domain::new(domain_id).build(&ALICE_ID)],
        [Account::new(ALICE_ID.clone()).build(&ALICE_ID)],
        [],
    );
    let state = test_state_with_chain(world, ChainId::from("authority-binding"));
    let mut block = state.block(BlockHeader::new(nonzero!(1_u64), None, None, None, 0, 0));
    let mut state_transaction = block.transaction();
    let transaction = signed_instruction_transaction(
        ChainId::from("authority-binding"),
        &ALICE_ID,
        &ALICE_KEYPAIR,
        Vec::new(),
    );
    let mut ivm_cache = IvmCache::new();

    let error = super::Executor::Initial
        .execute_transaction(&mut state_transaction, &BOB_ID, transaction, &mut ivm_cache)
        .expect_err("the call-site authority must match the signed transaction");
    assert!(matches!(error, ValidationFail::InternalError(message) if
        message.contains("authority argument")
            && message.contains("signed transaction authority")));
    assert_eq!(
        state_transaction.last_tx_gas_used, 0,
        "a mismatched authority must fail before execution or fee accounting"
    );
}

#[test]
fn transaction_metadata_cannot_change_governed_executor_fuel_budget() {
    let user_executor = user_provided_test_executor(generate_ok_program());

    for (executor_name, executor) in [
        ("initial", super::Executor::Initial),
        ("user-provided", user_executor),
    ] {
        let state = alice_domain_test_state();
        let block_header = BlockHeader::new(nonzero!(1_u64), None, None, None, 0, 0);
        let mut block = state.block(block_header);
        let mut state_tx = block.transaction();
        *state_tx.world.executor.get_mut() = executor;
        let governed_fuel = state_tx.world.parameters.get().executor().fuel.get();
        assert_eq!(
            state_tx.executor_fuel_remaining, governed_fuel,
            "{executor_name} transaction must start with the governed fuel budget"
        );

        let mut metadata = Metadata::default();
        metadata.insert(
            Name::from_str("additional_fuel").expect("static name"),
            Json::new(u64::MAX),
        );
        let tx = TransactionBuilder::new(
            ChainId::from("test-chain"),
            ALICE_ID.clone(),
            iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
        )
        .with_metadata(metadata)
        .with_executable(Executable::Instructions(Vec::new().into()))
        .sign(ALICE_KEYPAIR.private_key());
        let mut ivm_cache = crate::smartcontracts::ivm::cache::IvmCache::new();
        let executor = state_tx.world.executor.clone();

        executor
            .execute_transaction(&mut state_tx, &ALICE_ID, tx, &mut ivm_cache)
            .expect("ordinary metadata must not reject execution");

        assert_eq!(
            state_tx.executor_fuel_remaining, governed_fuel,
            "{executor_name} transaction metadata must not alter the governed fuel budget"
        );
    }
}

#[test]
fn executor_validation_consumes_fuel_budget() {
    let executor = user_provided_test_executor(generate_ok_program());

    let state = alice_domain_test_state();
    let block_header = BlockHeader::new(nonzero!(1_u64), None, None, None, 0, 0);
    let mut block = state.block(block_header);
    let mut state_tx = block.transaction();
    let base_fuel = state_tx.world.parameters.get().executor().fuel.get();

    let instruction: InstructionBox = Log::new(Level::INFO, "executor fuel".to_owned()).into();
    executor
        .execute_instruction(&mut state_tx, &ALICE_ID.clone(), instruction)
        .expect("execution");
    let remaining = state_tx.executor_fuel_remaining;
    assert!(
        remaining < base_fuel,
        "expected executor fuel budget to decrease"
    );
}

#[test]
fn executor_validation_rejects_when_budget_exhausted() {
    let executor = user_provided_test_executor(generate_ok_program());

    let world = World::new();
    let state = test_chain_state(world);
    let block_header = BlockHeader::new(nonzero!(1_u64), None, None, None, 0, 0);
    let mut block = state.block(block_header);
    let mut state_tx = block.transaction();
    state_tx.executor_fuel_remaining = 0;

    let instruction: InstructionBox = Log::new(Level::INFO, "executor fuel".to_owned()).into();
    let err = executor
        .execute_instruction(&mut state_tx, &ALICE_ID.clone(), instruction)
        .expect_err("expected fuel exhaustion");
    assert!(
        matches!(err, ValidationFail::TooComplex),
        "unexpected error: {err:?}"
    );
}

#[test]
fn validate_query_with_ivm() {
    let bytecode = read_default_bytecode().unwrap_or_else(generate_ok_program);
    let executor = user_provided_test_executor(bytecode);

    let state = alice_test_state();
    let block_header = BlockHeader::new(nonzero!(1_u64), None, None, None, 0, 0);
    let mut block = state.block(block_header);
    let state_tx = block.transaction();

    let query = QueryRequest::Singular(SingularQueryBox::FindParameters(FindParameters));
    executor
        .validate_query(&state_tx, &ALICE_ID.clone(), &query)
        .expect("validation");
}

#[test]
fn initial_executor_mirrors_default_private_query_permissions() {
    use iroha_data_model::query::sorafs::prelude::{
        FindSorafsModerationEvents, FindSorafsModerationJurorEligibility,
        FindSorafsModerationSnapshot, FindSorafsOrderbookPolicy,
        FindSorafsReputationJournalAuthorityPolicy, FindSorafsReputationJournalEventBySourceId,
        FindSorafsReserveEvents,
    };

    let alice_account = Account::new(ALICE_ID.clone()).build(&ALICE_ID);
    let bob_account = Account::new(BOB_ID.clone()).build(&BOB_ID);
    let world = World::with([], [alice_account, bob_account], []);
    let latest_block = BlockHeader::new(nonzero!(2_u64), None, None, None, 0, 0);
    let state = state_for_executor_testing(world);
    let mut block = state.block(latest_block.clone());
    let mut state_transaction = block.transaction();
    let executor = super::Executor::Initial;
    let orderbook = QueryRequest::Singular(FindSorafsOrderbookPolicy.into());
    let reserve_events =
        QueryRequest::Singular(FindSorafsReserveEvents::new(None, None, 16).into());
    let reputation_policy =
        QueryRequest::Singular(FindSorafsReputationJournalAuthorityPolicy.into());
    let reputation_event = QueryRequest::Singular(
        FindSorafsReputationJournalEventBySourceId::new(
            iroha_data_model::sorafs::reputation::ReputationJournalSourceIdV1([0x43; 32]),
            None,
        )
        .into(),
    );
    let own_eligibility = QueryRequest::Singular(
        FindSorafsModerationJurorEligibility::new(
            "case-1".to_owned(),
            "round-1".to_owned(),
            ALICE_ID.clone(),
        )
        .into(),
    );
    let foreign_eligibility = QueryRequest::Singular(
        FindSorafsModerationJurorEligibility::new(
            "case-1".to_owned(),
            "round-1".to_owned(),
            BOB_ID.clone(),
        )
        .into(),
    );
    let moderation_snapshot =
        QueryRequest::Singular(FindSorafsModerationSnapshot::new(8, 16).into());
    let moderation_events = QueryRequest::Singular(
        FindSorafsModerationEvents::new(
            iroha_data_model::sorafs::moderation_ledger::ModerationFinalizedCursorV1 {
                height: 1,
                block_hash: [0x42; 32],
            },
            None,
            16,
        )
        .into(),
    );

    let orderbook_error = executor
        .validate_query_with_world_parts(
            &state_transaction.world,
            Some(latest_block.clone()),
            &ALICE_ID,
            &orderbook,
        )
        .expect_err("orderbook state must not be public under the Initial executor");
    assert!(matches!(orderbook_error, ValidationFail::NotPermitted(_)));
    let reserve_error = executor
        .validate_query_with_world_parts(
            &state_transaction.world,
            Some(latest_block.clone()),
            &ALICE_ID,
            &reserve_events,
        )
        .expect_err("reserve committed events must remain governance-readable");
    assert!(matches!(reserve_error, ValidationFail::NotPermitted(_)));
    let reputation_policy_error = executor
        .validate_query_with_world_parts(
            &state_transaction.world,
            Some(latest_block.clone()),
            &ALICE_ID,
            &reputation_policy,
        )
        .expect_err("reputation authority policy must remain operator-readable");
    assert!(matches!(
        reputation_policy_error,
        ValidationFail::NotPermitted(_)
    ));
    executor
        .validate_query_with_world_parts(
            &state_transaction.world,
            Some(latest_block.clone()),
            &ALICE_ID,
            &reputation_event,
        )
        .expect("payload-free finalized reputation events must remain public");
    executor
        .validate_query_with_world_parts(
            &state_transaction.world,
            Some(latest_block.clone()),
            &ALICE_ID,
            &own_eligibility,
        )
        .expect("a juror must be able to read their own eligibility");
    let eligibility_error = executor
        .validate_query_with_world_parts(
            &state_transaction.world,
            Some(latest_block.clone()),
            &ALICE_ID,
            &foreign_eligibility,
        )
        .expect_err("another juror's eligibility must remain private");
    assert!(matches!(eligibility_error, ValidationFail::NotPermitted(_)));
    let snapshot_error = executor
        .validate_query_with_world_parts(
            &state_transaction.world,
            Some(latest_block.clone()),
            &ALICE_ID,
            &moderation_snapshot,
        )
        .expect_err("complete moderation snapshots must remain private");
    assert!(matches!(snapshot_error, ValidationFail::NotPermitted(_)));
    executor
        .validate_query_with_world_parts(
            &state_transaction.world,
            Some(latest_block.clone()),
            &ALICE_ID,
            &moderation_events,
        )
        .expect("payload-free committed moderation events must remain public");

    state_transaction.world.account_permissions.insert(
        ALICE_ID.clone(),
        BTreeSet::from([
            Permission::from(executor_permission::sorafs::CanSetSorafsPricing),
            Permission::from(executor_permission::sorafs::CanSetSorafsReservePolicy),
            Permission::from(executor_permission::sorafs::CanManageSorafsReputationJournalPolicy),
            Permission::from(executor_permission::sorafs::CanRecordSorafsReputationJournal),
            Permission::from(executor_permission::sorafs::CanResolveSorafsCapacityDispute),
            Permission::from(executor_permission::sorafs::CanManageSorafsModeration),
        ]),
    );
    executor
        .validate_query_with_world_parts(
            &state_transaction.world,
            Some(latest_block.clone()),
            &ALICE_ID,
            &orderbook,
        )
        .expect("pricing operators must be able to read orderbook state");
    executor
        .validate_query_with_world_parts(
            &state_transaction.world,
            Some(latest_block.clone()),
            &ALICE_ID,
            &reserve_events,
        )
        .expect("reserve governors must be able to read committed reserve events");
    executor
        .validate_query_with_world_parts(
            &state_transaction.world,
            Some(latest_block.clone()),
            &ALICE_ID,
            &reputation_policy,
        )
        .expect("reputation policy managers must be able to read the active authority policy");
    executor
        .validate_query_with_world_parts(
            &state_transaction.world,
            Some(latest_block.clone()),
            &ALICE_ID,
            &foreign_eligibility,
        )
        .expect("moderation managers must be able to read juror eligibility");
    executor
        .validate_query_with_world_parts(
            &state_transaction.world,
            Some(latest_block),
            &ALICE_ID,
            &moderation_snapshot,
        )
        .expect("moderation managers must be able to read complete snapshots");

    let public_query = QueryRequest::Singular(SingularQueryBox::FindParameters(FindParameters));
    executor
        .validate_query_with_world_parts(&state_transaction.world, None, &ALICE_ID, &public_query)
        .expect("standard public queries must remain available");
}

#[test]
fn validate_start_query_with_ivm() {
    use iroha_data_model::query::{
        QueryItemKind, QueryWithParams,
        dsl::{CompoundPredicate, SelectorTuple},
        parameters::QueryParams,
    };
    // Ensure the erased-query registry is initialized for iterable queries
    iroha_data_model::query::set_query_registry(iroha_data_model::query_registry![
        iroha_data_model::query::ErasedIterQuery<iroha_data_model::domain::Domain>,
        iroha_data_model::query::ErasedIterQuery<iroha_data_model::account::Account>,
        iroha_data_model::query::ErasedIterQuery<iroha_data_model::asset::value::Asset>,
        iroha_data_model::query::ErasedIterQuery<
            iroha_data_model::asset::definition::AssetDefinition,
        >,
        iroha_data_model::query::ErasedIterQuery<iroha_data_model::nft::Nft>,
        iroha_data_model::query::ErasedIterQuery<iroha_data_model::role::Role>,
        iroha_data_model::query::ErasedIterQuery<iroha_data_model::role::RoleId>,
        iroha_data_model::query::ErasedIterQuery<iroha_data_model::peer::PeerId>,
        iroha_data_model::query::ErasedIterQuery<iroha_data_model::trigger::TriggerId>,
        iroha_data_model::query::ErasedIterQuery<iroha_data_model::trigger::Trigger>,
        iroha_data_model::query::ErasedIterQuery<iroha_data_model::query::CommittedTransaction>,
        iroha_data_model::query::ErasedIterQuery<iroha_data_model::block::SignedBlock>,
        iroha_data_model::query::ErasedIterQuery<iroha_data_model::block::BlockHeader>,
    ]);
    let bytecode = read_default_bytecode().unwrap_or_else(generate_ok_program);
    let executor = user_provided_test_executor(bytecode);

    let state = alice_test_state();
    let block_header = BlockHeader::new(nonzero!(1_u64), None, None, None, 0, 0);
    let mut block = state.block(block_header);
    let state_tx = block.transaction();

    let iter_query = QueryWithParams {
        query: (),
        query_payload: Vec::new(),
        item: QueryItemKind::Domain,
        predicate_bytes: norito::codec::Encode::encode(&CompoundPredicate::<Domain>::PASS),
        selector_bytes: norito::codec::Encode::encode(&SelectorTuple::<Domain>::default()),
        params: QueryParams::default(),
    };
    let query = QueryRequest::Start(iter_query);

    executor
        .validate_query(&state_tx, &ALICE_ID.clone(), &query)
        .expect("validation");
}

#[test]
fn validate_query_rejected_by_executor() {
    let bytecode = generate_denied_program("queries disabled");
    let executor = user_provided_test_executor(bytecode);

    let state = alice_test_state();
    let block_header = BlockHeader::new(nonzero!(1_u64), None, None, None, 0, 0);
    let mut block = state.block(block_header);
    let state_tx = block.transaction();

    let query = QueryRequest::Singular(SingularQueryBox::FindParameters(FindParameters));
    let err = executor
        .validate_query(&state_tx, &ALICE_ID.clone(), &query)
        .expect_err("executor should deny the query");

    assert!(
        matches!(
            err,
            iroha_data_model::ValidationFail::NotPermitted(ref msg) if msg == "queries disabled"
        ),
        "unexpected validation failure: {err:?}"
    );
}

#[test]
fn migrate_invokes_entrypoint_and_swaps_executor() {
    // A loadable validation executor is not necessarily a migration
    // executor: migration must return the canonical migration payload.
    // Build that exact entrypoint contract instead of depending on the
    // independently generated bundled validation fixture.
    let bytecode = generate_migration_program(&Ok(initial_executor_data_model_fallback()));
    let raw = data_model_executor::Executor::new(IvmBytecode::from_compiled(bytecode));

    // Start with the initial executor
    let mut executor = super::Executor::Initial;

    // Minimal state scaffolding
    let world = World::new();
    let state = test_chain_state(world);
    let block_header = BlockHeader::new(nonzero!(1_u64), None, None, None, 0, 0);
    let mut block = state.block(block_header);
    let mut state_tx = block.transaction();

    // Perform migration
    executor
        .migrate(raw, &mut state_tx, &ALICE_ID.clone())
        .expect("migration should succeed");

    // Ensure executor has been swapped
    match executor {
        super::Executor::UserProvided(_) => {}
        _ => panic!("expected UserProvided executor after migration"),
    }
}

#[test]
fn migrate_applies_data_model_from_entrypoint() {
    let retained_permission = Permission::new(
        "permission.can_control_domain_lives".to_owned(),
        Json::new(()),
    );
    let expected_legacy_names = [
        "CanMintAsset",
        "CanInvokeContractEntrypoint",
        "CanPublishSpaceDirectoryManifest",
        "CanPublishSpaceDirectoryManifestForUaid",
        "CanPublishSpaceDirectoryManifestForAccountDomain",
    ];
    assert_eq!(LEGACY_ESCALATION_PERMISSION_NAMES, expected_legacy_names);
    let legacy_permissions = expected_legacy_names
        .into_iter()
        .map(|name| Permission::new(name.to_owned(), Json::new(())))
        .collect::<BTreeSet<_>>();
    let permissions = core::iter::once(retained_permission.name().to_owned())
        .chain(
            legacy_permissions
                .iter()
                .map(|permission| permission.name().to_owned()),
        )
        .collect();
    let custom_parameters: BTreeMap<CustomParameterId, CustomParameter> = BTreeMap::new();
    let data_model = ExecutorDataModel::new(
        custom_parameters,
        BTreeSet::new(),
        permissions,
        Json::new(()),
    );
    let verdict = Ok(data_model.clone());
    let bytecode = generate_migration_program(&verdict);
    let raw = data_model_executor::Executor::new(IvmBytecode::from_compiled(bytecode));

    let mut executor = super::Executor::Initial;

    let role_id: RoleId = "legacy_escalation_role".parse().expect("role id");
    let stored_permissions = core::iter::once(retained_permission.clone())
        .chain(legacy_permissions.iter().cloned())
        .collect::<BTreeSet<_>>();
    let mut permission_epochs = BTreeMap::from([(retained_permission.clone(), 8)]);
    permission_epochs.extend(legacy_permissions.iter().cloned().enumerate().map(
        |(index, permission)| {
            (
                permission,
                9 + u64::try_from(index).expect("legacy permission count fits u64"),
            )
        },
    ));
    let role = Role {
        id: role_id.clone(),
        permissions: stored_permissions.clone(),
        permission_epochs,
    };
    let mut world = World::with_assets_and_roles(
        [],
        [Account::new(ALICE_ID.clone()).build(&ALICE_ID)],
        [],
        [],
        [],
        [role],
    );
    world
        .account_permissions
        .insert(ALICE_ID.clone(), stored_permissions);
    let state = test_chain_state(world);
    let block_header = BlockHeader::new(nonzero!(1_u64), None, None, None, 0, 0);
    let mut block = state.block(block_header);
    let mut state_tx = block.transaction();

    executor
        .migrate(raw, &mut state_tx, &ALICE_ID.clone())
        .expect("migration should succeed");

    assert_eq!(*state_tx.world.executor_data_model.get(), data_model);
    assert_eq!(
        state_tx
            .world
            .account_permissions
            .get(&ALICE_ID)
            .expect("retained account permission entry"),
        &BTreeSet::from([retained_permission.clone()]),
    );
    let role = state_tx.world.roles.get(&role_id).expect("retained role");
    assert_eq!(
        role.permissions().cloned().collect::<BTreeSet<_>>(),
        BTreeSet::from([retained_permission.clone()]),
    );
    assert_eq!(role.permission_epochs().get(&retained_permission), Some(&8),);
    assert!(
        legacy_permissions
            .iter()
            .all(|permission| !role.permission_epochs().contains_key(permission)),
    );
    match executor {
        super::Executor::UserProvided(_) => {}
        _ => panic!("expected UserProvided executor after migration"),
    }
}

#[test]
fn migrate_fails_on_invalid_bytecode() {
    // Construct an invalid program (oversized code section) to trigger a VM error
    let mut prog = Vec::new();
    // Start with a fully valid authenticated header so rejection exercises the
    // oversized code section rather than an earlier metadata failure.
    prog.extend_from_slice(&ivm::ProgramMetadata::default_for(1, 0, 1).encode());
    // Oversized code
    let heap_start =
        usize::try_from(ivm::Memory::HEAP_START).expect("HEAP_START fits within usize");
    prog.extend(std::iter::repeat_n(0u8, heap_start + 8));

    let raw = data_model_executor::Executor::new(IvmBytecode::from_compiled(prog));

    let mut executor = super::Executor::Initial;

    let world = World::new();
    let state = test_chain_state(world);
    let block_header = BlockHeader::new(nonzero!(1_u64), None, None, None, 0, 0);
    let mut block = state.block(block_header);
    let mut state_tx = block.transaction();

    let res = executor.migrate(raw, &mut state_tx, &ALICE_ID.clone());
    assert!(res.is_err(), "migration with invalid bytecode must fail");
    // Ensure executor remains unchanged
    matches!(executor, super::Executor::Initial);
}
