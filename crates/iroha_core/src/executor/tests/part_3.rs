#[test]
fn borrowed_overlay_apply_matches_owned_initial_executor_for_register_domain() {
    fn test_state() -> State {
        let wonderland_domain_id: DomainId =
            DomainId::try_new("wonderland", "universal").expect("domain id");
        let domain = Domain::new(wonderland_domain_id).build(&ALICE_ID);
        let alice_account = Account::new(ALICE_ID.clone()).build(&ALICE_ID);
        let world = World::with([domain], [alice_account], []);
        test_state_with_chain(world, ChainId::from("test-chain"))
    }

    let executor = super::Executor::Initial;
    let domain_id: DomainId =
        DomainId::try_new("borrowed-overlay", "universal").expect("domain id");

    let owned_state = test_state();
    let mut owned_block =
        owned_state.block(BlockHeader::new(nonzero!(1_u64), None, None, None, 0, 0));
    let mut owned_tx = owned_block.transaction();
    let owned_instruction = Register::domain(Domain::new(domain_id.clone())).into();
    executor
        .execute_instruction(&mut owned_tx, &ALICE_ID.clone(), owned_instruction)
        .expect("owned initial executor applies instruction");
    assert!(owned_tx.world.domains.get(&domain_id).is_some());

    let overlay_state = test_state();
    let mut overlay_block =
        overlay_state.block(BlockHeader::new(nonzero!(1_u64), None, None, None, 0, 0));
    let mut overlay_tx = overlay_block.transaction();
    let overlay_instruction = Register::domain(Domain::new(domain_id.clone())).into();
    let overlay = crate::pipeline::overlay::TxOverlay::from_instructions(vec![overlay_instruction]);
    overlay
        .apply_with_chunk(&mut overlay_tx, &ALICE_ID.clone(), 1)
        .expect("borrowed overlay applies instruction");
    assert!(overlay_tx.world.domains.get(&domain_id).is_some());
}

#[test]
fn initial_executor_rejects_raw_domain_registration_after_genesis() {
    use iroha_executor_data_model::permission::domain::CanRegisterDomain;

    let existing_domain = DomainId::try_new("wonderland", "universal").expect("existing domain id");
    let world = World::with(
        [Domain::new(existing_domain).build(&ALICE_ID)],
        [Account::new(ALICE_ID.clone()).build(&ALICE_ID)],
        [],
    );
    let state = test_state_with_chain(world, ChainId::from("raw-domain-registration"));
    let mut block = state.block(BlockHeader::new(nonzero!(2_u64), None, None, None, 0, 0));
    let mut state_transaction = block.transaction();
    Grant::account_permission(CanRegisterDomain, ALICE_ID.clone())
        .execute(&ALICE_ID, &mut state_transaction)
        .expect("seed legacy permission directly");

    let domain_id = DomainId::try_new("planned", "universal").expect("planned domain id");
    let error = super::Executor::Initial
        .execute_instruction(
            &mut state_transaction,
            &ALICE_ID,
            Register::domain(Domain::new(domain_id)).into(),
        )
        .expect_err("raw domain registration must be denied after genesis");

    assert!(
        matches!(error, ValidationFail::NotPermitted(ref message) if message.contains("reserved for genesis"))
    );
}

#[test]
fn initial_executor_allows_native_escrow_open_without_transfer_permission() {
    let seller = ALICE_ID.clone();
    let asset_definition_id = AssetDefinitionId::new(
        DomainId::try_new("wonderland", "universal").expect("domain id"),
        "xor".parse().expect("asset name"),
    );
    let domain = Domain::new(asset_definition_id.domain().clone()).build(&seller);
    let seller_account = Account::new(seller.clone()).build(&seller);
    let asset_definition = AssetDefinition::numeric(asset_definition_id.clone())
        .with_name("XOR".to_owned())
        .build(&seller);
    let seller_asset_id = AssetId::of(asset_definition_id.clone(), seller.clone());
    let seller_asset = Asset::new(seller_asset_id.clone(), Quantity::from(100_u64));
    let world = World::with_assets(
        [domain],
        [seller_account],
        [asset_definition],
        [seller_asset],
        [],
    );
    let state = test_state_with_chain(world, ChainId::from("test-chain"));
    let header = BlockHeader::new(nonzero!(1_u64), None, None, None, 0, 0);
    let mut block = state.block(header);
    let mut stx = block.transaction();
    stx.tx_call_hash = Some(Hash::prehashed([0xE5; Hash::LENGTH]));

    let escrow_id = EscrowId::new(Hash::new("executor-native-escrow-open"));
    let instruction = iroha_data_model::isi::escrow::OpenAssetEscrow::new(
        escrow_id,
        asset_definition_id.clone(),
        Quantity::from(40_u64),
    );
    let res = super::Executor::Initial.execute_instruction(
        &mut stx,
        &seller,
        InstructionBox::from(instruction),
    );
    assert!(
        res.is_ok(),
        "native escrow opening should not require generic CanTransferAsset permission: {res:?}"
    );

    let record = stx
        .world
        .asset_escrows
        .get(&escrow_id)
        .expect("escrow record");
    let custody_asset_id = AssetId::of(asset_definition_id, record.custody.clone());
    let seller_balance = stx
        .world
        .assets
        .get(&seller_asset_id)
        .map(|value| value.as_ref().clone())
        .expect("seller balance");
    let custody_balance = stx
        .world
        .assets
        .get(&custody_asset_id)
        .map(|value| value.as_ref().clone())
        .expect("custody balance");
    assert_eq!(seller_balance, Quantity::from(60_u64));
    assert_eq!(custody_balance, Quantity::from(40_u64));
}

#[test]
fn initial_executor_rejects_domainless_asset_definition_registration_after_genesis() {
    let alice_id = ALICE_ID.clone();
    let domain_id: DomainId = DomainId::try_new("wonderland", "universal").expect("domain id");
    let domain: Domain = Domain::new(domain_id.clone()).build(&alice_id);
    let alice_account = Account::new(alice_id.clone()).build(&alice_id);

    let world = World::with([domain], [alice_account], []);
    let state = state_with_committed_bootstrap(world);
    let header = BlockHeader::new(nonzero!(2_u64), None, None, None, 0, 0);
    let mut block = state.block(header);

    let executor = super::Executor::Initial;
    let asset_definition_id = AssetDefinitionId::from_uuid_bytes([
        0x2e, 0x3d, 0x34, 0xbe, 0xb8, 0xa8, 0x42, 0x39, 0xb3, 0xd9, 0x59, 0x07, 0x70, 0xf1, 0x18,
        0x9e,
    ])
    .expect("opaque asset definition id");
    let instruction = InstructionBox::from(Register::asset_definition(
        AssetDefinition::numeric(asset_definition_id.clone()).with_name("cbdc".to_owned()),
    ));

    let mut stx = block.transaction();
    let result = executor.execute_instruction(&mut stx, &alice_id, instruction);
    assert!(
        matches!(
            result,
            Err(ValidationFail::NotPermitted(ref message))
                if message.contains("domainless asset definitions may only be registered in genesis")
        ),
        "post-genesis opaque asset registration must fail closed: {result:?}"
    );
    assert!(
        stx.world.asset_definition(&asset_definition_id).is_err(),
        "a rejected opaque asset definition must not enter world state"
    );
}

#[test]
fn initial_executor_enforces_exact_pkr_mint_and_metadata_permissions() {
    let owner = ALICE_ID.clone();
    let retail = checked_account_id();
    let domain_id = DomainId::try_new("wonderland", "universal").expect("domain id");
    let pkr = AssetDefinitionId::from_uuid_bytes([
        0x5d, 0x9f, 0x4d, 0x8d, 0x11, 0x5a, 0x49, 0xc0, 0x95, 0x3a, 0x6a, 0x9b, 0xe8, 0x22, 0x77,
        0x01,
    ])
    .expect("opaque PKR definition id");
    let world = World::with(
        [Domain::new(domain_id).build(&owner)],
        [
            Account::new(owner.clone()).build(&owner),
            Account::new(retail.clone()).build(&retail),
        ],
        [AssetDefinition::numeric(pkr.clone())
            .with_name("PKR".to_owned())
            .build(&owner)],
    );
    let state = state_with_committed_bootstrap(world);
    let mut block = state.block(BlockHeader::new(nonzero!(2_u64), None, None, None, 0, 0));
    let mut stx = block.transaction();
    let executor = super::Executor::Initial;
    let retail_pkr = AssetId::new(pkr.clone(), retail.clone());

    let unprivileged_mint = executor.execute_instruction(
        &mut stx,
        &retail,
        InstructionBox::from(Mint::asset_quantity(1_u32, retail_pkr.clone())),
    );
    assert!(matches!(
        unprivileged_mint,
        Err(ValidationFail::NotPermitted(ref message))
            if message.contains("exact mint permission")
    ));

    let offline_key: Name = "offline.enabled".parse().expect("metadata key");
    let unprivileged_metadata = executor.execute_instruction(
        &mut stx,
        &retail,
        InstructionBox::from(iroha_data_model::isi::SetKeyValue::asset_definition(
            pkr.clone(),
            offline_key.clone(),
            Json::new(true),
        )),
    );
    assert!(
        matches!(
            unprivileged_metadata,
            Err(ValidationFail::NotPermitted(ref message))
                if message.contains("metadata")
        ),
        "unexpected unprivileged PKR metadata result: {unprivileged_metadata:?}"
    );

    stx.world.account_permissions.insert(
        retail.clone(),
        BTreeSet::from([
            Permission::from(executor_permission::asset::CanMintAssetWithDefinition {
                asset_definition: pkr.clone(),
            }),
            Permission::from(
                executor_permission::asset_definition::CanModifyAssetDefinitionMetadata {
                    asset_definition: pkr.clone(),
                },
            ),
        ]),
    );
    executor
        .execute_instruction(
            &mut stx,
            &retail,
            InstructionBox::from(Mint::asset_quantity(1_u32, retail_pkr.clone())),
        )
        .expect("the exact PKR definition mint grant must authorize minting");
    executor
        .execute_instruction(
            &mut stx,
            &retail,
            InstructionBox::from(iroha_data_model::isi::SetKeyValue::asset_definition(
                pkr.clone(),
                offline_key,
                Json::new(true),
            )),
        )
        .expect("the exact PKR metadata grant must authorize offline metadata changes");

    assert_eq!(
        stx.world
            .assets
            .get(&retail_pkr)
            .expect("minted retail PKR balance")
            .as_ref(),
        &Quantity::from(1_u32),
    );
    assert_eq!(
        stx.world
            .asset_definition(&pkr)
            .expect("PKR definition")
            .metadata()
            .get(&"offline.enabled".parse::<Name>().expect("metadata key")),
        Some(&Json::new(true)),
    );
}

#[test]
fn extract_transfer_asset_definition_ignores_register_asset_definition_instruction() {
    let asset_definition_id: AssetDefinitionId = AssetDefinitionId::new(
        DomainId::try_new("defs", "universal").expect("defs domain id"),
        "bond".parse().expect("asset definition name"),
    );
    let instruction = InstructionBox::from(Register::asset_definition(
        AssetDefinition::numeric(asset_definition_id).with_name("bond".to_owned()),
    ));

    assert!(
        extract_transfer_asset_definition(&instruction).is_none(),
        "register asset-definition instruction must not decode as transfer"
    );
}

