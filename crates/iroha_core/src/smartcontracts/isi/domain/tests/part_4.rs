#[derive(Clone, Copy)]
enum OfflineMetadataDeactivation {
    SetFalse,
    Remove,
}

fn assert_offline_metadata_deactivation_preserves_reserve(
    deactivation: OfflineMetadataDeactivation,
) {
    let (domain_label, reserve_quantity) = match deactivation {
        OfflineMetadataDeactivation::SetFalse => ("offline-disable", 7_u32),
        OfflineMetadataDeactivation::Remove => ("offline-remove", 11_u32),
    };
    let mut state = test_state();
    let authority = (*ALICE_ID).clone();
    let domain_id = DomainId::try_new(domain_label, "universal").expect("domain id");
    seed_domain(&mut state, &domain_id, &authority);
    let definition_id = AssetDefinitionId::new(domain_id, "cash".parse().expect("asset name"));

    let mut block = test_block(&state);
    let mut tx = block.transaction();
    Register::asset_definition(global_asset_definition(
        definition_id.clone(),
        "Offline cash",
    ))
    .execute(&authority, &mut tx)
    .expect("register asset definition");

    let metadata_key = offline_metadata_key();
    SetKeyValue::asset_definition(definition_id.clone(), metadata_key.clone(), Json::new(true))
        .execute(&authority, &mut tx)
        .expect("activate offline asset");
    let escrow_account = tx
        .settlement
        .offline
        .escrow_accounts
        .get(&definition_id)
        .expect("active escrow binding")
        .clone();
    let escrow_reserve = AssetId::new(definition_id.clone(), escrow_account.clone());
    Mint::asset_quantity(reserve_quantity, escrow_reserve.clone())
        .execute(&authority, &mut tx)
        .expect("mint escrow reserve");
    let reserve_before = tx
        .world
        .assets
        .get(&escrow_reserve)
        .cloned()
        .expect("escrow reserve exists before deactivation");

    match deactivation {
        OfflineMetadataDeactivation::SetFalse => {
            SetKeyValue::asset_definition(
                definition_id.clone(),
                metadata_key.clone(),
                Json::new(false),
            )
            .execute(&authority, &mut tx)
            .expect("deactivate offline asset");
            assert_eq!(
                tx.world
                    .asset_definition(&definition_id)
                    .expect("asset definition remains registered")
                    .metadata()
                    .get(&metadata_key),
                Some(&Json::new(false))
            );
        }
        OfflineMetadataDeactivation::Remove => {
            RemoveKeyValue::asset_definition(definition_id.clone(), metadata_key.clone())
                .execute(&authority, &mut tx)
                .expect("remove offline opt-in metadata");
            assert!(
                tx.world
                    .asset_definition(&definition_id)
                    .expect("asset definition remains registered")
                    .metadata()
                    .get(&metadata_key)
                    .is_none(),
                "offline opt-in metadata must be removed"
            );
        }
    }

    assert!(
        !tx.settlement
            .offline
            .escrow_accounts
            .contains_key(&definition_id),
        "deactivation must remove the active escrow binding"
    );
    assert!(
        tx.world.account(&escrow_account).is_ok(),
        "deactivation must preserve the deterministic escrow account"
    );
    assert_eq!(
        tx.world.assets.get(&escrow_reserve),
        Some(&reserve_before),
        "deactivation must preserve escrow reserves"
    );
}

#[test]
fn setting_asset_definition_offline_enabled_false_deactivates_binding_only() {
    assert_offline_metadata_deactivation_preserves_reserve(OfflineMetadataDeactivation::SetFalse);
}

#[test]
fn removing_asset_definition_offline_enabled_deactivates_binding_only() {
    assert_offline_metadata_deactivation_preserves_reserve(OfflineMetadataDeactivation::Remove);
}

