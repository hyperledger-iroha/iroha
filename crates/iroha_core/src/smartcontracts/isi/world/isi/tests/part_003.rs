#[test]
fn shield_rejects_invalid_confidential_payload_before_state_change() {
    let dataspace = DataSpaceId::new(7);
    let (state, asset_def_id, asset_ids) = shield_fixture(
        AssetBalancePolicy::DataspaceRestricted,
        None,
        &[],
        &[(AssetBalanceScope::Dataspace(dataspace), 10)],
    );
    let block = new_dummy_block();
    let mut state_block = state.block(block.as_ref().header());
    let mut stx = state_block.transaction();
    stx.current_dataspace_id = Some(dataspace);
    stx.world.current_dataspace_id = Some(dataspace);

    for (payload, expected) in [
        (
            dm_confidential::ConfidentialEncryptedPayload::new([0u8; 32], [0x08; 24], vec![0x09]),
            "low-order",
        ),
        (
            dm_confidential::ConfidentialEncryptedPayload::new([0x07; 32], [0x08; 24], Vec::new()),
            "ciphertext must not be empty",
        ),
    ] {
        let err = shield_amount_with_payload(&mut stx, &asset_def_id, 3, payload).unwrap_err();
        let msg = smart_contract_instruction_error_message(err);
        assert!(msg.contains(expected));
        assert_eq!(
            quantity_balance(&stx, &asset_ids[0]),
            Quantity::from(10_u32)
        );
        assert_eq!(commitment_count(&stx, &asset_def_id), 0);
    }
}

#[derive(Clone, Copy, Debug)]
enum ShieldRoutingCase {
    UniqueAccountDataspace,
    DefinitionHomeDataspace,
    NonUniversalRoute,
    NonUniversalRouteWithAmbiguousBindings,
    MissingAccountDataspace,
    AmbiguousAccountDataspaces,
    StaleUnrelatedBinding,
    NoUniversalFallback,
    GlobalAsset,
}