#[test]
fn extract_register_asset_definition_accepts_register_asset_definition_instruction() {
    let asset_definition_id: AssetDefinitionId = AssetDefinitionId::new(
        DomainId::try_new("defs", "universal").expect("defs domain id"),
        "bond".parse().expect("asset definition name"),
    );
    let instruction = InstructionBox::from(Register::asset_definition(
        AssetDefinition::numeric(asset_definition_id.clone()).with_name("bond".to_owned()),
    ));

    let reg = extract_register_asset_definition(&instruction)
        .expect("expected to extract register asset-definition instruction");
    assert_eq!(reg.object().id(), &asset_definition_id);
}

#[test]
fn initial_executor_denies_transfer_domain_without_ownership() {
    let alice_id = ALICE_ID.clone();
    let users_domain_id: DomainId =
        DomainId::try_new("users", "universal").expect("users domain id");
    let foo_domain_id: DomainId = DomainId::try_new("foo", "universal").expect("foo domain id");
    let user1 = checked_account_id();
    let user2 = checked_account_id();

    let users_domain = Domain::new(users_domain_id.clone()).build(&user1);
    let foo_domain = Domain::new(foo_domain_id.clone()).build(&user1);
    let alice_account = Account::new(alice_id.clone()).build(&alice_id);
    let user1_account = Account::new(user1.clone()).build(&user1);
    let user2_account = Account::new(user2.clone()).build(&user2);

    let world = World::with(
        [users_domain, foo_domain],
        [alice_account, user1_account, user2_account],
        [],
    );
    let state = state_with_committed_bootstrap(world);
    let header = BlockHeader::new(nonzero!(2_u64), None, None, None, 0, 0);
    let mut block = state.block(header);

    let executor = super::Executor::Initial;
    let instruction = InstructionBox::from(Transfer::domain(
        user1.clone(),
        foo_domain_id,
        user2.clone(),
    ));
    let transfer = extract_transfer_domain(&instruction)
        .expect("expected to extract domain transfer from instruction");

    let mut stx = block.transaction();
    assert_eq!(
        stx.world
            .domain(&users_domain_id)
            .expect("users domain should exist")
            .owned_by(),
        &user1
    );
    assert_eq!(
        stx.world
            .domain(transfer.object())
            .expect("foo domain should exist")
            .owned_by(),
        &user1
    );
    let allowed = can_transfer_domain(&stx.world, &alice_id, &transfer, 0)
        .expect("domain transfer permission check");
    assert!(
        !allowed,
        "alice should not be allowed to transfer foo domain"
    );
    assert!(
        !(stx._curr_block.is_genesis() && stx.block_hashes.is_empty()),
        "test must execute in non-genesis context"
    );
    let res = executor.execute_instruction(&mut stx, &alice_id, instruction);
    assert!(
        matches!(res, Err(ValidationFail::NotPermitted(_))),
        "initial executor should deny domain transfer from another account, got: {res:?}"
    );
}

#[test]
fn initial_executor_denies_transfer_asset_by_asset_definition_domain_owner() {
    let alice_id = ALICE_ID.clone();
    let users_domain_id: DomainId =
        DomainId::try_new("users", "universal").expect("users domain id");
    let user1 = checked_account_id();
    let user2 = checked_account_id();

    let users_domain = Domain::new(users_domain_id.clone()).build(&alice_id);
    let alice_account = Account::new(alice_id.clone()).build(&alice_id);
    let user1_account = Account::new(user1.clone()).build(&user1);
    let user2_account = Account::new(user2.clone()).build(&user2);
    let asset_definition_id =
        AssetDefinitionId::new(users_domain_id.clone(), "coin".parse().unwrap());
    let asset_definition = AssetDefinition::numeric(asset_definition_id.clone())
        .with_name("coin".to_owned())
        .build(&user1);
    let transfer_asset_id = AssetId::new(asset_definition_id, user1.clone());
    let source_balance = Asset::new(transfer_asset_id.clone(), Quantity::from(10_u64));

    let world = World::with_assets(
        [users_domain],
        [alice_account, user1_account, user2_account],
        [asset_definition],
        [source_balance],
        [],
    );
    let state = state_with_committed_bootstrap(world);
    let header = BlockHeader::new(nonzero!(2_u64), None, None, None, 0, 0);
    let mut block = state.block(header);

    let instruction = InstructionBox::from(Transfer::asset_quantity(
        transfer_asset_id,
        1_u32,
        user2.clone(),
    ));
    let transfer = extract_transfer_asset(&instruction)
        .expect("expected to extract asset transfer from instruction");

    let mut stx = block.transaction();
    let allowed = can_transfer_asset(&stx.world, &alice_id, None, &transfer)
        .expect("asset transfer permission check");
    assert!(
        !allowed,
        "asset-definition domain ownership must not authorize transfers from another account"
    );
    let result = super::Executor::Initial.execute_instruction(&mut stx, &alice_id, instruction);
    assert!(
        matches!(
            result,
            Err(ValidationFail::NotPermitted(ref message))
                if message.contains("source asset owner must sign")
        ),
        "asset-definition domain owner bypass must fail before applying the transfer: {result:?}"
    );
}

#[test]
fn initial_executor_denies_transfer_asset_by_active_alias_domain_owner_for_all_shapes() {
    use iroha_data_model::{
        account::{
            AccountAddress,
            rekey::{AccountAlias, AccountAliasDomain},
        },
        nexus::DataSpaceCatalog,
        sns::{NameControllerV1, NameRecordV1},
    };

    let alias_domain_owner = ALICE_ID.clone();
    let source = checked_account_id();
    let destination = checked_account_id();
    let alias_domain_id = DomainId::try_new("fi", "universal").expect("alias domain id");
    let asset_domain_id = DomainId::try_new("assets", "universal").expect("asset domain id");
    let asset_definition_id =
        AssetDefinitionId::new(asset_domain_id.clone(), "coin".parse().unwrap());
    let source_asset_id = AssetId::new(asset_definition_id.clone(), source.clone());
    let mut world = World::with_assets(
        [
            Domain::new(alias_domain_id).build(&alias_domain_owner),
            Domain::new(asset_domain_id).build(&source),
        ],
        [
            Account::new(alias_domain_owner.clone()).build(&alias_domain_owner),
            Account::new(source.clone()).build(&source),
            Account::new(destination.clone()).build(&destination),
        ],
        [AssetDefinition::numeric(asset_definition_id)
            .with_name("coin".to_owned())
            .build(&source)],
        [Asset::new(source_asset_id.clone(), Quantity::from(10_u64))],
        [],
    );
    let alias = AccountAlias::new(
        "customer".parse().expect("alias label"),
        Some(AccountAliasDomain::new("fi".parse().expect("alias domain"))),
        DataSpaceId::UNIVERSAL,
    );
    let selector = crate::sns::selector_for_account_alias(&alias, &DataSpaceCatalog::default())
        .expect("account alias selector");
    let address = AccountAddress::from_account_id(&source).expect("source address");
    let lease = NameRecordV1::new(
        selector.clone(),
        source.clone(),
        vec![NameControllerV1::account(&address)],
        0,
        0,
        100,
        200,
        300,
        Metadata::default(),
    );
    world
        .smart_contract_state_mut_for_testing()
        .insert(crate::sns::record_storage_key(&selector), lease.encode());
    world.account_aliases.insert(alias.clone(), source.clone());
    world
        .account_aliases_by_account
        .insert(source.clone(), BTreeSet::from([alias.clone()]));
    world.account_rekey_records.insert(
        alias.clone(),
        iroha_data_model::account::rekey::AccountRekeyRecord::new(alias, source.clone()),
    );

    assert!(
        authority_owns_any_alias_domain(&world.view(), &alias_domain_owner, &source, 50)
            .expect("active alias-domain ownership check"),
        "fixture must prove that the attacker owns an active alias domain for the source"
    );

    let state = state_for_executor_testing(world);
    let mut block = state.block(BlockHeader::new(nonzero!(2_u64), None, None, None, 50, 0));
    let mut transaction = block.transaction();
    let transfer = Transfer::asset_quantity(source_asset_id, 1_u32, destination.clone());
    let boxed = InstructionBox::from(transfer.clone());
    let concrete = concrete_instruction_box!(Transfer<Asset, Quantity, Account>, transfer);

    let boxed_result =
        super::Executor::Initial.execute_instruction(&mut transaction, &alias_domain_owner, boxed);
    assert!(
        matches!(
            boxed_result,
            Err(ValidationFail::NotPermitted(ref message))
                if message.contains("source asset owner must sign")
        ),
        "active alias-domain ownership must not authorize TransferBox::Asset: {boxed_result:?}"
    );

    let concrete_result = super::Executor::Initial.execute_borrowed_overlay_instruction(
        &mut transaction,
        &alias_domain_owner,
        &concrete,
        None,
    );
    assert!(
        matches!(concrete_result, Err(ValidationFail::NotPermitted(_))),
        "active alias-domain ownership must not authorize a borrowed concrete transfer: {concrete_result:?}"
    );
}

#[test]
fn initial_executor_denies_transfer_asset_without_owner_signature() {
    let alice_id = ALICE_ID.clone();
    let users_domain_id: DomainId =
        DomainId::try_new("users", "universal").expect("users domain id");
    let user1 = checked_account_id();
    let user2 = checked_account_id();

    let users_domain = Domain::new(users_domain_id.clone()).build(&user1);
    let alice_account = Account::new(alice_id.clone()).build(&alice_id);
    let user1_account = Account::new(user1.clone()).build(&user1);
    let user2_account = Account::new(user2.clone()).build(&user2);

    let world = World::with(
        [users_domain],
        [alice_account, user1_account, user2_account],
        [],
    );
    let state = state_with_committed_bootstrap(world);
    let header = BlockHeader::new(nonzero!(2_u64), None, None, None, 0, 0);
    let mut block = state.block(header);

    let executor = super::Executor::Initial;
    let transfer_asset_id = AssetId::new(
        iroha_data_model::asset::AssetDefinitionId::new(
            DomainId::try_new("users", "universal").unwrap(),
            "coin".parse().unwrap(),
        ),
        user1.clone(),
    );
    let instruction = InstructionBox::from(Transfer::asset_quantity(
        transfer_asset_id,
        1_u32,
        user2.clone(),
    ));
    let transfer = extract_transfer_asset(&instruction)
        .expect("expected to extract asset transfer from instruction");

    let mut stx = block.transaction();
    let allowed = can_transfer_asset(&stx.world, &alice_id, None, &transfer)
        .expect("asset transfer permission check");
    assert!(
        !allowed,
        "alice should not be allowed to transfer user1's asset"
    );
    assert!(
        !(stx._curr_block.is_genesis() && stx.block_hashes.is_empty()),
        "test must execute in non-genesis context"
    );
    let res = executor.execute_instruction(&mut stx, &alice_id, instruction);
    match res {
        Err(ValidationFail::NotPermitted(msg)) => assert!(
            msg.contains("source asset owner must sign the transaction"),
            "unexpected rejection message: {msg}"
        ),
        other => panic!(
            "initial executor should deny asset transfer without owner signature, got: {other:?}"
        ),
    }
}

