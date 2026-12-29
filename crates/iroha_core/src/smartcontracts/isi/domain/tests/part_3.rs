fn test_asset_definition(
    id: AssetDefinitionId,
    name: &str,
    alias: Option<AssetDefinitionAlias>,
    metadata: Metadata,
    balance_scope_policy: iroha_data_model::asset::AssetBalancePolicy,
) -> NewAssetDefinition {
    NewAssetDefinition {
        id,
        name: name.to_owned(),
        description: None,
        alias,
        spec: NumericSpec::integer(),
        mintable: Mintable::Infinitely,
        logo: None,
        metadata,
        balance_scope_policy,
        confidential_policy: AssetConfidentialPolicy::transparent(),
    }
}

fn global_asset_definition(id: AssetDefinitionId, name: &str) -> NewAssetDefinition {
    test_asset_definition(
        id,
        name,
        None,
        Metadata::default(),
        iroha_data_model::asset::AssetBalancePolicy::Global,
    )
}

fn restricted_asset_definition(id: AssetDefinitionId, name: &str) -> NewAssetDefinition {
    test_asset_definition(
        id,
        name,
        None,
        Metadata::default(),
        iroha_data_model::asset::AssetBalancePolicy::DataspaceRestricted,
    )
}

fn aliased_asset_definition(
    id: AssetDefinitionId,
    name: &str,
    alias: AssetDefinitionAlias,
    balance_scope_policy: iroha_data_model::asset::AssetBalancePolicy,
) -> NewAssetDefinition {
    test_asset_definition(
        id,
        name,
        Some(alias),
        Metadata::default(),
        balance_scope_policy,
    )
}

fn account_guard_state() -> (State, DomainId, AccountId) {
    seeded_domain_state("owner", "world")
}

fn register_guard_account(
    state_transaction: &mut crate::state::StateTransaction<'_, '_>,
    authority: &AccountId,
) -> AccountId {
    let account_id = fresh_account_id();
    Register::account(NewAccount::new(account_id.clone()))
        .execute(authority, state_transaction)
        .expect("register account");
    account_id
}

#[derive(Clone, Copy)]
enum BalancePolicyErrorScenario {
    MissingMigration,
    NoopWithMigration,
    UnknownMigration,
    RestrictedToGlobal,
}

fn assert_balance_policy_error(scenario: BalancePolicyErrorScenario) {
    use iroha_data_model::asset::AssetBalancePolicy::{DataspaceRestricted, Global};

    let (domain, initial_policy, requested_policy, migration, expectation, expected_message) =
        match scenario {
            BalancePolicyErrorScenario::MissingMigration => (
                "policy-missing-migration",
                Global,
                DataspaceRestricted,
                None,
                "migration dataspace is required for global to restricted",
                "requires migrate_global_balances_to_dataspace",
            ),
            BalancePolicyErrorScenario::NoopWithMigration => (
                "policy-noop-migration",
                Global,
                Global,
                Some(DataSpaceId::UNIVERSAL),
                "migration dataspace is invalid for a policy no-op",
                "only accepted when changing Global to DataspaceRestricted",
            ),
            BalancePolicyErrorScenario::UnknownMigration => (
                "policy-unknown-migration",
                Global,
                DataspaceRestricted,
                Some(DataSpaceId::new(99)),
                "unknown migration dataspace must fail",
                "unknown migration dataspace 99",
            ),
            BalancePolicyErrorScenario::RestrictedToGlobal => (
                "policy-restricted",
                DataspaceRestricted,
                Global,
                None,
                "restricted assets cannot be promoted to global",
                "cannot be promoted",
            ),
        };
    let (state, domain_id, authority) = seeded_domain_state(domain, "universal");
    let definition_id = AssetDefinitionId::new(domain_id, "unit".parse().expect("name"));
    let definition = test_asset_definition(
        definition_id.clone(),
        "Private Unit",
        None,
        Metadata::default(),
        initial_policy,
    );
    let mut block = test_block_at(&state, 10_000);
    let mut tx = block.transaction();
    register_definition(&mut tx, &authority, definition);
    let error = SetAssetDefinitionBalancePolicy::new(definition_id, requested_policy, migration)
        .execute(&authority, &mut tx)
        .expect_err(expectation);

    if matches!(scenario, BalancePolicyErrorScenario::RestrictedToGlobal) {
        assert!(
            error.to_string().contains(expected_message),
            "unexpected error: {error}"
        );
    } else {
        let InstructionExecutionError::InvalidParameter(InvalidParameterError::SmartContract(
            message,
        )) = error
        else {
            panic!("unexpected error: {error:?}");
        };
        assert!(
            message.contains(expected_message),
            "unexpected error: {message}"
        );
    }
}

#[derive(Clone, Copy)]
enum AssetHomeRegistrationScenario {
    PublicAlias,
    WrongRoute,
    UniversalAlias,
    RestrictedPolicy,
}

#[derive(Clone, Copy)]
enum RestrictedAssetRegistrationScenario {
    Reject,
    Replay,
}

fn assert_restricted_asset_registration(scenario: RestrictedAssetRegistrationScenario) {
    let mut state = test_state();
    let authority = (*ALICE_ID).clone();
    let paynet = DataSpaceId::new(7);
    let domain_id = DomainId::try_new("private-unit", "paynet").expect("domain id");
    seed_domain(&mut state, &domain_id, &authority);
    let definition_id =
        AssetDefinitionId::new(domain_id, "unit".parse().expect("asset definition name"));
    let definition = global_asset_definition(definition_id, "Private Unit");

    let mut block = test_block(&state);
    let mut tx = block.transaction();
    install_dataspace_catalog_with_lane(&mut tx, paynet, "paynet", LaneVisibility::Restricted);
    tx.current_dataspace_id = Some(paynet);
    tx.world.current_dataspace_id = Some(paynet);

    match scenario {
        RestrictedAssetRegistrationScenario::Replay => {
            tx.replay_compatibility = true;
            register_definition(&mut tx, &authority, definition);
        }
        RestrictedAssetRegistrationScenario::Reject => {
            let error = Register::asset_definition(definition)
                .execute(&authority, &mut tx)
                .expect_err("restricted dataspaces must not register global asset definitions");
            match error {
                InstructionExecutionError::InvariantViolation(message) => assert!(
                    message.contains("restricted dataspace"),
                    "unexpected invariant message: {message}"
                ),
                other => panic!("unexpected error: {other:?}"),
            }
        }
    }
}

fn assert_asset_home_registration(scenario: AssetHomeRegistrationScenario) {
    use iroha_data_model::asset::AssetBalancePolicy::{DataspaceRestricted, Global};

    let (domain_name, namespace, alias_literal, policy, visibility, current_dataspace, rejection) =
        match scenario {
            AssetHomeRegistrationScenario::PublicAlias => (
                "private-unit",
                "universal",
                "unit#paynet",
                Global,
                LaneVisibility::Public,
                DataSpaceId::new(7),
                None,
            ),
            AssetHomeRegistrationScenario::WrongRoute => (
                "private-unit",
                "universal",
                "unit#paynet",
                Global,
                LaneVisibility::Public,
                DataSpaceId::UNIVERSAL,
                Some("global definition must be registered on its alias home route"),
            ),
            AssetHomeRegistrationScenario::UniversalAlias => (
                "private-unit",
                "paynet",
                "unit#universal",
                Global,
                LaneVisibility::Restricted,
                DataSpaceId::UNIVERSAL,
                None,
            ),
            AssetHomeRegistrationScenario::RestrictedPolicy => (
                "restricted-unit",
                "universal",
                "unit#paynet",
                DataspaceRestricted,
                LaneVisibility::Restricted,
                DataSpaceId::new(7),
                None,
            ),
        };
    let mut state = test_state();
    let authority = (*ALICE_ID).clone();
    let paynet = DataSpaceId::new(7);
    let domain_id = DomainId::try_new(domain_name, namespace).expect("domain");
    seed_domain(&mut state, &domain_id, &authority);
    let definition_id = AssetDefinitionId::new(domain_id, "unit".parse().expect("name"));
    let alias: AssetDefinitionAlias = alias_literal.parse().expect("alias");
    let definition = aliased_asset_definition(definition_id.clone(), "unit", alias.clone(), policy);

    let mut block = test_block(&state);
    let mut tx = block.transaction();
    install_dataspace_catalog_with_lane(&mut tx, paynet, "paynet", visibility);
    tx.current_dataspace_id = Some(current_dataspace);
    tx.world.current_dataspace_id = Some(current_dataspace);

    if let Some(expectation) = rejection {
        let error = Register::asset_definition(definition)
            .execute(&authority, &mut tx)
            .expect_err(expectation);
        assert!(
            error.to_string().contains("authoritative dataspace"),
            "unexpected error: {error}"
        );
        return;
    }

    register_definition(&mut tx, &authority, definition);
    assert_eq!(
        tx.world.asset_definition_aliases.get(&alias),
        Some(&definition_id)
    );
    if matches!(scenario, AssetHomeRegistrationScenario::RestrictedPolicy) {
        assert_eq!(
            tx.world
                .asset_definition(&definition_id)
                .expect("definition exists")
                .balance_scope_policy(),
            DataspaceRestricted
        );
    }
}