#[test]
fn local_offline_switch_does_not_change_metadata_activation_execution() {
    let mut state = test_state();
    let authority = (*ALICE_ID).clone();
    let domain_id: DomainId =
        DomainId::try_new("offline-metadata-disabled", "universal").expect("domain id");
    seed_domain(&mut state, &domain_id, &authority);

    let definition_id = AssetDefinitionId::new(domain_id, "gbp".parse().expect("asset name"));
    let definition = global_asset_definition(definition_id.clone(), "GBP");

    let mut block = test_block(&state);
    let mut tx = block.transaction();
    register_definition(&mut tx, &authority, definition);
    tx.settlement.offline.enabled = false;

    let metadata_key = offline_metadata_key();
    SetKeyValue::asset_definition(definition_id.clone(), metadata_key.clone(), Json::new(true))
        .execute(&authority, &mut tx)
        .expect("process-local service switches must not affect consensus execution");
    assert_eq!(
        tx.world
            .asset_definition(&definition_id)
            .expect("baseline definition remains registered")
            .metadata()
            .get(&metadata_key),
        Some(&Json::new(true)),
        "offline metadata activation must be independent of local service state"
    );
    assert!(
        tx.settlement
            .offline
            .escrow_accounts
            .contains_key(&definition_id),
        "offline metadata activation must still derive its escrow binding"
    );
}

#[test]
fn unregister_asset_definition_rejects_when_definition_has_repo_agreement_state() {
    let mut state = test_state();
    let authority = (*ALICE_ID).clone();
    let asset_domain: DomainId = DomainId::try_new("asset", "guard").expect("asset domain id");
    let counterparty_domain: DomainId =
        DomainId::try_new("counter", "guard").expect("counterparty domain");
    seed_domain(&mut state, &asset_domain, &authority);
    seed_domain(&mut state, &counterparty_domain, &authority);

    let initiator = fresh_account_id();
    let counterparty = fresh_account_id();
    let asset_definition_id = AssetDefinitionId::new(asset_domain.clone(), "usd".parse().unwrap());

    let mut block = test_block(&state);
    let mut tx = block.transaction();

    register_numeric_asset_definition(&mut tx, &authority, &asset_definition_id);

    let repo_id: iroha_data_model::repo::RepoAgreementId =
        "repo_asset_guard".parse().expect("repo agreement id");
    tx.world
        .insert_repo_agreement_entry(iroha_data_model::repo::RepoAgreement::new(
            repo_id,
            initiator.clone(),
            counterparty.clone(),
            iroha_data_model::repo::RepoCashLeg {
                asset_definition_id: asset_definition_id.clone(),
                quantity: Quantity::from(10_u32),
            },
            AssetId::new(asset_definition_id.clone(), counterparty.clone()),
            iroha_data_model::repo::RepoCollateralLeg::new(
                AssetDefinitionId::new(asset_domain.clone(), "bond".parse().unwrap()),
                Quantity::from(12_u32),
            ),
            AssetId::new(
                AssetDefinitionId::new(asset_domain, "bond".parse().unwrap()),
                counterparty,
            ),
            250,
            1_000,
            1,
            iroha_data_model::repo::RepoGovernance::with_defaults(1_000, 60),
            None,
        ));

    let err = Unregister::asset_definition(asset_definition_id.clone())
        .execute(&authority, &mut tx)
        .expect_err("asset definition with repo agreement reference must not be unregistered");
    let err_string = err.to_string();
    assert!(
        err_string.contains("repo agreement state"),
        "error should explain repo agreement conflict: {err_string}"
    );
    assert!(
        tx.world
            .asset_definitions
            .get(&asset_definition_id)
            .is_some(),
        "asset definition should remain after rejected unregister"
    );
}

#[derive(Clone, Copy)]
enum ProtectedAssetDefinitionReference {
    GovernanceVoting,
    GovernanceViralReward,
    OracleReward,
    NexusFee,
    NexusStaking,
}