#[test]
fn initial_executor_allows_source_owner_and_both_exact_transfer_permissions() {
    let asset_domain_id = DomainId::try_new("assets", "universal").expect("asset domain id");
    let definition_owner = checked_account_id();
    let source = checked_account_id();
    let delegate = checked_account_id();
    let destination = checked_account_id();
    let asset_definition_id =
        AssetDefinitionId::new(asset_domain_id.clone(), "coin".parse().unwrap());
    let source_asset_id = AssetId::new(asset_definition_id.clone(), source.clone());

    let authorities = [
        ("source owner", source.clone(), None),
        (
            "asset-specific permission",
            delegate.clone(),
            Some(Permission::from(
                executor_permission::asset::CanTransferAsset {
                    asset: source_asset_id.clone(),
                },
            )),
        ),
        (
            "asset-definition permission",
            delegate.clone(),
            Some(Permission::from(
                executor_permission::asset::CanTransferAssetWithDefinition {
                    asset_definition: asset_definition_id.clone(),
                },
            )),
        ),
    ];

    for (case, authority, permission) in authorities {
        let mut world = World::with_assets(
            [Domain::new(asset_domain_id.clone()).build(&definition_owner)],
            [
                Account::new(definition_owner.clone()).build(&definition_owner),
                Account::new(source.clone()).build(&source),
                Account::new(delegate.clone()).build(&delegate),
                Account::new(destination.clone()).build(&destination),
            ],
            [AssetDefinition::numeric(asset_definition_id.clone())
                .with_name("coin".to_owned())
                .build(&definition_owner)],
            [Asset::new(source_asset_id.clone(), Quantity::from(10_u64))],
            [],
        );
        if let Some(permission) = permission {
            world
                .account_permissions
                .insert(authority.clone(), BTreeSet::from([permission]));
        }
        let state = state_for_executor_testing(world);
        let mut block = state.block(BlockHeader::new(nonzero!(2_u64), None, None, None, 0, 0));
        let mut transaction = block.transaction();
        transaction.tx_call_hash = Some(Hash::new(case.as_bytes()));
        let result = super::Executor::Initial.execute_instruction(
            &mut transaction,
            &authority,
            Transfer::asset_quantity(source_asset_id.clone(), 1_u32, destination.clone()).into(),
        );
        assert!(
            result.is_ok(),
            "{case} must authorize only its exact asset transfer: {result:?}"
        );
    }
}

#[test]
fn initial_executor_requires_an_active_consistent_contract_context_for_contract_assets() {
    let deployer = checked_account_id();
    let destination = checked_account_id();
    let contract_address = ContractAddress::derive(
        iroha_data_model::account::address::chain_discriminant(),
        &deployer,
        808,
        DataSpaceId::UNIVERSAL,
    )
    .expect("contract address");
    let contract_subject = contract_address.subject_id();
    let asset_definition_id = AssetDefinitionId::from_uuid_bytes([
        0xa8, 0xa8, 0xa8, 0xa8, 0xa8, 0xa8, 0x48, 0xa8, 0xa8, 0xa8, 0xa8, 0xa8, 0xa8, 0xa8, 0xa8,
        0xa8,
    ])
    .expect("opaque asset definition");
    let source_asset_id = AssetId::new(asset_definition_id.clone(), contract_subject.clone());
    let mut world = World::with_assets(
        [],
        [
            Account::new(deployer.clone()).build(&deployer),
            Account::new(contract_subject.clone()).build(&contract_subject),
            Account::new(destination.clone()).build(&destination),
        ],
        [AssetDefinition::numeric(asset_definition_id)
            .with_name("contract coin".to_owned())
            .build(&deployer)],
        [Asset::new(source_asset_id.clone(), Quantity::from(10_u64))],
        [],
    );
    let code_hash = Hash::new(b"contract-transfer-context");
    world
        .contract_instances
        .insert(contract_address.clone(), code_hash);
    world.contract_subject_bindings.insert(
        contract_address.clone(),
        crate::smartcontracts::code::ContractSubjectBinding::new(&contract_address),
    );
    world
        .contract_subject_addresses
        .insert(contract_subject.clone(), contract_address.clone());

    let state = state_for_executor_testing(world);
    let mut block = state.block(BlockHeader::new(nonzero!(2_u64), None, None, None, 0, 0));
    let mut transaction = block.transaction();
    transaction.tx_call_hash = Some(Hash::new(b"contract-transfer-test"));
    let context = ContractRuntimeExecutionContext {
        contract_address: contract_address.clone(),
        contract_subject: contract_subject.clone(),
        contract_alias: None,
        entrypoint: "execute".to_owned(),
    };
    let transfer = Transfer::asset_quantity(source_asset_id.clone(), 1_u32, destination.clone());
    let boxed = InstructionBox::from(transfer.clone());
    let concrete = concrete_instruction_box!(Transfer<Asset, Quantity, Account>, transfer);

    super::Executor::Initial
        .execute_borrowed_overlay_instruction(
            &mut transaction,
            &contract_subject,
            &boxed,
            Some(&context),
        )
        .expect("active contract subject must be able to transfer its own asset");
    let concrete_result = super::Executor::Initial.execute_borrowed_overlay_instruction(
        &mut transaction,
        &contract_subject,
        &concrete,
        Some(&context),
    );
    assert!(
        matches!(concrete_result, Err(ValidationFail::NotPermitted(_))),
        "borrowed concrete transfers must remain outside the admitted native surface: \
             {concrete_result:?}"
    );

    transaction
        .world
        .contract_subject_addresses
        .remove(contract_subject.clone());
    let missing_reverse_binding = super::Executor::Initial
        .execute_instruction_with_contract_runtime_context(
            &mut transaction,
            &contract_subject,
            Transfer::asset_quantity(source_asset_id.clone(), 1_u32, destination.clone()).into(),
            Some(&context),
        );
    assert!(
        matches!(
            missing_reverse_binding,
            Err(ValidationFail::NotPermitted(_))
        ),
        "a contract context without the canonical reverse subject binding must fail closed: \
             {missing_reverse_binding:?}"
    );
    transaction
        .world
        .contract_subject_addresses
        .insert(contract_subject.clone(), contract_address.clone());

    let inactive_address = ContractAddress::derive(
        iroha_data_model::account::address::chain_discriminant(),
        &deployer,
        809,
        DataSpaceId::UNIVERSAL,
    )
    .expect("inactive contract address");
    let inconsistent_context = ContractRuntimeExecutionContext {
        contract_address: inactive_address,
        contract_subject: contract_subject.clone(),
        contract_alias: None,
        entrypoint: "execute".to_owned(),
    };
    let rejected = super::Executor::Initial.execute_instruction_with_contract_runtime_context(
        &mut transaction,
        &contract_subject,
        Transfer::asset_quantity(source_asset_id, 1_u32, destination).into(),
        Some(&inconsistent_context),
    );
    assert!(
        matches!(rejected, Err(ValidationFail::NotPermitted(_))),
        "an inactive or inconsistent contract context must fail closed: {rejected:?}"
    );
}

enum ContractAssetTransferContextCase {
    BenefitSpend,
    NonBenefit,
}

fn assert_contract_runtime_context_cannot_bypass_asset_transfer(
    case: ContractAssetTransferContextCase,
) {
    let alice_id = ALICE_ID.clone();
    let users_domain_id: DomainId =
        DomainId::try_new("users", "universal").expect("users domain id");
    let defs_domain_id: DomainId = DomainId::try_new("defs", "universal").expect("defs domain id");
    let alice_domain_id: DomainId =
        DomainId::try_new("wonderland", "universal").expect("domain id");
    let user1 = checked_account_id();
    let user2 = checked_account_id();

    let users_domain = Domain::new(users_domain_id.clone()).build(&user1);
    let defs_domain = Domain::new(defs_domain_id.clone()).build(&user1);
    let alice_domain = Domain::new(alice_domain_id.clone()).build(&alice_id);
    let alice_account = Account::new(alice_id.clone()).build(&alice_id);
    let user1_account = Account::new(user1.clone()).build(&user1);
    let user2_account = Account::new(user2.clone()).build(&user2);
    let asset_definition_id: AssetDefinitionId =
        AssetDefinitionId::new(defs_domain_id.clone(), "coin".parse().unwrap());
    let asset_definition = AssetDefinition::numeric(asset_definition_id.clone())
        .with_name("coin".to_owned())
        .build(&user1);
    let transfer_asset_id = AssetId::new(asset_definition_id.clone(), user1.clone());
    let source_balance = Asset::new(transfer_asset_id.clone(), Quantity::from(10_u64));

    let world = World::with_assets(
        [alice_domain, users_domain, defs_domain],
        [alice_account, user1_account, user2_account],
        [asset_definition],
        [source_balance],
        [],
    );
    let state = state_with_committed_bootstrap(world);
    let header = BlockHeader::new(nonzero!(2_u64), None, None, None, 0, 0);
    let mut block = state.block(header);

    let executor = super::Executor::Initial;
    let instruction = InstructionBox::from(Transfer::asset_quantity(
        transfer_asset_id,
        1_u32,
        user2.clone(),
    ));
    let contract_address = ContractAddress::derive(
        iroha_config::parameters::defaults::common::chain_discriminant(),
        &alice_id,
        0,
        DataSpaceId::UNIVERSAL,
    )
    .expect("benefit contract address");
    let (entrypoint, tx_call_hash, failure_label) = match case {
        ContractAssetTransferContextCase::BenefitSpend => (
            "spend_to_merchant",
            Some(Hash::prehashed([0xE6; Hash::LENGTH])),
            "contract alias",
        ),
        ContractAssetTransferContextCase::NonBenefit => {
            ("create_tranche", None, "non-spend context")
        }
    };
    let context = ContractRuntimeExecutionContext {
        contract_subject: contract_address.subject_id(),
        contract_address,
        contract_alias: Some("benefit::benefit".parse().expect("benefit alias")),
        entrypoint: entrypoint.to_owned(),
    };

    let mut stx = block.transaction();
    stx.tx_call_hash = tx_call_hash;
    let result = executor.execute_instruction_with_contract_runtime_context(
        &mut stx,
        &alice_id,
        instruction,
        Some(&context),
    );
    match result {
        Err(ValidationFail::NotPermitted(message)) => assert!(
            message.contains("source asset owner must sign the transaction"),
            "unexpected rejection message: {message}"
        ),
        other => {
            panic!("{failure_label} must not bypass source-owner authorization, got: {other:?}")
        }
    }
}

#[test]
fn contract_runtime_context_alias_does_not_bypass_asset_transfer_authorization() {
    assert_contract_runtime_context_cannot_bypass_asset_transfer(
        ContractAssetTransferContextCase::BenefitSpend,
    );
}

#[test]
fn contract_runtime_context_does_not_bypass_non_benefit_spend_entrypoints() {
    assert_contract_runtime_context_cannot_bypass_asset_transfer(
        ContractAssetTransferContextCase::NonBenefit,
    );
}