#[derive(Clone, Copy)]
enum ShieldRoutingOutcome {
    Success,
    Invariant(&'static str),
    MissingAsset,
}

fn assert_shield_routing_case(case: ShieldRoutingCase) {
    let first = DataSpaceId::new(7);
    let second = DataSpaceId::new(8);
    let account_uaid = UniversalAccountId::from_hash(Hash::new(b"uaid::shield-account"));
    let stale_uaid = UniversalAccountId::from_hash(Hash::new(b"uaid::stale-shield"));
    let universal = DataSpaceId::UNIVERSAL;
    let policy = if matches!(case, ShieldRoutingCase::GlobalAsset) {
        AssetBalancePolicy::Global
    } else {
        AssetBalancePolicy::DataspaceRestricted
    };
    let uaid = match case {
        ShieldRoutingCase::UniqueAccountDataspace
        | ShieldRoutingCase::NonUniversalRouteWithAmbiguousBindings
        | ShieldRoutingCase::AmbiguousAccountDataspaces
        | ShieldRoutingCase::StaleUnrelatedBinding
        | ShieldRoutingCase::NoUniversalFallback => Some(account_uaid),
        _ => None,
    };
    let bindings = match case {
        ShieldRoutingCase::UniqueAccountDataspace | ShieldRoutingCase::NoUniversalFallback => {
            vec![(account_uaid, first)]
        }
        ShieldRoutingCase::NonUniversalRouteWithAmbiguousBindings
        | ShieldRoutingCase::AmbiguousAccountDataspaces => {
            vec![(account_uaid, first), (account_uaid, second)]
        }
        ShieldRoutingCase::StaleUnrelatedBinding => vec![(stale_uaid, first)],
        _ => vec![],
    };
    let balances = match case {
        ShieldRoutingCase::DefinitionHomeDataspace => {
            vec![(AssetBalanceScope::Dataspace(second), 10)]
        }
        ShieldRoutingCase::NonUniversalRouteWithAmbiguousBindings
        | ShieldRoutingCase::AmbiguousAccountDataspaces => vec![
            (AssetBalanceScope::Dataspace(first), 10),
            (AssetBalanceScope::Dataspace(second), 11),
        ],
        ShieldRoutingCase::MissingAccountDataspace | ShieldRoutingCase::NoUniversalFallback => {
            vec![(AssetBalanceScope::Dataspace(universal), 10)]
        }
        ShieldRoutingCase::GlobalAsset => vec![(AssetBalanceScope::Global, 10)],
        _ => vec![(AssetBalanceScope::Dataspace(first), 10)],
    };
    let route = match case {
        ShieldRoutingCase::NonUniversalRoute => first,
        ShieldRoutingCase::NonUniversalRouteWithAmbiguousBindings => second,
        _ => universal,
    };
    let amount = if matches!(
        case,
        ShieldRoutingCase::NonUniversalRoute
            | ShieldRoutingCase::NonUniversalRouteWithAmbiguousBindings
    ) {
        4
    } else {
        3
    };
    let expected: Vec<u32> = match case {
        ShieldRoutingCase::NonUniversalRoute => vec![6],
        ShieldRoutingCase::NonUniversalRouteWithAmbiguousBindings => vec![10, 7],
        ShieldRoutingCase::AmbiguousAccountDataspaces => vec![10, 11],
        ShieldRoutingCase::MissingAccountDataspace
        | ShieldRoutingCase::StaleUnrelatedBinding
        | ShieldRoutingCase::NoUniversalFallback => vec![10],
        _ => vec![7],
    };
    let outcome = match case {
        ShieldRoutingCase::MissingAccountDataspace | ShieldRoutingCase::StaleUnrelatedBinding => {
            ShieldRoutingOutcome::Invariant("dataspace-restricted shield requires")
        }
        ShieldRoutingCase::AmbiguousAccountDataspaces => {
            ShieldRoutingOutcome::Invariant("multiple dataspaces")
        }
        ShieldRoutingCase::NoUniversalFallback => ShieldRoutingOutcome::MissingAsset,
        _ => ShieldRoutingOutcome::Success,
    };
    let (state, asset_definition, assets) = shield_fixture(policy, uaid, &bindings, &balances);
    let block = new_dummy_block();
    let mut state_block = state.block(block.as_ref().header());
    let mut stx = state_block.transaction();
    stx.current_dataspace_id = Some(route);
    stx.world.current_dataspace_id = Some(route);

    if matches!(case, ShieldRoutingCase::DefinitionHomeDataspace) {
        let catalog = DataSpaceCatalog::new(vec![
            DataSpaceMetadata::default(),
            DataSpaceMetadata {
                id: second,
                alias: "paynet".to_owned(),
                description: None,
                fault_tolerance: 1,
            },
        ])
        .unwrap();
        stx.nexus.dataspace_catalog = catalog.clone();
        stx.world.dataspace_catalog = catalog;
        stx.world
            .bind_asset_definition_alias(
                &asset_definition,
                "ticket#paynet".parse().unwrap(),
                None,
                None,
                0,
            )
            .unwrap();
    }
    if matches!(case, ShieldRoutingCase::UniqueAccountDataspace) {
        assert!(
            stx.world
                .uaid_dataspaces
                .iter()
                .any(|(_, bindings)| bindings.is_bound_to(first, &ALICE_ID))
        );
        assert_eq!(
            crate::smartcontracts::isi::asset::isi::unique_account_dataspace_hint(&stx, &ALICE_ID,)
                .unwrap(),
            Some(first)
        );
    }

    let result = shield_amount(&mut stx, &asset_definition, amount);
    match outcome {
        ShieldRoutingOutcome::Success => result.unwrap(),
        ShieldRoutingOutcome::Invariant(expected) => match result.unwrap_err() {
            InstructionExecutionError::InvariantViolation(message) => {
                assert!(message.contains(expected), "{case:?}: {message}")
            }
            other => panic!("{case:?}: unexpected error: {other:?}"),
        },
        ShieldRoutingOutcome::MissingAsset => {
            let error = result.unwrap_err();
            assert!(
                matches!(error, InstructionExecutionError::Find(FindError::Asset(_)))
                    || error.to_string().contains("NotEnoughQuantity"),
                "{case:?}: {error:?}"
            );
        }
    }
    for (asset, expected) in assets.iter().zip(expected) {
        assert_eq!(
            quantity_balance(&stx, asset),
            Quantity::from(expected),
            "{case:?}"
        );
    }
    assert_eq!(
        commitment_count(&stx, &asset_definition),
        usize::from(matches!(outcome, ShieldRoutingOutcome::Success)),
        "{case:?}"
    );
    if matches!(
        case,
        ShieldRoutingCase::UniqueAccountDataspace
            | ShieldRoutingCase::DefinitionHomeDataspace
            | ShieldRoutingCase::GlobalAsset
    ) {
        let universal_asset = AssetId::with_scope(
            asset_definition,
            ALICE_ID.clone(),
            AssetBalanceScope::Dataspace(universal),
        );
        assert!(
            stx.world.assets.view().get(&universal_asset).is_none(),
            "{case:?}"
        );
    }
}

#[test]
fn shield_routing_matrix_preserves_universal_account_semantics() {
    for case in [
        ShieldRoutingCase::UniqueAccountDataspace,
        ShieldRoutingCase::DefinitionHomeDataspace,
        ShieldRoutingCase::NonUniversalRoute,
        ShieldRoutingCase::NonUniversalRouteWithAmbiguousBindings,
        ShieldRoutingCase::MissingAccountDataspace,
        ShieldRoutingCase::AmbiguousAccountDataspaces,
        ShieldRoutingCase::StaleUnrelatedBinding,
        ShieldRoutingCase::NoUniversalFallback,
        ShieldRoutingCase::GlobalAsset,
    ] {
        assert_shield_routing_case(case);
    }
}

fn seed_manifest_record(
    stx: &mut StateTransaction<'_, '_>,
    uaid: UniversalAccountId,
    dataspace: DataSpaceId,
) {
    let manifest = AssetPermissionManifest {
        version: ManifestVersion::default(),
        uaid,
        dataspace,
        issued_ms: 0,
        activation_epoch: 0,
        expiry_epoch: None,
        entries: Vec::new(),
    };
    let mut record = SpaceDirectoryManifestRecord::new(manifest);
    record.lifecycle.mark_activated(1);
    let mut set = SpaceDirectoryManifestSet::default();
    set.upsert(record);
    stx.world.space_directory_manifests.insert(uaid, set);
}

fn grant_manage_lane_relay_emergency_permission(
    stx: &mut StateTransaction<'_, '_>,
    account: &AccountId,
) {
    let permission = Permission::new("CanManageLaneRelayEmergency".into(), Json::new(()));
    stx.world
        .account_permissions
        .insert(account.clone(), BTreeSet::from([permission]));
}

fn emergency_validators_instruction(
    lane_id: LaneId,
    peers: Vec<PeerId>,
    expires_at_height: Option<u64>,
) -> SetLaneRelayEmergencyValidators {
    SetLaneRelayEmergencyValidators {
        lane_id,
        peers,
        expires_at_height,
        metadata: Metadata::default(),
    }
}

fn seed_live_peer(stx: &mut StateTransaction<'_, '_>, keypair: &KeyPair) -> PeerId {
    let peer = PeerId::new(keypair.public_key().clone());
    if stx.world.peers.iter().all(|existing| existing != &peer) {
        let _ = stx.world.peers.push(peer.clone());
    }

    let record = ConsensusKeyRecord {
        id: crate::state::derive_validator_key_id(keypair.public_key()),
        public_key: keypair.public_key().clone(),
        pop: Some(iroha_crypto::bls_normal_pop_prove(keypair.private_key()).unwrap()),
        activation_height: 0,
        expiry_height: None,
        hsm: None,
        replaces: None,
        status: ConsensusKeyStatus::Active,
    };
    let record_id = record.id.clone();
    upsert_consensus_key(&mut stx.world, &record_id, record);
    peer
}

fn register_multisig_authority(
    stx: &mut StateTransaction<'_, '_>,
    threshold: u16,
    member_count: usize,
) -> AccountId {
    let mut members = Vec::with_capacity(member_count);
    for _ in 0..member_count {
        let kp = checked_keypair_with_algorithm(Algorithm::Ed25519);
        let member = MultisigMember::new(kp.public_key().clone(), 1).unwrap();
        members.push(member);
    }
    let policy = MultisigPolicy::new(threshold, members).unwrap();
    let multisig_id = AccountId::new_multisig(policy);
    Register::account(Account::new(multisig_id.clone()))
        .execute(&ALICE_ID, stx)
        .unwrap();
    multisig_id
}

fn insert_domain_guard_repo_agreement(
    stx: &mut StateTransaction<'_, '_>,
    repo_id: dm_repo::RepoAgreementId,
    initiator: AccountId,
    counterparty: AccountId,
    cash_definition: AssetDefinitionId,
    collateral_definition: AssetDefinitionId,
) {
    stx.world
        .insert_repo_agreement_entry(dm_repo::RepoAgreement::new(
            repo_id,
            initiator,
            counterparty.clone(),
            dm_repo::RepoCashLeg {
                asset_definition_id: cash_definition.clone(),
                quantity: Quantity::from(10_u32),
            },
            AssetId::new(cash_definition, counterparty.clone()),
            dm_repo::RepoCollateralLeg::new(collateral_definition.clone(), Quantity::from(12_u32)),
            AssetId::new(collateral_definition, counterparty),
            250,
            1_000,
            1,
            dm_repo::RepoGovernance::with_defaults(1_000, 60),
            None,
        ));
}

fn domain_guard_settlement_receipt(
    authority: AccountId,
    delivery_definition: AssetDefinitionId,
    delivery_from: AccountId,
    delivery_to: AccountId,
    payment_definition: AssetDefinitionId,
    payment_from: AccountId,
    payment_to: AccountId,
) -> dm_isi::SettlementReceipt {
    dm_isi::SettlementReceipt {
        kind: dm_isi::SettlementKind::Dvp,
        authority,
        plan: dm_isi::SettlementPlan::default(),
        metadata: Metadata::default(),
        block_height: 1,
        block_hash: iroha_crypto::HashOf::<dm_block::BlockHeader>::from_untyped_unchecked(
            Hash::prehashed([0; Hash::LENGTH]),
        ),
        executed_at_ms: 1,
        legs: [
            dm_isi::SettlementLegSnapshot {
                role: dm_isi::SettlementLegRole::Delivery,
                leg: dm_isi::SettlementLeg::new(
                    delivery_definition,
                    Quantity::one(),
                    delivery_from,
                    delivery_to,
                ),
            },
            dm_isi::SettlementLegSnapshot {
                role: dm_isi::SettlementLegRole::Payment,
                leg: dm_isi::SettlementLeg::new(
                    payment_definition,
                    Quantity::one(),
                    payment_from,
                    payment_to,
                ),
            },
        ],
        fx_corridor: None,
    }
}

fn domain_guard_public_lane_reward(
    lane_id: LaneId,
    asset: AssetId,
    account: AccountId,
) -> dm_nexus::PublicLaneRewardRecord {
    dm_nexus::PublicLaneRewardRecord {
        lane_id,
        epoch: 1,
        asset,
        total_reward: Quantity::from(1_u32),
        shares: vec![dm_nexus::PublicLaneRewardShare {
            account,
            role: dm_nexus::PublicLaneRewardRole::Validator,
            amount: Quantity::from(1_u32),
        }],
        metadata: Metadata::default(),
    }
}

fn active_public_lane_validator(
    lane_id: LaneId,
    validator: AccountId,
    peer_id: PeerId,
) -> dm_nexus::PublicLaneValidatorRecord {
    dm_nexus::PublicLaneValidatorRecord {
        lane_id,
        validator: validator.clone(),
        peer_id,
        stake_account: validator,
        total_stake: Quantity::from(1_u32),
        self_stake: Quantity::from(1_u32),
        metadata: Metadata::default(),
        status: dm_nexus::PublicLaneValidatorStatus::Active,
        activation_epoch: Some(1),
        activation_height: Some(1),
        last_reward_epoch: None,
    }
}

fn unregister_domain_with_surviving_account(
    stx: &mut StateTransaction<'_, '_>,
    domain_id: &DomainId,
    account_id: &AccountId,
) {
    Unregister::domain(domain_id.clone())
        .execute(&ALICE_ID, stx)
        .unwrap();
    assert!(stx.world.domains.get(domain_id).is_none());
    assert!(stx.world.accounts.get(account_id).is_some());
}

fn register_unit_numeric_asset(
    stx: &mut StateTransaction<'_, '_>,
    asset_definition_id: &AssetDefinitionId,
    holder: &AccountId,
) -> AssetId {
    register_numeric_test_asset_definition(stx, asset_definition_id, &ALICE_ID);
    let asset_id = AssetId::new(asset_definition_id.clone(), holder.clone());
    let (asset_id, asset_value) = Asset::new(asset_id, Quantity::from(1_u32)).into_key_value();
    stx.world.assets.insert(asset_id.clone(), asset_value);
    stx.world.track_asset_holder(&asset_id);
    stx.world
        .increase_asset_total_amount(asset_definition_id, &Quantity::one())
        .unwrap();
    asset_id
}

#[test]
fn unregister_domain_preserves_global_account_records_and_owned_foreign_nfts() {
    let domain_id: DomainId = DomainId::try_new("cleanup", "universal").unwrap();
    let other_domain_id: DomainId = DomainId::try_new("other", "world").unwrap();
    let account_label = AccountAlias::new(
        "primary".parse().unwrap(),
        Some(AccountAliasDomain::new(domain_id.name().clone())),
        DataSpaceId::UNIVERSAL,
    );
    let uaid = UniversalAccountId::from_hash(Hash::new(b"uaid::domain_unregister"));
    let dataspace = DataSpaceId::new(17);

    default_runtime_transaction!(state, block, state_block, stx);

    bootstrap_alice_account(&mut stx);

    register_test_domain(&mut stx, &domain_id, &ALICE_ID);
    register_test_domain(&mut stx, &other_domain_id, &ALICE_ID);

    seed_manifest_record(&mut stx, uaid, dataspace);
    seed_account_alias_manage_permissions(&mut stx, &ALICE_ID, &account_label);

    let keypair = checked_keypair();
    let account_id = AccountId::new(keypair.public_key().clone());
    seed_account_alias_lease_tx(&mut stx, &account_id, &account_label);
    Register::account(
        new_account_in_domain(&account_id)
            .with_label(Some(account_label.clone()))
            .with_uaid(Some(uaid)),
    )
    .execute(&ALICE_ID, &mut stx)
    .unwrap();

    assert!(stx.world.uaid_dataspaces.get(&uaid).is_some());

    stx.world.tx_sequences.insert(account_id.clone(), 7);

    let asset_def_id: AssetDefinitionId =
        AssetDefinitionId::new(domain_id.clone(), "rose".parse().unwrap());
    let asset_id = register_unit_numeric_asset(&mut stx, &asset_def_id, &account_id);

    let mut metadata = Metadata::default();
    let key: iroha_data_model::name::Name = "tag".parse().unwrap();
    let value = Json::from(norito::json!("cleanup"));
    metadata.insert(key, value);
    stx.world.asset_metadata.insert(asset_id.clone(), metadata);

    let nft_id = NftId::new(other_domain_id.clone(), "phoenix".parse().unwrap());
    let nft = Nft {
        id: nft_id.clone(),
        content: Metadata::default(),
        owned_by: account_id.clone(),
    };
    let (nft_id, nft_value) = nft.into_key_value();
    stx.world.nfts.insert(nft_id.clone(), nft_value);

    Unregister::domain(domain_id.clone())
        .execute(&ALICE_ID, &mut stx)
        .unwrap();

    assert!(stx.world.accounts.get(&account_id).is_some());
    assert!(stx.world.tx_sequences.get(&account_id) == Some(&7));
    assert!(
        stx.world
            .account_rekey_records
            .get(&account_label)
            .is_none()
    );
    assert!(stx.world.uaid_dataspaces.get(&uaid).is_some());
    assert!(stx.world.nfts.get(&nft_id).is_some());
    assert!(stx.world.asset_metadata.get(&asset_id).is_none());
    assert!(
        stx.world
            .accounts
            .get(&account_id)
            .is_some_and(|account| account.label().is_none())
    );
}

#[test]
fn unregister_domain_keeps_aliases_in_same_named_foreign_dataspace() {
    let global_domain_id: DomainId = DomainId::try_new("billing", "universal").unwrap();
    let retail_domain_id: DomainId = DomainId::try_new("billing", "retail").unwrap();
    let retail_dataspace = DataSpaceId::new(17);
    let primary_label = AccountAlias::new(
        "globaldesk".parse().unwrap(),
        Some(AccountAliasDomain::new(global_domain_id.name().clone())),
        DataSpaceId::UNIVERSAL,
    );
    let retail_label = AccountAlias::new(
        "retaildesk".parse().unwrap(),
        Some(AccountAliasDomain::new(retail_domain_id.name().clone())),
        retail_dataspace,
    );

    default_runtime_transaction!(state, block, state_block, stx);
    let dataspace_catalog = DataSpaceCatalog::new(vec![
        DataSpaceMetadata {
            id: DataSpaceId::UNIVERSAL,
            alias: "universal".to_string(),
            description: None,
            fault_tolerance: 1,
        },
        DataSpaceMetadata {
            id: retail_dataspace,
            alias: "retail".to_string(),
            description: None,
            fault_tolerance: 1,
        },
    ])
    .unwrap();
    stx.nexus.dataspace_catalog = dataspace_catalog.clone();
    stx.world.dataspace_catalog = dataspace_catalog;

    let authority_id = AccountId::new(checked_keypair().public_key().clone());
    Register::account(NewAccount::new(authority_id.clone()))
        .execute(&authority_id, &mut stx)
        .unwrap();
    seed_domain_name_lease_tx(&mut stx.world, &authority_id, &global_domain_id);
    seed_domain_name_lease_tx(&mut stx.world, &authority_id, &retail_domain_id);
    register_test_domain(&mut stx, &global_domain_id, &authority_id);
    register_test_domain(&mut stx, &retail_domain_id, &authority_id);

    let account_id = AccountId::new(checked_keypair().public_key().clone());
    register_test_account(&mut stx, &account_id, &authority_id);
    stx.world
        .account_mut(&account_id)
        .unwrap()
        .set_label(Some(primary_label.clone()));
    stx.world
        .insert_account_alias_binding(primary_label.clone(), account_id.clone());
    stx.world.account_rekey_records.insert(
        primary_label.clone(),
        dm_account::rekey::AccountRekeyRecord::new(primary_label.clone(), account_id.clone()),
    );
    stx.world
        .insert_account_alias_binding(retail_label.clone(), account_id.clone());
    stx.world.account_rekey_records.insert(
        retail_label.clone(),
        dm_account::rekey::AccountRekeyRecord::new(retail_label.clone(), account_id.clone()),
    );

    Unregister::domain(retail_domain_id.clone())
        .execute(&authority_id, &mut stx)
        .unwrap();

    assert_eq!(
        stx.world
            .accounts
            .get(&account_id)
            .and_then(|account| account.label().cloned()),
        Some(primary_label.clone())
    );
    assert_eq!(
        stx.world.account_aliases.get(&primary_label),
        Some(&account_id)
    );
    assert!(stx.world.account_aliases.get(&retail_label).is_none());
    assert!(
        stx.world
            .account_rekey_records
            .get(&primary_label)
            .is_some()
    );
    assert!(stx.world.account_rekey_records.get(&retail_label).is_none());
}

#[test]
fn unregister_domain_removes_assets_with_definitions_in_other_domains() {
    let domain_id: DomainId = DomainId::try_new("defs", "world").unwrap();
    let holder_domain: DomainId = DomainId::try_new("holder", "world").unwrap();
    default_runtime_transaction!(state, block, state_block, stx);

    register_test_domain(&mut stx, &domain_id, &ALICE_ID);
    register_test_domain(&mut stx, &holder_domain, &ALICE_ID);

    let (holder_id, _) = gen_account_in(&holder_domain);
    register_test_account(&mut stx, &holder_id, &ALICE_ID);

    let asset_def_id: AssetDefinitionId =
        AssetDefinitionId::new(domain_id.clone(), "rose".parse().unwrap());
    let asset_id = register_unit_numeric_asset(&mut stx, &asset_def_id, &holder_id);
    stx.world
        .asset_metadata
        .insert(asset_id.clone(), Metadata::default());

    Unregister::domain(domain_id.clone())
        .execute(&ALICE_ID, &mut stx)
        .unwrap();

    assert!(stx.world.accounts.get(&holder_id).is_some());
    assert!(stx.world.asset_definitions.get(&asset_def_id).is_none());
    assert!(stx.world.assets.get(&asset_id).is_none());
    assert!(stx.world.asset_metadata.get(&asset_id).is_none());
}

#[test]
fn unregister_domain_preserves_surviving_account_foreign_ownerships() {
    let domain_id: DomainId = DomainId::try_new("cleanup", "world").unwrap();
    let foreign_domain: DomainId = DomainId::try_new("foreign", "world").unwrap();
    default_runtime_transaction!(state, block, state_block, stx);

    register_test_domain(&mut stx, &domain_id, &ALICE_ID);
    register_test_domain(&mut stx, &foreign_domain, &ALICE_ID);

    let (account_id, _) = gen_account_in(&domain_id);
    register_test_account(&mut stx, &account_id, &ALICE_ID);
    stx.world
        .domain_mut(&foreign_domain)
        .unwrap()
        .set_owned_by(account_id.clone());
    stx.world
        .replace_domain_owner_index(&foreign_domain, &ALICE_ID, &account_id);

    let asset_def_id: AssetDefinitionId =
        AssetDefinitionId::new(foreign_domain.clone(), "bond".parse().unwrap());
    register_numeric_test_asset_definition(&mut stx, &asset_def_id, &ALICE_ID);
    stx.world
        .asset_definition_mut(&asset_def_id)
        .unwrap()
        .set_owned_by(account_id.clone());
    stx.world
        .replace_asset_definition_owner_index(&asset_def_id, &ALICE_ID, &account_id);

    unregister_domain_with_surviving_account(&mut stx, &domain_id, &account_id);
    assert_eq!(
        stx.world.domain(&foreign_domain).unwrap().owned_by(),
        &account_id
    );
    assert_eq!(
        stx.world
            .asset_definition(&asset_def_id)
            .unwrap()
            .owned_by(),
        &account_id
    );
}

#[test]
fn unregister_domain_allows_surviving_accounts_used_by_global_config_and_invalid_literals() {
    let domain_id: DomainId = DomainId::try_new("cleanup", "world").unwrap();
    default_runtime_transaction!(state, block, state_block, stx);

    register_test_domain(&mut stx, &domain_id, &ALICE_ID);

    let (account_id, _) = gen_account_in(&domain_id);
    register_test_account(&mut stx, &account_id, &ALICE_ID);
    stx.gov.bond_escrow_account = account_id.clone();
    stx.gov.viral_incentives.incentive_pool_account = account_id.clone();
    stx.oracle.economics.reward_pool = account_id.clone();
    stx.nexus.fees.fee_sink_account_id = "not-an-account-literal".to_owned();
    stx.nexus.staking.stake_escrow_account_id = account_id.to_string();
    stx.content.publish_allow_accounts = vec![account_id.clone()];

    let provider_id = dm_sorafs::capacity::ProviderId::new([0xC3; 32]);
    stx.gov
        .sorafs_telemetry
        .per_provider_submitters
        .insert(provider_id, vec![account_id.clone()]);
    stx.gov
        .sorafs_provider_owners
        .insert(provider_id, account_id.clone());

    unregister_domain_with_surviving_account(&mut stx, &domain_id, &account_id);
}

#[test]
fn unregister_domain_preserves_configured_canonical_account() {
    let remove_domain: DomainId = DomainId::try_new("cleanup", "world").unwrap();
    let retained_domain: DomainId = DomainId::try_new("retained", "world").unwrap();
    let holder_domain: DomainId = DomainId::try_new("holder", "world").unwrap();

    default_runtime_transaction!(state, block, state_block, stx);

    bootstrap_alice_account(&mut stx);
    register_test_domain(&mut stx, &remove_domain, &ALICE_ID);
    register_test_domain(&mut stx, &retained_domain, &ALICE_ID);
    register_test_domain(&mut stx, &holder_domain, &ALICE_ID);

    let account_id = AccountId::new(checked_keypair().public_key().clone());
    register_test_account(&mut stx, &account_id, &ALICE_ID);
    let (holder_id, _) = gen_account_in(&holder_domain);
    register_test_account(&mut stx, &holder_id, &ALICE_ID);

    let permission: Permission = executor_permission::account::CanModifyAccountMetadata {
        account: account_id.clone(),
    }
    .into();
    Grant::account_permission(permission.clone(), holder_id.clone())
        .execute(&ALICE_ID, &mut stx)
        .unwrap();
    stx.nexus.fees.fee_sink_account_id = account_id.to_string();

    unregister_domain_with_surviving_account(&mut stx, &remove_domain, &account_id);
    let account = stx.world.account(&account_id).unwrap();
    assert!(account.label().is_none());
    assert!(
        stx.world
            .account_permissions
            .get(&holder_id)
            .is_some_and(|perms| perms.contains(&permission))
    );
}

#[allow(non_camel_case_types)]
#[derive(Clone, Copy, Debug)]
enum DomainAssetCleanupCase {
    unregister_domain_rejects_when_domain_asset_definition_has_foreign_repo_agreement_state,
    unregister_domain_rejects_when_domain_asset_definition_has_settlement_receipt,
    unregister_domain_ignores_mismatched_public_lane_reward_record_for_domain_asset,
    unregister_domain_rejects_when_domain_asset_definition_is_governance_voting_asset,
    unregister_domain_rejects_immutable_governance_lock_custody_after_config_change,
    unregister_domain_rejects_when_domain_asset_definition_is_governance_viral_reward_asset,
    unregister_domain_rejects_when_domain_asset_definition_is_oracle_reward_asset,
    unregister_domain_rejects_when_domain_asset_definition_is_nexus_fee_asset,
    unregister_domain_rejects_when_domain_asset_definition_is_nexus_staking_asset,
    unregister_domain_removes_offline_escrow_mappings_for_domain_asset_definitions,
}

const DOMAIN_ASSET_CLEANUP_CASES: [DomainAssetCleanupCase; 10] = [
    DomainAssetCleanupCase::unregister_domain_rejects_when_domain_asset_definition_has_foreign_repo_agreement_state,
    DomainAssetCleanupCase::unregister_domain_rejects_when_domain_asset_definition_has_settlement_receipt,
    DomainAssetCleanupCase::unregister_domain_ignores_mismatched_public_lane_reward_record_for_domain_asset,
    DomainAssetCleanupCase::unregister_domain_rejects_when_domain_asset_definition_is_governance_voting_asset,
    DomainAssetCleanupCase::unregister_domain_rejects_immutable_governance_lock_custody_after_config_change,
    DomainAssetCleanupCase::unregister_domain_rejects_when_domain_asset_definition_is_governance_viral_reward_asset,
    DomainAssetCleanupCase::unregister_domain_rejects_when_domain_asset_definition_is_oracle_reward_asset,
    DomainAssetCleanupCase::unregister_domain_rejects_when_domain_asset_definition_is_nexus_fee_asset,
    DomainAssetCleanupCase::unregister_domain_rejects_when_domain_asset_definition_is_nexus_staking_asset,
    DomainAssetCleanupCase::unregister_domain_removes_offline_escrow_mappings_for_domain_asset_definitions,
];

fn assert_domain_asset_cleanup_case(case: DomainAssetCleanupCase) {
    let domain_id = match case {
        DomainAssetCleanupCase::unregister_domain_rejects_immutable_governance_lock_custody_after_config_change => {
            DomainId::try_new("custody", "history").unwrap()
        }
        _ => DomainId::try_new("cleanup", "world").unwrap(),
    };
    let asset_name = match case {
        DomainAssetCleanupCase::unregister_domain_rejects_when_domain_asset_definition_has_foreign_repo_agreement_state => "usd",
        DomainAssetCleanupCase::unregister_domain_rejects_when_domain_asset_definition_has_settlement_receipt => "bond",
        DomainAssetCleanupCase::unregister_domain_ignores_mismatched_public_lane_reward_record_for_domain_asset => "fee",
        DomainAssetCleanupCase::unregister_domain_rejects_when_domain_asset_definition_is_governance_voting_asset => "vote",
        DomainAssetCleanupCase::unregister_domain_rejects_immutable_governance_lock_custody_after_config_change => "locked",
        DomainAssetCleanupCase::unregister_domain_rejects_when_domain_asset_definition_is_governance_viral_reward_asset => "viral",
        DomainAssetCleanupCase::unregister_domain_rejects_when_domain_asset_definition_is_oracle_reward_asset => "oracle",
        DomainAssetCleanupCase::unregister_domain_rejects_when_domain_asset_definition_is_nexus_fee_asset => "nexusfee",
        DomainAssetCleanupCase::unregister_domain_rejects_when_domain_asset_definition_is_nexus_staking_asset => "stake",
        DomainAssetCleanupCase::unregister_domain_removes_offline_escrow_mappings_for_domain_asset_definitions => "offline",
    };
    default_runtime_transaction!(state, block, state_block, stx);
    register_test_domain(&mut stx, &domain_id, &ALICE_ID);
    let asset_definition_id =
        AssetDefinitionId::new(domain_id.clone(), asset_name.parse().unwrap());

    if matches!(case, DomainAssetCleanupCase::unregister_domain_removes_offline_escrow_mappings_for_domain_asset_definitions) {
        let mut metadata = Metadata::default();
        metadata.insert(
            iroha_data_model::offline::OFFLINE_ASSET_ENABLED_METADATA_KEY
                .parse()
                .unwrap(),
            Json::new(true),
        );
        Register::asset_definition(NewAssetDefinition {
            id: asset_definition_id.clone(),
            name: "offline".to_owned(),
            description: None,
            alias: None,
            spec: NumericSpec::integer(),
            mintable: Mintable::Infinitely,
            logo: None,
            metadata,
            balance_scope_policy: iroha_data_model::asset::AssetBalancePolicy::Global,
            confidential_policy: AssetConfidentialPolicy::transparent(),
        })
        .execute(&ALICE_ID, &mut stx)
        .unwrap();
    } else {
        register_numeric_test_asset_definition(&mut stx, &asset_definition_id, &ALICE_ID);
    }

    match case {
        DomainAssetCleanupCase::unregister_domain_rejects_when_domain_asset_definition_has_foreign_repo_agreement_state => {
            let foreign_domain = DomainId::try_new("external", "world").unwrap();
            register_test_domain(&mut stx, &foreign_domain, &ALICE_ID);
            let (initiator, _) = gen_account_in(&foreign_domain);
            let (counterparty, _) = gen_account_in(&foreign_domain);
            register_test_account(&mut stx, &initiator, &ALICE_ID);
            register_test_account(&mut stx, &counterparty, &ALICE_ID);
            let collateral_definition =
                AssetDefinitionId::new(foreign_domain, "bond".parse().unwrap());
            let repo_id: dm_repo::RepoAgreementId =
                "foreign_ref_guard".parse().unwrap();
            insert_domain_guard_repo_agreement(
                &mut stx,
                repo_id,
                initiator,
                counterparty,
                asset_definition_id.clone(),
                collateral_definition,
            );
        }
        DomainAssetCleanupCase::unregister_domain_rejects_when_domain_asset_definition_has_settlement_receipt => {
            let foreign_domain = DomainId::try_new("external", "world").unwrap();
            register_test_domain(&mut stx, &foreign_domain, &ALICE_ID);
            let payment_definition =
                AssetDefinitionId::new(foreign_domain.clone(), "cash".parse().unwrap());
            register_numeric_test_asset_definition(&mut stx, &payment_definition, &ALICE_ID);
            let (counterparty, _) = gen_account_in(&foreign_domain);
            register_test_account(&mut stx, &counterparty, &ALICE_ID);
            let settlement_id = "domain_receipt_guard".parse().unwrap();
            stx.world.settlement_receipts.insert(
                settlement_id,
                domain_guard_settlement_receipt(
                    ALICE_ID.clone(),
                    asset_definition_id.clone(),
                    ALICE_ID.clone(),
                    counterparty.clone(),
                    payment_definition,
                    counterparty,
                    ALICE_ID.clone(),
                ),
            );
        }
        DomainAssetCleanupCase::unregister_domain_ignores_mismatched_public_lane_reward_record_for_domain_asset => {
            stx.world.public_lane_rewards.insert(
                (LaneId::SINGLE, 1),
                domain_guard_public_lane_reward(
                    LaneId::new(1),
                    AssetId::new(asset_definition_id.clone(), ALICE_ID.clone()),
                    ALICE_ID.clone(),
                ),
            );
        }
        DomainAssetCleanupCase::unregister_domain_rejects_when_domain_asset_definition_is_governance_voting_asset => {
            stx.gov.voting_asset_id = asset_definition_id.clone();
        }
        DomainAssetCleanupCase::unregister_domain_rejects_immutable_governance_lock_custody_after_config_change => {
            let owner = (*BOB_ID).clone();
            let mut locks = crate::state::GovernanceLocksForReferendum::default();
            locks.locks.insert(
                owner.clone(),
                crate::state::GovernanceLockRecord {
                    owner,
                    amount: Quantity::from(150_u32),
                    slashed: Quantity::zero(),
                    expiry_height: 10,
                    direction: 0,
                    duration_blocks: 3_600,
                    custody: Some(crate::state::GovernanceLockCustody {
                        escrowed: true,
                        asset_definition_id: asset_definition_id.clone(),
                        bond_escrow_account: (*ALICE_ID).clone(),
                        slash_receiver_account: (*ALICE_ID).clone(),
                    }),
                },
            );
            stx.world
                .governance_locks
                .insert("retained-domain-custody".to_owned(), locks);
        }
        DomainAssetCleanupCase::unregister_domain_rejects_when_domain_asset_definition_is_governance_viral_reward_asset => {
            stx.gov.viral_incentives.reward_asset_definition_id = asset_definition_id.clone();
        }
        DomainAssetCleanupCase::unregister_domain_rejects_when_domain_asset_definition_is_oracle_reward_asset => {
            stx.oracle.economics.reward_asset = asset_definition_id.clone();
        }
        DomainAssetCleanupCase::unregister_domain_rejects_when_domain_asset_definition_is_nexus_fee_asset => {
            stx.nexus.fees.fee_asset_id = asset_definition_id.to_string();
        }
        DomainAssetCleanupCase::unregister_domain_rejects_when_domain_asset_definition_is_nexus_staking_asset => {
            stx.nexus.staking.stake_asset_id = asset_definition_id.to_string();
        }
        DomainAssetCleanupCase::unregister_domain_removes_offline_escrow_mappings_for_domain_asset_definitions => {}
    }

    match case {
        DomainAssetCleanupCase::unregister_domain_ignores_mismatched_public_lane_reward_record_for_domain_asset => {
            Unregister::domain(domain_id.clone())
                .execute(&ALICE_ID, &mut stx)
                .unwrap();
            assert!(stx.world.domains.get(&domain_id).is_none());
            assert!(
                stx.world
                    .asset_definitions
                    .get(&asset_definition_id)
                    .is_none()
            );
            assert!(
                stx.world
                    .public_lane_rewards
                    .get(&(LaneId::SINGLE, 1))
                    .is_some()
            );
        }
        DomainAssetCleanupCase::unregister_domain_removes_offline_escrow_mappings_for_domain_asset_definitions => {
            assert!(
                stx.settlement
                    .offline
                    .escrow_accounts
                    .get(&asset_definition_id)
                    .is_some()
            );
            Unregister::domain(domain_id.clone())
                .execute(&ALICE_ID, &mut stx)
                .unwrap();
            assert!(
                stx.settlement
                    .offline
                    .escrow_accounts
                    .get(&asset_definition_id)
                    .is_none()
            );
            assert!(stx.world.domains.get(&domain_id).is_none());
        }
        _ => {
            let error = Unregister::domain(domain_id.clone())
                .execute(&ALICE_ID, &mut stx)
                .unwrap_err();
            let message = error.to_string();
            match case {
                DomainAssetCleanupCase::unregister_domain_rejects_when_domain_asset_definition_has_foreign_repo_agreement_state => {
                    assert!(
                        message.contains("asset definition")
                            && message.contains("repo agreement state")
                    );
                }
                DomainAssetCleanupCase::unregister_domain_rejects_when_domain_asset_definition_has_settlement_receipt => {
                    assert!(message.contains("committed settlement receipt"));
                }
                DomainAssetCleanupCase::unregister_domain_rejects_when_domain_asset_definition_is_governance_voting_asset => {
                    assert!(message.contains("governance voting asset definition"));
                }
                DomainAssetCleanupCase::unregister_domain_rejects_immutable_governance_lock_custody_after_config_change => {
                    assert!(message.contains("retained by immutable governance lock custody"));
                }
                DomainAssetCleanupCase::unregister_domain_rejects_when_domain_asset_definition_is_governance_viral_reward_asset => {
                    assert!(message.contains("governance viral reward asset definition"));
                }
                DomainAssetCleanupCase::unregister_domain_rejects_when_domain_asset_definition_is_oracle_reward_asset => {
                    assert!(message.contains("oracle reward asset definition"));
                }
                DomainAssetCleanupCase::unregister_domain_rejects_when_domain_asset_definition_is_nexus_fee_asset => {
                    assert!(message.contains("nexus fee asset definition"));
                }
                DomainAssetCleanupCase::unregister_domain_rejects_when_domain_asset_definition_is_nexus_staking_asset => {
                    assert!(message.contains("nexus staking asset definition"));
                }
                DomainAssetCleanupCase::unregister_domain_ignores_mismatched_public_lane_reward_record_for_domain_asset
                | DomainAssetCleanupCase::unregister_domain_removes_offline_escrow_mappings_for_domain_asset_definitions => unreachable!(),
            }
            assert!(stx.world.domains.get(&domain_id).is_some());
            assert!(
                stx.world
                    .asset_definitions
                    .get(&asset_definition_id)
                    .is_some()
            );
        }
    }
}

#[test]
fn unregister_domain_asset_cleanup_cases() {
    for case in DOMAIN_ASSET_CLEANUP_CASES {
        eprintln!("case: {case:?}");
        assert_domain_asset_cleanup_case(case);
    }
}
#[test]
fn unregister_domain_preserves_accounts_with_active_settlement_oracle_and_offline_state() {
    let domain_id: DomainId = DomainId::try_new("cleanup", "world").unwrap();
    let external_domain: DomainId = DomainId::try_new("external", "world").unwrap();
    default_runtime_transaction!(state, block, state_block, stx);

    register_test_domain(&mut stx, &domain_id, &ALICE_ID);
    register_test_domain(&mut stx, &external_domain, &ALICE_ID);

    let (account_id, _) = gen_account_in(&domain_id);
    register_test_account(&mut stx, &account_id, &ALICE_ID);

    let cash_def = AssetDefinitionId::new(external_domain.clone(), "usd".parse().unwrap());
    let collateral_def = AssetDefinitionId::new(external_domain.clone(), "bond".parse().unwrap());
    let reward_def = AssetDefinitionId::new(external_domain.clone(), "fee".parse().unwrap());
    for definition in [&cash_def, &collateral_def, &reward_def] {
        register_numeric_test_asset_definition(&mut stx, definition, &ALICE_ID);
    }
    let repo_id: dm_repo::RepoAgreementId = "repoguard".parse().unwrap();
    insert_domain_guard_repo_agreement(
        &mut stx,
        repo_id.clone(),
        account_id.clone(),
        ALICE_ID.clone(),
        cash_def,
        collateral_def,
    );

    let settlement_id: dm_isi::SettlementId = "settleguard".parse().unwrap();
    stx.world.settlement_receipts.insert(
        settlement_id,
        domain_guard_settlement_receipt(
            account_id.clone(),
            reward_def.clone(),
            account_id.clone(),
            ALICE_ID.clone(),
            AssetDefinitionId::new(external_domain.clone(), "settlement_cash".parse().unwrap()),
            ALICE_ID.clone(),
            account_id.clone(),
        ),
    );

    let kit = dm_oracle::kits::price_xor_usd();
    let mut feed = kit.feed_config;
    feed.providers = vec![account_id.clone()];
    let feed_id = feed.feed_id.clone();
    let feed_config_version = feed.feed_config_version;
    let request_hash = kit.connector_request.request_hash();
    stx.world.oracle_feeds.insert(feed_id.clone(), feed);
    stx.world.oracle_history.insert(
        feed_id.clone(),
        vec![dm_events::data::oracle::FeedEventRecord {
            event: dm_oracle::FeedEvent {
                feed_id,
                feed_config_version,
                slot: 1,
                request_hash,
                outcome: dm_oracle::FeedEventOutcome::Success(dm_oracle::FeedSuccess {
                    value: dm_oracle::ObservationValue::new(1_000, 2),
                    entries: vec![dm_oracle::ReportEntry {
                        oracle_id: account_id.clone(),
                        observation_hash: iroha_crypto::HashOf::from_untyped_unchecked(Hash::new(
                            b"oracle-history-domain-guard",
                        )),
                        value: dm_oracle::ObservationValue::new(1_000, 2),
                        outlier: false,
                    }],
                }),
            },
            evidence_hashes: Vec::new(),
        }],
    );

    stx.world.public_lane_validators.insert(
        (LaneId::SINGLE, account_id.clone()),
        active_public_lane_validator(
            LaneId::SINGLE,
            account_id.clone(),
            PeerId::from(account_id.expect_single_signatory().clone()),
        ),
    );
    stx.world.public_lane_rewards.insert(
        (LaneId::SINGLE, 1),
        domain_guard_public_lane_reward(
            LaneId::SINGLE,
            AssetId::new(reward_def.clone(), account_id.clone()),
            account_id.clone(),
        ),
    );
    stx.world.public_lane_reward_claims.insert(
        (
            LaneId::SINGLE,
            ALICE_ID.clone(),
            AssetId::new(reward_def, account_id.clone()),
        ),
        1,
    );

    unregister_domain_with_surviving_account(&mut stx, &domain_id, &account_id);
    assert!(stx.world.repo_agreements.get(&repo_id).is_some());
}

#[test]
fn unregister_domain_preserves_accounts_with_active_governance_and_storage_audit_state() {
    let domain_id: DomainId = DomainId::try_new("cleanup", "world").unwrap();
    default_runtime_transaction!(state, block, state_block, stx);

    register_test_domain(&mut stx, &domain_id, &ALICE_ID);

    let (account_id, _) = gen_account_in(&domain_id);
    register_test_account(&mut stx, &account_id, &ALICE_ID);

    let proposal_id = [0xB7; 32];
    let kind = ProposalKind::DeployContract(DeployContractProposal {
        contract_address: "tairac1qyqqqqqqqqqqqq95fes93ygegsv5enq9mqsz6x4lv4vp9ggff82m7"
            .parse()
            .unwrap(),
        code_hash_hex: ContractCodeHash::new([0x31; 32]),
        abi_hash_hex: ContractAbiHash::new([0x41; 32]),
        abi_version: AbiVersion::new(1),
        manifest_provenance: None,
    });
    stx.world.governance_proposals.insert(
        proposal_id,
        crate::state::GovernanceProposalRecord {
            proposer: account_id.clone(),
            kind,
            created_height: 1,
            status: crate::state::GovernanceProposalStatus::Proposed,
            pipeline: crate::state::GovernancePipeline::default(),
            parliament_snapshot: Some(crate::state::GovernanceParliamentSnapshot {
                selection_epoch: 1,
                beacon: [0x91; 32],
                roster_root: [0x92; 32],
                bodies: dm_governance::types::ParliamentBodies {
                    selection_epoch: 1,
                    rosters: std::collections::BTreeMap::from([(
                        dm_governance::types::ParliamentBody::AgendaCouncil,
                        dm_governance::types::ParliamentRoster {
                            body: dm_governance::types::ParliamentBody::AgendaCouncil,
                            epoch: 1,
                            members: vec![account_id.clone()],
                            alternates: Vec::new(),
                            candidate_count: 0,
                            derived_by: Default::default(),
                        },
                    )]),
                },
            }),
            finalization_evidence: None,
            enacted_at_height: None,
        },
    );

    let bundle_id = Hash::new(b"content-bundle-domain-guard");
    let stripe_layout = dm_da::prelude::DaStripeLayout::default();
    let manifest = dm_content::ContentBundleManifest {
        bundle_id,
        index_hash: [0x55; 32],
        dataspace: DataSpaceId::UNIVERSAL,
        lane: LaneId::SINGLE,
        blob_class: dm_da::types::BlobClass::GovernanceArtifact,
        retention: dm_da::types::RetentionPolicy::default(),
        cache: dm_content::ContentCachePolicy {
            max_age_seconds: 60,
            immutable: false,
        },
        auth: dm_content::ContentAuthMode::Public,
        stripe_layout,
        mime_overrides: std::collections::BTreeMap::new(),
    };
    stx.world.content_bundles.insert(
        bundle_id,
        dm_content::ContentBundleRecord {
            bundle_id,
            manifest,
            total_bytes: 0,
            chunk_size: 1,
            chunk_hashes: Vec::new(),
            chunk_root: [0; 32],
            stripe_layout,
            pdp_commitment: None,
            files: Vec::new(),
            created_by: account_id.clone(),
            created_height: 1,
            expires_at_height: None,
        },
    );

    let runtime_manifest = dm_runtime::RuntimeUpgradeManifest {
        name: "runtime-guard".to_string(),
        description: "guard".to_string(),
        abi_version: 1,
        abi_hash: [0x61; 32],
        added_syscalls: Vec::new(),
        added_pointer_types: Vec::new(),
        start_height: 1,
        end_height: 2,
        sbom_digests: Vec::new(),
        slsa_attestation: Vec::new(),
        provenance: Vec::new(),
    };
    let upgrade_id = runtime_manifest.id();
    stx.world.runtime_upgrades.insert(
        upgrade_id,
        dm_runtime::RuntimeUpgradeRecord {
            manifest: runtime_manifest,
            status: dm_runtime::RuntimeUpgradeStatus::Proposed,
            proposer: account_id.clone(),
            created_height: 1,
        },
    );

    let binding_digest = Hash::new(b"viral-escrow-domain-guard");
    stx.world.viral_escrows.insert(
        binding_digest,
        iroha_data_model::social::ViralEscrowRecord {
            binding_hash: dm_oracle::KeyedHash {
                pepper_id: "pepper".to_string(),
                digest: binding_digest,
            },
            sender: account_id.clone(),
            amount: iroha_primitives::numeric::Quantity::from(1_u32),
            created_at_ms: 1,
        },
    );

    let digest = pin_registry::ManifestDigest::new([0xAC; 32]);
    stx.world.pin_manifests.insert(
        digest,
        pin_registry::PinManifestRecord::new(
            digest,
            pin_registry::ManifestRootCid::from_blake3_digest([0xBC; 32]).unwrap(),
            pin_registry::ChunkerProfileHandle {
                profile_id: 1,
                namespace: "sorafs".to_string(),
                name: "sf1".to_string(),
                semver: "1.0.0".to_string(),
                multihash_code: 0x1E,
            },
            [0xDC; 32],
            [0; 32],
            0,
            pin_registry::PinPolicy::default(),
            account_id.clone(),
            1,
            None,
            None,
            Metadata::default(),
        ),
    );

    let ticket_id = dm_da::types::StorageTicketId::new([0xD2; 32]);
    stx.world.da_pin_intents_by_ticket.insert(
        ticket_id,
        dm_da::pin_intent::DaPinIntentWithLocation {
            intent: dm_da::pin_intent::DaPinIntent {
                lane_id: LaneId::new(1),
                epoch: 1,
                sequence: 1,
                storage_ticket: ticket_id,
                manifest_hash: pin_registry::ManifestDigest::new([0xE3; 32]),
                alias: None,
                owner: Some(account_id.clone()),
            },
            location: dm_da::commitment::DaCommitmentLocation {
                block_height: 1,
                index_in_bundle: 0,
            },
        },
    );
    stx.world.lane_relay_emergency_validators.insert(
        LaneId::new(0),
        dm_nexus::LaneRelayEmergencyValidatorSet {
            peers: vec![PeerId::from(account_id.expect_single_signatory().clone())],
            expires_at_height: 10,
            metadata: Metadata::default(),
        },
    );

    unregister_domain_with_surviving_account(&mut stx, &domain_id, &account_id);
    assert!(stx.world.governance_proposals.get(&proposal_id).is_some());
    assert!(stx.world.pin_manifests.get(&digest).is_some());
}

#[allow(non_camel_case_types)]
#[derive(Clone, Copy, Debug)]
enum DomainPermissionCleanupCase {
    unregister_domain_removes_associated_permissions_from_accounts_and_roles,
    unregister_domain_preserves_account_target_permissions_for_surviving_accounts_and_roles,
    unregister_domain_preserves_citizen_service_permissions_for_surviving_accounts_and_roles,
    unregister_domain_preserves_other_domain_permissions_for_same_subject,
    unregister_domain_preserves_foreign_nft_permissions_for_surviving_accounts_and_roles,
}

const DOMAIN_PERMISSION_CLEANUP_CASES: [DomainPermissionCleanupCase; 5] = [
    DomainPermissionCleanupCase::unregister_domain_removes_associated_permissions_from_accounts_and_roles,
    DomainPermissionCleanupCase::unregister_domain_preserves_account_target_permissions_for_surviving_accounts_and_roles,
    DomainPermissionCleanupCase::unregister_domain_preserves_citizen_service_permissions_for_surviving_accounts_and_roles,
    DomainPermissionCleanupCase::unregister_domain_preserves_other_domain_permissions_for_same_subject,
    DomainPermissionCleanupCase::unregister_domain_preserves_foreign_nft_permissions_for_surviving_accounts_and_roles,
];

struct DomainPermissionGrant {
    holder_id: AccountId,
    role_id: RoleId,
    permission: Permission,
}

impl DomainPermissionGrant {
    fn new(
        stx: &mut StateTransaction<'_, '_>,
        holder_id: AccountId,
        role_name: &str,
        permission: Permission,
    ) -> Self {
        Grant::account_permission(permission.clone(), holder_id.clone())
            .execute(&ALICE_ID, stx)
            .unwrap();
        let role_id: RoleId = role_name.parse().unwrap();
        Register::role(Role::new(role_id.clone(), ALICE_ID.clone()))
            .execute(&ALICE_ID, stx)
            .unwrap();
        Grant::role_permission(permission.clone(), role_id.clone())
            .execute(&ALICE_ID, stx)
            .unwrap();
        Grant::account_role(role_id.clone(), holder_id.clone())
            .execute(&ALICE_ID, stx)
            .unwrap();
        Self {
            holder_id,
            role_id,
            permission,
        }
    }