fn assert_protected_asset_definition_rejects_unregister(
    reference: ProtectedAssetDefinitionReference,
) {
    let mut state = test_state();
    let authority = (*ALICE_ID).clone();
    let asset_domain = DomainId::try_new("asset", "guard").expect("asset domain id");
    seed_domain(&mut state, &asset_domain, &authority);
    let asset_definition_id =
        AssetDefinitionId::new(asset_domain, "usd".parse().expect("asset name"));

    let mut block = test_block(&state);
    let mut tx = block.transaction();
    Register::asset_definition(
        AssetDefinition::numeric(asset_definition_id.clone())
            .with_name(asset_definition_id.name().to_string()),
    )
    .execute(&authority, &mut tx)
    .expect("register asset definition");

    let (expectation, expected_fragment) = match reference {
        ProtectedAssetDefinitionReference::GovernanceVoting => {
            tx.gov.voting_asset_id = asset_definition_id.clone();
            (
                "governance voting asset definition must not be unregistered",
                "governance voting asset definition",
            )
        }
        ProtectedAssetDefinitionReference::GovernanceViralReward => {
            tx.gov.viral_incentives.reward_asset_definition_id = asset_definition_id.clone();
            (
                "governance viral reward asset definition must not be unregistered",
                "governance viral reward asset definition",
            )
        }
        ProtectedAssetDefinitionReference::OracleReward => {
            tx.oracle.economics.reward_asset = asset_definition_id.clone();
            (
                "oracle reward asset definition must not be unregistered",
                "oracle reward asset definition",
            )
        }
        ProtectedAssetDefinitionReference::NexusFee => {
            tx.nexus.fees.fee_asset_id = asset_definition_id.to_string();
            (
                "nexus fee asset definition must not be unregistered",
                "nexus fee asset definition",
            )
        }
        ProtectedAssetDefinitionReference::NexusStaking => {
            tx.nexus.staking.stake_asset_id = asset_definition_id.to_string();
            (
                "nexus staking asset definition must not be unregistered",
                "nexus staking asset definition",
            )
        }
    };

    let err = Unregister::asset_definition(asset_definition_id.clone())
        .execute(&authority, &mut tx)
        .expect_err(expectation);
    assert!(
        err.to_string().contains(expected_fragment),
        "error should identify protected asset reference `{expected_fragment}`: {err}"
    );
    assert!(
        tx.world
            .asset_definitions
            .get(&asset_definition_id)
            .is_some(),
        "asset definition should remain after rejected unregister"
    );
}

#[test]
fn unregister_asset_definition_rejects_when_definition_is_governance_voting_asset() {
    assert_protected_asset_definition_rejects_unregister(
        ProtectedAssetDefinitionReference::GovernanceVoting,
    );
}

#[test]
fn unregister_asset_definition_rejects_immutable_governance_lock_custody_after_config_change() {
    let mut state = test_state();
    let authority = (*ALICE_ID).clone();
    let asset_domain: DomainId = DomainId::try_new("asset", "guard").expect("asset domain id");
    seed_domain(&mut state, &asset_domain, &authority);
    let asset_definition_id =
        AssetDefinitionId::new(asset_domain.clone(), "locked".parse().unwrap());

    let mut block = test_block(&state);
    let mut tx = block.transaction();
    Register::asset_definition({
        let __asset_definition_id = asset_definition_id.clone();
        AssetDefinition::numeric(__asset_definition_id.clone())
            .with_name(__asset_definition_id.name().to_string())
    })
    .execute(&authority, &mut tx)
    .expect("register retained custody asset definition");

    let owner = (*BOB_ID).clone();
    let locks = governance_lock_fixture(owner, asset_definition_id.clone(), &authority);
    tx.world
        .governance_locks
        .insert("retained-asset-custody".to_owned(), locks);
    tx.gov.voting_asset_id = AssetDefinitionId::new(asset_domain, "replacement".parse().unwrap());

    let err = Unregister::asset_definition(asset_definition_id.clone())
        .execute(&authority, &mut tx)
        .expect_err("immutable lock custody asset definition must remain registered");
    assert!(
        err.to_string()
            .contains("retained by immutable governance lock custody"),
        "error should identify retained lock custody: {err}"
    );
    assert!(
        tx.world
            .asset_definitions
            .get(&asset_definition_id)
            .is_some(),
        "custody asset definition must remain after rejected unregister"
    );
}