#[test]
fn contract_runtime_context_alias_does_not_bypass_permission_grant_authorization() {
    let alice_id = ALICE_ID.clone();
    let beneficiary = checked_account_id();
    let domain_id: DomainId = DomainId::try_new("wonderland", "universal").expect("domain id");
    let domain = Domain::new(domain_id).build(&alice_id);
    let alice_account = Account::new(alice_id.clone()).build(&alice_id);
    let beneficiary_account = Account::new(beneficiary.clone()).build(&beneficiary);
    let world = World::with([domain], [alice_account, beneficiary_account], []);
    let state = state_with_committed_bootstrap(world);
    let header = BlockHeader::new(nonzero!(2_u64), None, None, None, 0, 0);
    let mut block = state.block(header);

    let raw = data_model_executor::Executor::new(IvmBytecode::from_compiled(
        generate_denied_program("executor denies permission grants"),
    ));
    let executor = super::Executor::UserProvided(
        super::LoadedExecutor::load(raw).expect("load denying executor"),
    );
    let instruction = InstructionBox::from(Grant::account_permission(
        Permission::new("BispSpend".to_owned(), Json::new(())),
        beneficiary.clone(),
    ));
    let contract_address = ContractAddress::derive(
        iroha_config::parameters::defaults::common::chain_discriminant(),
        &alice_id,
        0,
        DataSpaceId::UNIVERSAL,
    )
    .expect("bisp contract address");
    let context = ContractRuntimeExecutionContext {
        contract_subject: contract_address.subject_id(),
        contract_address,
        contract_alias: Some("bisp_bisp::sbp".parse().expect("bisp alias")),
        entrypoint: "create_tranche".to_owned(),
    };
    let mut stx = block.transaction();
    stx.tx_call_hash = Some(Hash::prehashed([0xE7; Hash::LENGTH]));
    let result = executor.execute_instruction_with_contract_runtime_context(
        &mut stx,
        &alice_id,
        instruction,
        Some(&context),
    );
    assert!(
        matches!(
            result,
            Err(ValidationFail::NotPermitted(ref message))
                if message.contains(
                    "deployed contracts may grant or revoke only exact CanInvokeContractEntrypoint tokens"
                )
        ),
        "contract alias must not bypass the common permission boundary: {result:?}"
    );
}

#[test]
fn initial_executor_contract_alias_never_bypasses_permission_grant_validation() {
    fn execute_case(
        alias: &str,
        entrypoint: &str,
        permission_name: &str,
    ) -> Result<(), ValidationFail> {
        let alice_id = ALICE_ID.clone();
        let beneficiary = checked_account_id();
        let domain_id = DomainId::try_new("wonderland", "universal").expect("domain id");
        let world = World::with(
            [Domain::new(domain_id).build(&alice_id)],
            [
                Account::new(alice_id.clone()).build(&alice_id),
                Account::new(beneficiary.clone()).build(&beneficiary),
            ],
            [],
        );
        let state = state_with_committed_bootstrap(world);
        let mut block = state.block(BlockHeader::new(nonzero!(2_u64), None, None, None, 0, 0));
        let contract_address = ContractAddress::derive(
            iroha_config::parameters::defaults::common::chain_discriminant(),
            &alice_id,
            0,
            DataSpaceId::UNIVERSAL,
        )
        .expect("contract address");
        let context = ContractRuntimeExecutionContext {
            contract_subject: contract_address.subject_id(),
            contract_address,
            contract_alias: Some(alias.parse().expect("contract alias")),
            entrypoint: entrypoint.to_owned(),
        };
        let instruction = InstructionBox::from(Grant::account_permission(
            Permission::new(permission_name.to_owned(), Json::new(())),
            beneficiary,
        ));
        super::Executor::Initial.execute_instruction_with_contract_runtime_context(
            &mut block.transaction(),
            &alice_id,
            instruction,
            Some(&context),
        )
    }

    for entrypoint in ["create_tranche", "set_beneficiary_spend_authority"] {
        assert!(matches!(
            execute_case("bisp_bisp::sbp", entrypoint, "BispSpend"),
            Err(ValidationFail::NotPermitted(_))
        ));
    }
    for (alias, entrypoint, permission) in [
        (
            "bisp_bisp::sbp",
            "grant_beneficiary_spend_permission",
            "BispSpend",
        ),
        ("bisp_bisp::sbp", "unrelated", "BispSpend"),
        ("unrelated::sbp", "create_tranche", "BispSpend"),
        ("bisp_bisp::sbp", "create_tranche", "CanSetParameters"),
    ] {
        assert!(
            matches!(
                execute_case(alias, entrypoint, permission),
                Err(ValidationFail::NotPermitted(_))
            ),
            "contract {alias}/{entrypoint} must not grant {permission}"
        );
    }
}

#[test]
fn initial_executor_contract_alias_never_bypasses_transfer_control_validation() {
    fn assert_rejected(result: Result<(), ValidationFail>, context: &str) {
        assert!(
            matches!(
                &result,
                Err(ValidationFail::NotPermitted(_)
                    | ValidationFail::InstructionFailed(
                        InstructionExecutionError::InvariantViolation(_)
                    ))
            ),
            "{context} must be rejected by authorization or the matching execution invariant: {result:?}"
        );
    }

    fn execute_case(
        alias: &str,
        entrypoint: &str,
        instruction_kind: &str,
        window: AssetTransferControlWindow,
    ) -> Result<(), ValidationFail> {
        let caller = ALICE_ID.clone();
        let owner = checked_account_id();
        let target = checked_account_id();
        let domain_id = DomainId::try_new("cbdc", "sbp").expect("domain id");
        let asset_definition_id =
            AssetDefinitionId::new(domain_id.clone(), "pkr".parse().expect("asset name"));
        let world = World::with(
            [Domain::new(domain_id).build(&owner)],
            [
                Account::new(caller.clone()).build(&caller),
                Account::new(owner.clone()).build(&owner),
                Account::new(target.clone()).build(&target),
            ],
            [AssetDefinition::numeric(asset_definition_id.clone())
                .with_name("PKR".to_owned())
                .build(&owner)],
        );
        let state = state_with_committed_bootstrap(world);
        let mut block = state.block(BlockHeader::new(nonzero!(2_u64), None, None, None, 0, 0));
        let instruction = match instruction_kind {
            "availability" => InstructionBox::from(SetAssetTransferAvailability::new(
                target,
                asset_definition_id,
                0,
                AssetTransferAvailability::Enabled,
                AssetTransferAvailability::Disabled,
                Some("branded contract availability fixture".to_owned()),
            )),
            "limit" => InstructionBox::from(SetAssetTransferControl::new(
                target,
                asset_definition_id,
                vec![iroha_data_model::asset::AssetTransferLimit {
                    window,
                    cap_amount: Some(Quantity::from(100_u32)),
                }],
            )),
            other => panic!("unsupported test instruction kind {other}"),
        };
        let contract_address = ContractAddress::derive(
            iroha_config::parameters::defaults::common::chain_discriminant(),
            &caller,
            0,
            DataSpaceId::UNIVERSAL,
        )
        .expect("contract address");
        let context = ContractRuntimeExecutionContext {
            contract_subject: contract_address.subject_id(),
            contract_address,
            contract_alias: Some(alias.parse().expect("contract alias")),
            entrypoint: entrypoint.to_owned(),
        };
        super::Executor::Initial.execute_instruction_with_contract_runtime_context(
            &mut block.transaction(),
            &caller,
            instruction,
            Some(&context),
        )
    }

    assert_rejected(
        execute_case(
            "apps_freeze::sbp",
            "apply_freeze",
            "availability",
            AssetTransferControlWindow::Day,
        ),
        "unprivileged branded freeze",
    );
    assert_rejected(
        execute_case(
            "apps_limits_update::sbp",
            "apply_limits",
            "limit",
            AssetTransferControlWindow::Day,
        ),
        "unprivileged branded limit update",
    );

    for (alias, entrypoint, kind, window) in [
        (
            "apps_freeze::sbp",
            "wrong",
            "availability",
            AssetTransferControlWindow::Day,
        ),
        (
            "wrong::sbp",
            "apply_freeze",
            "availability",
            AssetTransferControlWindow::Day,
        ),
        (
            "apps_freeze::sbp",
            "apply_freeze",
            "limit",
            AssetTransferControlWindow::Day,
        ),
        (
            "apps_limits_update::sbp",
            "apply_limits",
            "availability",
            AssetTransferControlWindow::Day,
        ),
        (
            "apps_limits_update::sbp",
            "apply_limits",
            "limit",
            AssetTransferControlWindow::Week,
        ),
    ] {
        assert_rejected(
            execute_case(alias, entrypoint, kind, window),
            &format!("contract {alias}/{entrypoint} must not emit {kind}/{window}"),
        );
    }
}

enum AssetDefinitionTransferAuthority {
    Unrelated,
    DefinitionDomainOwner,
}

fn assert_initial_executor_denies_asset_definition_transfer(
    case: AssetDefinitionTransferAuthority,
) {
    let alice_id = ALICE_ID.clone();
    let users_domain_id: DomainId =
        DomainId::try_new("users", "universal").expect("users domain id");
    let defs_domain_id: DomainId = DomainId::try_new("defs", "universal").expect("defs domain id");
    let user1 = checked_account_id();
    let user2 = checked_account_id();
    let alice_domain_id: DomainId =
        DomainId::try_new("wonderland", "universal").expect("domain id");

    let users_domain = Domain::new(users_domain_id.clone()).build(&user1);
    let (defs_owner, ownership_message, failure_message) = match case {
        AssetDefinitionTransferAuthority::Unrelated => (
            &user1,
            "alice should not be allowed to transfer user1-owned asset definition",
            "initial executor should deny asset-definition transfer from another account",
        ),
        AssetDefinitionTransferAuthority::DefinitionDomainOwner => (
            &alice_id,
            "definition-domain ownership must not authorize transfer without source ownership",
            "initial executor should deny asset-definition transfer by non-source owner",
        ),
    };
    let defs_domain = Domain::new(defs_domain_id.clone()).build(defs_owner);
    let alice_domain = Domain::new(alice_domain_id.clone()).build(&alice_id);
    let alice_account = Account::new(alice_id.clone()).build(&alice_id);
    let user1_account = Account::new(user1.clone()).build(&user1);
    let user2_account = Account::new(user2.clone()).build(&user2);

    let asset_definition_id: AssetDefinitionId = AssetDefinitionId::new(
        defs_domain_id.clone(),
        "bond".parse().expect("asset definition name"),
    );
    let asset_definition = AssetDefinition::numeric(asset_definition_id.clone())
        .with_name("bond".to_owned())
        .build(&user1);

    let world = World::with(
        [alice_domain, users_domain, defs_domain],
        [alice_account, user1_account, user2_account],
        [asset_definition],
    );
    let state = state_with_committed_bootstrap(world);
    let header = BlockHeader::new(nonzero!(2_u64), None, None, None, 0, 0);
    let mut block = state.block(header);

    let instruction = InstructionBox::from(Transfer::asset_definition(
        user1.clone(),
        asset_definition_id.clone(),
        user2.clone(),
    ));
    let transfer = extract_transfer_asset_definition(&instruction)
        .expect("expected to extract asset-definition transfer from instruction");

    let mut stx = block.transaction();
    let allowed = can_transfer_asset_definition(&stx.world, &alice_id, &transfer)
        .expect("asset-definition transfer permission check");
    assert!(!allowed, "{ownership_message}");
    let res = super::Executor::Initial.execute_instruction(&mut stx, &alice_id, instruction);
    match res {
        Err(ValidationFail::NotPermitted(msg)) => assert!(
            msg.contains("Can't transfer asset definition"),
            "unexpected rejection message: {msg}"
        ),
        other => panic!("{failure_message}, got: {other:?}"),
    }
}

