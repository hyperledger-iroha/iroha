#[test]
fn ivm_access_rejects_unproven_exact_state_entrypoint_hints() {
    let fixture = IvmAccessTestFixture::new();
    let program = parsed_test_program_with_syscall(ivm::syscalls::SYSCALL_STATE_GET);
    let code_hash = ivm::contract_code_hash(&program);

    let entrypoints = vec![
        test_entrypoint_with_keys(
            "main",
            vec!["state:alpha".to_owned()],
            vec!["state:beta".to_owned()],
        ),
        test_entrypoint_with_keys(
            "run",
            vec!["state:run-read".to_owned()],
            vec!["state:run-write".to_owned()],
        ),
    ];
    let manifest = test_manifest(
        code_hash,
        Some(static_access_hints(
            vec!["state:manifest-read".to_owned()],
            vec!["state:manifest-write".to_owned()],
        )),
        Some(entrypoints),
    )
    .signed(&fixture.keypair);
    fixture.install_manifest(1, code_hash, manifest);

    let transaction = fixture.transaction(program, None);
    let (set, source) = fixture.derive(&transaction, IvmStrategy::Conservative);
    assert!(set.write_keys.contains("*"));
    assert!(!set.read_keys.contains("state:alpha"));
    assert!(!set.write_keys.contains("state:beta"));
    assert!(!set.read_keys.contains("state:manifest-read"));
    assert!(!set.write_keys.contains("state:manifest-write"));
    assert!(!set.read_keys.contains("state:run-read"));
    assert!(!set.write_keys.contains("state:run-write"));
    assert_eq!(source, Some(AccessSetSource::ConservativeFallback));
}

#[test]
fn ivm_access_skips_entrypoint_hints_for_unsafe_syscalls() {
    let fixture = IvmAccessTestFixture::new();
    let program = parsed_test_program_with_syscall(ivm::syscalls::SYSCALL_TRANSFER_ASSET_SCOPED);
    let code_hash = ivm::contract_code_hash(&program);
    let entrypoints = vec![test_entrypoint_with_keys(
        "main",
        vec!["state:alpha".to_owned()],
        vec!["state:beta".to_owned()],
    )];
    let manifest = test_manifest(code_hash, None, Some(entrypoints)).signed(&fixture.keypair);
    fixture.install_manifest(1, code_hash, manifest);

    let transaction = fixture.transaction(program, None);
    let (set, source) = fixture.derive(&transaction, IvmStrategy::Conservative);
    assert!(set.write_keys.contains("*"));
    assert!(!set.read_keys.contains("state:alpha"));
    assert_eq!(source, Some(AccessSetSource::ConservativeFallback));
}

#[test]
fn ivm_access_rejects_unproven_exact_ledger_entrypoint_hints() {
    use iroha_data_model::asset::id::{AssetDefinitionId, AssetId};

    let fixture = IvmAccessTestFixture::new();
    let program = parsed_test_program_with_syscall(ivm::syscalls::SYSCALL_TRANSFER_ASSET_SCOPED);
    let code_hash = ivm::contract_code_hash(&program);

    let asset_def: AssetDefinitionId = iroha_data_model::asset::AssetDefinitionId::new(
        DomainId::try_new("wonderland", "universal").unwrap(),
        "rose".parse().unwrap(),
    );
    let asset_id = AssetId::of(asset_def, fixture.authority.clone());
    let authority = &fixture.authority;
    let entrypoints = vec![test_entrypoint_with_keys(
        "main",
        vec![format!("account:{authority}")],
        vec![format!("asset:{asset_id}")],
    )];
    let manifest = test_manifest(code_hash, None, Some(entrypoints)).signed(&fixture.keypair);
    fixture.install_manifest(1, code_hash, manifest);

    let transaction = fixture.transaction(program, None);
    let (set, source) = fixture.derive(&transaction, IvmStrategy::Conservative);
    assert!(set.write_keys.contains("*"));
    assert!(!set.write_keys.contains(&format!("asset:{asset_id}")));
    assert_eq!(source, Some(AccessSetSource::ConservativeFallback));
}

#[test]
fn grant_revoke_role_and_permission_have_static_keys() {
    use iroha_data_model::permission::Permission;
    let (alice, alice_keypair) = iroha_test_samples::gen_account_in("wonderland");
    let role_id: RoleId = "auditor".parse().unwrap();
    let perm = Permission::new(
        "CanMintAsset".to_string(),
        norito::json!({"asset":"coin#wonderland"}),
    );

    // Build ISI batch with grant/revoke combinations
    let isis: Vec<InstructionBox> = vec![
        Grant::account_role(role_id.clone(), alice.clone()).into(),
        Revoke::account_role(role_id.clone(), alice.clone()).into(),
        Grant::account_permission(perm.clone(), alice.clone()).into(),
        Revoke::account_permission(perm.clone(), alice.clone()).into(),
        Grant::role_permission(perm.clone(), role_id.clone()).into(),
        Revoke::role_permission(perm.clone(), role_id.clone()).into(),
    ];
    let tx = signed_test_transaction(&alice, &alice_keypair, Executable::from_iter(isis));
    let set =
        derive_for_transaction::<crate::state::StateView<'_>>(&tx, None, IvmStrategy::Conservative);

    // Expect role registry touched and account-role binding keys written
    assert!(set.read_keys.contains(&format!("role:{}", &role_id)));
    assert!(
        set.write_keys
            .contains(&format!("role.binding:{}:{}", &alice, &role_id))
    );
    // Expect permission keys touched for account and role
    assert!(
        set.write_keys
            .contains(&format!("perm.account:{}:{}", &alice, perm.name()))
    );
    assert!(
        set.write_keys
            .contains(&format!("perm.role:{}:{}", &role_id, perm.name()))
    );
    assert!(
        set.write_keys.contains(AUTHORIZATION_EPOCH_KEY),
        "permission and role mutations must order protected contract calls"
    );
}