#[test]
fn unregister_account_rejects_when_account_has_repo_agreement_state() {
    let (state, domain_id, authority) = account_guard_state();
    let mut block = test_block(&state);
    let mut tx = block.transaction();
    let account_id = register_guard_account(&mut tx, &authority);

    let repo_id: iroha_data_model::repo::RepoAgreementId =
        "repoguard".parse().expect("repo agreement id");
    let agreement = iroha_data_model::repo::RepoAgreement::new(
        repo_id.clone(),
        account_id.clone(),
        authority.clone(),
        iroha_data_model::repo::RepoCashLeg {
            asset_definition_id: AssetDefinitionId::new(domain_id.clone(), "usd".parse().unwrap()),
            quantity: Quantity::from(10_u32),
        },
        AssetId::new(
            AssetDefinitionId::new(domain_id.clone(), "usd".parse().unwrap()),
            authority.clone(),
        ),
        iroha_data_model::repo::RepoCollateralLeg::new(
            AssetDefinitionId::new(domain_id.clone(), "bond".parse().unwrap()),
            Quantity::from(12_u32),
        ),
        AssetId::new(
            AssetDefinitionId::new(domain_id.clone(), "bond".parse().unwrap()),
            authority.clone(),
        ),
        250,
        1000,
        1,
        iroha_data_model::repo::RepoGovernance::with_defaults(1_000, 60),
        None,
    );
    tx.world.insert_repo_agreement_entry(agreement);

    let err = Unregister::account(account_id.clone())
        .execute(&authority, &mut tx)
        .expect_err("account with repo agreement state must not be unregistered");
    let err_string = err.to_string();
    assert!(
        err_string.contains("repo agreement state"),
        "error should explain repo-state conflict: {err_string}"
    );
    assert!(
        tx.world.accounts.get(&account_id).is_some(),
        "account should remain after rejected unregister"
    );
}

#[test]
fn unregister_account_rejects_when_account_has_committed_settlement_receipt() {
    let (state, domain_id, authority) = account_guard_state();
    let mut block = test_block(&state);
    let mut tx = block.transaction();
    let account_id = register_guard_account(&mut tx, &authority);

    let settlement_id: iroha_data_model::isi::SettlementId =
        "settleguard".parse().expect("settlement id");
    let receipt = iroha_data_model::isi::SettlementReceipt {
        kind: iroha_data_model::isi::SettlementKind::Dvp,
        authority: account_id.clone(),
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
                    AssetDefinitionId::new(domain_id.clone(), "usd".parse().unwrap()),
                    Quantity::one(),
                    account_id.clone(),
                    authority.clone(),
                ),
            },
            iroha_data_model::isi::SettlementLegSnapshot {
                role: iroha_data_model::isi::SettlementLegRole::Payment,
                leg: iroha_data_model::isi::SettlementLeg::new(
                    AssetDefinitionId::new(domain_id.clone(), "eur".parse().unwrap()),
                    Quantity::one(),
                    authority.clone(),
                    account_id.clone(),
                ),
            },
        ],
        fx_corridor: None,
    };
    tx.world.settlement_receipts.insert(settlement_id, receipt);

    let err = Unregister::account(account_id.clone())
        .execute(&authority, &mut tx)
        .expect_err("account with a committed settlement receipt must not be unregistered");
    let err_string = err.to_string();
    assert!(
        err_string.contains("committed settlement receipt"),
        "error should explain settlement-state conflict: {err_string}"
    );
    assert!(
        tx.world.accounts.get(&account_id).is_some(),
        "account should remain after rejected unregister"
    );
}

#[test]
fn unregister_account_rejects_when_account_has_oracle_feed_provider_state() {
    let (state, _domain_id, authority) = account_guard_state();
    let mut block = test_block(&state);
    let mut tx = block.transaction();
    let account_id = register_guard_account(&mut tx, &authority);

    let mut feed = iroha_data_model::oracle::kits::price_xor_usd().feed_config;
    feed.providers = vec![account_id.clone()];
    tx.world.oracle_feeds.insert(feed.feed_id.clone(), feed);

    let err = Unregister::account(account_id.clone())
        .execute(&authority, &mut tx)
        .expect_err("account with oracle provider state must not be unregistered");
    let err_string = err.to_string();
    assert!(
        err_string.contains("active oracle feed provider state"),
        "error should explain oracle-state conflict: {err_string}"
    );
    assert!(
        tx.world.accounts.get(&account_id).is_some(),
        "account should remain after rejected unregister"
    );
}

#[test]
fn unregister_account_rejects_when_account_has_oracle_feed_history_state() {
    let (state, _domain_id, authority) = account_guard_state();
    let mut block = test_block(&state);
    let mut tx = block.transaction();
    let account_id = register_guard_account(&mut tx, &authority);

    let kit = iroha_data_model::oracle::kits::price_xor_usd();
    let feed = kit.feed_config;
    let feed_id = feed.feed_id.clone();
    let request_hash = kit.connector_request.request_hash();
    tx.world.oracle_history.insert(
        feed_id.clone(),
        vec![iroha_data_model::events::data::oracle::FeedEventRecord {
            event: iroha_data_model::oracle::FeedEvent {
                feed_id: feed_id.clone(),
                feed_config_version: feed.feed_config_version,
                slot: 1,
                request_hash,
                outcome: iroha_data_model::oracle::FeedEventOutcome::Success(
                    iroha_data_model::oracle::FeedSuccess {
                        value: iroha_data_model::oracle::ObservationValue::new(1_000, 2),
                        entries: vec![iroha_data_model::oracle::ReportEntry {
                            oracle_id: account_id.clone(),
                            observation_hash: iroha_crypto::HashOf::from_untyped_unchecked(
                                Hash::new(b"oracle-history-account-guard"),
                            ),
                            value: iroha_data_model::oracle::ObservationValue::new(1_000, 2),
                            outlier: false,
                        }],
                    },
                ),
            },
            evidence_hashes: Vec::new(),
        }],
    );

    let err = Unregister::account(account_id.clone())
        .execute(&authority, &mut tx)
        .expect_err("account with oracle history state must not be unregistered");
    let err_string = err.to_string();
    assert!(
        err_string.contains("active oracle feed history state"),
        "error should explain oracle-history conflict: {err_string}"
    );
    assert!(
        tx.world.accounts.get(&account_id).is_some(),
        "account should remain after rejected unregister"
    );
}

#[test]
fn unregister_account_rejects_when_account_has_governance_proposal_state() {
    let (state, _domain_id, authority) = account_guard_state();
    let mut block = test_block(&state);
    let mut tx = block.transaction();
    let account_id = register_guard_account(&mut tx, &authority);

    let proposal_id = [0xA5; 32];
    let kind = iroha_data_model::governance::types::ProposalKind::DeployContract(
        iroha_data_model::governance::types::DeployContractProposal {
            contract_address: "tairac1qyqqqqqqqqqqqq95fes93ygegsv5enq9mqsz6x4lv4vp9ggff82m7"
                .parse()
                .expect("contract address"),
            code_hash_hex: iroha_data_model::governance::types::ContractCodeHash::new([0x11; 32]),
            abi_hash_hex: iroha_data_model::governance::types::ContractAbiHash::new([0x22; 32]),
            abi_version: iroha_data_model::governance::types::AbiVersion::new(1),
            manifest_provenance: None,
        },
    );
    tx.world.governance_proposals.insert(
        proposal_id,
        crate::state::GovernanceProposalRecord {
            proposer: account_id.clone(),
            kind,
            created_height: 1,
            status: crate::state::GovernanceProposalStatus::Proposed,
            pipeline: crate::state::GovernancePipeline::default(),
            parliament_snapshot: None,
            finalization_evidence: None,
            enacted_at_height: None,
        },
    );

    let err = Unregister::account(account_id.clone())
        .execute(&authority, &mut tx)
        .expect_err("account with governance proposal state must not be unregistered");
    let err_string = err.to_string();
    assert!(
        err_string.contains("active governance proposal state"),
        "error should explain governance proposal conflict: {err_string}"
    );
    assert!(
        tx.world.accounts.get(&account_id).is_some(),
        "account should remain after rejected unregister"
    );
}