#[test]
fn initial_executor_denies_transfer_asset_definition_without_ownership() {
    assert_initial_executor_denies_asset_definition_transfer(
        AssetDefinitionTransferAuthority::Unrelated,
    );
}

#[test]
fn initial_executor_denies_transfer_asset_definition_by_definition_domain_owner() {
    assert_initial_executor_denies_asset_definition_transfer(
        AssetDefinitionTransferAuthority::DefinitionDomainOwner,
    );
}

enum NftTransferAuthority {
    Unrelated,
    NftDomainOwner,
}

fn assert_initial_executor_nft_transfer(case: NftTransferAuthority) {
    let alice_id = ALICE_ID.clone();
    let users_domain_id: DomainId =
        DomainId::try_new("users", "universal").expect("users domain id");
    let user1 = checked_account_id();
    let user2 = checked_account_id();
    let alice_domain_id: DomainId =
        DomainId::try_new("wonderland", "universal").expect("domain id");

    let (users_domain_owner, expected_allowed) = match case {
        NftTransferAuthority::Unrelated => (&user1, false),
        NftTransferAuthority::NftDomainOwner => (&alice_id, true),
    };
    let users_domain = Domain::new(users_domain_id.clone()).build(users_domain_owner);
    let alice_domain = Domain::new(alice_domain_id.clone()).build(&alice_id);
    let alice_account = Account::new(alice_id.clone()).build(&alice_id);
    let user1_account = Account::new(user1.clone()).build(&user1);
    let user2_account = Account::new(user2.clone()).build(&user2);
    let nft_id: NftId = "ticket$users.universal".parse().expect("nft id");
    let nft = Nft::new(nft_id.clone(), Metadata::default()).build(&user1);

    let world = World::with_assets(
        [alice_domain, users_domain],
        [alice_account, user1_account, user2_account],
        [],
        [],
        [nft],
    );
    let state = state_with_committed_bootstrap(world);
    let header = BlockHeader::new(nonzero!(2_u64), None, None, None, 0, 0);
    let mut block = state.block(header);

    let instruction =
        InstructionBox::from(Transfer::nft(user1.clone(), nft_id.clone(), user2.clone()));
    let transfer = extract_transfer_nft(&instruction)
        .expect("expected to extract nft transfer from instruction");

    let mut stx = block.transaction();
    let allowed =
        can_transfer_nft(&stx.world, &alice_id, &transfer).expect("nft transfer permission check");
    assert_eq!(
        allowed, expected_allowed,
        "NFT transfer policy decision must match the authority case"
    );
    let result = super::Executor::Initial.execute_instruction(&mut stx, &alice_id, instruction);
    if expected_allowed {
        assert!(
            result.is_ok(),
            "nft-domain owner transfer should succeed, got {result:?}"
        );
    } else {
        match result {
            Err(ValidationFail::NotPermitted(message)) => assert!(
                message.contains("Can't transfer NFT"),
                "unexpected rejection message: {message}"
            ),
            other => panic!(
                "initial executor should deny nft transfer from another account, got: {other:?}"
            ),
        }
    }
}

#[test]
fn initial_executor_denies_transfer_nft_without_ownership() {
    assert_initial_executor_nft_transfer(NftTransferAuthority::Unrelated);
}

#[test]
fn initial_executor_allows_transfer_nft_by_nft_domain_owner() {
    assert_initial_executor_nft_transfer(NftTransferAuthority::NftDomainOwner);
}

#[test]
fn initial_executor_denies_nft_metadata_edit_in_transaction() {
    let (bob_id, bob_kp) = gen_account_in("wonderland");
    let domain_id: DomainId = DomainId::try_new("wonderland", "universal").expect("domain id");
    let domain: Domain = Domain::new(domain_id.clone()).build(&ALICE_ID);
    let alice_account = Account::new(ALICE_ID.clone()).build(&ALICE_ID);
    let bob_account = Account::new(bob_id.clone()).build(&bob_id);
    let nft_id: NftId = "nft_owner_modify$wonderland.universal"
        .parse()
        .expect("nft id");
    let nft = Nft::new(nft_id.clone(), Metadata::default()).build(&bob_id);

    let world = World::with_assets([domain], [alice_account, bob_account], [], [], [nft]);
    let chain: ChainId = "test-chain".parse().unwrap();
    let state = test_state_with_chain(world, chain.clone());
    let header = BlockHeader::new(nonzero!(2_u64), None, None, None, 0, 0);
    let mut block = state.block(header);

    let instruction = SetKeyValue::nft(nft_id, "foo".parse().expect("key"), "value");
    let tx = TransactionBuilder::new(
        chain,
        bob_id.clone(),
        iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
    )
    .with_instructions([instruction])
    .sign(bob_kp.private_key());

    let executor = super::Executor::Initial;
    let mut ivm_cache = crate::smartcontracts::ivm::cache::IvmCache::new();
    let mut stx = block.transaction();
    let res = executor.execute_transaction(&mut stx, &bob_id, tx, &mut ivm_cache);
    assert!(
        matches!(res, Err(ValidationFail::NotPermitted(_))),
        "initial executor should deny NFT metadata edits by non-domain owners"
    );
}

#[test]
fn bench_profile_runs_without_logger() {
    let authority = ALICE_ID.clone();
    let account = Account::new(authority.clone()).build(&authority);
    let world = World::with([], [account], []);
    let state = state_with_blank_stores(world);
    let mut block = state.block(BlockHeader::new(nonzero!(1_u64), None, None, None, 0, 0));
    let mut tx = block.transaction();
    let executor = super::Executor::default();
    let instr: InstructionBox = Log::new(Level::INFO, "bench profile".to_owned()).into();

    executor
        .execute_instruction_with_profile(
            &mut tx,
            &authority,
            instr,
            InstructionExecutionProfile::Bench,
        )
        .expect("bench profile should execute without logger");
}

#[test]
fn multisig_account_direct_signing_is_rejected() {
    let domain_id: DomainId = DomainId::try_new("wonderland", "universal").expect("domain id");
    let chain: iroha_data_model::ChainId = "multisig-direct-sign".parse().unwrap();
    let signer = checked_keypair();
    let member = iroha_data_model::account::MultisigMember::new(signer.public_key().clone(), 1)
        .expect("valid member");
    let policy = iroha_data_model::account::MultisigPolicy::new(1, vec![member]).expect("policy");
    let multisig_id = AccountId::new_multisig(policy);

    let domain: Domain = Domain::new(domain_id.clone()).build(&multisig_id);
    let multisig_account = Account::new(multisig_id.clone()).build(&multisig_id);

    let world = World::with([domain], [multisig_account], []);
    let state = state_with_blank_stores(world);
    let block_header = BlockHeader::new(nonzero!(1_u64), None, None, None, 0, 0);
    let mut block = state.block(block_header);

    let builder = TransactionBuilder::new(
        chain,
        multisig_id.clone(),
        iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
    )
    .with_executable(Executable::Instructions(Vec::new().into()));
    let signature = Signature::try_new(signer.private_key(), &builder.payload_hash_bytes())
        .expect("fixture signer should sign the multisig-authority payload prehash");
    let tx = builder.build_with_signature(signature);

    let executor = super::Executor::Initial;
    let mut ivm_cache = crate::smartcontracts::ivm::cache::IvmCache::new();

    let mut stx = block.transaction();
    let res = executor.execute_transaction(&mut stx, &multisig_id, tx, &mut ivm_cache);
    match res {
        Err(ValidationFail::NotPermitted(msg)) => assert!(
            msg.contains("direct signing with multisig accounts is forbidden"),
            "unexpected message: {msg}"
        ),
        other => panic!("expected multisig direct signing rejection, got {other:?}"),
    }
    #[cfg(feature = "telemetry")]
    {
        assert_eq!(
            stx.telemetry
                .metrics_ref()
                .multisig_direct_sign_reject_total
                .get(),
            1
        );
    }
}

// Shared test helpers for generating or loading executor bytecode
fn read_default_bytecode() -> Option<Vec<u8>> {
    std::env::var_os("IROHA_TEST_USE_DEFAULT_EXECUTOR")?;
    let path1 =
        std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../defaults/executor.to");
    if let Ok(b) = std::fs::read(&path1) {
        return Some(b);
    }
    if let Ok(b) = std::fs::read("defaults/executor.to") {
        return Some(b);
    }
    None
}

fn generate_migration_program(
    verdict: &Result<ExecutorDataModel, iroha_data_model::ValidationFail>,
) -> Vec<u8> {
    use norito::codec::Encode as _;
    let payload = match verdict {
        Ok(model) => MigrationResultPayload::Ok(model.clone()),
        Err(err) => MigrationResultPayload::Err(err.clone()),
    };
    let verdict_bytes = payload.encode();
    build_program_from_encoded_result(&verdict_bytes)
}

fn generate_ok_program() -> Vec<u8> {
    let verdict = Ok(());
    generate_verdict_program(&verdict)
}

fn executor_result_test_context() -> ExecutorContext {
    ExecutorContext {
        authority: ALICE_ID.clone(),
        curr_block: BlockHeader::new(nonzero!(1_u64), None, None, None, 0, 0),
    }
}

fn loaded_executor_with_result_prefix(declared_len: u64, encoded_payload: &[u8]) -> LoadedExecutor {
    let mut program = build_program_from_encoded_result(encoded_payload);
    let parsed = ivm::ProgramMetadata::parse(&program).expect("parse executor test program");
    let literal_section = parsed
        .literal_section
        .expect("encoded result program has a literal section");
    program[literal_section.data_start..literal_section.data_start + 8]
        .copy_from_slice(&declared_len.to_le_bytes());
    let raw = data_model_executor::Executor::new(IvmBytecode::from_compiled(program));
    LoadedExecutor::load(raw).expect("load executor test program")
}