#[test]
fn unregister_asset_definition_rejects_when_definition_is_governance_viral_reward_asset() {
    assert_protected_asset_definition_rejects_unregister(
        ProtectedAssetDefinitionReference::GovernanceViralReward,
    );
}

#[test]
fn unregister_asset_definition_rejects_when_definition_is_oracle_reward_asset() {
    assert_protected_asset_definition_rejects_unregister(
        ProtectedAssetDefinitionReference::OracleReward,
    );
}

#[test]
fn unregister_asset_definition_rejects_when_definition_is_nexus_fee_asset() {
    assert_protected_asset_definition_rejects_unregister(
        ProtectedAssetDefinitionReference::NexusFee,
    );
}

#[test]
fn unregister_asset_definition_rejects_when_definition_is_nexus_staking_asset() {
    assert_protected_asset_definition_rejects_unregister(
        ProtectedAssetDefinitionReference::NexusStaking,
    );
}

#[test]
fn unregister_asset_definition_removes_associated_permissions_from_accounts_and_roles() {
    let mut state = test_state();
    let authority = (*ALICE_ID).clone();
    let asset_domain: DomainId = DomainId::try_new("asset", "guard").expect("asset domain id");
    let holder_domain: DomainId = DomainId::try_new("holder", "guard").expect("holder domain id");
    seed_domain(&mut state, &asset_domain, &authority);
    seed_domain(&mut state, &holder_domain, &authority);

    let asset_definition_id = AssetDefinitionId::new(asset_domain.clone(), "usd".parse().unwrap());
    let asset_account = fresh_account_id();
    let holder_id = fresh_account_id();
    let asset_id = AssetId::new(asset_definition_id.clone(), asset_account.clone());

    let mut block = test_block(&state);
    let mut tx = block.transaction();

    Register::account(NewAccount::new(asset_account.clone()))
        .execute(&authority, &mut tx)
        .expect("register asset account");
    Register::account(NewAccount::new(holder_id.clone()))
        .execute(&authority, &mut tx)
        .expect("register holder account");
    register_numeric_asset_definition(&mut tx, &authority, &asset_definition_id);

    let permission_with_definition: Permission =
        iroha_executor_data_model::permission::asset_definition::CanModifyAssetDefinitionMetadata {
            asset_definition: asset_definition_id.clone(),
        }
        .into();
    let permission_with_asset: Permission =
        iroha_executor_data_model::permission::asset::CanModifyAssetMetadata { asset: asset_id }
            .into();
    Grant::account_permission(permission_with_definition.clone(), holder_id.clone())
        .execute(&authority, &mut tx)
        .expect("grant definition permission to holder");
    Grant::account_permission(permission_with_asset.clone(), holder_id.clone())
        .execute(&authority, &mut tx)
        .expect("grant asset permission to holder");

    let role_id: RoleId = "ASSET_CLEANUP".parse().expect("role id");
    Register::role(Role::new(role_id.clone(), holder_id.clone()))
        .execute(&authority, &mut tx)
        .expect("register role");
    Grant::role_permission(permission_with_definition.clone(), role_id.clone())
        .execute(&authority, &mut tx)
        .expect("grant definition permission to role");
    Grant::role_permission(permission_with_asset.clone(), role_id.clone())
        .execute(&authority, &mut tx)
        .expect("grant asset permission to role");

    assert!(
        tx.world
            .account_permissions
            .get(&holder_id)
            .is_some_and(|perms| {
                perms.contains(&permission_with_definition)
                    && perms.contains(&permission_with_asset)
            }),
        "holder should have permissions before unregister"
    );
    let role = tx.world.roles.get(&role_id).expect("role should exist");
    assert!(
        role.permissions()
            .any(|perm| perm == &permission_with_definition),
        "role should include definition permission before unregister"
    );
    assert!(
        role.permissions()
            .any(|perm| perm == &permission_with_asset),
        "role should include asset permission before unregister"
    );

    Unregister::asset_definition(asset_definition_id.clone())
        .execute(&authority, &mut tx)
        .expect("unregister asset definition");

    assert!(
        !tx.world
            .account_permissions
            .get(&holder_id)
            .is_some_and(|perms| {
                perms.contains(&permission_with_definition)
                    || perms.contains(&permission_with_asset)
            }),
        "holder permissions should be removed"
    );
    let role = tx.world.roles.get(&role_id).expect("role should exist");
    assert!(
        !role
            .permissions()
            .any(|perm| perm == &permission_with_definition),
        "role definition permission should be removed"
    );
    assert!(
        !role
            .permissions()
            .any(|perm| perm == &permission_with_asset),
        "role asset permission should be removed"
    );
    assert!(
        !role
            .permission_epochs()
            .contains_key(&permission_with_definition),
        "definition permission epoch should be pruned"
    );
    assert!(
        !role
            .permission_epochs()
            .contains_key(&permission_with_asset),
        "asset permission epoch should be pruned"
    );
}