#[test]
fn execute_trigger_keys_cover_definition_and_repetitions() {
    let (alice, alice_keypair) = iroha_test_samples::gen_account_in("wonderland");
    let trig: TriggerId = "t0".parse().unwrap();
    let isi: InstructionBox = ExecuteTrigger::new(trig.clone()).into();
    let exec = Executable::from_iter([isi]);
    let tx = signed_test_transaction(&alice, &alice_keypair, exec);
    let set =
        derive_for_transaction::<crate::state::StateView<'_>>(&tx, None, IvmStrategy::Conservative);
    assert!(set.read_keys.contains(&format!("trigger:{}", &trig)));
    assert!(set.write_keys.contains(&format!("trigger:{}", &trig)));
    assert!(
        set.write_keys
            .contains(&format!("trigger.repetitions:{}", &trig))
    );
}

#[test]
fn execute_trigger_includes_access_from_trigger_instructions() {
    let kura = crate::kura::Kura::blank_kura_for_testing();
    let query = crate::query::store::LiveQueryStore::start_test();
    let state = State::new(World::default(), kura, query);
    let alice = iroha_test_samples::ALICE_ID.clone();

    let mut st_block = state.block(test_block_header(1));
    {
        let mut stx = st_block.transaction();
        let domain_id: DomainId = DomainId::try_new("wonderland", "universal").unwrap();
        Register::domain(Domain::new(domain_id.clone()))
            .execute(&alice, &mut stx)
            .unwrap();
        Register::account(new_wonderland_account(&alice))
            .execute(&alice, &mut stx)
            .unwrap();
        let asset_def_id: AssetDefinitionId = iroha_data_model::asset::AssetDefinitionId::new(
            DomainId::try_new("wonderland", "universal").unwrap(),
            "rose".parse().unwrap(),
        );
        Register::asset_definition({
            let __asset_definition_id = asset_def_id.clone();
            AssetDefinition::numeric(__asset_definition_id.clone())
                .with_name(__asset_definition_id.name().to_string())
        })
        .execute(&alice, &mut stx)
        .unwrap();
        let asset_id = AssetId::of(asset_def_id.clone(), alice.clone());
        let trigger_id: TriggerId = "mint_asset_trigger".parse().unwrap();
        let trigger = Trigger::new(
            trigger_id.clone(),
            alice_trigger_action(
                &trigger_id,
                Executable::from_iter([InstructionBox::from(Mint::asset_quantity(
                    1_u32,
                    asset_id.clone(),
                ))]),
            ),
        );
        Register::trigger(trigger)
            .execute(&alice, &mut stx)
            .unwrap();
        stx.apply();
    }
    st_block.commit().unwrap();

    let tx = alice_execute_trigger_transaction("mint_asset_trigger".parse().unwrap());
    let set = derive_for_transaction::<crate::state::StateView<'_>>(
        &tx,
        Some(&state.view()),
        IvmStrategy::Conservative,
    );

    let asset_def_id: AssetDefinitionId = iroha_data_model::asset::AssetDefinitionId::new(
        DomainId::try_new("wonderland", "universal").unwrap(),
        "rose".parse().unwrap(),
    );
    let asset_id = AssetId::of(asset_def_id.clone(), alice.clone());
    let asset_key = key_asset(&asset_id);
    let asset_def_key = key_asset_def(&asset_def_id);
    assert!(set.write_keys.contains(&asset_key));
    assert!(set.write_keys.contains(&asset_def_key));
}