    fn assert_present(&self, stx: &StateTransaction<'_, '_>) {
        assert!(
            stx.world
                .account_permissions
                .get(&self.holder_id)
                .is_some_and(|permissions| permissions.contains(&self.permission))
        );
        let role = stx.world.roles.get(&self.role_id).unwrap();
        assert!(
            role.permissions()
                .any(|permission| permission == &self.permission)
        );
    }

    fn assert_epoch_present(&self, stx: &StateTransaction<'_, '_>) {
        let role = stx.world.roles.get(&self.role_id).unwrap();
        assert!(role.permission_epochs().contains_key(&self.permission));
    }

    fn assert_absent(&self, stx: &StateTransaction<'_, '_>) {
        assert!(
            !stx.world
                .account_permissions
                .get(&self.holder_id)
                .is_some_and(|permissions| permissions.contains(&self.permission))
        );
        let role = stx.world.roles.get(&self.role_id).unwrap();
        assert!(
            !role
                .permissions()
                .any(|permission| permission == &self.permission)
        );
        assert!(!role.permission_epochs().contains_key(&self.permission));
    }
}

fn assert_domain_permission_cleanup_case(case: DomainPermissionCleanupCase) {
    let domain_id = match case {
        DomainPermissionCleanupCase::unregister_domain_removes_associated_permissions_from_accounts_and_roles => {
            DomainId::try_new("kingdom", "universal").unwrap()
        }
        _ => DomainId::try_new("cleanup", "world").unwrap(),
    };
    default_runtime_transaction!(state, block, state_block, stx);
    bootstrap_alice_account(&mut stx);
    register_test_domain(&mut stx, &domain_id, &ALICE_ID);

    match case {
        DomainPermissionCleanupCase::unregister_domain_removes_associated_permissions_from_accounts_and_roles => {
            let owner_domain = DomainId::try_new("wonderland", "universal").unwrap();
            let (holder_id, _) = gen_account_in(&owner_domain);
            register_test_account(&mut stx, &holder_id, &ALICE_ID);
            let grant = DomainPermissionGrant::new(
                &mut stx,
                holder_id,
                "KINGDOM_ADMIN",
                CanModifyDomainMetadata {
                    domain: domain_id.clone(),
                }
                .into(),
            );
            grant.assert_present(&stx);
            Unregister::domain(domain_id)
                .execute(&ALICE_ID, &mut stx)
                .unwrap();
            grant.assert_absent(&stx);
        }
        DomainPermissionCleanupCase::unregister_domain_preserves_account_target_permissions_for_surviving_accounts_and_roles
        | DomainPermissionCleanupCase::unregister_domain_preserves_citizen_service_permissions_for_surviving_accounts_and_roles => {
            let (target_id, _) = gen_account_in(&domain_id);
            register_test_account(&mut stx, &target_id, &ALICE_ID);
            let owner_domain = DomainId::try_new("wonderland", "universal").unwrap();
            let (holder_id, _) = gen_account_in(&owner_domain);
            register_test_account(&mut stx, &holder_id, &ALICE_ID);
            let (role_name, permission): (&str, Permission) = match case {
                DomainPermissionCleanupCase::unregister_domain_preserves_account_target_permissions_for_surviving_accounts_and_roles => (
                    "ACCOUNT_SCOPE_ADMIN",
                    executor_permission::account::CanModifyAccountMetadata {
                        account: target_id,
                    }
                    .into(),
                ),
                DomainPermissionCleanupCase::unregister_domain_preserves_citizen_service_permissions_for_surviving_accounts_and_roles => (
                    "CITIZEN_SERVICE_ADMIN",
                    executor_permission::governance::CanRecordCitizenService {
                        owner: target_id,
                    }
                    .into(),
                ),
                _ => unreachable!(),
            };
            let grant = DomainPermissionGrant::new(&mut stx, holder_id, role_name, permission);
            grant.assert_present(&stx);
            Unregister::domain(domain_id)
                .execute(&ALICE_ID, &mut stx)
                .unwrap();
            grant.assert_present(&stx);
            grant.assert_epoch_present(&stx);
        }
        DomainPermissionCleanupCase::unregister_domain_preserves_other_domain_permissions_for_same_subject => {
            let retained_domain_id = DomainId::try_new("retained", "world").unwrap();
            let holder_domain_id = DomainId::try_new("holder", "world").unwrap();
            register_test_domain(&mut stx, &retained_domain_id, &ALICE_ID);
            register_test_domain(&mut stx, &holder_domain_id, &ALICE_ID);
            let target_id = AccountId::new(checked_keypair().public_key().clone());
            register_test_account(&mut stx, &target_id, &ALICE_ID);
            let (holder_id, _) = gen_account_in(&holder_domain_id);
            register_test_account(&mut stx, &holder_id, &ALICE_ID);
            let grant = DomainPermissionGrant::new(
                &mut stx,
                holder_id,
                "CROSS_DOMAIN_KEEP",
                executor_permission::account::CanModifyAccountMetadata {
                    account: target_id.clone(),
                }
                .into(),
            );
            Unregister::domain(domain_id)
                .execute(&ALICE_ID, &mut stx)
                .unwrap();
            assert!(stx.world.domains.get(&retained_domain_id).is_some());
            assert!(stx.world.accounts.get(&target_id).is_some());
            assert!(stx.world.account(&target_id).is_ok());
            grant.assert_present(&stx);
            grant.assert_epoch_present(&stx);
        }
        DomainPermissionCleanupCase::unregister_domain_preserves_foreign_nft_permissions_for_surviving_accounts_and_roles => {
            let foreign_domain_id = DomainId::try_new("foreign", "world").unwrap();
            let holder_domain_id = DomainId::try_new("holder", "world").unwrap();
            register_test_domain(&mut stx, &foreign_domain_id, &ALICE_ID);
            register_test_domain(&mut stx, &holder_domain_id, &ALICE_ID);
            let (target_id, _) = gen_account_in(&domain_id);
            register_test_account(&mut stx, &target_id, &ALICE_ID);
            let (holder_id, _) = gen_account_in(&holder_domain_id);
            register_test_account(&mut stx, &holder_id, &ALICE_ID);
            let nft_id = NftId::new(foreign_domain_id, "phoenix".parse().unwrap());
            let nft = Nft {
                id: nft_id.clone(),
                content: Metadata::default(),
                owned_by: target_id,
            };
            let (nft_id, nft_value) = nft.into_key_value();
            stx.world.nfts.insert(nft_id.clone(), nft_value);
            let grant = DomainPermissionGrant::new(
                &mut stx,
                holder_id,
                "NFT_SCOPE_ADMIN",
                executor_permission::nft::CanTransferNft {
                    nft: nft_id.clone(),
                }
                .into(),
            );
            grant.assert_present(&stx);
            Unregister::domain(domain_id)
                .execute(&ALICE_ID, &mut stx)
                .unwrap();
            assert!(stx.world.nfts.get(&nft_id).is_some());
            grant.assert_present(&stx);
            grant.assert_epoch_present(&stx);
        }
    }
}

#[test]
fn unregister_domain_permission_cleanup_cases() {
    for case in DOMAIN_PERMISSION_CLEANUP_CASES {
        eprintln!("case: {case:?}");
        assert_domain_permission_cleanup_case(case);
    }
}
#[test]
fn unregister_domain_clears_endorsements_and_policy() {
    let domain_id: DomainId = DomainId::try_new("endorsed", "world").unwrap();
    default_runtime_transaction!(state, block, state_block, stx);

    register_test_domain(&mut stx, &domain_id, &ALICE_ID);

    let policy = DomainEndorsementPolicy {
        committee_id: "default".to_owned(),
        max_endorsement_age: 10,
        required: false,
    };
    stx.world
        .domain_endorsement_policies
        .insert(domain_id.clone(), policy);

    let statement_hash = Hash::new(domain_id.to_string().as_bytes());
    let endorsement = DomainEndorsement {
        version: dm_nexus::DOMAIN_ENDORSEMENT_VERSION_V1,
        domain_id: domain_id.clone(),
        committee_id: "default".to_owned(),
        statement_hash,
        issued_at_height: stx.block_height(),
        expires_at_height: stx.block_height() + 5,
        scope: DomainEndorsementScope::default(),
        signatures: Vec::new(),
        metadata: Metadata::default(),
    };
    let msg_hash = endorsement.body_hash();
    persist_endorsement_record(
        &domain_id,
        endorsement,
        stx.block_height(),
        msg_hash,
        &mut stx,
    );

    assert!(
        stx.world
            .domain_endorsement_policies
            .get(&domain_id)
            .is_some()
    );
    assert!(
        stx.world
            .domain_endorsements_by_domain
            .get(&domain_id)
            .is_some()
    );
    assert!(stx.world.domain_endorsements.get(&msg_hash).is_some());

    Unregister::domain(domain_id.clone())
        .execute(&ALICE_ID, &mut stx)
        .unwrap();

    assert!(
        stx.world
            .domain_endorsement_policies
            .get(&domain_id)
            .is_none()
    );
    assert!(
        stx.world
            .domain_endorsements_by_domain
            .get(&domain_id)
            .is_none()
    );
    assert!(stx.world.domain_endorsements.get(&msg_hash).is_none());
}

#[test]
fn register_role_auto_grants_owner() {
    default_runtime_transaction!(state, block, state_block, stx);

    // Bootstrap a domain and the Alice account
    bootstrap_alice_account(&mut stx);

    // Register a role with Alice as the initial owner
    let role_id: RoleId = "TEST_ROLE".parse().unwrap();
    Register::role(Role::new(role_id.clone(), ALICE_ID.clone()))
        .execute(&ALICE_ID, &mut stx)
        .unwrap();

    let roles = crate::smartcontracts::ValidQuery::execute(
        dm_query::role::prelude::FindRoles,
        dm_query::dsl::CompoundPredicate::<Role>::build(|predicate| {
            predicate.equals("id", role_id.clone())
        }),
        &stx,
    )
    .unwrap()
    .map(|role| role.id().clone())
    .collect::<Vec<_>>();
    assert_eq!(roles, vec![role_id.clone()]);

    let role_ids = crate::smartcontracts::ValidQuery::execute(
        dm_query::role::prelude::FindRoleIds,
        dm_query::dsl::CompoundPredicate::<RoleId>::build(|predicate| {
            predicate.equals("id", role_id.clone())
        }),
        &stx,
    )
    .unwrap()
    .collect::<Vec<_>>();
    assert_eq!(role_ids, vec![role_id.clone()]);

    let missing_role_id: RoleId = "MISSING_ROLE".parse().unwrap();
    let missing_count = crate::smartcontracts::ValidQuery::execute(
        dm_query::role::prelude::FindRoleIds,
        dm_query::dsl::CompoundPredicate::<RoleId>::build(|predicate| {
            predicate.equals("id", missing_role_id)
        }),
        &stx,
    )
    .unwrap()
    .count();
    assert_eq!(missing_count, 0);

    // Verify Alice has been granted the role
    let has_role = stx
        .world
        .account_roles_iter(&ALICE_ID)
        .any(|rid| rid == &role_id);
    assert!(has_role);
}

#[test]
fn register_peer_rejects_non_bls() {
    let mut state = state_with_default_runtime(World::default());
    // Enable BLS batching requirement so we exercise the key-type validation.
    let mut pipeline = state.view().pipeline().clone();
    pipeline.signature_batch_max_bls = 1;
    state.set_pipeline(pipeline);

    let block = new_dummy_block();
    let mut state_block = state.block(block.as_ref().header());
    let mut stx = state_block.transaction();

    // Construct a peer with a non-BLS-normal key (Ed25519)
    let kp = checked_keypair_with_algorithm(Algorithm::Ed25519);
    let peer_id = crate::PeerId::new(kp.public_key().clone());
    let isi = dm_isi::register::RegisterPeerWithPop::new(peer_id.clone(), vec![]);
    let res = isi.execute(&ALICE_ID, &mut stx);
    assert!(res.is_err());
    // World should not contain the peer
    assert!(stx.world.peers().iter().all(|p| p != &peer_id));
}

#[test]
fn unregister_peer_ignores_mismatched_public_lane_validator_rows() {
    default_runtime_transaction!(state, block, state_block, stx);

    let keypair = checked_keypair_with_algorithm(Algorithm::BlsNormal);
    let peer_id = PeerId::new(keypair.public_key().clone());
    let validator = AccountId::new(keypair.public_key().clone());
    let _ = stx.world.peers.push(peer_id.clone());
    stx.world.public_lane_validators.insert(
        (LaneId::SINGLE, validator.clone()),
        active_public_lane_validator(LaneId::new(1), validator.clone(), peer_id.clone()),
    );

    Unregister::<Peer>::peer(peer_id.clone())
        .execute(&ALICE_ID, &mut stx)
        .unwrap();

    assert!(stx.world.peers().iter().all(|peer| peer != &peer_id));
    let record = stx
        .world
        .public_lane_validators
        .get(&(LaneId::SINGLE, validator))
        .unwrap();
    assert_eq!(record.lane_id, LaneId::new(1));
    assert!(matches!(
        record.status,
        dm_nexus::PublicLaneValidatorStatus::Active
    ));
}

fn assert_receipt_proof_available(
    stx: &StateTransaction<'_, '_>,
    proof_hash: [u8; 32],
    expected: bool,
) {
    assert_eq!(
        stx.bridge_receipt_proofs_available_in_tx
            .contains(&proof_hash),
        expected
    );
}

fn assert_no_bridge_receipt_event(stx: &StateTransaction<'_, '_>) {
    assert!(
        stx.world
            .internal_event_buf
            .iter()
            .all(|event| { !matches!(event.as_ref(), DataEvent::Bridge(BridgeEvent::Emitted(_))) })
    );
}

fn seed_sccp_bridge_receipt(
    stx: &mut StateTransaction<'_, '_>,
    nonce: u64,
    proof_seed: u8,
    clear_events: bool,
) -> ([u8; 32], BridgeReceipt) {
    let artifact = sccp_receipt_artifact(sccp_receipt_transfer(nonce), proof_seed);
    let proof = sccp_receipt_proof(&artifact);
    let proof_hash = insert_receipt_proof(stx, proof);
    set_current_lane_for_test(stx, LaneId::SINGLE);
    if clear_events {
        stx.world.internal_event_buf.clear();
    }
    (proof_hash, sccp_receipt(proof_hash, &artifact))
}

fn assert_record_bridge_receipt_emits_event(nonce: u64, proof_seed: u8, clear_events: bool) {
    default_runtime_transaction!(state, block, state_block, stx);

    let (proof_hash, receipt) = seed_sccp_bridge_receipt(&mut stx, nonce, proof_seed, clear_events);

    RecordBridgeReceipt::new(receipt.clone())
        .execute(&ALICE_ID, &mut stx)
        .unwrap();
    assert_receipt_proof_available(&stx, proof_hash, false);

    let events = &stx.world.internal_event_buf;
    assert_eq!(events.len(), 1);
    match events[0].as_ref() {
        DataEvent::Bridge(BridgeEvent::Emitted(emitted)) => {
            assert_eq!(emitted, &receipt);
        }
        other => panic!("unexpected event: {other:?}"),
    }
}

#[test]
fn record_bridge_receipt_emits_event() {
    assert_record_bridge_receipt_emits_event(50, 1, true);
}

#[test]
fn generic_bridge_proof_cannot_be_submitted_even_if_seeded_for_receipt_tests() {
    default_runtime_transaction!(state, block, state_block, stx);

    let (proof, proof_hash) = seed_generic_receipt_proof(&mut stx, 2);
    let err = SubmitBridgeProof::new(proof)
        .execute(&ALICE_ID, &mut stx)
        .unwrap_err();
    assert!(matches!(
        &err,
        Error::InvalidParameter(InvalidParameterError::SmartContract(message))
            if message.contains("already been recorded")
    ));
    assert_receipt_proof_available(&stx, proof_hash, true);
}

#[test]
fn generic_bridge_proof_has_no_receipt_projection() {
    default_runtime_transaction!(state, block, state_block, stx);
    let (_, proof_hash) = seed_generic_receipt_proof(&mut stx, 11);
    set_current_lane_for_test(&mut stx, LaneId::SINGLE);
    stx.world.internal_event_buf.clear();

    let error = RecordBridgeReceipt::new(bridge_receipt_for_test(proof_hash))
        .execute(&ALICE_ID, &mut stx)
        .unwrap_err();
    assert!(format!("{error:?}").contains("no authenticated receipt projection"));
    assert_receipt_proof_available(&stx, proof_hash, true);
    assert!(stx.world.internal_event_buf.is_empty());
}

#[test]
fn bridge_proof_storage_size_rejects_values_outside_u32_domain() {
    let max = usize::try_from(u32::MAX).unwrap();
    assert_eq!(canonical_bridge_proof_size_bytes(max).unwrap(), u32::MAX);

    if let Some(too_large) = max.checked_add(1) {
        let error = canonical_bridge_proof_size_bytes(too_large).unwrap_err();
        assert!(format!("{error:?}").contains("canonical u32 storage domain"));
    }
}

#[test]
fn destination_proof_reserves_quota_before_decode_or_crypto() {
    let exact = iroha_sccp::sccp_exact_outbound_test_fixture_v1();
    let proof = BridgeProof {
        range: BridgeProofRange {
            start_height: exact.request.public_inputs.finality_height,
            end_height: exact.request.public_inputs.finality_height,
        },
        payload: BridgeProofPayload::SccpDestination(exact.bridge_proof),
    };
    default_runtime_transaction!(state, block, state_block, stx);
    stx.register_sccp_proof(1, crate::state::SccpVerifierWorkV1::default())
        .unwrap();
    iroha_sccp::reset_sccp_destination_proof_work_counters_v1();

    let error = SubmitBridgeProof::new(proof)
        .execute(&ALICE_ID, &mut stx)
        .unwrap_err();
    assert!(format!("{error:?}").contains("SCCP proof count per transaction exceeded"));
    assert_eq!(
        iroha_sccp::sccp_destination_proof_work_counters_v1(),
        iroha_sccp::SccpDestinationProofWorkCountersV1::default()
    );
    assert!(stx.world.proofs.is_empty());
    assert!(stx.world.sccp_outbound_proofs.is_empty());
}

#[test]
fn destination_replay_index_rejects_before_pairing_or_bls() {
    let exact = iroha_sccp::sccp_exact_outbound_test_fixture_v1();
    let key = dm_bridge::SccpOutboundMessageKeyV1::new(
        exact.bundle.commitment.context.lane,
        exact.bundle.commitment.message_id,
    )
    .unwrap();
    let message = dm_bridge::SccpOutboundPendingMessageRecordV1 {
        payload_hash: exact.bundle.commitment.payload_hash,
        payload_bytes: iroha_sccp::canonical_sccp_payload_bytes(&exact.bundle.payload).unwrap(),
        destination_binding_hash: exact.bundle.commitment.context.destination_binding_hash,
        route_configuration_hash: exact.bundle.commitment.context.route_configuration_hash,
        recorded_at_height: exact.request.public_inputs.finality_height,
        commitment_index: 0,
    };
    let replay = dm_bridge::SccpOutboundProofRecordV1 {
        payload_hash: message.payload_hash,
        destination_binding_hash: message.destination_binding_hash,
        route_configuration_hash: message.route_configuration_hash,
        finality_block_hash: exact.request.public_inputs.finality_block_hash,
        destination_proof_commitment: [0xE7; 32],
        finality_height: message.recorded_at_height,
        commitment_index: message.commitment_index,
        accepted_at_height: message.recorded_at_height,
    };
    assert!(message.is_well_formed_for_key(&key));
    assert!(replay.is_well_formed_for_key(&key));
    let proof = BridgeProof {
        range: BridgeProofRange {
            start_height: message.recorded_at_height,
            end_height: message.recorded_at_height,
        },
        payload: BridgeProofPayload::SccpDestination(exact.bridge_proof),
    };
    default_runtime_transaction!(state, block, state_block, stx);
    stx.chain_id = iroha_data_model::ChainId::from(iroha_sccp::SCCP_TAIRA_FINALITY_CHAIN_ID_V1);
    stx.zk.max_proof_size_bytes = 32 * 1024 * 1024;
    stx.world
        .sccp_outbound_message_locator
        .insert(key.message_id, key);
    let index = SccpOutboundMessageIndexKeyV1::from_terminal(key, &replay).unwrap();
    stx.world.sccp_outbound_message_index.insert(index, ());
    stx.world.sccp_outbound_proofs.insert(key, replay);
    iroha_sccp::reset_sccp_destination_proof_work_counters_v1();
    let verifier_work_before = stx.sccp_verifier_work_for_testing();

    let error = SubmitBridgeProof::new(proof)
        .execute(&ALICE_ID, &mut stx)
        .unwrap_err();
    assert!(format!("{error:?}").contains("exact outbound lane and message"));
    assert_eq!(
        iroha_sccp::sccp_destination_proof_work_counters_v1(),
        iroha_sccp::SccpDestinationProofWorkCountersV1 {
            artifact_framing_decodes: 1,
            bundle_decodes: 1,
            groth16_pairings: 0,
            bls_verifications: 0,
        }
    );
    assert_eq!(stx.sccp_verifier_work_for_testing(), verifier_work_before);
}

#[test]
fn submit_native_transfer_proof_rejects_missing_call_hash_without_mutation_and_retries() {
    default_runtime_transaction!(state, block, state_block, stx);
    let (proof, native, asset, custody) = native_transfer_settlement_fixture(
        &mut stx,
        80,
        NumericSpec::default(),
        Quantity::from(100_u64),
    );
    assert!(stx.tx_call_hash.is_none());
    let before = sccp_inbound_mutation_snapshot(&stx, &asset, &custody, &ALICE_ID);
    iroha_sccp::reset_sccp_destination_proof_work_counters_v1();

    let error = SubmitBridgeProof::new(proof.clone())
        .execute(&ALICE_ID, &mut stx)
        .unwrap_err();
    assert!(format!("{error:?}").contains("transaction call_hash"));
    assert_eq!(
        sccp_inbound_mutation_snapshot(&stx, &asset, &custody, &ALICE_ID),
        before
    );
    assert_eq!(
        iroha_sccp::sccp_destination_proof_work_counters_v1(),
        iroha_sccp::SccpDestinationProofWorkCountersV1::default()
    );

    seed_sccp_test_tx_call_hash(&mut stx, 0x8C);
    SubmitBridgeProof::new(proof.clone())
        .execute(&ALICE_ID, &mut stx)
        .unwrap();

    let after = sccp_inbound_mutation_snapshot(&stx, &asset, &custody, &ALICE_ID);
    assert_sccp_transfer_balances(&after, &before);
    assert_eq!(after.transfer_transcripts, before.transfer_transcripts + 1);
    assert_eq!(after.proofs.len(), before.proofs.len() + 1);
    assert_eq!(after.inbound.len(), before.inbound.len() + 1);
    assert_eq!(after.high_water.len(), before.high_water.len() + 1);
    assert_eq!(
        after.receipt_markers.len(),
        before.receipt_markers.len() + 1
    );
    assert!(
        after
            .receipt_markers
            .contains(&bridge_proof_hash_for_test(&proof))
    );
    let replay_key =
        SccpInboundMessageKeyV1::new(native.message_key.lane, native.message_key.message_id)
            .unwrap();
    assert!(after.inbound.contains_key(&replay_key));
}

#[derive(Clone, Copy, Debug)]
enum NativeInboundAdmissionCase {
    BlacklistedCustody,
    CustodyCap,
    EmptyCustody,
    AssetPrecisionLoss,
    NonSoraHomeAsset,
}

fn assert_native_inbound_admission_case(case: NativeInboundAdmissionCase) {
    default_runtime_transaction!(state, block, state_block, stx);
    let (proof, asset, custody) = match case {
        NativeInboundAdmissionCase::NonSoraHomeAsset => {
            let mut payload = sccp_native_inbound_transfer_payload_for_test(84, 7);
            let iroha_sccp::SccpPayloadV1::Transfer(transfer) = &mut payload;
            transfer.asset_home_domain = iroha_sccp::SCCP_DOMAIN_ETH;
            let (proof, _, registry) = native_ethereum_bridge_proof_for_payload_for_test(payload);
            let (asset, custody) = configure_native_sccp_settlement_for_test(
                &mut stx,
                registry,
                NumericSpec::default(),
                Quantity::from(100_u64),
            );
            (proof, asset, custody)
        }
        _ => {
            let (nonce, spec, amount) = match case {
                NativeInboundAdmissionCase::BlacklistedCustody => {
                    (179, NumericSpec::default(), Quantity::from(100_u64))
                }
                NativeInboundAdmissionCase::CustodyCap => {
                    (177, NumericSpec::default(), Quantity::from(100_u64))
                }
                NativeInboundAdmissionCase::EmptyCustody => {
                    (82, NumericSpec::default(), Quantity::zero())
                }
                NativeInboundAdmissionCase::AssetPrecisionLoss => {
                    (83, NumericSpec::integer(), Quantity::from(100_u64))
                }
                NativeInboundAdmissionCase::NonSoraHomeAsset => unreachable!(),
            };
            let (proof, _, asset, custody) =
                native_transfer_settlement_fixture(&mut stx, nonce, spec, amount);
            (proof, asset, custody)
        }
    };

    match case {
        NativeInboundAdmissionCase::BlacklistedCustody => {
            SetAssetTransferBlacklist::new(custody.clone(), asset.clone(), true)
                .execute(&ALICE_ID, &mut stx)
                .unwrap();
        }
        NativeInboundAdmissionCase::CustodyCap => {
            SetAssetTransferControl::new(
                custody.clone(),
                asset.clone(),
                vec![AssetTransferLimit {
                    window: AssetTransferControlWindow::Day,
                    cap_amount: Some("0.000000006".parse().unwrap()),
                }],
            )
            .execute(&ALICE_ID, &mut stx)
            .unwrap();
        }
        _ => {}
    }
    stx.world.internal_event_buf.clear();
    seed_sccp_test_tx_call_hash(
        &mut stx,
        match case {
            NativeInboundAdmissionCase::BlacklistedCustody => 0x9A,
            NativeInboundAdmissionCase::CustodyCap => 0x98,
            NativeInboundAdmissionCase::EmptyCustody => 0x91,
            NativeInboundAdmissionCase::AssetPrecisionLoss => 0x92,
            NativeInboundAdmissionCase::NonSoraHomeAsset => 0x93,
        },
    );
    let before = sccp_inbound_mutation_snapshot(&stx, &asset, &custody, &ALICE_ID);
    let rejects_before_proof_work = matches!(
        case,
        NativeInboundAdmissionCase::BlacklistedCustody | NativeInboundAdmissionCase::CustodyCap
    );
    if rejects_before_proof_work {
        iroha_sccp::reset_sccp_destination_proof_work_counters_v1();
    }

    let error = SubmitBridgeProof::new(proof)
        .execute(&ALICE_ID, &mut stx)
        .unwrap_err();

    match case {
        NativeInboundAdmissionCase::BlacklistedCustody => assert!(matches!(
            error,
            InstructionExecutionError::AssetTransferAdmission(
                AssetTransferAdmissionError::Blacklisted(_)
            )
        )),
        NativeInboundAdmissionCase::CustodyCap => assert!(matches!(
            error,
            InstructionExecutionError::AssetTransferAdmission(
                AssetTransferAdmissionError::PolicyRejected(_)
            )
        )),
        NativeInboundAdmissionCase::NonSoraHomeAsset => {
            assert!(format!("{error:?}").contains("SORA-home asset"));
        }
        NativeInboundAdmissionCase::EmptyCustody
        | NativeInboundAdmissionCase::AssetPrecisionLoss => {}
    }
    assert_eq!(
        sccp_inbound_mutation_snapshot(&stx, &asset, &custody, &ALICE_ID),
        before
    );
    if rejects_before_proof_work {
        assert_eq!(
            iroha_sccp::sccp_destination_proof_work_counters_v1(),
            iroha_sccp::SccpDestinationProofWorkCountersV1::default()
        );
    }
}

#[test]
fn submit_native_transfer_proof_admission_matrix_is_atomic() {
    for case in [
        NativeInboundAdmissionCase::BlacklistedCustody,
        NativeInboundAdmissionCase::CustodyCap,
        NativeInboundAdmissionCase::EmptyCustody,
        NativeInboundAdmissionCase::AssetPrecisionLoss,
        NativeInboundAdmissionCase::NonSoraHomeAsset,
    ] {
        eprintln!("case: {case:?}");
        assert_native_inbound_admission_case(case);
    }
}

#[test]
fn submit_native_transfer_proof_persists_custody_transfer_control_usage() {
    default_runtime_transaction!(state, block, state_block, stx);
    let (proof, _, asset, custody) = native_transfer_settlement_fixture(
        &mut stx,
        178,
        NumericSpec::default(),
        Quantity::from(100_u64),
    );
    let released = sccp_test_transfer_quantity();
    SetAssetTransferControl::new(
        custody.clone(),
        asset.clone(),
        vec![AssetTransferLimit {
            window: AssetTransferControlWindow::Day,
            cap_amount: Some(released.clone()),
        }],
    )
    .execute(&ALICE_ID, &mut stx)
    .unwrap();
    seed_sccp_test_tx_call_hash(&mut stx, 0x99);

    SubmitBridgeProof::new(proof)
        .execute(&ALICE_ID, &mut stx)
        .unwrap();

    let store = sccp_asset_transfer_control_store(&stx, &custody);
    let record = store.find(&asset).unwrap();
    assert_eq!(record.usages.len(), 1);
    assert_eq!(record.usages[0].window, AssetTransferControlWindow::Day);
    assert_eq!(record.usages[0].spent_amount, released);
    assert_eq!(record.updated_at_ms, Some(stx.block_unix_timestamp_ms()));
}

#[test]
fn submit_native_transfer_proof_rejects_recipient_overflow_before_work_or_mutation() {
    default_runtime_transaction!(state, block, state_block, stx);
    let (proof, _, asset, custody) = native_transfer_settlement_fixture(
        &mut stx,
        180,
        NumericSpec::default(),
        Quantity::from(100_u64),
    );
    let recipient_asset = AssetId::new(asset.clone(), ALICE_ID.clone());

    // Inject the largest representable balance without changing the definition aggregate.
    // A valid aggregate normally makes this state unreachable, but persisted-state
    // corruption must still fail closed without turning a checked arithmetic error into a
    // partial custody debit.
    let mut maximum_bytes = [0xff_u8; iroha_primitives::numeric::MAX_MANTISSA_BYTES];
    *maximum_bytes.last_mut().unwrap() = 0x7f;
    let maximum = Numeric::new(
        iroha_primitives::bigint::BigInt::from_twos_bytes(&maximum_bytes).unwrap(),
        0,
    );
    **stx
        .world
        .asset_or_insert_exact(&recipient_asset, Quantity::zero())
        .unwrap() = Quantity::from_canonical_numeric(maximum).unwrap();
    stx.world.track_nonzero_asset_holder(&recipient_asset);
    stx.world.internal_event_buf.clear();
    seed_sccp_test_tx_call_hash(&mut stx, 0x8E);
    let before = sccp_inbound_mutation_snapshot(&stx, &asset, &custody, &ALICE_ID);

    let error = SubmitBridgeProof::new(proof.clone())
        .execute(&ALICE_ID, &mut stx)
        .unwrap_err();
    assert!(format!("{error:?}").contains("Overflow"));
    assert_eq!(
        sccp_inbound_mutation_snapshot(&stx, &asset, &custody, &ALICE_ID),
        before
    );

    assert!(
        stx.world
            .remove_asset_and_metadata(&recipient_asset)
            .is_some()
    );
    stx.world.internal_event_buf.clear();
    let retry_before = sccp_inbound_mutation_snapshot(&stx, &asset, &custody, &ALICE_ID);
    SubmitBridgeProof::new(proof)
        .execute(&ALICE_ID, &mut stx)
        .unwrap();
    let after = sccp_inbound_mutation_snapshot(&stx, &asset, &custody, &ALICE_ID);
    assert_sccp_transfer_balances(&after, &retry_before);
    assert_eq!(
        after.transfer_transcripts,
        retry_before.transfer_transcripts + 1
    );
    assert_eq!(after.proofs.len(), retry_before.proofs.len() + 1);
    assert_eq!(after.inbound.len(), retry_before.inbound.len() + 1);
    assert_eq!(
        after.receipt_markers.len(),
        retry_before.receipt_markers.len() + 1
    );
}

#[test]
fn replay_native_transfer_skips_call_hash_and_transfer_transcript() {
    let state = state_with_default_runtime(World::default());
    let block = new_dummy_block();
    let mut state_block = state.block(block.as_ref().header());
    state_block.replay_compatibility = true;
    let mut stx = state_block.transaction();
    let (proof, _, asset, custody) = native_transfer_settlement_fixture(
        &mut stx,
        79,
        NumericSpec::default(),
        Quantity::from(100_u64),
    );
    assert!(stx.tx_call_hash.is_none());
    let before = sccp_inbound_mutation_snapshot(&stx, &asset, &custody, &ALICE_ID);

    SubmitBridgeProof::new(proof)
        .execute(&ALICE_ID, &mut stx)
        .unwrap();

    let after = sccp_inbound_mutation_snapshot(&stx, &asset, &custody, &ALICE_ID);
    assert_eq!(after.transfer_transcripts, before.transfer_transcripts);
    assert_sccp_transfer_balances(&after, &before);
    assert_eq!(after.proofs.len(), before.proofs.len() + 1);
    assert_eq!(after.inbound.len(), before.inbound.len() + 1);
}

#[test]
fn submit_native_transfer_proof_releases_custody_atomically_and_only_once() {
    default_runtime_transaction!(state, block, state_block, stx);
    let (proof, native, asset, custody) = native_transfer_settlement_fixture(
        &mut stx,
        81,
        NumericSpec::default(),
        Quantity::from(100_u64),
    );
    let custody_asset = AssetId::new(asset.clone(), custody);
    let recipient_asset = AssetId::new(asset, ALICE_ID.clone());
    let custody_before = sccp_asset_balance(&stx, &custody_asset);
    let recipient_before = sccp_asset_balance(&stx, &recipient_asset);
    let released = sccp_test_transfer_quantity();
    seed_sccp_test_tx_call_hash(&mut stx, 0x8D);

    SubmitBridgeProof::new(proof.clone())
        .execute(&ALICE_ID, &mut stx)
        .unwrap();

    let custody_after = sccp_asset_balance(&stx, &custody_asset);
    let recipient_after = sccp_asset_balance(&stx, &recipient_asset);
    assert_eq!(
        custody_after,
        custody_before.checked_sub(&released).unwrap()
    );
    assert_eq!(
        recipient_after,
        recipient_before.checked_add(&released).unwrap()
    );
    let replay_key =
        SccpInboundMessageKeyV1::new(native.message_key.lane, native.message_key.message_id)
            .unwrap();
    assert!(stx.world.sccp_inbound_messages.get(&replay_key).is_some());

    SubmitBridgeProof::new(proof)
        .execute(&ALICE_ID, &mut stx)
        .unwrap_err();
    assert_eq!(sccp_asset_balance(&stx, &custody_asset), custody_after);
    assert_eq!(sccp_asset_balance(&stx, &recipient_asset), recipient_after);
}

#[test]
fn proof_finalized_under_previous_anchor_settles_once_after_rotation() {
    default_runtime_transaction!(state, block, state_block, stx);
    stx.zk.sccp.max_proofs_per_transaction = NonZeroU32::new(2).unwrap();
    let (proof, native, registry) = native_ethereum_bridge_proof_for_payload_for_test(
        sccp_native_inbound_transfer_payload_for_test(181, 7),
    );
    let previous = native.trust_anchor;
    let next = SccpNativeTrustAnchorV1 {
        anchor_hash: [0xD7; 32],
        checkpoint_height: native.anchor_interval_height + 1,
        ..previous
    };
    let rotated = rotate_native_registry_for_test(registry.as_ref(), next);
    let lane = rotated.lane(native.message_key.lane).unwrap();
    assert_eq!(lane.current_native_trust_anchor(), Some(next));
    assert_eq!(
        rotated.native_trust_anchor(native.message_key.lane, previous.anchor_hash),
        Some(&previous)
    );
    let (asset, custody) = configure_native_sccp_settlement_for_test(
        &mut stx,
        rotated,
        NumericSpec::default(),
        Quantity::from(100_u64),
    );
    let custody_asset = AssetId::new(asset.clone(), custody);
    let recipient_asset = AssetId::new(asset, ALICE_ID.clone());
    let custody_before = sccp_asset_balance(&stx, &custody_asset);
    seed_sccp_test_tx_call_hash(&mut stx, 0x8E);

    SubmitBridgeProof::new(proof.clone())
        .execute(&ALICE_ID, &mut stx)
        .unwrap();
    let released = sccp_test_transfer_quantity();
    assert_eq!(
        sccp_asset_balance(&stx, &custody_asset),
        custody_before.checked_sub(&released).unwrap()
    );
    assert_eq!(sccp_asset_balance(&stx, &recipient_asset), released);

    let proof_count = stx.world.proofs.iter().count();
    let error = SubmitBridgeProof::new(proof)
        .execute(&ALICE_ID, &mut stx)
        .unwrap_err();
    let message = format!("{error:?}");
    assert!(
        message.contains("bridge proof has already been recorded")
            || message.contains("already been admitted on this exact lane")
    );
    assert_eq!(stx.world.proofs.iter().count(), proof_count);
}

#[test]
fn trust_anchor_advance_cannot_close_below_admitted_high_water() {
    default_runtime_transaction!(state, block, state_block, stx);
    let (_, native, registry) = native_ethereum_bridge_proof_for_test();
    stx.sccp_registry = registry;
    stx.chain_id = iroha_data_model::ChainId::from(iroha_sccp::SCCP_TAIRA_FINALITY_CHAIN_ID_V1);

    let current = native.trust_anchor;
    let admitted_high_water = current.checkpoint_height.checked_add(10).unwrap();
    let high_water_key =
        SccpInboundAnchorHighWaterKeyV1::new(native.message_key.lane, current.anchor_hash).unwrap();
    stx.world
        .sccp_inbound_anchor_high_water
        .insert(high_water_key, admitted_high_water);

    let below = SccpNativeTrustAnchorV1 {
        anchor_hash: [0xD8; 32],
        checkpoint_height: admitted_high_water - 1,
        ..current
    };
    let before = stx.sccp_registry.revision();
    let error = apply_sccp_route_governance_action(
        bridge::SccpRouteGovernanceActionV1::AdvanceTrustAnchor(
            bridge::SccpAdvanceLaneTrustAnchorV1 {
                lane_id: native.message_key.lane,
                expected_current: current,
                next: below,
            },
        ),
        &mut stx,
    )
    .unwrap_err();
    assert!(format!("{error:?}").contains("below already-admitted consensus progress"));
    assert_eq!(stx.sccp_registry.revision(), before);
    assert_eq!(
        stx.sccp_registry
            .lane(native.message_key.lane)
            .unwrap()
            .current_native_trust_anchor(),
        Some(current)
    );

    let boundary = SccpNativeTrustAnchorV1 {
        anchor_hash: [0xD9; 32],
        checkpoint_height: admitted_high_water,
        ..current
    };
    apply_sccp_route_governance_action(
        bridge::SccpRouteGovernanceActionV1::AdvanceTrustAnchor(
            bridge::SccpAdvanceLaneTrustAnchorV1 {
                lane_id: native.message_key.lane,
                expected_current: current,
                next: boundary,
            },
        ),
        &mut stx,
    )
    .unwrap();
    let lane = stx.sccp_registry.lane(native.message_key.lane).unwrap();
    assert_eq!(lane.current_native_trust_anchor(), Some(boundary));
    assert_eq!(lane.native_trust_anchors, vec![current, boundary]);
}

#[test]
fn trust_anchor_advance_rejects_retained_history_overflow_without_mutation() {
    default_runtime_transaction!(state, block, state_block, stx);
    let mut wire = test_active_eth_registry();
    let lane = wire.lanes.first_mut().unwrap();
    let initial = lane.current_native_trust_anchor().unwrap();
    let retained_cap = dm_bridge::SCCP_V1_MAX_RETAINED_NATIVE_TRUST_ANCHORS_PER_LANE;
    for offset in 1..retained_cap {
        let offset = u64::try_from(offset).unwrap();
        let checkpoint_height = initial.checkpoint_height.checked_add(offset).unwrap();
        let mut anchor_hash = [0_u8; 32];
        anchor_hash[0] = 0xEC;
        anchor_hash[24..].copy_from_slice(&checkpoint_height.to_be_bytes());
        lane.native_trust_anchors.push(SccpNativeTrustAnchorV1 {
            anchor_hash,
            checkpoint_height,
            ..initial
        });
    }
    let current = *lane.native_trust_anchors.last().unwrap();
    lane.current_native_trust_anchor_hash = Some(current.anchor_hash);
    let lane_id = lane.lane_id;
    assert_eq!(lane.native_trust_anchors.len(), retained_cap);
    stx.sccp_registry = ValidatedSccpRegistryV1::try_from_wire(wire).unwrap();
    stx.chain_id = iroha_data_model::ChainId::from(iroha_sccp::SCCP_TAIRA_FINALITY_CHAIN_ID_V1);

    let mut next_hash = [0_u8; 32];
    next_hash[0] = 0xED;
    let next_height = current.checkpoint_height.checked_add(1).unwrap();
    next_hash[24..].copy_from_slice(&next_height.to_be_bytes());
    let next = SccpNativeTrustAnchorV1 {
        anchor_hash: next_hash,
        checkpoint_height: next_height,
        ..current
    };
    let before = stx.sccp_registry.revision();
    let error = apply_sccp_route_governance_action(
        bridge::SccpRouteGovernanceActionV1::AdvanceTrustAnchor(
            bridge::SccpAdvanceLaneTrustAnchorV1 {
                lane_id,
                expected_current: current,
                next,
            },
        ),
        &mut stx,
    )
    .unwrap_err();
    assert!(format!("{error:?}").contains("retained native trust anchors"));
    assert_eq!(stx.sccp_registry.revision(), before);
    let retained_lane = stx.sccp_registry.lane(lane_id).unwrap();
    assert_eq!(retained_lane.current_native_trust_anchor(), Some(current));
    assert_eq!(retained_lane.native_trust_anchors.len(), retained_cap);
}

#[test]
fn retired_route_admits_pre_cutoff_claim_and_rejects_post_cutoff_event() {
    let payload = sccp_native_inbound_transfer_payload_for_test(182, 7);
    let (proof, native, registry) = native_ethereum_bridge_proof_for_payload_for_test(payload);
    let successor_anchor = SccpNativeTrustAnchorV1 {
        anchor_hash: [0xDA; 32],
        checkpoint_height: native.anchor_interval_height + 1,
        ..native.trust_anchor
    };
    let cutoff = dm_bridge::SccpInboundFinalityCutoffV1 {
        trust_anchor_hash: native.trust_anchor.anchor_hash,
        max_anchor_interval_height: successor_anchor.checkpoint_height,
    };
    let rotated = rotate_native_registry_for_test(registry.as_ref(), successor_anchor);
    let retired = retire_native_registry_route_for_test(rotated.as_ref(), cutoff);

    default_runtime_transaction!(state, block, state_block, pre_cutoff);
    let (asset, custody) = configure_native_sccp_settlement_for_test(
        &mut pre_cutoff,
        Arc::clone(&retired),
        NumericSpec::default(),
        Quantity::from(100_u64),
    );
    let custody_asset = AssetId::new(asset.clone(), custody);
    let recipient_asset = AssetId::new(asset, ALICE_ID.clone());
    seed_sccp_test_tx_call_hash(&mut pre_cutoff, 0x8F);
    SubmitBridgeProof::new(proof.clone())
        .execute(&ALICE_ID, &mut pre_cutoff)
        .unwrap();
    assert_eq!(
        sccp_asset_balance(&pre_cutoff, &recipient_asset),
        sccp_test_transfer_quantity()
    );
    assert_eq!(
        sccp_asset_balance(&pre_cutoff, &custody_asset),
        Quantity::from(100_u64)
            .checked_sub(&sccp_test_transfer_quantity())
            .unwrap()
    );
    let retired_route = retired.route(&retired.lanes()[0].routes[0].key()).unwrap();
    assert!(retired_route.allows_inbound_at(cutoff.max_anchor_interval_height));
    assert!(
        !retired_route.allows_inbound_at(cutoff.max_anchor_interval_height.checked_add(1).unwrap())
    );
}