fn loaded_executor_returning_past_heap_result() -> LoadedExecutor {
    let metadata = ivm::ProgramMetadata {
        version_major: 1,
        version_minor: 0,
        mode: 0,
        vector_length: 0,
        max_cycles: 100_000,
        abi_version: 1,
    };
    let mut program = metadata.encode();
    let mut displacement = Memory::HEAP_MAX_SIZE - EXECUTOR_LENGTH_PREFIX_BYTES_U64;
    while displacement != 0 {
        let chunk = displacement.min(127);
        program.extend_from_slice(
            &ivm::kotodama::wide::encode_addi(
                10,
                10,
                i8::try_from(chunk).expect("bounded ADDI chunk"),
            )
            .to_le_bytes(),
        );
        displacement -= chunk;
    }
    program.extend_from_slice(&ivm::kotodama::wide::encode_move(11, 0).to_le_bytes());
    program.extend_from_slice(&ivm::kotodama::wide::encode_addi(11, 11, 16).to_le_bytes());
    program.extend_from_slice(&ivm::kotodama::wide::encode_store64(10, 11, 0).to_le_bytes());
    program.extend_from_slice(&ivm::encoding::wide::encode_halt().to_le_bytes());

    let raw = data_model_executor::Executor::new(IvmBytecode::from_compiled(program));
    LoadedExecutor::load(raw).expect("load past-heap executor test program")
}

fn assert_executor_result_length_rejected_by_validation_and_migration(
    declared_len: u64,
    expected_message: &str,
) {
    let loaded = loaded_executor_with_result_prefix(declared_len, &[]);
    let context = executor_result_test_context();
    let validation_payload = ValidatePayload {
        context: context.clone(),
        target: 0_u8,
    };
    let validation_result = run_executor_validation(
        &loaded,
        &validation_payload,
        "hostile-output-test",
        1_000_000,
        Memory::HEAP_MAX_SIZE,
    );
    let validation_error = match validation_result {
        Err(error) => error,
        Ok(_) => panic!("hostile validation result must be rejected"),
    };
    assert!(
        validation_error.to_string().contains(expected_message),
        "unexpected validation error: {validation_error}"
    );

    let migration_error =
        run_executor_migration(&loaded, &context, 1_000_000, Memory::HEAP_MAX_SIZE)
            .expect_err("hostile migration result must be rejected");
    assert!(
        migration_error.to_string().contains(expected_message),
        "unexpected migration error: {migration_error}"
    );
}

#[test]
fn executor_result_reader_rejects_short_and_gigabyte_prefixes_in_both_paths() {
    assert_executor_result_length_rejected_by_validation_and_migration(
        EXECUTOR_LENGTH_PREFIX_BYTES_U64 - 1,
        "shorter than its fixed u64 length prefix",
    );
    assert_executor_result_length_rejected_by_validation_and_migration(
        u64::from(u32::MAX),
        "length exceeds the 1048576-byte limit",
    );
    assert_executor_result_length_rejected_by_validation_and_migration(
        1_u64 << 32,
        "length exceeds the 1048576-byte limit",
    );
}

#[test]
fn executor_result_reader_rejects_ranges_past_readable_memory_in_both_paths() {
    let loaded = loaded_executor_returning_past_heap_result();
    let context = executor_result_test_context();
    let validation_result = run_executor_validation(
        &loaded,
        &ValidatePayload {
            context: context.clone(),
            target: 0_u8,
        },
        "past-heap-output-test",
        100_000,
        Memory::HEAP_MAX_SIZE,
    );
    let validation_error = match validation_result {
        Err(error) => error,
        Ok(_) => panic!("past-heap validation result must be rejected"),
    };
    assert!(
        validation_error
            .to_string()
            .contains("is not fully readable"),
        "unexpected validation error: {validation_error}"
    );

    let migration_error = run_executor_migration(&loaded, &context, 100_000, Memory::HEAP_MAX_SIZE)
        .expect_err("past-heap migration result must be rejected");
    assert!(
        migration_error
            .to_string()
            .contains("is not fully readable"),
        "unexpected migration error: {migration_error}"
    );
}

#[test]
fn migration_result_requires_a_canonical_complete_payload() {
    let discriminant_only = [0_u8; 4];
    let mut discriminant_only_slice = discriminant_only.as_slice();
    assert!(
        MigrationResultPayload::decode(&mut discriminant_only_slice).is_err(),
        "an Ok discriminant without an ExecutorDataModel must not decode"
    );

    let canonical_unit = MigrationUnitPayload::Ok(()).encode();
    assert_eq!(
        canonical_unit.as_slice(),
        discriminant_only.as_slice(),
        "the discriminant-only bytes are instead a complete unit-success payload"
    );
    let context = executor_result_test_context();
    let declared_len = EXECUTOR_LENGTH_PREFIX_BYTES_U64
        + u64::try_from(discriminant_only.len()).expect("bounded migration result");
    let unit_success =
        loaded_executor_with_result_prefix(declared_len, discriminant_only.as_slice());
    assert_eq!(
        run_executor_migration(&unit_success, &context, 1_000_000, Memory::HEAP_MAX_SIZE,)
            .expect("a canonical unit-success migration result must be accepted"),
        None,
        "the unit-success payload must not install an empty data model"
    );

    let model = initial_executor_data_model_fallback();
    let canonical = MigrationResultPayload::Ok(model.clone()).encode();
    let declared_len = EXECUTOR_LENGTH_PREFIX_BYTES_U64
        + u64::try_from(canonical.len()).expect("bounded migration result");
    let complete = loaded_executor_with_result_prefix(declared_len, canonical.as_slice());
    assert_eq!(
        run_executor_migration(&complete, &context, 1_000_000, Memory::HEAP_MAX_SIZE)
            .expect("a canonical complete migration result must be accepted"),
        Some(model)
    );

    let mut non_canonical = canonical;
    non_canonical.push(0);
    let declared_len = EXECUTOR_LENGTH_PREFIX_BYTES_U64
        + u64::try_from(non_canonical.len()).expect("bounded migration result");
    let trailing = loaded_executor_with_result_prefix(declared_len, non_canonical.as_slice());
    let trailing_error =
        run_executor_migration(&trailing, &context, 1_000_000, Memory::HEAP_MAX_SIZE)
            .expect_err("a migration result with trailing bytes must be rejected");
    assert!(
        trailing_error
            .to_string()
            .contains("undecodable or non-canonical"),
        "unexpected non-canonical migration result error: {trailing_error}"
    );
}

#[test]
fn executor_result_reader_preserves_legitimate_validation_and_migration_results() {
    let context = executor_result_test_context();
    let validation_verdict: Result<(), ValidationFail> = Ok(());
    let validation = loaded_executor_with_result_prefix(
        EXECUTOR_LENGTH_PREFIX_BYTES_U64
            + u64::try_from(validation_verdict.encode().len()).expect("bounded verdict"),
        &validation_verdict.encode(),
    );
    let report = run_executor_validation(
        &validation,
        &ValidatePayload {
            context: context.clone(),
            target: 0_u8,
        },
        "legitimate-output-test",
        1_000_000,
        Memory::HEAP_MAX_SIZE,
    )
    .expect("legitimate validation result is readable");
    assert!(report.verdict.is_ok());

    let migration_verdict = MigrationUnitPayload::Ok(()).encode();
    let migration = loaded_executor_with_result_prefix(
        EXECUTOR_LENGTH_PREFIX_BYTES_U64
            + u64::try_from(migration_verdict.len()).expect("bounded migration result"),
        &migration_verdict,
    );
    assert_eq!(
        run_executor_migration(&migration, &context, 1_000_000, Memory::HEAP_MAX_SIZE,)
            .expect("legitimate migration result is readable"),
        None
    );
}

fn contract_program_with_entrypoint(entrypoint: &str, permission: Option<&str>) -> (Vec<u8>, u64) {
    use iroha_data_model::smart_contract::manifest::EntryPointKind;

    contract_program_with_entrypoint_kind(entrypoint, EntryPointKind::Kotoage, permission)
}

fn contract_program_with_entrypoint_kind(
    entrypoint: &str,
    kind: iroha_data_model::smart_contract::manifest::EntryPointKind,
    permission: Option<&str>,
) -> (Vec<u8>, u64) {
    use ivm::{EmbeddedContractInterfaceV1, EmbeddedEntrypointDescriptor, ProgramMetadata};

    let descriptor = EmbeddedEntrypointDescriptor {
        name: entrypoint.to_owned(),
        kind,
        params: Vec::new(),
        argument_schema: None,
        return_type: None,
        return_schema: None,
        permission: permission.map(str::to_owned),
        read_keys: Vec::new(),
        write_keys: Vec::new(),
        access_hints_complete: Some(true),
        access_hints_skipped: Vec::new(),
        triggers: Vec::new(),
        entry_pc: 0,
    };
    let interface = EmbeddedContractInterfaceV1 {
        seiyaku_name: "TestContract".to_owned(),
        compiler_fingerprint: "executor-test".to_owned(),
        abi_hash: ivm::syscalls::compute_abi_hash(ivm::SyscallPolicy::AbiV1),
        features_bitmap: 0,
        access_set_hints: None,
        kotoba: Vec::new(),
        entrypoints: vec![descriptor],
        error_codes: Vec::new(),
        states: Vec::new(),
    };
    let interface_section = interface.encode_section();
    let expected_entrypoint_pc =
        u64::try_from(interface_section.len()).expect("section length fits u64");
    let metadata = ProgramMetadata {
        version_major: 1,
        version_minor: 1,
        mode: 0,
        vector_length: 0,
        max_cycles: 1_000_000,
        abi_version: 1,
    };
    let mut program = metadata.encode();
    program.extend_from_slice(&interface_section);
    program.extend_from_slice(&ivm::encoding::wide::encode_halt().to_le_bytes());
    (program, expected_entrypoint_pc)
}

fn contract_program_with_private_input_entrypoint(
    entrypoint: &str,
    kind: iroha_data_model::smart_contract::manifest::EntryPointKind,
) -> Vec<u8> {
    use ivm::{EmbeddedContractInterfaceV1, EmbeddedEntrypointDescriptor, ProgramMetadata};

    let descriptor = EmbeddedEntrypointDescriptor {
        name: entrypoint.to_owned(),
        kind,
        params: Vec::new(),
        argument_schema: None,
        return_type: None,
        return_schema: None,
        permission: (kind == iroha_data_model::smart_contract::manifest::EntryPointKind::Kotoage)
            .then(|| "ExecutePrivate".to_owned()),
        read_keys: Vec::new(),
        write_keys: Vec::new(),
        access_hints_complete: Some(true),
        access_hints_skipped: Vec::new(),
        triggers: Vec::new(),
        entry_pc: 0,
    };
    let interface = EmbeddedContractInterfaceV1 {
        seiyaku_name: "PrivateInputContract".to_owned(),
        compiler_fingerprint: "executor-private-input-test".to_owned(),
        abi_hash: ivm::syscalls::compute_abi_hash(ivm::SyscallPolicy::AbiV1),
        features_bitmap: ivm::CONTRACT_FEATURE_BIT_ZK,
        access_set_hints: None,
        kotoba: Vec::new(),
        entrypoints: vec![descriptor],
        error_codes: Vec::new(),
        states: Vec::new(),
    };
    let metadata = ProgramMetadata {
        version_major: 1,
        version_minor: 1,
        mode: ivm::ivm_mode::ZK,
        vector_length: 0,
        max_cycles: 1_000_000,
        abi_version: 1,
    };
    let mut program = metadata.encode();
    program.extend_from_slice(&interface.encode_section());
    program.extend_from_slice(
        &ivm::encoding::wide::encode_sys(
            ivm::instruction::wide::system::SCALL,
            ivm::syscalls::SYSCALL_GET_PRIVATE_INPUT as u8,
        )
        .to_le_bytes(),
    );
    program.extend_from_slice(&ivm::encoding::wide::encode_halt().to_le_bytes());
    program
}