#[test]
fn unregister_asset_definition_removes_offline_escrow_mapping() {
    let mut state = test_state();
    let authority = (*ALICE_ID).clone();
    let asset_domain: DomainId = DomainId::try_new("asset", "guard").expect("asset domain id");
    seed_domain(&mut state, &asset_domain, &authority);

    let asset_definition_id = AssetDefinitionId::new(asset_domain, "usd".parse().unwrap());

    let mut block = test_block(&state);
    let mut tx = block.transaction();

    register_numeric_asset_definition(&mut tx, &authority, &asset_definition_id);
    tx.settlement
        .offline
        .escrow_accounts
        .insert(asset_definition_id.clone(), ALICE_ID.clone());
    assert!(
        tx.settlement
            .offline
            .escrow_accounts
            .get(&asset_definition_id)
            .is_some(),
        "escrow mapping should exist before unregister"
    );

    Unregister::asset_definition(asset_definition_id.clone())
        .execute(&authority, &mut tx)
        .expect("unregister asset definition");

    assert!(
        tx.settlement
            .offline
            .escrow_accounts
            .get(&asset_definition_id)
            .is_none(),
        "escrow mapping should be removed with asset definition"
    );
}

#[test]
fn unregister_asset_definition_rejects_when_definition_has_committed_settlement_receipt() {
    let mut state = test_state();
    let authority = (*ALICE_ID).clone();
    let asset_domain: DomainId = DomainId::try_new("asset", "guard").expect("asset domain id");
    let counterparty_domain: DomainId =
        DomainId::try_new("counter", "guard").expect("counterparty domain");
    seed_domain(&mut state, &asset_domain, &authority);
    seed_domain(&mut state, &counterparty_domain, &authority);

    let from = fresh_account_id();
    let to = fresh_account_id();
    let asset_definition_id = AssetDefinitionId::new(asset_domain, "usd".parse().unwrap());

    let mut block = test_block(&state);
    let mut tx = block.transaction();

    register_numeric_asset_definition(&mut tx, &authority, &asset_definition_id);

    let settlement_id: iroha_data_model::isi::SettlementId =
        "settle_asset_guard".parse().expect("settlement id");
    let receipt = iroha_data_model::isi::SettlementReceipt {
        kind: iroha_data_model::isi::SettlementKind::Dvp,
        authority: from.clone(),
        plan: iroha_data_model::isi::SettlementPlan::default(),
        metadata: Metadata::default(),
        block_height: 1,
        block_hash:
            iroha_crypto::HashOf::<iroha_data_model::block::BlockHeader>::from_untyped_unchecked(
                Hash::prehashed([0; Hash::LENGTH]),
            ),
        executed_at_ms: 1,
        legs: [
            iroha_data_model::isi::SettlementLegSnapshot {
                role: iroha_data_model::isi::SettlementLegRole::Delivery,
                leg: iroha_data_model::isi::SettlementLeg::new(
                    asset_definition_id.clone(),
                    Quantity::one(),
                    from.clone(),
                    to.clone(),
                ),
            },
            iroha_data_model::isi::SettlementLegSnapshot {
                role: iroha_data_model::isi::SettlementLegRole::Payment,
                leg: iroha_data_model::isi::SettlementLeg::new(
                    AssetDefinitionId::new(counterparty_domain, "eur".parse().expect("asset name")),
                    Quantity::one(),
                    to,
                    from,
                ),
            },
        ],
        fx_corridor: None,
    };
    tx.world.settlement_receipts.insert(settlement_id, receipt);

    let err = Unregister::asset_definition(asset_definition_id.clone())
        .execute(&authority, &mut tx)
        .expect_err(
            "asset definition with a committed settlement receipt must not be unregistered",
        );
    let err_string = err.to_string();
    assert!(
        err_string.contains("committed settlement receipt"),
        "error should explain settlement receipt conflict: {err_string}"
    );
    assert!(
        tx.world
            .asset_definitions
            .get(&asset_definition_id)
            .is_some(),
        "asset definition should remain after rejected unregister"
    );
}