#[test]
fn execute_trigger_includes_trigger_metadata_keys() {
    let kura = crate::kura::Kura::blank_kura_for_testing();
    let query = crate::query::store::LiveQueryStore::start_test();
    let state = State::new(World::default(), kura, query);
    let alice = iroha_test_samples::ALICE_ID.clone();

    let mut st_block = state.block(test_block_header(1));
    {
        let mut stx = st_block.transaction();
        Register::domain(Domain::new(
            DomainId::try_new("wonderland", "universal").unwrap(),
        ))
        .execute(&alice, &mut stx)
        .unwrap();
        Register::account(new_wonderland_account(&alice))
            .execute(&alice, &mut stx)
            .unwrap();
        let trigger_id: TriggerId = "meta_trigger".parse().unwrap();
        let key: Name = "flag".parse().unwrap();
        let trigger = Trigger::new(
            trigger_id.clone(),
            alice_trigger_action(
                &trigger_id,
                Executable::from_iter([InstructionBox::from(SetKeyValue::trigger(
                    trigger_id.clone(),
                    key.clone(),
                    iroha_primitives::json::Json::from(norito::json!("ok")),
                ))]),
            ),
        );
        Register::trigger(trigger)
            .execute(&alice, &mut stx)
            .unwrap();
        stx.apply();
    }
    st_block.commit().unwrap();

    let tx = alice_execute_trigger_transaction("meta_trigger".parse().unwrap());
    let set = derive_for_transaction::<crate::state::StateView<'_>>(
        &tx,
        Some(&state.view()),
        IvmStrategy::Conservative,
    );
    let detail_key = format!("trigger.detail:{}:{}", "meta_trigger", "flag");
    assert!(set.write_keys.contains(&detail_key));
}

#[test]
fn execute_trigger_uses_retained_entrypoint_hints_without_repreparing() {
    access_set_cache_clear();

    let fixture = IvmTriggerAccessTestFixture::new(TriggerEntrypointSelector::Retained);
    let set = fixture.derive();
    let prepared_cache = fixture.state.view().prepared_contract_cache();
    let prepared_after_first = prepared_cache.stats();
    let warm_set = fixture.derive();
    let prepared_after_second = prepared_cache.stats();

    let authority = &fixture.authority;
    let alice = authority;
    let trigger_id = &fixture.trigger_id;
    assert!(set.read_keys.contains(&format!("account:{authority}")));
    assert!(set.read_keys.contains(&format!("trigger:{trigger_id}")));
    assert!(
        set.write_keys
            .contains(&format!("trigger.repetitions:{trigger_id}"))
    );
    assert!(set.write_keys.contains(&format!("trigger:{trigger_id}")));
    assert!(set.write_keys.contains(&format!("tx.sequence:{alice}")));
    assert!(set.read_keys.contains(&fixture.hints.read_keys[0]));
    assert!(set.write_keys.contains(&fixture.hints.write_keys[0]));
    assert_eq!(warm_set, set);
    assert_eq!(
        prepared_after_second.hits,
        prepared_after_first.hits + 1,
        "warm trigger access should resolve solely by its retained deployable hash"
    );
    assert_eq!(
        prepared_after_second.preparations, prepared_after_first.preparations,
        "warm trigger access must not parse, hash, validate, or predecode again"
    );
    assert_eq!(
        prepared_after_second.runtime_template_builds, prepared_after_first.runtime_template_builds,
        "scheduler access derivation must not build a runtime template"
    );
    assert!(
        fixture
            .state
            .view()
            .world()
            .contract_manifests()
            .get(&fixture.code_hash)
            .is_some()
    );
}

#[test]
fn execute_trigger_without_selector_does_not_use_entrypoint_hints() {
    access_set_cache_clear();

    let fixture = IvmTriggerAccessTestFixture::new(TriggerEntrypointSelector::Missing);
    let set = fixture.derive();

    let authority = &fixture.authority;
    let trigger_id = &fixture.trigger_id;
    assert!(set.read_keys.contains(&format!("account:{authority}")));
    assert!(set.read_keys.contains(&format!("trigger:{trigger_id}")));
    assert!(set.write_keys.contains("*"));
    assert!(!set.read_keys.contains(&fixture.hints.read_keys[0]));
    assert!(!set.write_keys.contains(&fixture.hints.write_keys[0]));
    assert!(
        fixture
            .state
            .view()
            .world()
            .contract_manifests()
            .get(&fixture.code_hash)
            .is_some()
    );
}

#[test]
fn register_trigger_keys_cover_definition_and_repetitions() {
    use iroha_primitives::const_vec::ConstVec;
    let (alice, alice_keypair) = iroha_test_samples::gen_account_in("wonderland");
    let trig: TriggerId = "t_reg".parse().unwrap();
    let trigger = Trigger::new(
        trig.clone(),
        Action::new(
            ConstVec::<InstructionBox>::new_empty(),
            Repeats::Exactly(1),
            alice.clone(),
            ExecuteTriggerEventFilter::new()
                .for_trigger(trig.clone())
                .under_authority(alice.clone()),
        ),
    );
    let tx = signed_test_transaction(
        &alice,
        &alice_keypair,
        Executable::from_iter([InstructionBox::from(Register::trigger(trigger))]),
    );
    let set =
        derive_for_transaction::<crate::state::StateView<'_>>(&tx, None, IvmStrategy::Conservative);
    assert!(set.read_keys.contains(&format!("trigger:{trig}")));
    assert!(set.write_keys.contains(&format!("trigger:{trig}")));
    assert!(
        set.write_keys
            .contains(&format!("trigger.repetitions:{trig}"))
    );
}