fn prepared_parameterized_trigger_contract() -> ivm::PreparedContract {
    let source = r#"
seiyaku TriggerArguments {
  kotoage fn run(quantity val) authorize("Admin") {
    let _val = val;
  }
}
"#;
    let code = ivm::KotodamaCompiler::new()
        .compile_source(source)
        .expect("compile parameterized trigger callback");
    ivm::prepare_contract(Arc::<[u8]>::from(code)).expect("prepare parameterized trigger callback")
}

#[test]
fn protected_contract_call_is_denied_before_argument_record_decode() {
    const REQUIRED_PERMISSION: &str = "CanInvokeContractEntrypoint";
    let (program, manifest) = ivm::KotodamaCompiler::new()
        .compile_source_with_manifest(
            r#"
seiyaku GuardedValue {
  kotoage fn write(int value) authorize("CanInvokeContractEntrypoint") {
    ledger::account::set_detail(
      account: context::authority(),
      key: Name::parse("guarded_value"),
      value: Json::parse("{\"authorized\":true}")
    );
  }
}
"#,
        )
        .expect("compile parameterized protected contract");
    let parsed = ivm::ProgramMetadata::parse(&program).expect("parse protected contract");
    let schema = parsed
        .contract_interface
        .as_ref()
        .and_then(|interface| {
            interface
                .entrypoints
                .iter()
                .find(|entry| entry.name == "write")
        })
        .and_then(|entry| entry.argument_schema.as_ref())
        .expect("write argument schema");
    let arguments =
        ivm::encode_argument_record_from_json(schema, &Json::from(norito::json!({ "value": "7" })))
            .expect("encode valid protected arguments");
    let arguments =
        iroha_data_model::transaction::executable::ContractArgumentRecord::try_new(arguments)
            .expect("bounded protected arguments");

    let chain_id = ChainId::from("protected-direct-call");
    let authority = ALICE_ID.clone();
    let domain =
        Domain::new(DomainId::try_new("wonderland", "universal").expect("valid domain id"))
            .build(&authority);
    let account = Account::new(authority.clone()).build(&authority);
    let mut world = World::with([domain], [account], []);
    let code_hash = ivm::contract_code_hash(&program);
    let contract_address = universal_contract_address(&authority, 0);
    let metadata_marker: Name = "guarded_value"
        .parse()
        .expect("valid direct-call metadata marker");
    world.contract_code.insert(code_hash, program);
    world
        .contract_manifests
        .insert(code_hash, manifest.signed(&ALICE_KEYPAIR));
    world
        .contract_instances
        .insert(contract_address.clone(), code_hash);
    let state = test_state_with_chain(world, chain_id.clone());
    let transaction = TransactionBuilder::new(
        chain_id,
        authority.clone(),
        iroha_data_model::transaction::FeePaymentIntent::authority(
            Vec::new(),
            core::num::NonZeroU64::new(50_000_000),
        ),
    )
    .with_executable(Executable::ContractCall(ContractInvocation {
        contract_address: contract_address.clone(),
        expected_code_hash: code_hash,
        entrypoint: "write".to_owned(),
        arguments: Some(arguments),
    }))
    .sign(ALICE_KEYPAIR.private_key());
    let mut block = state.block(BlockHeader::new(nonzero!(1_u64), None, None, None, 0, 0));
    let mut state_tx = block.transaction();
    let mut ivm_cache = IvmCache::new();

    ivm::reset_argument_record_decode_count();
    let error = super::Executor::Initial
        .execute_transaction(
            &mut state_tx,
            &authority,
            transaction.clone(),
            &mut ivm_cache,
        )
        .expect_err("missing entrypoint permission must deny the direct call");

    assert!(
        error.to_string().contains(REQUIRED_PERMISSION),
        "unexpected direct contract authorization error: {error}"
    );
    assert_eq!(
        ivm::argument_record_decode_count(),
        0,
        "denied direct-call arguments must remain undecoded"
    );
    assert!(
        state_tx
            .world
            .account(&authority)
            .expect("authority account")
            .metadata()
            .get(&metadata_marker)
            .is_none(),
        "denied direct contract call must apply no queued effect"
    );

    let entrypoint_permission: Permission =
        iroha_executor_data_model::permission::smart_contract::CanInvokeContractEntrypoint {
            contract: contract_address.clone(),
            entrypoint: "write".to_owned(),
        }
        .into();
    Grant::account_permission(entrypoint_permission.clone(), authority.clone())
        .execute(&authority, &mut state_tx)
        .expect("grant direct-call entrypoint permission");
    ivm::reset_argument_record_decode_count();
    super::Executor::Initial
        .execute_transaction(
            &mut state_tx,
            &authority,
            transaction.clone(),
            &mut ivm_cache,
        )
        .expect("granted direct contract call must execute");
    assert_eq!(
        ivm::argument_record_decode_count(),
        1,
        "granted direct-call arguments must be prepared exactly once"
    );
    let authorized_marker = state_tx
        .world
        .account(&authority)
        .expect("authority account")
        .metadata()
        .get(&metadata_marker)
        .cloned()
        .expect("authorized direct call writes its metadata marker");

    let live_code = state_tx
        .world
        .contract_code
        .remove(code_hash)
        .expect("remove live bytecode for warm-cache adversarial check");
    ivm::reset_argument_record_decode_count();
    let missing_code = super::Executor::Initial
        .execute_transaction(
            &mut state_tx,
            &authority,
            transaction.clone(),
            &mut ivm_cache,
        )
        .expect_err("a warm cache must not substitute for missing live bytecode");
    assert!(missing_code.to_string().contains("not found in WSV"));
    assert_eq!(ivm::argument_record_decode_count(), 0);
    assert_eq!(
        state_tx
            .world
            .account(&authority)
            .expect("authority account")
            .metadata()
            .get(&metadata_marker),
        Some(&authorized_marker),
        "missing live bytecode must apply no queued effect"
    );
    state_tx.world.contract_code.insert(code_hash, live_code);

    let live_manifest = state_tx
        .world
        .contract_manifests
        .remove(code_hash)
        .expect("remove live manifest for warm-cache adversarial check");
    ivm::reset_argument_record_decode_count();
    let missing_manifest = super::Executor::Initial
        .execute_transaction(
            &mut state_tx,
            &authority,
            transaction.clone(),
            &mut ivm_cache,
        )
        .expect_err("a warm cache must not substitute for a missing live manifest");
    assert!(missing_manifest.to_string().contains("has no manifest"));
    assert_eq!(ivm::argument_record_decode_count(), 0);
    assert_eq!(
        state_tx
            .world
            .account(&authority)
            .expect("authority account")
            .metadata()
            .get(&metadata_marker),
        Some(&authorized_marker),
        "missing live manifest must apply no queued effect"
    );
    state_tx
        .world
        .contract_manifests
        .insert(code_hash, live_manifest);

    Revoke::account_permission(entrypoint_permission.clone(), authority.clone())
        .execute(&authority, &mut state_tx)
        .expect("revoke direct-call entrypoint permission");
    ivm::reset_argument_record_decode_count();
    let revoked = super::Executor::Initial
        .execute_transaction(
            &mut state_tx,
            &authority,
            transaction.clone(),
            &mut ivm_cache,
        )
        .expect_err("revoked direct-call permission must deny execution");
    assert!(revoked.to_string().contains(REQUIRED_PERMISSION));
    assert_eq!(
        ivm::argument_record_decode_count(),
        0,
        "revoked direct-call arguments must remain undecoded"
    );
    assert_eq!(
        state_tx
            .world
            .account(&authority)
            .expect("authority account")
            .metadata()
            .get(&metadata_marker),
        Some(&authorized_marker),
        "revoked direct contract call must preserve authorized state"
    );

    Grant::account_permission(entrypoint_permission, authority.clone())
        .execute(&authority, &mut state_tx)
        .expect("restore direct-call entrypoint permission");

    let (rebound_program, rebound_manifest) = ivm::KotodamaCompiler::new()
        .compile_source_with_manifest(
            r#"
seiyaku GuardedValueRebound {
  kotoage fn write(int value) authorize("CanInvokeContractEntrypoint") {
    ledger::account::set_detail(
      account: context::authority(),
      key: Name::parse("guarded_value"),
      value: Json::parse("{\"authorized\":\"rebound\"}")
    );
  }
}
"#,
        )
        .expect("compile a fully valid rebound contract");
    let rebound_code_hash = ivm::contract_code_hash(&rebound_program);
    state_tx
        .world
        .contract_code
        .insert(rebound_code_hash, rebound_program);
    state_tx
        .world
        .contract_manifests
        .insert(rebound_code_hash, rebound_manifest.signed(&ALICE_KEYPAIR));
    state_tx
        .world
        .contract_instances
        .insert(contract_address.clone(), rebound_code_hash);
    ivm::reset_argument_record_decode_count();
    let rebound = super::Executor::Initial
        .execute_transaction(
            &mut state_tx,
            &authority,
            transaction.clone(),
            &mut ivm_cache,
        )
        .expect_err("a signed direct call must not cross a live code rebind");
    assert!(
        matches!(rebound, ValidationFail::NotPermitted(ref message)
            if message.contains(&contract_address.to_string())
                && message.contains(&code_hash.to_string())
                && message.contains(&rebound_code_hash.to_string())),
        "unexpected live-rebind error: {rebound}"
    );
    assert_eq!(
        ivm::argument_record_decode_count(),
        0,
        "a live code rebind must be rejected before argument decoding"
    );
    assert_eq!(
        state_tx
            .world
            .account(&authority)
            .expect("authority account")
            .metadata()
            .get(&metadata_marker),
        Some(&authorized_marker),
        "a live code rebind must apply no queued contract effect"
    );
    state_tx
        .world
        .contract_instances
        .insert(contract_address.clone(), code_hash);
    state_tx
        .world
        .contract_code
        .remove(rebound_code_hash)
        .expect("remove rebound bytecode after restoring the original binding");
    state_tx
        .world
        .contract_manifests
        .remove(rebound_code_hash)
        .expect("remove rebound manifest after restoring the original binding");

    state_tx
        .world
        .contract_instances
        .remove(contract_address.clone());
    ivm::reset_argument_record_decode_count();
    let deactivated = super::Executor::Initial
        .execute_transaction(&mut state_tx, &authority, transaction, &mut ivm_cache)
        .expect_err("deactivated direct-call target must deny execution");
    assert!(
        deactivated.to_string().contains("not found"),
        "unexpected deactivated direct-call error: {deactivated}"
    );
    assert_eq!(
        ivm::argument_record_decode_count(),
        0,
        "deactivated direct-call arguments must remain undecoded"
    );
    assert_eq!(
        state_tx
            .world
            .account(&authority)
            .expect("authority account")
            .metadata()
            .get(&metadata_marker),
        Some(&authorized_marker),
        "deactivated direct contract call must apply no queued effect"
    );
}