#[test]
fn unregister_asset_definition_ignores_mismatched_public_lane_reward_record() {
    let mut state = test_state();
    let authority = (*ALICE_ID).clone();
    let domain_id: DomainId = DomainId::try_new("asset", "guard").expect("asset domain id");
    seed_domain(&mut state, &domain_id, &authority);

    let account_id = fresh_account_id();
    let asset_definition_id = AssetDefinitionId::new(domain_id, "fee".parse().unwrap());
    let mut block = test_block(&state);
    let mut tx = block.transaction();

    register_numeric_asset_definition(&mut tx, &authority, &asset_definition_id);
    tx.world.public_lane_rewards.insert(
        (LaneId::SINGLE, 1),
        public_lane_reward_record(LaneId::new(1), asset_definition_id.clone(), &account_id),
    );

    Unregister::asset_definition(asset_definition_id.clone())
        .execute(&authority, &mut tx)
        .expect("mismatched public-lane reward row must not block asset definition unregister");

    assert!(
        tx.world
            .asset_definitions
            .get(&asset_definition_id)
            .is_none(),
        "asset definition should be removed when only malformed rewards reference it"
    );
    assert!(
        tx.world
            .public_lane_rewards
            .get(&(LaneId::SINGLE, 1))
            .is_some(),
        "malformed reward row remains as stored"
    );
}

#[test]
fn unregister_asset_definition_removes_confidential_state() {
    let mut state = test_state();
    let authority = (*ALICE_ID).clone();
    let domain_id: DomainId = DomainId::try_new("zk", "guard").expect("domain id");
    seed_domain(&mut state, &domain_id, &authority);

    let asset_definition_id = AssetDefinitionId::new(domain_id, "shield".parse().unwrap());

    let mut block = test_block(&state);
    let mut tx = block.transaction();

    register_numeric_asset_definition(&mut tx, &authority, &asset_definition_id);
    tx.world.zk_assets.insert(
        asset_definition_id.clone(),
        crate::state::ZkAssetState::default(),
    );

    Unregister::asset_definition(asset_definition_id.clone())
        .execute(&authority, &mut tx)
        .expect("unregister asset definition");

    assert!(
        tx.world
            .asset_definitions
            .get(&asset_definition_id)
            .is_none(),
        "asset definition should be removed"
    );
    assert!(
        tx.world.zk_assets.get(&asset_definition_id).is_none(),
        "confidential state should be removed with asset definition"
    );
}