#[test]
fn unregister_account_rejects_when_account_has_content_bundle_state() {
    let (state, _domain_id, authority) = account_guard_state();
    let mut block = test_block(&state);
    let mut tx = block.transaction();
    let account_id = register_guard_account(&mut tx, &authority);

    let bundle_id = Hash::new(b"content-bundle-account-guard");
    let stripe_layout = iroha_data_model::da::prelude::DaStripeLayout::default();
    let manifest = iroha_data_model::content::ContentBundleManifest {
        bundle_id,
        index_hash: [0x44; 32],
        dataspace: DataSpaceId::UNIVERSAL,
        lane: LaneId::SINGLE,
        blob_class: iroha_data_model::da::types::BlobClass::GovernanceArtifact,
        retention: iroha_data_model::da::types::RetentionPolicy::default(),
        cache: iroha_data_model::content::ContentCachePolicy {
            max_age_seconds: 60,
            immutable: false,
        },
        auth: iroha_data_model::content::ContentAuthMode::Public,
        stripe_layout,
        mime_overrides: std::collections::BTreeMap::new(),
    };
    tx.world.content_bundles.insert(
        bundle_id,
        iroha_data_model::content::ContentBundleRecord {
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

    let err = Unregister::account(account_id.clone())
        .execute(&authority, &mut tx)
        .expect_err("account with content bundle state must not be unregistered");
    let err_string = err.to_string();
    assert!(
        err_string.contains("content bundle state"),
        "error should explain content-bundle conflict: {err_string}"
    );
    assert!(
        tx.world.accounts.get(&account_id).is_some(),
        "account should remain after rejected unregister"
    );
}

#[test]
fn unregister_account_rejects_when_account_has_runtime_upgrade_state() {
    let (state, _domain_id, authority) = account_guard_state();
    let mut block = test_block(&state);
    let mut tx = block.transaction();
    let account_id = register_guard_account(&mut tx, &authority);

    let manifest = iroha_data_model::runtime::RuntimeUpgradeManifest {
        name: "runtime-guard".to_string(),
        description: "guard".to_string(),
        abi_version: 1,
        abi_hash: [0x51; 32],
        added_syscalls: Vec::new(),
        added_pointer_types: Vec::new(),
        start_height: 1,
        end_height: 2,
        sbom_digests: Vec::new(),
        slsa_attestation: Vec::new(),
        provenance: Vec::new(),
    };
    let upgrade_id = manifest.id();
    tx.world.runtime_upgrades.insert(
        upgrade_id,
        iroha_data_model::runtime::RuntimeUpgradeRecord {
            manifest,
            status: iroha_data_model::runtime::RuntimeUpgradeStatus::Proposed,
            proposer: account_id.clone(),
            created_height: 1,
        },
    );

    let err = Unregister::account(account_id.clone())
        .execute(&authority, &mut tx)
        .expect_err("account with runtime upgrade state must not be unregistered");
    let err_string = err.to_string();
    assert!(
        err_string.contains("active runtime upgrade proposal state"),
        "error should explain runtime-upgrade conflict: {err_string}"
    );
    assert!(
        tx.world.accounts.get(&account_id).is_some(),
        "account should remain after rejected unregister"
    );
}

#[test]
fn unregister_account_rejects_when_account_has_viral_escrow_state() {
    let (state, _domain_id, authority) = account_guard_state();
    let mut block = test_block(&state);
    let mut tx = block.transaction();
    let account_id = register_guard_account(&mut tx, &authority);

    let binding_digest = Hash::new(b"viral-escrow-account-guard");
    tx.world.viral_escrows.insert(
        binding_digest,
        iroha_data_model::social::ViralEscrowRecord {
            binding_hash: iroha_data_model::oracle::KeyedHash {
                pepper_id: "pepper".to_string(),
                digest: binding_digest,
            },
            sender: account_id.clone(),
            amount: iroha_primitives::numeric::Quantity::from(1_u32),
            created_at_ms: 1,
        },
    );

    let err = Unregister::account(account_id.clone())
        .execute(&authority, &mut tx)
        .expect_err("account with viral escrow state must not be unregistered");
    let err_string = err.to_string();
    assert!(
        err_string.contains("active viral escrow state"),
        "error should explain viral-escrow conflict: {err_string}"
    );
    assert!(
        tx.world.accounts.get(&account_id).is_some(),
        "account should remain after rejected unregister"
    );
}

#[test]
fn unregister_account_rejects_when_account_has_sorafs_pin_manifest_state() {
    let (state, _domain_id, authority) = account_guard_state();
    let mut block = test_block(&state);
    let mut tx = block.transaction();
    let account_id = register_guard_account(&mut tx, &authority);

    let digest = iroha_data_model::sorafs::pin_registry::ManifestDigest::new([0xAB; 32]);
    tx.world.pin_manifests.insert(
        digest,
        iroha_data_model::sorafs::pin_registry::PinManifestRecord::new(
            digest,
            iroha_data_model::sorafs::pin_registry::ManifestRootCid::from_blake3_digest([0xBC; 32])
                .expect("canonical manifest root CID"),
            iroha_data_model::sorafs::pin_registry::ChunkerProfileHandle {
                profile_id: 1,
                namespace: "sorafs".to_string(),
                name: "sf1".to_string(),
                semver: "1.0.0".to_string(),
                multihash_code: 0x1E,
            },
            [0xCD; 32],
            [0; 32],
            0,
            iroha_data_model::sorafs::pin_registry::PinPolicy::default(),
            account_id.clone(),
            1,
            None,
            None,
            Metadata::default(),
        ),
    );

    let err = Unregister::account(account_id.clone())
        .execute(&authority, &mut tx)
        .expect_err("account with SoraFS pin manifest state must not be unregistered");
    let err_string = err.to_string();
    assert!(
        err_string.contains("active SoraFS pin manifest state"),
        "error should explain SoraFS pin-manifest conflict: {err_string}"
    );
    assert!(
        tx.world.accounts.get(&account_id).is_some(),
        "account should remain after rejected unregister"
    );
}

#[test]
fn unregister_account_rejects_when_account_has_da_pin_intent_owner_state() {
    let (state, _domain_id, authority) = account_guard_state();
    let mut block = test_block(&state);
    let mut tx = block.transaction();
    let account_id = register_guard_account(&mut tx, &authority);

    let ticket_id = iroha_data_model::da::types::StorageTicketId::new([0xD1; 32]);
    tx.world.da_pin_intents_by_ticket.insert(
        ticket_id,
        iroha_data_model::da::pin_intent::DaPinIntentWithLocation {
            intent: iroha_data_model::da::pin_intent::DaPinIntent {
                lane_id: LaneId::new(1),
                epoch: 1,
                sequence: 1,
                storage_ticket: ticket_id,
                manifest_hash: iroha_data_model::sorafs::pin_registry::ManifestDigest::new(
                    [0xE2; 32],
                ),
                alias: None,
                owner: Some(account_id.clone()),
            },
            location: iroha_data_model::da::commitment::DaCommitmentLocation {
                block_height: 1,
                index_in_bundle: 0,
            },
        },
    );

    let err = Unregister::account(account_id.clone())
        .execute(&authority, &mut tx)
        .expect_err("account with DA pin intent owner state must not be unregistered");
    let err_string = err.to_string();
    assert!(
        err_string.contains("active DA pin intent owner state"),
        "error should explain DA pin intent owner conflict: {err_string}"
    );
    assert!(
        tx.world.accounts.get(&account_id).is_some(),
        "account should remain after rejected unregister"
    );
}

#[test]
fn unregister_account_allows_peer_based_lane_relay_emergency_state() {
    let (state, _domain_id, authority) = account_guard_state();
    let mut block = test_block(&state);
    let mut tx = block.transaction();
    let account_id = register_guard_account(&mut tx, &authority);

    let peer = PeerId::new(
        checked_keypair_with_algorithm(iroha_crypto::Algorithm::BlsNormal)
            .public_key()
            .clone(),
    );
    tx.world.lane_relay_emergency_validators.insert(
        LaneId::new(0),
        iroha_data_model::nexus::LaneRelayEmergencyValidatorSet {
            peers: vec![peer],
            expires_at_height: 10,
            metadata: Metadata::default(),
        },
    );

    assert!(
        Unregister::account(account_id.clone())
            .execute(&authority, &mut tx)
            .is_ok(),
        "peer-based emergency override state should not block account unregister"
    );
    assert!(
        tx.world.accounts.get(&account_id).is_none(),
        "account should be removed when lane-relay override stores peers instead"
    );
}

#[test]
fn unregister_account_rejects_when_account_in_governance_parliament_snapshot_state() {
    let (state, _domain_id, authority) = account_guard_state();
    let mut block = test_block(&state);
    let mut tx = block.transaction();
    let account_id = register_guard_account(&mut tx, &authority);

    let proposal_id = [0xC5; 32];
    let kind = iroha_data_model::governance::types::ProposalKind::DeployContract(
        iroha_data_model::governance::types::DeployContractProposal {
            contract_address: "tairac1qyqqqqqqqqqqqq95fes93ygegsv5enq9mqsz6x4lv4vp9ggff82m7"
                .parse()
                .expect("contract address"),
            code_hash_hex: iroha_data_model::governance::types::ContractCodeHash::new([0x51; 32]),
            abi_hash_hex: iroha_data_model::governance::types::ContractAbiHash::new([0x61; 32]),
            abi_version: iroha_data_model::governance::types::AbiVersion::new(1),
            manifest_provenance: None,
        },
    );
    let roster = iroha_data_model::governance::types::ParliamentRoster {
        body: iroha_data_model::governance::types::ParliamentBody::AgendaCouncil,
        epoch: 1,
        members: vec![account_id.clone()],
        alternates: Vec::new(),
        candidate_count: 0,
        derived_by: Default::default(),
    };
    tx.world.governance_proposals.insert(
        proposal_id,
        crate::state::GovernanceProposalRecord {
            proposer: authority.clone(),
            kind,
            created_height: 1,
            status: crate::state::GovernanceProposalStatus::Proposed,
            pipeline: crate::state::GovernancePipeline::default(),
            parliament_snapshot: Some(crate::state::GovernanceParliamentSnapshot {
                selection_epoch: 1,
                beacon: [0x71; 32],
                roster_root: [0x72; 32],
                bodies: iroha_data_model::governance::types::ParliamentBodies {
                    selection_epoch: 1,
                    rosters: std::collections::BTreeMap::from([(
                        iroha_data_model::governance::types::ParliamentBody::AgendaCouncil,
                        roster,
                    )]),
                },
            }),
            finalization_evidence: None,
            enacted_at_height: None,
        },
    );

    let err = Unregister::account(account_id.clone())
        .execute(&authority, &mut tx)
        .expect_err("account in governance parliament snapshot must not be unregistered");
    let err_string = err.to_string();
    assert!(
        err_string.contains("governance proposal parliament snapshot state"),
        "error should explain governance parliament snapshot conflict: {err_string}"
    );
    assert!(
        tx.world.accounts.get(&account_id).is_some(),
        "account should remain after rejected unregister"
    );
}

#[test]
fn space_directory_events_drive_bindings() {
    let mut state = test_state();
    let domain_id: DomainId = DomainId::try_new("spaces", "events").expect("domain id");
    let authority = (*ALICE_ID).clone();
    seed_domain(&mut state, &domain_id, &authority);

    let uaid = UniversalAccountId::from_hash(Hash::new(b"uaid::events"));
    let dataspace = DataSpaceId::new(33);
    let manifest_hash = seed_manifest_record(&mut state.world, uaid, dataspace, |_| {});

    let account_id = fresh_account_id();
    let new_account = NewAccount::new(account_id.clone()).with_uaid(Some(uaid));

    let mut block = test_block(&state);
    let mut tx = block.transaction();
    Register::account(new_account)
        .execute(&authority, &mut tx)
        .expect("register account");

    assert!(
        tx.world.uaid_dataspaces.get(&uaid).is_none(),
        "inactive manifest should not bind accounts"
    );

    tx.world
        .emit_events(Some(SpaceDirectoryEvent::ManifestActivated(
            SpaceDirectoryManifestActivated {
                dataspace,
                uaid,
                manifest_hash,
                activation_epoch: 10,
                expiry_epoch: None,
            },
        )));

    let bindings = tx
        .world
        .uaid_dataspaces
        .get(&uaid)
        .expect("bindings must exist after activation");
    assert!(
        bindings
            .iter()
            .any(|(id, accounts)| *id == dataspace && accounts.contains(&account_id))
    );
    let manifest_record = tx
        .world
        .space_directory_manifests
        .get(&uaid)
        .and_then(|set| set.get(&dataspace))
        .expect("manifest record present");
    assert_eq!(
        manifest_record.lifecycle.activated_epoch,
        Some(10),
        "activation epoch recorded"
    );

    tx.world
        .emit_events(Some(SpaceDirectoryEvent::ManifestRevoked(
            SpaceDirectoryManifestRevoked {
                dataspace,
                uaid,
                manifest_hash,
                revoked_epoch: 25,
                reason: Some("operator request".to_string()),
            },
        )));

    assert!(
        tx.world.uaid_dataspaces.get(&uaid).is_none(),
        "bindings cleared after revocation"
    );
    let manifest_record = tx
        .world
        .space_directory_manifests
        .get(&uaid)
        .and_then(|set| set.get(&dataspace))
        .expect("manifest record still present");
    assert!(
        manifest_record.lifecycle.revocation.is_some(),
        "revocation metadata recorded"
    );
    assert_eq!(
        manifest_record.lifecycle.revocation.as_ref().unwrap().epoch,
        25
    );

    tx.apply();
    block.commit().unwrap();
}

#[test]
fn register_asset_definition_auto_creates_offline_escrow_account() {
    let (state, domain_id, authority) = seeded_domain_state("offline", "universal");

    let asset_name: Name = "usd".parse().expect("asset name");
    let definition_id = AssetDefinitionId::new(domain_id.clone(), asset_name);
    let metadata = offline_enabled_metadata();

    let new_definition = test_asset_definition(
        definition_id.clone(),
        "USD",
        None,
        metadata,
        iroha_data_model::asset::AssetBalancePolicy::Global,
    );

    let mut block = test_block(&state);
    let mut tx = block.transaction();
    register_definition(&mut tx, &authority, new_definition);

    assert_offline_escrow_created(&tx, &definition_id);
}

#[test]
fn local_offline_switch_does_not_change_asset_registration_execution() {
    let (state, domain_id, authority) = seeded_domain_state("offline-disabled", "universal");

    let definition_id = AssetDefinitionId::new(domain_id, "usd".parse().expect("asset name"));
    let metadata = offline_enabled_metadata();
    let definition = test_asset_definition(
        definition_id.clone(),
        "USD",
        None,
        metadata,
        iroha_data_model::asset::AssetBalancePolicy::Global,
    );

    let mut block = test_block(&state);
    let mut tx = block.transaction();
    tx.settlement.offline.enabled = false;

    register_definition(&mut tx, &authority, definition);
    assert!(
        tx.world.asset_definition(&definition_id).is_ok(),
        "offline-enabled asset registration must be independent of local service state"
    );
    assert!(
        tx.settlement
            .offline
            .escrow_accounts
            .contains_key(&definition_id),
        "offline-enabled asset registration must still derive its escrow binding"
    );
}

#[test]
fn register_asset_definition_without_offline_flag_skips_escrow() {
    let (state, domain_id, authority) = seeded_domain_state("offline2", "universal");

    let asset_name: Name = "eur".parse().expect("asset name");
    let definition_id = AssetDefinitionId::new(domain_id.clone(), asset_name);
    let new_definition = global_asset_definition(definition_id.clone(), "EUR");

    let mut block = test_block(&state);
    let mut tx = block.transaction();
    register_definition(&mut tx, &authority, new_definition);

    assert!(
        tx.settlement
            .offline
            .escrow_accounts
            .get(&definition_id)
            .is_none(),
        "escrow mapping should not be created"
    );
}

#[test]
fn register_global_asset_definition_rejects_restricted_dataspace_home() {
    assert_restricted_asset_registration(RestrictedAssetRegistrationScenario::Reject);
}

#[test]
fn replay_allows_legacy_global_asset_definition_in_restricted_dataspace() {
    assert_restricted_asset_registration(RestrictedAssetRegistrationScenario::Replay);
}

#[test]
fn register_global_asset_definition_allows_public_alias_home_on_authoritative_route() {
    assert_asset_home_registration(AssetHomeRegistrationScenario::PublicAlias);
}

#[test]
fn register_global_asset_definition_rejects_public_alias_home_on_wrong_route() {
    assert_asset_home_registration(AssetHomeRegistrationScenario::WrongRoute);
}

#[test]
fn asset_home_extra_coverage_register_global_allows_universal_alias_home() {
    assert_asset_home_registration(AssetHomeRegistrationScenario::UniversalAlias);
}

#[test]
fn asset_home_more_coverage_register_restricted_policy_allows_restricted_alias_home() {
    assert_asset_home_registration(AssetHomeRegistrationScenario::RestrictedPolicy);
}

#[test]
fn register_asset_definition_rejects_missing_explicit_name() {
    let (state, domain_id, authority) = seeded_domain_state("missing-name", "universal");

    let definition_id =
        AssetDefinitionId::new(domain_id, "usd".parse().expect("asset definition name"));
    let mut block = test_block(&state);
    let mut tx = block.transaction();

    let err = Register::asset_definition(AssetDefinition::numeric(definition_id))
        .execute(&authority, &mut tx)
        .expect_err("registration without explicit name must fail");
    assert!(
        err.to_string().contains("invalid asset definition name"),
        "unexpected error: {err}"
    );
}

#[test]
fn register_asset_definition_rejects_duplicate_alias() {
    let (state, domain_id, authority) = seeded_domain_state("alias-test", "universal");

    let id1 = AssetDefinitionId::new(domain_id.clone(), "usd1".parse().expect("asset name"));
    let id2 = AssetDefinitionId::new(domain_id, "usd2".parse().expect("asset name"));
    let alias: AssetDefinitionAlias = "USD#issuer.main".parse().expect("alias");

    let first = NewAssetDefinition {
        id: id1,
        name: "USD".to_owned(),
        description: None,
        alias: Some(alias.clone()),
        spec: NumericSpec::integer(),
        mintable: Mintable::Infinitely,
        logo: None,
        metadata: Metadata::default(),
        balance_scope_policy: iroha_data_model::asset::AssetBalancePolicy::Global,
        confidential_policy: AssetConfidentialPolicy::transparent(),
    };
    let second = NewAssetDefinition {
        id: id2,
        name: "USD".to_owned(),
        description: None,
        alias: Some(alias),
        spec: NumericSpec::integer(),
        mintable: Mintable::Infinitely,
        logo: None,
        metadata: Metadata::default(),
        balance_scope_policy: iroha_data_model::asset::AssetBalancePolicy::Global,
        confidential_policy: AssetConfidentialPolicy::transparent(),
    };

    let mut block = test_block(&state);
    let mut tx = block.transaction();

    Register::asset_definition(first)
        .execute(&authority, &mut tx)
        .expect("first registration should succeed");

    let err = Register::asset_definition(second)
        .execute(&authority, &mut tx)
        .expect_err("duplicate alias must fail");
    assert!(
        err.to_string().contains("already bound"),
        "unexpected error: {err}"
    );
}

#[test]
fn set_asset_definition_alias_updates_world_indexes() {
    let (state, domain_id, authority) = seeded_domain_state("alias-update", "universal");

    let definition_id = AssetDefinitionId::new(domain_id, "usd".parse().expect("name"));
    let definition = global_asset_definition(definition_id.clone(), "USD");

    let mut block = test_block_at(&state, 10_000);
    let mut tx = block.transaction();
    register_definition(&mut tx, &authority, definition);

    let alias: AssetDefinitionAlias = "USD#issuer.main".parse().expect("alias");
    SetAssetDefinitionAlias::bind(definition_id.clone(), alias.clone(), Some(11_000))
        .execute(&authority, &mut tx)
        .expect("bind alias");

    assert_eq!(
        tx.world.asset_definition_aliases.get(&alias),
        Some(&definition_id),
        "alias index must resolve to definition id"
    );
    let binding = tx
        .world
        .asset_definition_alias_bindings
        .get(&definition_id)
        .expect("binding should be present");
    assert_eq!(binding.alias, alias);
    assert_eq!(binding.lease_expiry_ms, Some(11_000));
    assert_eq!(
        binding.grace_until_ms,
        Some(11_000 + 369u64 * 60 * 60 * 1_000)
    );
    let updated = tx
        .world
        .asset_definition(&definition_id)
        .expect("definition should exist");
    assert_eq!(updated.alias().as_ref(), Some(&binding.alias));
}

#[test]
fn set_asset_definition_alias_clear_removes_indexes() {
    let (state, domain_id, authority) = seeded_domain_state("alias-clear", "universal");

    let definition_id = AssetDefinitionId::new(domain_id, "usd".parse().expect("name"));
    let definition = global_asset_definition(definition_id.clone(), "USD");

    let mut block = test_block_at(&state, 10_000);
    let mut tx = block.transaction();
    register_definition(&mut tx, &authority, definition);

    let alias: AssetDefinitionAlias = "USD#issuer.main".parse().expect("alias");
    SetAssetDefinitionAlias::bind(definition_id.clone(), alias.clone(), None)
        .execute(&authority, &mut tx)
        .expect("bind alias");
    SetAssetDefinitionAlias::clear(definition_id.clone())
        .execute(&authority, &mut tx)
        .expect("clear alias");

    assert!(
        tx.world.asset_definition_aliases.get(&alias).is_none(),
        "alias index should be removed"
    );
    assert!(
        tx.world
            .asset_definition_alias_bindings
            .get(&definition_id)
            .is_none(),
        "binding index should be removed"
    );
    let updated = tx
        .world
        .asset_definition(&definition_id)
        .expect("definition should exist");
    assert!(
        updated.alias().is_none(),
        "definition alias should be cleared"
    );
}

#[test]
fn set_asset_definition_alias_rejects_global_move_to_restricted_dataspace() {
    let (state, domain_id, authority) = seeded_domain_state("alias-global", "universal");

    let definition_id = AssetDefinitionId::new(domain_id, "unit".parse().expect("name"));
    let definition = global_asset_definition(definition_id.clone(), "unit");

    let mut block = test_block_at(&state, 10_000);
    let mut tx = block.transaction();
    let paynet = DataSpaceId::new(7);
    install_dataspace_catalog_with_lane(&mut tx, paynet, "paynet", LaneVisibility::Restricted);
    register_definition(&mut tx, &authority, definition);

    let alias: AssetDefinitionAlias = "unit#paynet".parse().expect("alias");
    let err = SetAssetDefinitionAlias::bind(definition_id, alias, None)
        .execute(&authority, &mut tx)
        .expect_err("global alias must not move home to restricted dataspace");

    assert!(
        err.to_string().contains("restricted dataspace"),
        "unexpected error: {err}"
    );
}

#[test]
fn set_asset_definition_alias_allows_global_move_to_public_dataspace() {
    let (state, domain_id, authority) = seeded_domain_state("alias-public", "universal");

    let definition_id = AssetDefinitionId::new(domain_id, "unit".parse().expect("name"));
    let definition = global_asset_definition(definition_id.clone(), "unit");

    let mut block = test_block_at(&state, 10_000);
    let mut tx = block.transaction();
    let paynet = DataSpaceId::new(7);
    install_dataspace_catalog_with_lane(&mut tx, paynet, "paynet", LaneVisibility::Public);
    register_definition(&mut tx, &authority, definition);

    let alias: AssetDefinitionAlias = "unit#paynet".parse().expect("alias");
    SetAssetDefinitionAlias::bind(definition_id.clone(), alias.clone(), None)
        .execute(&authority, &mut tx)
        .expect("public dataspace may home a global asset alias");

    assert_eq!(
        tx.world.asset_definition_aliases.get(&alias),
        Some(&definition_id)
    );
}

#[test]
fn asset_home_extra_coverage_set_alias_allows_global_move_to_universal() {
    let (state, domain_id, authority) = seeded_domain_state("alias-universal", "paynet");

    let definition_id = AssetDefinitionId::new(domain_id, "unit".parse().expect("name"));
    let mut block = test_block_at(&state, 10_000);
    let mut tx = block.transaction();
    let paynet = DataSpaceId::new(7);
    install_dataspace_catalog_with_lane(&mut tx, paynet, "paynet", LaneVisibility::Restricted);
    tx.world.insert_asset_definition_entry(
        definition_id.clone(),
        AssetDefinition::numeric(definition_id.clone())
            .with_name("unit".to_owned())
            .with_balance_scope_policy(iroha_data_model::asset::AssetBalancePolicy::Global)
            .build(&authority),
    );

    let alias: AssetDefinitionAlias = "unit#universal".parse().expect("alias");
    SetAssetDefinitionAlias::bind(definition_id.clone(), alias.clone(), None)
        .execute(&authority, &mut tx)
        .expect("universal dataspace may home a global asset alias");

    assert_eq!(
        tx.world.asset_definition_aliases.get(&alias),
        Some(&definition_id)
    );
}

#[test]
fn asset_home_extra_coverage_clear_alias_keeps_global_home_universal() {
    let (state, domain_id, authority) = seeded_domain_state("alias-clear-universal", "universal");

    let definition_id = AssetDefinitionId::new(domain_id, "unit".parse().expect("name"));
    let definition = global_asset_definition(definition_id.clone(), "unit");

    let mut block = test_block_at(&state, 10_000);
    let mut tx = block.transaction();
    register_definition(&mut tx, &authority, definition);

    let alias: AssetDefinitionAlias = "unit#universal".parse().expect("alias");
    SetAssetDefinitionAlias::bind(definition_id.clone(), alias.clone(), None)
        .execute(&authority, &mut tx)
        .expect("bind universal alias");
    SetAssetDefinitionAlias::clear(definition_id.clone())
        .execute(&authority, &mut tx)
        .expect("clearing alias should leave universal domain fallback");

    assert!(tx.world.asset_definition_aliases.get(&alias).is_none());
    assert!(
        tx.world
            .asset_definition_alias_bindings
            .get(&definition_id)
            .is_none()
    );
}

#[test]
fn set_asset_definition_alias_clear_rejects_restricted_domain_fallback_for_global_asset() {
    let state = test_state();
    let authority = (*ALICE_ID).clone();
    let paynet = DataSpaceId::new(7);
    let domain_id: DomainId = DomainId::try_new("cash", "paynet").expect("domain");
    let definition_id = AssetDefinitionId::new(domain_id, "unit".parse().expect("name"));
    let definition = AssetDefinition::numeric(definition_id.clone())
        .with_name("unit".to_owned())
        .with_balance_scope_policy(iroha_data_model::asset::AssetBalancePolicy::Global)
        .build(&authority);

    let mut block = test_block_at(&state, 10_000);
    let mut tx = block.transaction();
    install_dataspace_catalog_with_lane(&mut tx, paynet, "paynet", LaneVisibility::Restricted);
    tx.world
        .asset_definitions
        .insert(definition_id.clone(), definition);
    tx.world
        .bind_asset_definition_alias(
            &definition_id,
            "unit#universal".parse().expect("alias"),
            None,
            None,
            10_000,
        )
        .expect("seed public alias");

    let err = SetAssetDefinitionAlias::clear(definition_id)
        .execute(&authority, &mut tx)
        .expect_err("clearing alias would expose restricted domain fallback");

    assert!(
        err.to_string().contains("restricted dataspace"),
        "unexpected error: {err}"
    );
}

#[test]
fn set_asset_definition_alias_allows_restricted_policy_in_restricted_dataspace() {
    let (state, domain_id, authority) = seeded_domain_state("alias-restricted", "universal");

    let definition_id = AssetDefinitionId::new(domain_id, "unit".parse().expect("name"));
    let definition = restricted_asset_definition(definition_id.clone(), "unit");

    let mut block = test_block_at(&state, 10_000);
    let mut tx = block.transaction();
    let paynet = DataSpaceId::new(7);
    install_dataspace_catalog_with_lane(&mut tx, paynet, "paynet", LaneVisibility::Restricted);
    register_definition(&mut tx, &authority, definition);

    let alias: AssetDefinitionAlias = "unit#paynet".parse().expect("alias");
    SetAssetDefinitionAlias::bind(definition_id.clone(), alias.clone(), None)
        .execute(&authority, &mut tx)
        .expect("restricted asset alias may use restricted dataspace");

    assert_eq!(
        tx.world.asset_definition_aliases.get(&alias),
        Some(&definition_id)
    );
}

#[test]
fn balance_policy_migration_rejects_fee_sponsor_revision_and_vault_assets() {
    use iroha_data_model::nexus::{
        FeeSponsorAssetBudget, FeeSponsorEligibility, FeeSponsorIvmSelector, FeeSponsorProgramId,
        FeeSponsorProgramRevision, FeeSponsorProgramRevisionKey, FeeSponsorRule,
        FeeSponsorRuleEffect, FeeSponsorRuleSelector, FeeSponsorVault, FeeSponsorVaultKey,
    };

    let mut state = test_state();
    let authority = (*ALICE_ID).clone();
    let domain_id = DomainId::try_new("sponsor-policy-lock", "universal").expect("domain id");
    seed_domain(&mut state, &domain_id, &authority);

    let revision_asset =
        AssetDefinitionId::new(domain_id.clone(), "revision".parse().expect("name"));
    let vault_asset = AssetDefinitionId::new(domain_id, "vault".parse().expect("name"));
    let mut block = test_block_at(&state, 10_000);
    let mut tx = block.transaction();
    let paynet = DataSpaceId::new(7);
    install_dataspace_catalog_with_lane(&mut tx, paynet, "paynet", LaneVisibility::Restricted);
    for (id, name) in [
        (revision_asset.clone(), "Revision Fee Asset"),
        (vault_asset.clone(), "Vault Fee Asset"),
    ] {
        Register::asset_definition(NewAssetDefinition {
            id,
            name: name.to_owned(),
            description: None,
            alias: None,
            spec: NumericSpec::integer(),
            mintable: Mintable::Infinitely,
            logo: None,
            metadata: Metadata::default(),
            balance_scope_policy: iroha_data_model::asset::AssetBalancePolicy::Global,
            confidential_policy: AssetConfidentialPolicy::transparent(),
        })
        .execute(&authority, &mut tx)
        .expect("register global fee asset");
    }

    let program_id = FeeSponsorProgramId::new(
        authority.clone(),
        "policy_lock".parse().expect("program name"),
    );
    tx.world.fee_sponsor_program_revisions.insert(
        FeeSponsorProgramRevisionKey::new(program_id.clone(), 1),
        FeeSponsorProgramRevision {
            program_id: program_id.clone(),
            revision: 1,
            eligibility: FeeSponsorEligibility::EnrolledOnly,
            rules: vec![FeeSponsorRule {
                id: "allow_ivm".parse().expect("rule name"),
                effect: FeeSponsorRuleEffect::Allow,
                selectors: vec![FeeSponsorRuleSelector::Ivm(FeeSponsorIvmSelector {
                    code_hash: Hash::new(b"fee-sponsor-policy-lock"),
                })],
            }],
            asset_budgets: vec![FeeSponsorAssetBudget {
                asset_definition_id: revision_asset.clone(),
                per_transaction: Quantity::from(1_u32),
                per_block: Quantity::from(10_u32),
                per_program_epoch: Quantity::from(100_u32),
                per_beneficiary_epoch: Quantity::from(5_u32),
                reserve_floor: Quantity::zero(),
                epoch_length_blocks: nonzero!(100_u64),
            }],
        },
    );
    let vault_key = FeeSponsorVaultKey {
        program_id,
        asset_definition_id: vault_asset.clone(),
    };
    tx.world.fee_sponsor_vaults.insert(
        vault_key.clone(),
        FeeSponsorVault {
            key: vault_key,
            balance: Quantity::from(1_u32),
        },
    );

    for asset_definition_id in [revision_asset, vault_asset] {
        let error = SetAssetDefinitionBalancePolicy::new(
            asset_definition_id.clone(),
            iroha_data_model::asset::AssetBalancePolicy::DataspaceRestricted,
            Some(paynet),
        )
        .execute(&authority, &mut tx)
        .expect_err("fee sponsor reference must lock global balance policy");
        assert!(
            instruction_error_contains(&error, "fee sponsor revision, vault, or relay lease"),
            "unexpected migration error: {error}"
        );
        assert_eq!(
            tx.world
                .asset_definition(&asset_definition_id)
                .expect("fee asset definition remains registered")
                .balance_scope_policy(),
            iroha_data_model::asset::AssetBalancePolicy::Global
        );
    }
}

#[test]
fn set_asset_definition_balance_policy_migrates_global_balances_to_dataspace() {
    let (mut state, domain_id, authority) = seeded_domain_state("policy-migration", "universal");
    seed_account(&mut state, &ALICE_ID, &domain_id);
    seed_account(&mut state, &BOB_ID, &domain_id);

    let definition_id = AssetDefinitionId::new(domain_id, "unit".parse().expect("name"));
    let definition = global_asset_definition(definition_id.clone(), "Private Unit");

    let mut block = test_block_at(&state, 10_000);
    let mut tx = block.transaction();
    let paynet = DataSpaceId::new(7);
    let dataspace_catalog = DataSpaceCatalog::new(vec![
        DataSpaceMetadata::default(),
        DataSpaceMetadata {
            id: paynet,
            alias: "paynet".to_owned(),
            description: None,
            fault_tolerance: 1,
        },
    ])
    .expect("dataspace catalog");
    tx.nexus.dataspace_catalog = dataspace_catalog.clone();
    tx.world.dataspace_catalog = dataspace_catalog;

    register_definition(&mut tx, &authority, definition);
    Mint::asset_quantity(10_u32, AssetId::of(definition_id.clone(), ALICE_ID.clone()))
        .execute(&authority, &mut tx)
        .expect("mint alice");
    Mint::asset_quantity(5_u32, AssetId::of(definition_id.clone(), BOB_ID.clone()))
        .execute(&authority, &mut tx)
        .expect("mint bob");

    let original_total = tx
        .world
        .asset_definition(&definition_id)
        .expect("definition exists")
        .total_quantity()
        .clone();

    SetAssetDefinitionBalancePolicy::new(
        definition_id.clone(),
        iroha_data_model::asset::AssetBalancePolicy::DataspaceRestricted,
        Some(paynet),
    )
    .execute(&authority, &mut tx)
    .expect("migrate balance policy");

    let updated = tx
        .world
        .asset_definition(&definition_id)
        .expect("definition exists");
    assert_eq!(
        updated.balance_scope_policy(),
        iroha_data_model::asset::AssetBalancePolicy::DataspaceRestricted
    );
    assert_eq!(updated.total_quantity(), &original_total);

    let alice_global = AssetId::of(definition_id.clone(), ALICE_ID.clone());
    let bob_global = AssetId::of(definition_id.clone(), BOB_ID.clone());
    let alice_scoped = AssetId::with_scope(
        definition_id.clone(),
        ALICE_ID.clone(),
        iroha_data_model::asset::AssetBalanceScope::Dataspace(paynet),
    );
    let bob_scoped = AssetId::with_scope(
        definition_id.clone(),
        BOB_ID.clone(),
        iroha_data_model::asset::AssetBalanceScope::Dataspace(paynet),
    );

    assert!(tx.world.assets.get(&alice_global).is_none());
    assert!(tx.world.assets.get(&bob_global).is_none());
    assert_eq!(
        tx.world
            .assets
            .get(&alice_scoped)
            .map(|value| value.clone().into_inner()),
        Some(Quantity::from(10_u32))
    );
    assert_eq!(
        tx.world
            .assets
            .get(&bob_scoped)
            .map(|value| value.clone().into_inner()),
        Some(Quantity::from(5_u32))
    );
    assert!(
        tx.world
            .asset_definition_assets
            .get(&definition_id)
            .is_some_and(|assets| assets.contains(&alice_scoped) && assets.contains(&bob_scoped))
    );
}

#[test]
fn balance_policy_migration_rejects_merged_bucket_above_holding_limit_atomically() {
    let mut state = test_state();
    let authority = (*ALICE_ID).clone();
    let domain_id = DomainId::try_new("policy-limit-migration", "universal").expect("domain id");
    seed_domain(&mut state, &domain_id, &authority);
    seed_account(&mut state, &ALICE_ID, &domain_id);

    let definition_id = AssetDefinitionId::new(domain_id, "unit".parse().expect("name"));
    let definition = global_asset_definition(definition_id.clone(), "Limited Private Unit");

    let mut block = test_block_at(&state, 10_000);
    let mut tx = block.transaction();
    let paynet = DataSpaceId::new(7);
    install_dataspace_catalog_with_lane(&mut tx, paynet, "paynet", LaneVisibility::Restricted);
    register_definition(&mut tx, &authority, definition);

    let global_asset = AssetId::new(definition_id.clone(), ALICE_ID.clone());
    Mint::asset_quantity(10_u32, global_asset.clone())
        .execute(&authority, &mut tx)
        .expect("mint global balance");
    let scoped_asset = AssetId::with_scope(
        definition_id.clone(),
        ALICE_ID.clone(),
        AssetBalanceScope::Dataspace(paynet),
    );
    let (scoped_asset_id, scoped_value) =
        Asset::new(scoped_asset.clone(), Quantity::from(2_u32)).into_key_value();
    tx.world
        .assets
        .insert(scoped_asset_id.clone(), scoped_value);
    tx.world.track_asset_holder(&scoped_asset_id);
    tx.world.track_nonzero_asset_holder(&scoped_asset_id);
    tx.world
        .increase_asset_total_amount(&definition_id, &Quantity::from(2_u32))
        .expect("fixture total includes the pre-existing scoped bucket");

    let metadata_key: Name = "migration_note".parse().expect("metadata key");
    let mut global_metadata = Metadata::default();
    global_metadata.insert(
        metadata_key,
        Json::new("stay global on rejection".to_owned()),
    );
    tx.world
        .asset_metadata
        .insert(global_asset.clone(), global_metadata.clone());

    SetAssetHoldingLimit::new(
        ALICE_ID.clone(),
        definition_id.clone(),
        Some(Quantity::from(11_u32)),
    )
    .execute(&authority, &mut tx)
    .expect("set a limit below the merged destination balance");
    let total_before = tx
        .world
        .asset_definition(&definition_id)
        .expect("definition exists")
        .total_quantity()
        .clone();
    let external_events_before = tx.world.external_event_buf.len();
    let internal_events_before = tx.world.internal_event_buf.len();

    let error = SetAssetDefinitionBalancePolicy::new(
        definition_id.clone(),
        iroha_data_model::asset::AssetBalancePolicy::DataspaceRestricted,
        Some(paynet),
    )
    .execute(&authority, &mut tx)
    .expect_err("the merged scoped balance must respect the holding limit");
    assert!(matches!(
        error,
        InstructionExecutionError::AssetTransferAdmission(
            AssetTransferAdmissionError::HoldingLimitExceeded(_)
        )
    ));

    assert_eq!(
        tx.world
            .assets
            .get(&global_asset)
            .map(|value| value.as_ref().clone()),
        Some(Quantity::from(10_u32))
    );
    assert_eq!(
        tx.world
            .assets
            .get(&scoped_asset)
            .map(|value| value.as_ref().clone()),
        Some(Quantity::from(2_u32))
    );
    assert_eq!(
        tx.world.asset_metadata.get(&global_asset),
        Some(&global_metadata)
    );
    assert!(tx.world.asset_metadata.get(&scoped_asset).is_none());
    let definition = tx
        .world
        .asset_definition(&definition_id)
        .expect("definition remains");
    assert_eq!(
        definition.balance_scope_policy(),
        iroha_data_model::asset::AssetBalancePolicy::Global
    );
    assert_eq!(definition.total_quantity(), &total_before);
    assert_eq!(tx.world.external_event_buf.len(), external_events_before);
    assert_eq!(tx.world.internal_event_buf.len(), internal_events_before);
}

#[test]
fn set_asset_definition_balance_policy_rejects_missing_migration_dataspace() {
    assert_balance_policy_error(BalancePolicyErrorScenario::MissingMigration);
}

#[test]
fn set_asset_definition_balance_policy_rejects_noop_with_migration_dataspace() {
    assert_balance_policy_error(BalancePolicyErrorScenario::NoopWithMigration);
}

#[test]
fn asset_home_coverage_balance_policy_noop_without_migration_succeeds() {
    let (state, domain_id, authority) = seeded_domain_state("policy-noop-ok", "universal");

    let definition_id = AssetDefinitionId::new(domain_id, "unit".parse().expect("name"));
    let definition = global_asset_definition(definition_id.clone(), "Private Unit");

    let mut block = test_block_at(&state, 10_000);
    let mut tx = block.transaction();
    register_definition(&mut tx, &authority, definition);

    SetAssetDefinitionBalancePolicy::new(
        definition_id.clone(),
        iroha_data_model::asset::AssetBalancePolicy::Global,
        None,
    )
    .execute(&authority, &mut tx)
    .expect("policy no-op without migration dataspace should succeed");

    assert_eq!(
        tx.world
            .asset_definition(&definition_id)
            .expect("definition exists")
            .balance_scope_policy(),
        iroha_data_model::asset::AssetBalancePolicy::Global
    );
}

#[test]
fn asset_home_more_coverage_balance_policy_migrates_empty_definition_without_assets() {
    let (state, domain_id, authority) = seeded_domain_state("policy-empty-migration", "universal");

    let definition_id = AssetDefinitionId::new(domain_id, "unit".parse().expect("name"));
    let definition = global_asset_definition(definition_id.clone(), "Private Unit");

    let mut block = test_block_at(&state, 10_000);
    let mut tx = block.transaction();
    let paynet = DataSpaceId::new(7);
    install_dataspace_catalog_with_lane(&mut tx, paynet, "paynet", LaneVisibility::Restricted);
    register_definition(&mut tx, &authority, definition);

    SetAssetDefinitionBalancePolicy::new(
        definition_id.clone(),
        iroha_data_model::asset::AssetBalancePolicy::DataspaceRestricted,
        Some(paynet),
    )
    .execute(&authority, &mut tx)
    .expect("empty global definition can migrate policy without balances");

    let updated = tx
        .world
        .asset_definition(&definition_id)
        .expect("definition exists");
    assert_eq!(
        updated.balance_scope_policy(),
        iroha_data_model::asset::AssetBalancePolicy::DataspaceRestricted
    );
    assert!(
        tx.world
            .asset_definition_assets
            .get(&definition_id)
            .is_none_or(|assets| assets.is_empty()),
        "empty migration should not synthesize scoped balance entries"
    );
}

#[test]
fn asset_home_coverage_balance_policy_rejects_unknown_migration_dataspace() {
    assert_balance_policy_error(BalancePolicyErrorScenario::UnknownMigration);
}

#[test]
fn set_asset_definition_balance_policy_rejects_restricted_to_global() {
    assert_balance_policy_error(BalancePolicyErrorScenario::RestrictedToGlobal);
}

#[test]
fn set_contract_alias_updates_world_indexes() {
    let state = test_state();
    let authority = (*ALICE_ID).clone();
    let contract_address =
        ContractAddress::derive(0, &authority, 0, DataSpaceId::UNIVERSAL).expect("address");

    let mut block = test_block_at(&state, 10_000);
    let mut tx = block.transaction();
    tx.world
        .contract_instances
        .insert(contract_address.clone(), Hash::new("contract-alias"));

    let alias: ContractAlias = "router::universal".parse().expect("alias");
    seed_contract_alias_manage_permissions(&mut tx, &authority, &alias);
    SetContractAlias::bind(contract_address.clone(), alias.clone(), Some(11_000))
        .execute(&authority, &mut tx)
        .expect("bind contract alias");

    assert_eq!(
        tx.world.contract_aliases.get(&alias),
        Some(&contract_address),
        "alias index must resolve to contract address"
    );
    let binding = tx
        .world
        .contract_alias_bindings
        .get(&contract_address)
        .expect("binding should be present");
    assert_eq!(binding.alias, alias);
    assert_eq!(binding.lease_expiry_ms, Some(11_000));
    assert_eq!(
        binding.grace_until_ms,
        Some(11_000 + 369u64 * 60 * 60 * 1_000)
    );
}

#[test]
fn unprivileged_authority_cannot_bind_privileged_benefit_alias() {
    let state = test_state();
    let authority = (*ALICE_ID).clone();
    let benefit_dataspace = DataSpaceId::new(42);
    let contract_address =
        ContractAddress::derive(0, &authority, 0, benefit_dataspace).expect("address");
    let alias: ContractAlias = "benefit::benefit".parse().expect("benefit alias");

    let mut block = test_block_at(&state, 10_000);
    let mut tx = block.transaction();
    install_dataspace_catalog_with_lane(
        &mut tx,
        benefit_dataspace,
        "benefit",
        LaneVisibility::Public,
    );
    tx.world.contract_instances.insert(
        contract_address.clone(),
        Hash::new("malicious-benefit-lookalike"),
    );

    let error = SetContractAlias::bind(contract_address, alias, None)
        .execute(&authority, &mut tx)
        .expect_err("unprivileged alias binding must fail closed");
    assert!(
        error
            .to_string()
            .contains("not permitted to manage contract alias"),
        "unexpected alias authorization error: {error}"
    );
}

#[test]
fn set_contract_alias_allows_active_dynamic_sns_dataspace() {
    let state = test_state();
    let authority = (*ALICE_ID).clone();
    let dynamic_dataspace =
        crate::sns::dataspace_id_for_sns_alias("is").expect("dynamic dataspace id");
    let contract_address =
        ContractAddress::derive(0, &authority, 0, dynamic_dataspace).expect("address");

    let mut block = test_block_at(&state, 10_000);
    let mut tx = block.transaction();
    seed_dataspace_alias_lease(&mut tx, &authority, "is");
    tx.world.contract_instances.insert(
        contract_address.clone(),
        Hash::new("dynamic-contract-alias"),
    );

    let alias: ContractAlias = "router::is".parse().expect("alias");
    seed_contract_alias_manage_permissions(&mut tx, &authority, &alias);
    SetContractAlias::bind(contract_address.clone(), alias.clone(), Some(11_000))
        .execute(&authority, &mut tx)
        .expect("bind dynamic dataspace contract alias");

    assert_eq!(
        tx.world.contract_aliases.get(&alias),
        Some(&contract_address)
    );
    assert_eq!(
        tx.world
            .contract_alias_bindings
            .get(&contract_address)
            .map(|record| record.alias.clone()),
        Some(alias)
    );
}

#[test]
fn set_contract_alias_rejects_unknown_dynamic_dataspace_alias() {
    let state = test_state();
    let authority = (*ALICE_ID).clone();
    let dynamic_dataspace = DataSpaceId::new(4_242);
    let contract_address =
        ContractAddress::derive(0, &authority, 0, dynamic_dataspace).expect("address");

    let mut block = test_block_at(&state, 10_000);
    let mut tx = block.transaction();
    tx.world.contract_instances.insert(
        contract_address.clone(),
        Hash::new("dynamic-contract-alias"),
    );

    let err = SetContractAlias::bind(
        contract_address,
        "router::missing".parse().expect("alias"),
        Some(11_000),
    )
    .execute(&authority, &mut tx)
    .expect_err("unknown dynamic dataspace must fail closed");

    let err_debug = format!("{err:?}");
    assert!(
        err_debug.contains("unknown or inactive dataspace alias `missing`"),
        "unexpected error: {err_debug}"
    );
}

#[test]
fn set_contract_alias_clear_allows_stale_undeployed_binding() {
    let state = test_state();
    let authority = (*ALICE_ID).clone();
    let contract_address =
        ContractAddress::derive(0, &authority, 0, DataSpaceId::UNIVERSAL).expect("address");

    let mut block = test_block_at(&state, 10_000);
    let mut tx = block.transaction();

    tx.world
        .bind_contract_alias(
            &contract_address,
            "router::universal".parse().expect("alias"),
            None,
            None,
            10_000,
        )
        .expect("seed stale contract alias");
    seed_contract_alias_manage_permissions(
        &mut tx,
        &authority,
        &"router::universal".parse().expect("alias"),
    );

    SetContractAlias::clear(contract_address.clone())
        .execute(&authority, &mut tx)
        .expect("clear should tolerate undeployed stale alias");

    assert!(
        tx.world
            .contract_alias_bindings
            .get(&contract_address)
            .is_none(),
        "binding index should be removed"
    );
    assert!(
        tx.world
            .contract_aliases
            .get(&"router::universal".parse::<ContractAlias>().expect("alias"))
            .is_none(),
        "alias index should be removed"
    );
}

#[test]
fn set_contract_alias_clear_allows_stale_dynamic_dataspace_binding() {
    let state = test_state();
    let authority = (*ALICE_ID).clone();
    let dynamic_dataspace =
        crate::sns::dataspace_id_for_sns_alias("is").expect("dynamic dataspace id");
    let contract_address =
        ContractAddress::derive(0, &authority, 0, dynamic_dataspace).expect("address");
    let alias: ContractAlias = "router::is".parse().expect("alias");

    let mut block = test_block_at(&state, 10_000);
    let mut tx = block.transaction();
    tx.world
        .bind_contract_alias(&contract_address, alias.clone(), None, None, 10_000)
        .expect("seed stale dynamic contract alias");
    seed_contract_alias_manage_permissions_in_dataspace(
        &mut tx,
        &authority,
        alias.name_segment().parse().expect("alias label"),
        alias
            .domain_segment()
            .map(|name| AccountAliasDomain::new(name.parse().expect("alias domain"))),
        dynamic_dataspace,
    );

    SetContractAlias::clear(contract_address.clone())
        .execute(&authority, &mut tx)
        .expect("clear should tolerate undeployed dynamic alias");

    assert!(
        tx.world
            .contract_alias_bindings
            .get(&contract_address)
            .is_none(),
        "binding index should be removed"
    );
    assert!(
        tx.world.contract_aliases.get(&alias).is_none(),
        "alias index should be removed"
    );
}

#[test]
fn set_contract_alias_clear_allows_unknown_dynamic_dataspace_without_binding() {
    let state = test_state();
    let authority = (*ALICE_ID).clone();
    let contract_address =
        ContractAddress::derive(0, &authority, 0, DataSpaceId::new(4_242)).expect("address");

    let mut block = test_block_at(&state, 10_000);
    let mut tx = block.transaction();

    SetContractAlias::clear(contract_address.clone())
        .execute(&authority, &mut tx)
        .expect("clear should be a no-op for unknown undeployed dynamic address");

    assert!(
        tx.world
            .contract_alias_bindings
            .get(&contract_address)
            .is_none(),
        "clear should not create a binding"
    );
}

#[test]
fn set_contract_alias_clear_rejects_lease_without_alias() {
    let state = test_state();
    let authority = (*ALICE_ID).clone();
    let contract_address =
        ContractAddress::derive(0, &authority, 0, DataSpaceId::new(4_242)).expect("address");

    let mut block = test_block_at(&state, 10_000);
    let mut tx = block.transaction();

    let err = SetContractAlias {
        contract_address,
        alias: None,
        lease_expiry_ms: Some(11_000),
    }
    .execute(&authority, &mut tx)
    .expect_err("lease metadata without alias must fail");

    let err_debug = format!("{err:?}");
    assert!(
        err_debug.contains("lease_expiry_ms requires alias binding"),
        "unexpected error: {err_debug}"
    );
}

#[test]
fn set_contract_alias_rejects_account_alias_collision() {
    let state = test_state();
    let authority = (*ALICE_ID).clone();
    let contract_address =
        ContractAddress::derive(0, &authority, 0, DataSpaceId::UNIVERSAL).expect("address");
    let label = AccountAlias::domainless("router".parse().expect("label"), DataSpaceId::UNIVERSAL);

    let mut block = test_block_at(&state, 10_000);
    let mut tx = block.transaction();
    tx.world
        .contract_instances
        .insert(contract_address.clone(), Hash::new("contract-alias"));
    seed_account_alias_lease(&mut tx, &authority, &label);
    seed_contract_alias_manage_permissions(
        &mut tx,
        &authority,
        &"router::universal".parse().expect("alias"),
    );

    let err = SetContractAlias::bind(
        contract_address,
        "router::universal".parse().expect("alias"),
        Some(11_000),
    )
    .execute(&authority, &mut tx)
    .expect_err("account alias collision must fail");
    assert!(
        err.to_string()
            .contains("collides with an active account alias"),
        "unexpected error: {err}"
    );
}

#[test]
fn bind_account_alias_rejects_contract_alias_collision() {
    let mut state = test_state();
    let authority = (*ALICE_ID).clone();
    let contract_address =
        ContractAddress::derive(0, &authority, 0, DataSpaceId::UNIVERSAL).expect("address");
    let label = AccountAlias::domainless("router".parse().expect("label"), DataSpaceId::UNIVERSAL);
    let account = Account {
        id: authority.clone(),
        metadata: Metadata::default(),
        label: None,
        uaid: None,
        opaque_ids: Vec::new(),
    };
    let (account_id, account_value) = account.into_key_value();
    state.world.accounts.insert(account_id, account_value);

    let mut block = test_block_at(&state, 10_000);
    let mut tx = block.transaction();
    tx.world.add_account_permission(
        &authority,
        Permission::from(CanManageAccountAlias {
            scope: AccountAliasPermissionScope::Dataspace(DataSpaceId::UNIVERSAL),
        }),
    );
    seed_account_alias_lease(&mut tx, &authority, &label);
    tx.world
        .contract_instances
        .insert(contract_address.clone(), Hash::new("contract-alias"));
    tx.world
        .bind_contract_alias(
            &contract_address,
            "router::universal".parse().expect("alias"),
            Some(11_000),
            Some(11_000 + 369u64 * 60 * 60 * 1_000),
            10_000,
        )
        .expect("seed contract alias");

    let err = EnsureTestAccountAliasBinding {
        account: authority.clone(),
        alias: Some(label),
        lease_expiry_ms: None,
    }
    .execute(&authority, &mut tx)
    .expect_err("contract alias collision must fail");
    assert!(
        err.to_string()
            .contains("collides with an active contract alias"),
        "unexpected error: {err}"
    );
}

#[test]
fn set_asset_definition_alias_grace_window_sweeps_after_expiry() {
    let (state, domain_id, authority) = seeded_domain_state("alias-grace", "universal");

    let definition_id = AssetDefinitionId::new(domain_id, "usd".parse().expect("name"));
    let definition = global_asset_definition(definition_id.clone(), "USD");

    let mut block = test_block_at(&state, 10_000);
    let mut tx = block.transaction();
    register_definition(&mut tx, &authority, definition);

    let alias: AssetDefinitionAlias = "USD#issuer.main".parse().expect("alias");
    let lease_expiry = 11_000_u64;
    let grace_until = lease_expiry + 369u64 * 60 * 60 * 1_000;
    SetAssetDefinitionAlias::bind(definition_id.clone(), alias.clone(), Some(lease_expiry))
        .execute(&authority, &mut tx)
        .expect("bind alias");

    let swept_at_grace = tx.world.sweep_expired_asset_definition_aliases(grace_until);
    assert!(
        swept_at_grace.is_empty(),
        "alias must remain bound while still inside grace window"
    );
    assert_eq!(
        tx.world.asset_definition_aliases.get(&alias),
        Some(&definition_id),
        "alias should still resolve during grace window"
    );

    let swept_after_grace = tx
        .world
        .sweep_expired_asset_definition_aliases(grace_until + 1);
    assert_eq!(
        swept_after_grace,
        vec![definition_id.clone()],
        "sweep should unbind alias after grace window"
    );
    assert!(
        tx.world.asset_definition_aliases.get(&alias).is_none(),
        "alias index should be removed after grace expiry"
    );
    assert!(
        tx.world
            .asset_definition_alias_bindings
            .get(&definition_id)
            .is_none(),
        "binding record should be removed after grace expiry"
    );
}

#[test]
fn set_asset_definition_alias_rejects_expired_lease_at_bind_time() {
    let (state, domain_id, authority) = seeded_domain_state("alias-past-expiry", "universal");

    let definition_id = AssetDefinitionId::new(domain_id, "usd".parse().expect("name"));
    let definition = global_asset_definition(definition_id.clone(), "USD");

    let mut block = test_block_at(&state, 10_000);
    let mut tx = block.transaction();
    register_definition(&mut tx, &authority, definition);

    let alias: AssetDefinitionAlias = "USD#issuer.main".parse().expect("alias");
    let err = SetAssetDefinitionAlias::bind(definition_id, alias, Some(10_000))
        .execute(&authority, &mut tx)
        .expect_err("expired lease should be rejected");
    let debug = format!("{err:?}");

    assert!(
        debug.contains("lease_expiry_ms must be greater than the current block timestamp"),
        "unexpected error: {debug}"
    );
}

#[test]
fn set_asset_definition_offline_enabled_creates_escrow_account() {
    let (state, domain_id, authority) = seeded_domain_state("offline3", "universal");

    let asset_name: Name = "gbp".parse().expect("asset name");
    let definition_id = AssetDefinitionId::new(domain_id.clone(), asset_name);
    let new_definition = global_asset_definition(definition_id.clone(), "GBP");

    let mut block = test_block(&state);
    let mut tx = block.transaction();
    register_definition(&mut tx, &authority, new_definition);

    assert!(
        tx.settlement
            .offline
            .escrow_accounts
            .get(&definition_id)
            .is_none(),
        "escrow mapping should not be created before metadata update"
    );

    SetKeyValue::asset_definition(
        definition_id.clone(),
        OFFLINE_ASSET_ENABLED_METADATA_KEY
            .parse()
            .expect("metadata key"),
        Json::new(true),
    )
    .execute(&authority, &mut tx)
    .expect("set offline.enabled metadata");

    assert_offline_escrow_created(&tx, &definition_id);
}