#[test]
fn mixed_batch_observes_ordered_permission_state_and_rolls_back_on_failure() {
    let (program, manifest) = ivm::KotodamaCompiler::new()
        .compile_source_with_manifest(
            r#"
seiyaku OrderedBatchGuard {
  kotoage fn write(int value) authorize("CanInvokeContractEntrypoint") {
    ledger::account::set_detail(
      account: context::authority(),
      key: Name::parse("mixed_batch_marker"),
      value: Json::parse("{\"written\":true}")
    );
  }
}
"#,
        )
        .expect("compile ordered mixed-batch contract");
    let parsed = ivm::ProgramMetadata::parse(&program).expect("parse mixed-batch contract");
    let schema = parsed
        .contract_interface
        .as_ref()
        .and_then(|interface| {
            interface
                .entrypoints
                .iter()
                .find(|entry| entry.name == "write")
        })
        .and_then(|entry| entry.argument_schema.as_ref())
        .expect("write argument schema");
    let arguments =
        ivm::encode_argument_record_from_json(schema, &Json::from(norito::json!({ "value": "9" })))
            .expect("encode mixed-batch arguments");
    let arguments =
        iroha_data_model::transaction::executable::ContractArgumentRecord::try_new(arguments)
            .expect("bounded mixed-batch arguments");

    let chain_id = ChainId::from("ordered-mixed-batch");
    let authority = ALICE_ID.clone();
    let domain = Domain::new(DomainId::try_new("wonderland", "universal").expect("domain id"))
        .build(&authority);
    let account = Account::new(authority.clone()).build(&authority);
    let mut world = World::with([domain], [account], []);
    let code_hash = ivm::contract_code_hash(&program);
    let contract_address = universal_contract_address(&authority, 93);
    world.contract_code.insert(code_hash, program);
    world
        .contract_manifests
        .insert(code_hash, manifest.signed(&ALICE_KEYPAIR));
    world
        .contract_instances
        .insert(contract_address.clone(), code_hash);
    let state = test_state_with_chain(world, chain_id.clone());
    let entrypoint_permission: Permission =
        iroha_executor_data_model::permission::smart_contract::CanInvokeContractEntrypoint {
            contract: contract_address.clone(),
            entrypoint: "write".to_owned(),
        }
        .into();
    let invocation = ContractInvocation {
        contract_address,
        expected_code_hash: code_hash,
        entrypoint: "write".to_owned(),
        arguments: Some(arguments),
    };
    let explicit_instructions = vec![
        InstructionBox::from(Grant::account_permission(
            entrypoint_permission.clone(),
            authority.clone(),
        )),
        InstructionBox::from(Revoke::account_permission(
            entrypoint_permission.clone(),
            authority.clone(),
        )),
    ];
    let transaction = TransactionBuilder::new(
        chain_id.clone(),
        authority.clone(),
        FeePaymentIntent::authority(Vec::new(), core::num::NonZeroU64::new(50_000_000)),
    )
    .with_executable(Executable::Batch(
        vec![
            ExecutableBatchItem::Instruction(explicit_instructions[0].clone()),
            ExecutableBatchItem::ContractCall(invocation.clone()),
            ExecutableBatchItem::Instruction(explicit_instructions[1].clone()),
        ]
        .into(),
    ))
    .sign(ALICE_KEYPAIR.private_key());

    let mut block = state.block(BlockHeader::new(nonzero!(1_u64), None, None, None, 0, 0));
    let mut state_tx = block.transaction();
    let mut ivm_cache = IvmCache::new();
    super::Executor::Initial
        .execute_transaction(&mut state_tx, &authority, transaction, &mut ivm_cache)
        .expect("grant-call-revoke batch must execute in order");

    let marker: Name = "mixed_batch_marker".parse().expect("marker name");
    assert!(
        state_tx
            .world
            .account(&authority)
            .expect("authority account")
            .metadata()
            .get(&marker)
            .is_some(),
        "the contract call must observe the preceding permission grant"
    );
    assert!(
        !state_tx
            .world
            .account_permissions_iter(&authority)
            .expect("authority permissions")
            .any(|permission| permission == &entrypoint_permission),
        "the trailing revoke must remain visible after the call"
    );
    assert!(
        state_tx.last_tx_gas_used > isi_gas::meter_instructions(&explicit_instructions),
        "aggregate batch gas must include contract execution"
    );
    state_tx.apply();

    let capped_transaction = TransactionBuilder::new(
        chain_id.clone(),
        authority.clone(),
        FeePaymentIntent::authority(Vec::new(), core::num::NonZeroU64::new(50_000_000)),
    )
    .with_executable(Executable::Batch(
        vec![
            ExecutableBatchItem::Instruction(explicit_instructions[0].clone()),
            ExecutableBatchItem::ContractCall(invocation.clone()),
        ]
        .into(),
    ))
    .sign(ALICE_KEYPAIR.private_key());

    let mut instruction_capped_state_tx = block.transaction();
    instruction_capped_state_tx
        .pipeline
        .overlay_max_instructions = 1;
    let instruction_cap_error = super::Executor::Initial
        .execute_transaction(
            &mut instruction_capped_state_tx,
            &authority,
            capped_transaction.clone(),
            &mut ivm_cache,
        )
        .expect_err("contract-emitted ISIs must count toward the mixed-batch overlay cap");
    assert!(
        matches!(instruction_cap_error, ValidationFail::NotPermitted(ref message)
            if message == "overlay exceeds max instructions: 2 > 1"),
        "unexpected mixed-batch instruction-cap error: {instruction_cap_error}"
    );
    drop(instruction_capped_state_tx);

    let explicit_overlay_bytes = super::live_batch_overlay_byte_size(&explicit_instructions[..1]);
    let mut byte_capped_state_tx = block.transaction();
    byte_capped_state_tx.pipeline.overlay_max_instructions = 0;
    byte_capped_state_tx.pipeline.overlay_max_bytes = explicit_overlay_bytes;
    let byte_cap_error = super::Executor::Initial
        .execute_transaction(
            &mut byte_capped_state_tx,
            &authority,
            capped_transaction,
            &mut ivm_cache,
        )
        .expect_err("contract-emitted ISIs must count toward the mixed-batch byte cap");
    assert!(
        matches!(byte_cap_error, ValidationFail::NotPermitted(ref message)
            if message.starts_with("overlay exceeds max bytes: ")
                && message.ends_with(&format!(" > {explicit_overlay_bytes}"))),
        "unexpected mixed-batch byte-cap error: {byte_cap_error}"
    );
    drop(byte_capped_state_tx);

    let cap_verification_tx = block.transaction();
    assert!(
        !cap_verification_tx
            .world
            .account_permissions_iter(&authority)
            .expect("authority permissions")
            .any(|permission| permission == &entrypoint_permission),
        "dropping a cap-rejected mixed batch must roll back its permission grant"
    );
    drop(cap_verification_tx);

    let rollback_marker: Name = "mixed_batch_rollback_marker"
        .parse()
        .expect("rollback marker name");
    let failing_transaction = TransactionBuilder::new(
        chain_id,
        authority.clone(),
        FeePaymentIntent::authority(Vec::new(), core::num::NonZeroU64::new(50_000_000)),
    )
    .with_executable(Executable::Batch(
        vec![
            ExecutableBatchItem::Instruction(InstructionBox::from(SetKeyValue::account(
                authority.clone(),
                rollback_marker.clone(),
                Json::new(true),
            ))),
            ExecutableBatchItem::ContractCall(invocation),
        ]
        .into(),
    ))
    .sign(ALICE_KEYPAIR.private_key());
    let mut failed_state_tx = block.transaction();
    let error = super::Executor::Initial
        .execute_transaction(
            &mut failed_state_tx,
            &authority,
            failing_transaction,
            &mut ivm_cache,
        )
        .expect_err("the revoked permission must reject the later call");
    assert!(error.to_string().contains("CanInvokeContractEntrypoint"));
    drop(failed_state_tx);

    let verification_tx = block.transaction();
    assert!(
        verification_tx
            .world
            .account(&authority)
            .expect("authority account")
            .metadata()
            .get(&rollback_marker)
            .is_none(),
        "dropping the failed batch transaction must roll back its preceding native write"
    );
}

#[test]
fn resolved_contract_invocation_releases_cache_and_records_vm_error_gas() {
    let (program, manifest) = ivm::KotodamaCompiler::new()
        .compile_source_with_manifest(
            r#"
seiyaku MeteredFailure {
  kotoage fn run() authorize("CanInvokeContractEntrypoint") {
    ledger::account::set_detail(
      account: context::authority(),
      key: Name::parse("must_not_be_written"),
      value: Json::parse("true")
    );
  }
}
"#,
        )
        .expect("compile metered failure contract");
    let authority = ALICE_ID.clone();
    let domain =
        Domain::new(DomainId::try_new("wonderland", "universal").expect("valid domain id"))
            .build(&authority);
    let account = Account::new(authority.clone()).build(&authority);
    let code_hash = ivm::contract_code_hash(&program);
    let contract_address = ContractAddress::derive(
        iroha_data_model::account::address::chain_discriminant(),
        &authority,
        94,
        DataSpaceId::UNIVERSAL,
    )
    .expect("derive metered failure contract address");
    let contract_account = Account::new(contract_address.subject_id()).build(&authority);
    let mut world = World::with([domain], [account, contract_account], []);
    world.contract_code.insert(code_hash, program);
    world
        .contract_manifests
        .insert(code_hash, manifest.signed(&ALICE_KEYPAIR));
    world
        .contract_instances
        .insert(contract_address.clone(), code_hash);
    let state = state_with_blank_stores(world);
    let mut block = state.block(BlockHeader::new(nonzero!(1_u64), None, None, None, 0, 0));
    let mut state_transaction = block.transaction();
    let entrypoint_permission: Permission =
        iroha_executor_data_model::permission::smart_contract::CanInvokeContractEntrypoint {
            contract: contract_address.clone(),
            entrypoint: "run".to_owned(),
        }
        .into();
    Grant::account_permission(entrypoint_permission, authority.clone())
        .execute(&authority, &mut state_transaction)
        .expect("grant metered failure entrypoint permission");
    let invocation = ContractInvocation {
        contract_address,
        expected_code_hash: code_hash,
        entrypoint: "run".to_owned(),
        arguments: None,
    };
    let executor = state_transaction.world.executor.clone();
    let cache = state_transaction.ivm_cache;
    let resolved = {
        let mut guard = cache.lock();
        executor
            .resolve_contract_invocation(&state_transaction, &invocation, &mut guard)
            .expect("resolve deployed contract while the cache is locked")
    };
    assert!(
        cache.try_lock().is_some(),
        "the resolved invocation must not retain the outer cache mutex"
    );

    let error = executor
        .execute_resolved_contract_invocation(
            &mut state_transaction,
            &authority,
            &invocation,
            resolved,
            10,
            0,
            None,
        )
        .expect_err("ten units of gas cannot complete the contract");

    assert!(
        error.to_string().contains("gas"),
        "unexpected VM failure: {error}"
    );
    assert!(
        (1..=10).contains(&state_transaction.last_tx_gas_used),
        "failed VM execution must retain its chargeable gas, observed {}",
        state_transaction.last_tx_gas_used
    );
}
