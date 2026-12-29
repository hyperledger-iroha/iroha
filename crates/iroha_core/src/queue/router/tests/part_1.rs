use std::collections::{BTreeMap, BTreeSet};

use iroha_config::parameters::actual::{LaneRoutingMatcher, LaneRoutingRule};
use iroha_crypto::{Hash, HashOf};
use iroha_data_model::{
    Encode, IntoKeyValue,
    account::{AccountAddress, AccountAliasDomain},
    alias_setup::{AccountAliasName, ResolvedAccountAliasV1},
    asset::{
        AssetDefinitionAlias, Mintable, NewAssetDefinition, definition::AssetConfidentialPolicy,
    },
    confidential::ConfidentialEncryptedPayload,
    isi::{
        alias_setup::CompareAndSetPrimaryAccountAlias,
        prelude::{Mint, Register, Transfer},
        settlement::{
            DvpIsi, FxCorridorPolicy, FxCorridorPolicyRegistry, FxCorridorSource, PvpIsi,
            SettleFxCorridor, SettlementAtomicity, SettlementExecutionOrder,
            SettlementInstructionBox, SettlementLeg, SettlementPlan,
        },
        smart_contract_code::{
            FinalizeSmartContractCodeUpload, RegisterSmartContractBytes,
            UploadSmartContractCodeChunk,
        },
        zk::{Shield, Unshield, ZkTransfer},
    },
    merge::{LaneDrainIntentV1, LaneDrainStateV1},
    metadata::Metadata,
    nexus::{
        AUTOSCALE_META_COMMITTEE, AUTOSCALE_META_CREATED_HEIGHT, AUTOSCALE_META_DRAIN_STATE,
        AUTOSCALE_META_MANAGED, AssetPermissionManifest, LaneConfig, LaneVisibility,
        ManifestVersion, UniversalAccountId,
    },
    peer::PeerId,
    permission::Permission,
    prelude::*,
    proof::{ProofAttachment, ProofBox, VerifyingKeyId},
    sns::{NameControllerV1, NameRecordV1},
    transaction::TransactionBuilder,
};
use iroha_executor_data_model::permission::{
    account::{
        AccountAliasPermissionScope, CanDelegateAccountAliasResolution, CanManageAccountAlias,
        CanResolveAccountAlias,
    },
    nexus::{
        CanPublishSpaceDirectoryManifest, CanPublishSpaceDirectoryManifestForAccountDomain,
        CanPublishSpaceDirectoryManifestForUaid,
    },
    trigger::CanRegisterTrigger,
};
use iroha_primitives::numeric::NumericSpec;
use iroha_test_samples::gen_account_in;
use nonzero_ext::nonzero;

use super::*;

fn sample_transaction(
    authority: &AccountId,
    signer: &iroha_crypto::PrivateKey,
    instructions: Vec<InstructionBox>,
) -> AcceptedTransaction<'static> {
    sample_transaction_with_metadata(authority, signer, instructions, Metadata::default())
}

fn resolved_account_alias(alias: &str, dataspace_id: DataSpaceId) -> ResolvedAccountAliasV1 {
    ResolvedAccountAliasV1::new(
        alias
            .parse::<AccountAliasName>()
            .expect("canonical account alias"),
        dataspace_id,
    )
}

fn sample_transaction_with_metadata(
    authority: &AccountId,
    signer: &iroha_crypto::PrivateKey,
    instructions: Vec<InstructionBox>,
    metadata: Metadata,
) -> AcceptedTransaction<'static> {
    let chain_id = ChainId::from("chain");
    let tx = TransactionBuilder::new(
        chain_id.clone(),
        authority.clone(),
        iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
    )
    .with_instructions(instructions)
    .with_metadata(metadata)
    .sign(signer);
    accept_sample_transaction(tx, &chain_id)
}

fn accept_sample_transaction(
    tx: iroha_data_model::transaction::SignedTransaction,
    chain_id: &ChainId,
) -> AcceptedTransaction<'static> {
    let default_limits = TransactionParameters::default();
    let params = TransactionParameters::with_max_signatures(
        nonzero!(16_u64),
        nonzero!(4096_u64),
        nonzero!(4096_u64),
        default_limits.max_tx_bytes(),
        default_limits.max_decompressed_bytes(),
        default_limits.max_metadata_depth(),
    );
    let crypto_cfg = iroha_config::parameters::actual::Crypto::default();
    AcceptedTransaction::accept(
        tx,
        chain_id,
        core::time::Duration::from_secs(30),
        params,
        &crypto_cfg,
    )
    .expect("tx should be accepted")
}

fn sample_executable_transaction(
    authority: &AccountId,
    signer: &iroha_crypto::PrivateKey,
    executable: iroha_data_model::transaction::Executable,
) -> AcceptedTransaction<'static> {
    sample_executable_transaction_with_metadata(authority, signer, executable, Metadata::default())
}

fn sample_executable_transaction_with_metadata(
    authority: &AccountId,
    signer: &iroha_crypto::PrivateKey,
    executable: iroha_data_model::transaction::Executable,
    metadata: Metadata,
) -> AcceptedTransaction<'static> {
    let chain_id = ChainId::from("chain");
    let tx = TransactionBuilder::new(
        chain_id.clone(),
        authority.clone(),
        iroha_data_model::transaction::FeePaymentIntent::authority(
            Vec::new(),
            core::num::NonZeroU64::new(10_000),
        ),
    )
    .with_executable(executable)
    .with_metadata(metadata)
    .sign(signer);
    accept_sample_transaction(tx, &chain_id)
}

fn sample_proved_executable(
    overlay: Vec<InstructionBox>,
) -> iroha_data_model::transaction::Executable {
    let meta = ivm::ProgramMetadata {
        version_major: 1,
        version_minor: 0,
        mode: 0,
        vector_length: 0,
        max_cycles: 1,
        abi_version: 1,
    };
    let mut bytecode = meta.encode();
    bytecode.extend_from_slice(b"LTLB");
    bytecode.extend_from_slice(&0u32.to_le_bytes());
    bytecode.extend_from_slice(&0u32.to_le_bytes());
    bytecode.extend_from_slice(&0u32.to_le_bytes());
    bytecode.extend_from_slice(&ivm::encoding::wide::encode_halt().to_le_bytes());

    iroha_data_model::transaction::Executable::IvmProved(iroha_data_model::transaction::IvmProved {
        bytecode: iroha_data_model::transaction::IvmBytecode::from_compiled(bytecode),
        overlay: overlay.into(),
        events_commitment: Hash::new(b"events"),
        gas_policy_commitment: Hash::new(b"gas-policy"),
    })
}

fn sample_contract_address(
    authority: &AccountId,
    nonce: u64,
    dataspace: DataSpaceId,
) -> ContractAddress {
    ContractAddress::derive(0, authority, nonce, dataspace).expect("contract address")
}

fn sample_smart_contract_code_registration() -> InstructionBox {
    let code = vec![0xCA, 0xFE, 0xBA, 0xBE];
    InstructionBox::from(RegisterSmartContractBytes {
        code_hash: Hash::new(&code),
        code,
    })
}

fn sample_contract_activation(authority: &AccountId, dataspace: DataSpaceId) -> InstructionBox {
    InstructionBox::from(
        iroha_data_model::isi::smart_contract_code::ActivateContractInstance {
            contract_address: sample_contract_address(authority, 0, dataspace),
            code_hash: Hash::new(b"contract-code"),
        },
    )
}

fn sample_contract_invocation(
    authority: &AccountId,
    dataspace: DataSpaceId,
    nonce: u64,
) -> iroha_data_model::transaction::executable::ContractInvocation {
    iroha_data_model::transaction::executable::ContractInvocation {
        contract_address: sample_contract_address(authority, nonce, dataspace),
        expected_code_hash: Hash::new(format!("router-contract-{nonce}").as_bytes()),
        entrypoint: "transfer".to_owned(),
        arguments: None,
    }
}

fn sample_trigger_registration(
    authority: &AccountId,
    name: &str,
    executable: Executable,
) -> InstructionBox {
    let trigger_id: iroha_data_model::trigger::TriggerId = name.parse().expect("trigger id");
    let action = iroha_data_model::trigger::action::Action::new(
        executable,
        iroha_data_model::trigger::action::Repeats::Exactly(1),
        authority.clone(),
        iroha_data_model::events::execute_trigger::ExecuteTriggerEventFilter::new()
            .for_trigger(trigger_id.clone()),
    );
    InstructionBox::from(Register::trigger(Trigger::new(trigger_id, action)))
}

fn sample_contract_trigger_registration(
    authority: &AccountId,
    name: &str,
    dataspace: DataSpaceId,
    nonce: u64,
) -> InstructionBox {
    sample_trigger_registration(
        authority,
        name,
        Executable::ContractCall(sample_contract_invocation(authority, dataspace, nonce)),
    )
}

fn three_dataspace_contract_router() -> (
    LaneRoutingPolicy,
    DataSpaceCatalog,
    LaneCatalog,
    ConfigLaneRouter,
) {
    let policy = universal_lane_policy(LaneId::SINGLE, Vec::new());
    let catalog = dataspace_catalog(&[
        (DataSpaceId::new(7), "signer"),
        (DataSpaceId::new(8), "multisig"),
        (DataSpaceId::new(9), "contract"),
    ]);
    let lane_catalog = catalog_with_lane_dataspaces(&[
        (LaneId::SINGLE, DataSpaceId::UNIVERSAL),
        (LaneId::new(2), DataSpaceId::new(7)),
        (LaneId::new(3), DataSpaceId::new(8)),
        (LaneId::new(4), DataSpaceId::new(9)),
    ]);
    let router = ConfigLaneRouter::new(policy.clone(), catalog.clone(), lane_catalog.clone());
    (policy, catalog, lane_catalog, router)
}

fn account_scope_entry(
    dataspace: DataSpaceId,
) -> crate::nexus::space_directory::AccountScopeDirectoryEntry {
    let mut entry = crate::nexus::space_directory::AccountScopeDirectoryEntry::default();
    entry.ensure_dataspace(dataspace);
    entry
}

fn catalog_with_lane_dataspaces(entries: &[(LaneId, DataSpaceId)]) -> LaneCatalog {
    let max_lane = entries
        .iter()
        .map(|(lane, _)| lane.as_u32())
        .max()
        .unwrap_or(0);
    let lane_count =
        std::num::NonZeroU32::new(max_lane + 1).expect("catalog requires nonzero lanes");
    let lanes = entries
        .iter()
        .map(|(lane_id, dataspace_id)| LaneConfig {
            id: *lane_id,
            dataspace_id: *dataspace_id,
            alias: format!("lane-{}", lane_id.as_u32()),
            ..LaneConfig::default()
        })
        .collect();
    LaneCatalog::new(lane_count, lanes).expect("valid lane catalog")
}

fn lane_catalog_from_configs(lanes: Vec<LaneConfig>) -> LaneCatalog {
    let max_lane = lanes.iter().map(|lane| lane.id.as_u32()).max().unwrap_or(0);
    let lane_count =
        std::num::NonZeroU32::new(max_lane + 1).expect("catalog requires nonzero lanes");
    LaneCatalog::new(lane_count, lanes).expect("valid lane catalog")
}

fn nexus_with_routing(
    routing_policy: LaneRoutingPolicy,
    lane_catalog: LaneCatalog,
    dataspace_catalog: DataSpaceCatalog,
) -> Nexus {
    let lane_config = iroha_config::parameters::actual::LaneConfig::from_catalog(&lane_catalog);
    Nexus {
        enabled: true,
        routing_policy,
        lane_catalog,
        lane_config,
        dataspace_catalog,
        ..Nexus::default()
    }
}

fn default_lane_config() -> LaneConfig {
    LaneConfig::default()
}

fn autoscale_elastic_lane_config(
    lane_id: LaneId,
    dataspace_id: DataSpaceId,
    created_height: u64,
) -> LaneConfig {
    let mut metadata = BTreeMap::new();
    metadata.insert(AUTOSCALE_META_MANAGED.to_string(), "true".to_string());
    metadata.insert(
        AUTOSCALE_META_CREATED_HEIGHT.to_string(),
        created_height.to_string(),
    );
    let mut lane = LaneConfig {
        id: lane_id,
        dataspace_id,
        alias: format!("elastic-lane-{}", lane_id.as_u32()),
        metadata,
        ..LaneConfig::default()
    };
    crate::state::attach_synthetic_autoscale_committee_for_test(&mut lane);
    lane
}

fn role_registration_instruction(authority: &AccountId, name: &str) -> InstructionBox {
    let role_id = iroha_data_model::role::RoleId {
        name: name.parse().expect("valid role name"),
    };
    InstructionBox::from(Register::role(iroha_data_model::role::Role::new(
        role_id,
        authority.clone(),
    )))
}

fn domain_reg(name: &str, scope: &str, error: &str) -> InstructionBox {
    InstructionBox::from(Register::domain(Domain::new(
        DomainId::try_new(name, scope).expect(error),
    )))
}

fn settlement_asset_definition(scope: &str, name: &str) -> AssetDefinitionId {
    AssetDefinitionId::new(
        DomainId::try_new("settlement", scope).expect("domain id"),
        name.parse().expect("asset definition name"),
    )
}

fn role_registration_transaction(
    authority: &AccountId,
    signer: &iroha_crypto::PrivateKey,
    name: &str,
) -> AcceptedTransaction<'static> {
    sample_transaction(
        authority,
        signer,
        vec![role_registration_instruction(authority, name)],
    )
}

fn universal_lane_policy(default_lane: LaneId, rules: Vec<LaneRoutingRule>) -> LaneRoutingPolicy {
    LaneRoutingPolicy {
        default_lane,
        default_dataspace: DataSpaceId::UNIVERSAL,
        rules,
    }
}

fn universal_single_rule_policy(
    default_lane: LaneId,
    lane: LaneId,
    dataspace: Option<DataSpaceId>,
    account: Option<String>,
    instruction: Option<String>,
) -> LaneRoutingPolicy {
    universal_lane_policy(
        default_lane,
        vec![LaneRoutingRule {
            lane,
            dataspace,
            matcher: LaneRoutingMatcher {
                account,
                instruction,
                description: None,
            },
        }],
    )
}

fn default_elastic_lane_catalog(elastic_lane: LaneId) -> LaneCatalog {
    lane_catalog_from_configs(vec![
        default_lane_config(),
        autoscale_elastic_lane_config(elastic_lane, DataSpaceId::UNIVERSAL, 7),
    ])
}

fn universal_router_state(
    policy: LaneRoutingPolicy,
    lane_catalog: LaneCatalog,
) -> (ConfigLaneRouter, crate::state::State) {
    let router = ConfigLaneRouter::new(policy, DataSpaceCatalog::default(), lane_catalog);
    let state = blank_state();
    install_router_nexus(&state, &router);
    (router, state)
}

fn universal_autoscale_router_state(
    default_lane: LaneId,
    elastic_lane: LaneId,
    enabled: bool,
    min_lanes: u32,
    max_lanes: u32,
) -> (LaneRoutingPolicy, ConfigLaneRouter, crate::state::State) {
    let policy = universal_lane_policy(default_lane, Vec::new());
    let (router, state) =
        universal_router_state(policy.clone(), default_elastic_lane_catalog(elastic_lane));
    set_nexus_autoscale_range(&state, enabled, min_lanes, max_lanes);
    (policy, router, state)
}

fn assert_default_role_routes(
    router: &ConfigLaneRouter,
    state: &crate::state::State,
    authority: &AccountId,
    signer: &iroha_crypto::PrivateKey,
    prefix: &str,
    expected: RoutingDecision,
    route_message: &str,
    plan_message: &str,
    check_infallible_routes: bool,
    plan_with_state: bool,
    expected_message: Option<&str>,
) {
    for idx in 0..64 {
        let tx = role_registration_transaction(authority, signer, &format!("{prefix}{idx}"));
        let with_view = router
            .try_route_with_view(&tx, &state.view())
            .expect(route_message);
        if let Some(message) = expected_message {
            assert_eq!(with_view, expected, "{message}");
        } else {
            assert_eq!(with_view, expected);
        }
        if check_infallible_routes {
            assert_eq!(router.route_with_view(&tx, &state.view()), with_view);
            assert_eq!(router.route_with_state(&tx, state), with_view);
        }
        let plan = if plan_with_state {
            router
                .try_route_plan_with_state(&tx, state)
                .expect(plan_message)
        } else {
            router
                .try_route_plan_with_view(&tx, &state.view())
                .expect(plan_message)
        };
        assert_eq!(plan, RoutingPlan::single(with_view));
    }
}

fn assert_state_and_world_route(
    router: &ConfigLaneRouter,
    tx: &AcceptedTransaction<'_>,
    state: &crate::state::State,
    expected: RoutingDecision,
    state_message: &str,
    world_message: &str,
) {
    let state_view = state.view();
    assert_eq!(
        router
            .try_route_with_view(tx, &state_view)
            .expect(state_message),
        expected
    );
    assert_eq!(
        evaluate_policy_with_catalog_and_world(
            router.policy.as_ref(),
            router.lane_catalog.as_ref(),
            router.dataspace_catalog.as_ref(),
            tx,
            state_view.world(),
        )
        .expect(world_message),
        expected
    );
}

fn conflicting_target_error(
    first_dataspace_id: DataSpaceId,
    second_dataspace_id: DataSpaceId,
) -> RoutingResolveError {
    RoutingResolveError::ConflictingTransactionDataspaceTargets {
        first_dataspace_id,
        second_dataspace_id,
    }
}

fn autoscale_default_error(lane_id: LaneId) -> RoutingResolveError {
    RoutingResolveError::AutoscaleOwnedDefaultLane { lane_id }
}

fn autoscale_rule_error(lane_id: LaneId) -> RoutingResolveError {
    RoutingResolveError::AutoscaleOwnedRuleLane { lane_id }
}

enum RouteResolutionFailure {
    LaneDataspaceMismatch,
    UnknownLane,
    MissingDefaultLane,
    MissingDefaultDataspace,
}

fn assert_route_resolution_failure(scenario: RouteResolutionFailure) {
    let (alice_id, alice_keypair) = gen_account_in("wonderland");
    let (policy, catalog, lane_catalog, domain_name, install_nexus, error_message) = match &scenario
    {
        RouteResolutionFailure::LaneDataspaceMismatch => (
            universal_single_rule_policy(
                LaneId::SINGLE,
                LaneId::new(4),
                Some(DataSpaceId::new(9)),
                Some(alice_id.to_string()),
                None,
            ),
            dataspace_catalog(&[
                (DataSpaceId::new(7), "beta"),
                (DataSpaceId::new(9), "gamma"),
            ]),
            catalog_with_lane_dataspaces(&[
                (LaneId::SINGLE, DataSpaceId::UNIVERSAL),
                (LaneId::new(4), DataSpaceId::new(7)),
            ]),
            "override",
            true,
            "mismatched lane/dataspace must be rejected",
        ),
        RouteResolutionFailure::UnknownLane => (
            universal_single_rule_policy(
                LaneId::SINGLE,
                LaneId::new(9),
                Some(DataSpaceId::new(7)),
                Some(alice_id.to_string()),
                None,
            ),
            dataspace_catalog(&[(DataSpaceId::new(7), "alpha")]),
            catalog_with_lane_dataspaces(&[(LaneId::SINGLE, DataSpaceId::UNIVERSAL)]),
            "fallback",
            true,
            "unknown lane must be rejected",
        ),
        RouteResolutionFailure::MissingDefaultLane => (
            universal_single_rule_policy(
                LaneId::new(9),
                LaneId::new(11),
                None,
                Some(alice_id.to_string()),
                None,
            ),
            dataspace_catalog(&[
                (DataSpaceId::new(7), "alpha"),
                (DataSpaceId::new(9), "beta"),
            ]),
            catalog_with_lane_dataspaces(&[
                (LaneId::new(2), DataSpaceId::new(7)),
                (LaneId::new(4), DataSpaceId::new(9)),
            ]),
            "fallback",
            true,
            "missing default lane must be rejected",
        ),
        RouteResolutionFailure::MissingDefaultDataspace => (
            LaneRoutingPolicy {
                default_lane: LaneId::SINGLE,
                default_dataspace: DataSpaceId::new(11),
                rules: vec![LaneRoutingRule {
                    lane: LaneId::SINGLE,
                    dataspace: None,
                    matcher: LaneRoutingMatcher {
                        account: Some(alice_id.to_string()),
                        instruction: None,
                        description: None,
                    },
                }],
            },
            DataSpaceCatalog::new(vec![iroha_data_model::nexus::DataSpaceMetadata {
                id: DataSpaceId::new(7),
                alias: "alpha".to_string(),
                description: None,
                fault_tolerance: 1,
            }])
            .expect("valid dataspace catalog"),
            catalog_with_lane_dataspaces(&[(LaneId::SINGLE, DataSpaceId::new(9))]),
            "fallback",
            false,
            "missing default dataspace must be rejected",
        ),
    };
    let router = ConfigLaneRouter::new(policy, catalog.clone(), lane_catalog.clone());
    let state = install_nexus.then(|| {
        let state = blank_state();
        install_router_nexus(&state, &router);
        state
    });
    let tx = sample_transaction(
        &alice_id,
        alice_keypair.private_key(),
        vec![domain_reg(domain_name, "universal", "domain")],
    );
    let decision = if let Some(state) = &state {
        router.route_with_view(&tx, &state.view())
    } else {
        router.route_with_view(&tx, &blank_state().view())
    };
    match &scenario {
        RouteResolutionFailure::MissingDefaultDataspace => {
            assert_eq!(decision.lane_id, LaneId::SINGLE);
            assert_eq!(decision.dataspace_id, DataSpaceId::UNIVERSAL);
        }
        _ => assert_eq!(
            decision,
            RoutingDecision::new(LaneId::SINGLE, DataSpaceId::UNIVERSAL)
        ),
    }

    let error = evaluate_policy_with_catalog(router.policy.as_ref(), &lane_catalog, &catalog, &tx)
        .expect_err(error_message);
    match scenario {
        RouteResolutionFailure::LaneDataspaceMismatch => assert!(matches!(
            error,
            RoutingResolveError::LaneDataspaceMismatch { .. }
        )),
        RouteResolutionFailure::UnknownLane | RouteResolutionFailure::MissingDefaultLane => {
            assert!(matches!(error, RoutingResolveError::UnknownLane { .. }));
        }
        RouteResolutionFailure::MissingDefaultDataspace => {
            assert!(matches!(
                error,
                RoutingResolveError::UnknownDataspace { .. }
            ));
        }
    }
}

enum SettlementRouteScenario {
    CommonDvp,
    CrossDvp,
    CrossPvp,
}

fn assert_settlement_route(scenario: SettlementRouteScenario) {
    let (alice_id, alice_keypair) = gen_account_in("wonderland");
    let (bob_id, _) = gen_account_in("wonderland");
    let (first_scope, first_name, second_scope, second_name, id, first_alias, second_alias) =
        match &scenario {
            SettlementRouteScenario::CommonDvp => (
                "universal",
                "bond",
                "universal",
                "cash",
                "commonroute",
                "restricted",
                None,
            ),
            SettlementRouteScenario::CrossDvp => (
                "delivery",
                "bond",
                "payment",
                "cash",
                "crossroute",
                "delivery",
                Some("payment"),
            ),
            SettlementRouteScenario::CrossPvp => (
                "primary",
                "usd",
                "counter",
                "eur",
                "pvpcrossroute",
                "primary",
                Some("counter"),
            ),
        };
    let (policy, catalog, lane_catalog) = if let Some(second_alias) = second_alias {
        (
            LaneRoutingPolicy {
                default_lane: LaneId::new(1),
                default_dataspace: DataSpaceId::new(7),
                rules: vec![LaneRoutingRule {
                    lane: LaneId::new(1),
                    dataspace: Some(DataSpaceId::new(7)),
                    matcher: LaneRoutingMatcher {
                        account: Some(alice_id.to_string()),
                        instruction: None,
                        description: None,
                    },
                }],
            },
            dataspace_catalog(&[
                (DataSpaceId::new(7), first_alias),
                (DataSpaceId::new(9), second_alias),
            ]),
            catalog_with_lane_dataspaces(&[
                (LaneId::SINGLE, DataSpaceId::UNIVERSAL),
                (LaneId::new(1), DataSpaceId::new(7)),
                (LaneId::new(2), DataSpaceId::new(9)),
            ]),
        )
    } else {
        (
            universal_single_rule_policy(
                LaneId::SINGLE,
                LaneId::new(1),
                Some(DataSpaceId::new(7)),
                Some(alice_id.to_string()),
                None,
            ),
            dataspace_catalog(&[(DataSpaceId::new(7), first_alias)]),
            catalog_with_lane_dataspaces(&[
                (LaneId::SINGLE, DataSpaceId::UNIVERSAL),
                (LaneId::new(1), DataSpaceId::new(7)),
            ]),
        )
    };
    let router = ConfigLaneRouter::new(policy, catalog, lane_catalog);
    let first_definition = settlement_asset_definition(first_scope, first_name);
    let second_definition = settlement_asset_definition(second_scope, second_name);
    let settlement_id = id.parse().expect("settlement id");
    let first_leg = SettlementLeg::new(first_definition, 1_u32, alice_id.clone(), bob_id.clone());
    let second_leg = SettlementLeg::new(second_definition, 1_u32, bob_id, alice_id.clone());
    let plan = SettlementPlan::new(
        SettlementExecutionOrder::DeliveryThenPayment,
        SettlementAtomicity::AllOrNothing,
    );
    let instruction = match scenario {
        SettlementRouteScenario::CommonDvp | SettlementRouteScenario::CrossDvp => {
            InstructionBox::from(DvpIsi::new(settlement_id, first_leg, second_leg, plan))
        }
        SettlementRouteScenario::CrossPvp => {
            InstructionBox::from(PvpIsi::new(settlement_id, first_leg, second_leg, plan))
        }
    };
    let tx = sample_transaction(&alice_id, alice_keypair.private_key(), vec![instruction]);

    assert_eq!(
        router.try_route(&tx).expect("settlement route"),
        RoutingDecision::new(LaneId::SINGLE, DataSpaceId::UNIVERSAL)
    );
}

fn catalog_with_lanes(lanes: &[LaneId]) -> LaneCatalog {
    let entries: Vec<(LaneId, DataSpaceId)> = lanes
        .iter()
        .map(|lane_id| (*lane_id, DataSpaceId::UNIVERSAL))
        .collect();
    catalog_with_lane_dataspaces(&entries)
}

fn state_from_world(world: crate::state::World) -> crate::state::State {
    let kura = crate::kura::Kura::blank_kura_for_testing();
    let query = crate::query::store::LiveQueryStore::start_test();
    #[cfg(feature = "telemetry")]
    let telemetry = crate::telemetry::StateTelemetry::default();
    #[cfg(feature = "telemetry")]
    return crate::state::State::with_telemetry(world, kura, query, telemetry);
    #[cfg(not(feature = "telemetry"))]
    crate::state::State::new(world, kura, query)
}

fn blank_state() -> crate::state::State {
    state_from_world(crate::state::World::default())
}

fn seed_committed_height_for_router_test(state: &crate::state::State, height: u64) {
    let mut block_hashes = state.block_hashes.block();
    for idx in 0..height {
        block_hashes.push_for_tests(
            iroha_crypto::HashOf::<iroha_data_model::block::BlockHeader>::from_untyped_unchecked(
                Hash::new(idx.to_le_bytes()),
            ),
        );
    }
    block_hashes.commit_for_tests();
}

fn install_router_nexus(state: &crate::state::State, router: &ConfigLaneRouter) {
    let mut nexus = state.nexus.write();
    nexus.enabled = true;
    nexus.routing_policy = router.policy.as_ref().clone();
    nexus.dataspace_catalog = router.dataspace_catalog.as_ref().clone();
    nexus.lane_catalog = router.lane_catalog.as_ref().clone();
}

fn set_nexus_autoscale_range(
    state: &crate::state::State,
    enabled: bool,
    min_lanes: u32,
    max_lanes: u32,
) {
    let mut nexus = state.nexus.write();
    nexus.autoscale.enabled = enabled;
    nexus.autoscale.min_lanes =
        std::num::NonZeroU32::new(min_lanes).expect("autoscale test min_lanes must be nonzero");
    nexus.autoscale.max_lanes =
        std::num::NonZeroU32::new(max_lanes).expect("autoscale test max_lanes must be nonzero");
}

fn dataspace_catalog(entries: &[(DataSpaceId, &str)]) -> DataSpaceCatalog {
    let mut metadata = vec![iroha_data_model::nexus::DataSpaceMetadata::default()];
    metadata.extend(
        entries
            .iter()
            .map(|(id, alias)| iroha_data_model::nexus::DataSpaceMetadata {
                id: *id,
                alias: (*alias).to_string(),
                description: None,
                fault_tolerance: 1,
            }),
    );
    DataSpaceCatalog::new(metadata).expect("valid dataspace catalog")
}

fn world_with_dynamic_dataspace_until(
    alias: &str,
    owner: &AccountId,
    expires_at_ms: u64,
) -> crate::state::World {
    let selector = crate::sns::selector_for_dataspace_alias(alias).expect("selector");
    let address = AccountAddress::from_account_id(owner).expect("account address");
    let record = NameRecordV1::new(
        selector.clone(),
        owner.clone(),
        vec![NameControllerV1::account(&address)],
        0,
        0,
        expires_at_ms,
        expires_at_ms.saturating_add(100),
        expires_at_ms.saturating_add(200),
        Metadata::default(),
    );
    let mut world = crate::state::World::default();
    world
        .smart_contract_state_mut_for_testing()
        .insert(crate::sns::record_storage_key(&selector), record.encode());
    world
}

fn world_with_dynamic_dataspace(alias: &str, owner: &AccountId) -> crate::state::World {
    world_with_dynamic_dataspace_until(alias, owner, u64::MAX)
}

fn account_alias(literal: &str, catalog: &DataSpaceCatalog) -> AccountAlias {
    AccountAlias::from_literal(literal, catalog).expect("valid account alias")
}

fn state_with_account_aliases(
    accounts: &[(AccountId, AccountAlias)],
    dataspace_catalog: DataSpaceCatalog,
) -> crate::state::State {
    let mut world = crate::state::World::default();
    for (account_id, alias) in accounts {
        let account = Account::new(account_id.clone())
            .with_label(Some(alias.clone()))
            .build(account_id);
        let (account_id, account_value) = account.into_key_value();
        world.accounts.insert(account_id.clone(), account_value);
        world
            .account_aliases
            .insert(alias.clone(), account_id.clone());
        world
            .account_aliases_by_account
            .insert(account_id.clone(), BTreeSet::from([alias.clone()]));
        world.account_rekey_records.insert(
            alias.clone(),
            iroha_data_model::account::rekey::AccountRekeyRecord::new(
                alias.clone(),
                account_id.clone(),
            ),
        );

        let selector = crate::sns::selector_for_account_alias(alias, &dataspace_catalog)
            .expect("fixture account alias selector");
        let address = AccountAddress::from_account_id(&account_id)
            .expect("fixture account address must be canonical");
        let record = NameRecordV1::new(
            selector.clone(),
            account_id.clone(),
            vec![NameControllerV1::account(&address)],
            0,
            0,
            u64::MAX,
            u64::MAX,
            u64::MAX,
            Metadata::default(),
        );
        world
            .smart_contract_state_mut_for_testing()
            .insert(crate::sns::record_storage_key(&selector), record.encode());
    }
    let kura = crate::kura::Kura::blank_kura_for_testing();
    let query = crate::query::store::LiveQueryStore::start_test();
    #[cfg(feature = "telemetry")]
    let telemetry = crate::telemetry::StateTelemetry::default();
    #[cfg(feature = "telemetry")]
    let state = crate::state::State::with_telemetry(world, kura, query, telemetry);
    #[cfg(not(feature = "telemetry"))]
    let state = crate::state::State::new(world, kura, query);
    state.nexus.write().dataspace_catalog = dataspace_catalog;
    state
}

fn state_with_account_scope_entries(
    accounts: &[(
        AccountId,
        crate::nexus::space_directory::AccountScopeDirectoryEntry,
    )],
    dataspace_catalog: DataSpaceCatalog,
) -> crate::state::State {
    let mut state = blank_state();
    state.nexus.write().dataspace_catalog = dataspace_catalog;
    for (account_id, entry) in accounts {
        let account = Account::new(account_id.clone()).build(account_id);
        let (account_id, account_value) = account.into_key_value();
        state
            .world
            .accounts
            .insert(account_id.clone(), account_value);
        state
            .world
            .account_scope_directory
            .insert(account_id, entry.clone());
    }
    state
}

fn state_with_asset_definitions(
    asset_definitions: Vec<AssetDefinition>,
    dataspace_catalog: DataSpaceCatalog,
    lane_catalog: LaneCatalog,
) -> crate::state::State {
    let mut state = blank_state();
    {
        let mut nexus = state.nexus.write();
        nexus.dataspace_catalog = dataspace_catalog;
        nexus.lane_catalog = lane_catalog;
    }
    for asset_definition in asset_definitions {
        state
            .world
            .asset_definitions
            .insert(asset_definition.id.clone(), asset_definition);
    }
    state
}

fn bind_asset_definition_alias(
    state: &mut crate::state::State,
    asset_definition: &AssetDefinitionId,
    alias: &str,
) {
    let alias: AssetDefinitionAlias = alias.parse().expect("asset alias");
    state
        .world
        .asset_definition_aliases
        .insert(alias.clone(), asset_definition.clone());
    state.world.asset_definition_alias_bindings.insert(
        asset_definition.clone(),
        crate::state::AssetDefinitionAliasBindingRecord {
            alias,
            lease_expiry_ms: None,
            grace_until_ms: None,
            bound_at_ms: 0,
        },
    );
}

fn state_with_global_asset_definition(
    owner: &AccountId,
    asset_definition: &AssetDefinitionId,
    name: &str,
    alias: Option<&str>,
    dataspace_catalog: DataSpaceCatalog,
    lane_catalog: LaneCatalog,
) -> crate::state::State {
    let mut state = state_with_asset_definitions(
        vec![
            AssetDefinition::numeric(asset_definition.clone())
                .with_name(name.to_owned())
                .with_balance_scope_policy(AssetBalancePolicy::Global)
                .build(owner),
        ],
        dataspace_catalog,
        lane_catalog,
    );
    if let Some(alias) = alias {
        bind_asset_definition_alias(&mut state, asset_definition, alias);
    }
    state
}

fn numeric_asset_definition(
    id: AssetDefinitionId,
    name: &str,
    alias: Option<&str>,
    balance_scope_policy: AssetBalancePolicy,
) -> NewAssetDefinition {
    NewAssetDefinition {
        id,
        name: name.to_owned(),
        description: None,
        alias: alias.map(|value| value.parse().expect("asset alias")),
        spec: NumericSpec::integer(),
        mintable: Mintable::Infinitely,
        logo: None,
        metadata: Metadata::default(),
        balance_scope_policy,
        confidential_policy: AssetConfidentialPolicy::transparent(),
    }
}

fn test_asset_definition_id(
    domain_name: &str,
    domain_scope: &str,
    asset_name: &str,
) -> AssetDefinitionId {
    AssetDefinitionId::new(
        DomainId::try_new(domain_name, domain_scope).expect("asset definition domain"),
        asset_name.parse().expect("asset definition name"),
    )
}

fn assert_stored_global_asset_alias_route(
    instruction: fn(AssetDefinitionId, AccountId) -> InstructionBox,
) {
    let (authority, authority_keypair) = gen_account_in("wonderland");
    let (permission_holder, _) = gen_account_in("wonderland");
    let (dataspace_id, lane_id, dataspace_catalog, lane_catalog, router) =
        default_single_dataspace_router_fixture("paynet");
    let asset_definition = test_asset_definition_id("cash", "universal", "pkr");
    let tx = sample_transaction(
        &authority,
        authority_keypair.private_key(),
        vec![instruction(asset_definition.clone(), permission_holder)],
    );
    let state = state_with_global_asset_definition(
        &authority,
        &asset_definition,
        "pkr",
        Some("pkr#paynet"),
        dataspace_catalog,
        lane_catalog,
    );

    assert_eq!(
        router
            .try_route_without_state(&tx)
            .expect("global asset alias lookup should defer to state"),
        None
    );
    assert_eq!(
        router
            .try_route_with_view(&tx, &state.view())
            .expect("stored global asset alias route must resolve with state"),
        RoutingDecision::new(lane_id, dataspace_id)
    );
}

fn add_unlabeled_account_with_alias(
    state: &mut crate::state::State,
    account_id: &AccountId,
    alias: AccountAlias,
) {
    let account = Account::new(account_id.clone()).build(account_id);
    let (account_id, account_value) = account.into_key_value();
    state
        .world
        .accounts
        .insert(account_id.clone(), account_value);
    state
        .world
        .account_aliases
        .insert(alias.clone(), account_id.clone());
    state
        .world
        .account_aliases_by_account
        .insert(account_id, BTreeSet::from([alias]));
}

fn scope_account_to_dataspace(
    state: &mut crate::state::State,
    account_id: &AccountId,
    dataspace_id: DataSpaceId,
) {
    let mut scope_entry = crate::nexus::space_directory::AccountScopeDirectoryEntry::default();
    scope_entry.ensure_dataspace(dataspace_id);
    state
        .world
        .account_scope_directory
        .insert(account_id.clone(), scope_entry);
}

fn dummy_zk_proof_attachment() -> ProofAttachment {
    ProofAttachment::new_ref(
        "halo2/ipa".into(),
        ProofBox::new("halo2/ipa".into(), vec![0xCA, 0xFE]),
        VerifyingKeyId::new("halo2/ipa", "router-zk-route-fixture"),
    )
}

fn attach_valid_drain_state(lane: &mut LaneConfig, close_global_height: u64) {
    let keypair = KeyPair::try_from_seed(
        b"queue-router-drain-validator".to_vec(),
        Algorithm::BlsNormal,
    )
    .expect("derive queue-router drain validator");
    let validator_set = vec![PeerId::new(keypair.public_key().clone())];
    let state = LaneDrainStateV1 {
        version: 1,
        intent: LaneDrainIntentV1 {
            version: 1,
            chain_id_digest: Hash::new(b"queue-router-drain-chain"),
            lane_id: lane.id,
            dataspace_id: lane.dataspace_id,
            lane_incarnation: Hash::new(b"queue-router-drain-incarnation"),
            close_global_height,
            initial_frontier: iroha_data_model::merge::LaneDrainFrontierV1::ordinary(
                lane.id,
                lane.dataspace_id,
                Hash::new(b"queue-router-drain-incarnation"),
                0,
                None,
            ),
            validator_set_hash_version: iroha_data_model::consensus::VALIDATOR_SET_HASH_VERSION_V1,
            validator_set_hash: HashOf::new(&validator_set),
            validator_set,
            validator_count: 1,
            min_quorum: 1,
        },
        commitment: None,
    };
    lane.metadata.insert(
        AUTOSCALE_META_DRAIN_STATE.to_owned(),
        hex::encode(norito::to_bytes(&state).expect("encode valid drain state")),
    );
}

#[test]
fn applies_account_and_instruction_rules() {
    let (alice_id, alice_keypair) = gen_account_in("wonderland");
    let (_bob_id, _) = gen_account_in("wonderland");

    let policy = universal_lane_policy(
        LaneId::new(0),
        vec![
            LaneRoutingRule {
                lane: LaneId::new(1),
                dataspace: None,
                matcher: LaneRoutingMatcher {
                    account: Some(alice_id.to_string()),
                    instruction: Some("Mint".into()),
                    description: None,
                },
            },
            LaneRoutingRule {
                lane: LaneId::new(2),
                dataspace: None,
                matcher: LaneRoutingMatcher {
                    account: Some("sorauﾛ1NｲﾘｳdPBeｼRoｸQ2ﾔgｼQqeｶﾍｽﾁhRW2ｺｿZ9ﾕｦUﾅRX5NJYH53".into()),
                    instruction: None,
                    description: None,
                },
            },
        ],
    );
    let lane_catalog = catalog_with_lanes(&[LaneId::SINGLE, LaneId::new(1), LaneId::new(2)]);
    let router = ConfigLaneRouter::new(policy, DataSpaceCatalog::default(), lane_catalog);

    let asset_definition: AssetDefinitionId = iroha_data_model::asset::AssetDefinitionId::new(
        DomainId::try_new("wonderland", "universal").unwrap(),
        "xor".parse().unwrap(),
    );
    let asset_id = AssetId::of(asset_definition.clone(), alice_id.clone());
    let mint = Mint::asset_quantity(1u32, asset_id);
    let register = Register::asset_definition(
        AssetDefinition::numeric(asset_definition.clone())
            .with_name(asset_definition.name().to_string()),
    );

    let tx = sample_transaction(
        &alice_id,
        alice_keypair.private_key(),
        vec![InstructionBox::from(mint), InstructionBox::from(register)],
    );

    let state = blank_state();
    install_router_nexus(&state, &router);
    let decision = router.route_with_view(&tx, &state.view());
    assert_eq!(decision.lane_id.as_u32(), 1);
    assert_eq!(decision.dataspace_id, DataSpaceId::UNIVERSAL);

    // Non-matching instruction should fall back to default lane.
    let tx = sample_transaction(
        &alice_id,
        alice_keypair.private_key(),
        vec![domain_reg("fallback", "universal", "domain")],
    );
    let decision = router.route_with_view(&tx, &state.view());
    assert_eq!(decision.lane_id.as_u32(), 0);
}

#[test]
fn single_lane_router_supports_state_free_routing() {
    let (alice_id, alice_keypair) = gen_account_in("wonderland");
    let tx = sample_transaction(
        &alice_id,
        alice_keypair.private_key(),
        vec![domain_reg("single", "universal", "domain")],
    );
    let state = blank_state();
    let router = SingleLaneRouter::new();
    let with_view = router.route_with_view(&tx, &state.view());
    let without_view = router.route_without_state(&tx);
    assert_eq!(without_view, Some(with_view));
}

#[test]
fn config_lane_router_state_free_path_matches_view_path() {
    let (alice_id, alice_keypair) = gen_account_in("wonderland");
    let policy = universal_single_rule_policy(
        LaneId::SINGLE,
        LaneId::new(3),
        Some(DataSpaceId::new(7)),
        Some(alice_id.to_string()),
        Some("register::role".to_string()),
    );
    let lane_catalog = catalog_with_lane_dataspaces(&[
        (LaneId::SINGLE, DataSpaceId::UNIVERSAL),
        (LaneId::new(3), DataSpaceId::new(7)),
    ]);
    let dataspace_catalog = DataSpaceCatalog::new(vec![
        iroha_data_model::nexus::DataSpaceMetadata::default(),
        iroha_data_model::nexus::DataSpaceMetadata {
            id: DataSpaceId::new(7),
            alias: "alpha".to_string(),
            description: None,
            fault_tolerance: 1,
        },
    ])
    .expect("valid dataspace catalog");
    let router = ConfigLaneRouter::new(policy, dataspace_catalog, lane_catalog);
    let tx = sample_transaction(
        &alice_id,
        alice_keypair.private_key(),
        vec![role_registration_instruction(&alice_id, "statefree")],
    );
    let state = blank_state();
    install_router_nexus(&state, &router);
    let with_view = router.route_with_view(&tx, &state.view());
    let without_view = router.route_without_state(&tx);
    assert_eq!(without_view, Some(with_view));
}

#[test]
fn default_route_elastic_candidates_require_autoscale_metadata() {
    let policy = universal_lane_policy(LaneId::SINGLE, Vec::new());

    let valid = autoscale_elastic_lane_config(LaneId::new(1), DataSpaceId::UNIVERSAL, 7);
    let mut bad_alias = autoscale_elastic_lane_config(LaneId::new(2), DataSpaceId::UNIVERSAL, 7);
    bad_alias.alias = "lane-2".to_string();
    let mut missing_height =
        autoscale_elastic_lane_config(LaneId::new(3), DataSpaceId::UNIVERSAL, 7);
    missing_height
        .metadata
        .remove(AUTOSCALE_META_CREATED_HEIGHT);
    let mut zero_height = autoscale_elastic_lane_config(LaneId::new(4), DataSpaceId::UNIVERSAL, 7);
    zero_height
        .metadata
        .insert(AUTOSCALE_META_CREATED_HEIGHT.to_string(), "0".to_string());
    let mut malformed_height =
        autoscale_elastic_lane_config(LaneId::new(5), DataSpaceId::UNIVERSAL, 7);
    malformed_height.metadata.insert(
        AUTOSCALE_META_CREATED_HEIGHT.to_string(),
        "later".to_string(),
    );
    let other_dataspace = autoscale_elastic_lane_config(LaneId::new(6), DataSpaceId::new(9), 7);
    let mut false_managed =
        autoscale_elastic_lane_config(LaneId::new(7), DataSpaceId::UNIVERSAL, 7);
    false_managed
        .metadata
        .insert(AUTOSCALE_META_MANAGED.to_string(), "TRUE".to_string());
    let mut restricted_lane =
        autoscale_elastic_lane_config(LaneId::new(8), DataSpaceId::UNIVERSAL, 7);
    restricted_lane.visibility = LaneVisibility::Restricted;

    let valid_lane_catalog = lane_catalog_from_configs(vec![default_lane_config(), valid]);

    assert_eq!(
        default_route_elastic_candidates(&policy, &valid_lane_catalog, None),
        vec![LaneId::SINGLE]
    );
    assert_eq!(
        default_route_elastic_candidates(
            &policy,
            &valid_lane_catalog,
            Some(AutoscaleElasticRange {
                min_lanes: 1,
                max_lanes: 9,
                current_height: None,
            }),
        ),
        vec![LaneId::SINGLE, LaneId::new(1)]
    );
    assert_eq!(
        default_route_elastic_candidates(
            &policy,
            &valid_lane_catalog,
            Some(AutoscaleElasticRange {
                min_lanes: 1,
                max_lanes: 9,
                current_height: Some(6),
            }),
        ),
        vec![LaneId::SINGLE],
        "future-created elastic lanes must fail closed until their creation height is committed"
    );
    assert_eq!(
        default_route_elastic_candidates(
            &policy,
            &valid_lane_catalog,
            Some(AutoscaleElasticRange {
                min_lanes: 1,
                max_lanes: 9,
                current_height: Some(7),
            }),
        ),
        vec![LaneId::SINGLE, LaneId::new(1)]
    );

    let corrupted_lane_catalog = lane_catalog_from_configs(vec![
        default_lane_config(),
        autoscale_elastic_lane_config(LaneId::new(1), DataSpaceId::UNIVERSAL, 7),
        bad_alias,
        missing_height,
        zero_height,
        malformed_height,
        other_dataspace,
        false_managed,
        restricted_lane,
    ]);
    assert_eq!(
        default_route_elastic_candidates(
            &policy,
            &corrupted_lane_catalog,
            Some(AutoscaleElasticRange {
                min_lanes: 1,
                max_lanes: 9,
                current_height: None,
            }),
        ),
        vec![LaneId::SINGLE],
        "corrupted lanes inside the active elastic range must fail closed to the base default lane"
    );

    let mismatched_default_catalog = lane_catalog_from_configs(vec![
        LaneConfig {
            dataspace_id: DataSpaceId::new(9),
            ..default_lane_config()
        },
        autoscale_elastic_lane_config(LaneId::new(1), DataSpaceId::UNIVERSAL, 7),
    ]);
    assert!(
        default_route_elastic_candidates(
            &policy,
            &mismatched_default_catalog,
            Some(AutoscaleElasticRange {
                min_lanes: 1,
                max_lanes: 8,
                current_height: None,
            }),
        )
        .is_empty()
    );
}

#[test]
fn default_route_elastic_candidates_reshard_away_after_drain_close() {
    let policy = universal_lane_policy(LaneId::SINGLE, Vec::new());
    let mut draining = autoscale_elastic_lane_config(LaneId::new(1), DataSpaceId::UNIVERSAL, 7);
    attach_valid_drain_state(&mut draining, 10);
    let catalog = lane_catalog_from_configs(vec![default_lane_config(), draining.clone()]);

    assert_eq!(
        default_route_elastic_candidates(
            &policy,
            &catalog,
            Some(AutoscaleElasticRange {
                min_lanes: 1,
                max_lanes: 2,
                current_height: Some(10),
            }),
        ),
        vec![LaneId::SINGLE, LaneId::new(1)],
        "pre-close proposal heights remain valid for delayed work"
    );
    assert_eq!(
        default_route_elastic_candidates(
            &policy,
            &catalog,
            Some(AutoscaleElasticRange {
                min_lanes: 1,
                max_lanes: 2,
                current_height: Some(11),
            }),
        ),
        vec![LaneId::SINGLE],
        "new work must be re-sharded before hashing can select the closed lane"
    );

    draining.metadata.insert(
        AUTOSCALE_META_DRAIN_STATE.to_owned(),
        "not-canonical-hex".to_owned(),
    );
    let malformed = lane_catalog_from_configs(vec![default_lane_config(), draining]);
    assert_eq!(
        default_route_elastic_candidates(
            &policy,
            &malformed,
            Some(AutoscaleElasticRange {
                min_lanes: 1,
                max_lanes: 2,
                current_height: Some(10),
            }),
        ),
        vec![LaneId::SINGLE],
        "malformed drain metadata must fail closed before shard selection"
    );
}

#[test]
fn default_route_elastic_candidates_apply_autoscale_range_when_available() {
    let policy = universal_lane_policy(LaneId::SINGLE, Vec::new());
    let lane_catalog = lane_catalog_from_configs(vec![
        default_lane_config(),
        autoscale_elastic_lane_config(LaneId::new(1), DataSpaceId::UNIVERSAL, 7),
        autoscale_elastic_lane_config(LaneId::new(7), DataSpaceId::UNIVERSAL, 7),
        autoscale_elastic_lane_config(LaneId::new(8), DataSpaceId::UNIVERSAL, 7),
    ]);

    assert_eq!(
        default_route_elastic_candidates(&policy, &lane_catalog, None),
        vec![LaneId::SINGLE]
    );
    assert_eq!(
        default_route_elastic_candidates(
            &policy,
            &lane_catalog,
            Some(AutoscaleElasticRange {
                min_lanes: 1,
                max_lanes: 8,
                current_height: None,
            }),
        ),
        vec![LaneId::SINGLE, LaneId::new(1), LaneId::new(7)]
    );
    assert_eq!(
        default_route_elastic_candidates(
            &policy,
            &lane_catalog,
            Some(AutoscaleElasticRange {
                min_lanes: 2,
                max_lanes: 7,
                current_height: None,
            }),
        ),
        vec![LaneId::SINGLE]
    );
}

#[test]
fn routable_lane_ids_for_nexus_at_height_ignores_unrouted_same_dataspace_sidecar() {
    let policy = universal_lane_policy(LaneId::SINGLE, Vec::new());
    let lane_catalog = lane_catalog_from_configs(vec![
        default_lane_config(),
        LaneConfig {
            id: LaneId::new(1),
            dataspace_id: DataSpaceId::UNIVERSAL,
            alias: "sidecar".to_string(),
            ..LaneConfig::default()
        },
    ]);
    let nexus = nexus_with_routing(policy, lane_catalog, DataSpaceCatalog::default());

    assert_eq!(
        routable_lane_ids_for_nexus_at_height(&nexus, 1),
        BTreeSet::from([LaneId::SINGLE]),
        "active same-dataspace lanes that no policy path can select must not enable lookahead"
    );
}

#[test]
fn routable_lane_ids_for_nexus_at_height_includes_explicit_rule_sidecar() {
    let policy = universal_single_rule_policy(
        LaneId::SINGLE,
        LaneId::new(1),
        Some(DataSpaceId::UNIVERSAL),
        Some("alice".to_string()),
        None,
    );
    let lane_catalog = lane_catalog_from_configs(vec![
        default_lane_config(),
        LaneConfig {
            id: LaneId::new(1),
            dataspace_id: DataSpaceId::UNIVERSAL,
            alias: "sidecar".to_string(),
            ..LaneConfig::default()
        },
    ]);
    let nexus = nexus_with_routing(policy, lane_catalog, DataSpaceCatalog::default());

    assert_eq!(
        routable_lane_ids_for_nexus_at_height(&nexus, 1),
        BTreeSet::from([LaneId::SINGLE, LaneId::new(1)]),
        "explicit rules make an otherwise sidecar lane reachable"
    );
}

#[test]
fn routable_lane_ids_for_nexus_at_height_respects_autoscale_created_height() {
    let policy = universal_lane_policy(LaneId::SINGLE, Vec::new());
    let lane_catalog = default_elastic_lane_catalog(LaneId::new(1));
    let mut nexus = nexus_with_routing(policy, lane_catalog, DataSpaceCatalog::default());
    nexus.autoscale.enabled = true;
    nexus.autoscale.min_lanes = nonzero!(1_u32);
    nexus.autoscale.max_lanes = nonzero!(4_u32);

    assert_eq!(
        routable_lane_ids_for_nexus_at_height(&nexus, 6),
        BTreeSet::from([LaneId::SINGLE]),
        "future-created autoscale lanes must not be policy-reachable yet"
    );
    assert_eq!(
        routable_lane_ids_for_nexus_at_height(&nexus, 7),
        BTreeSet::from([LaneId::SINGLE, LaneId::new(1)]),
        "autoscale lanes become policy-reachable once their creation height is committed"
    );
}

#[test]
fn routable_lane_ids_for_nexus_at_height_rejects_autoscale_owned_default_anchor() {
    let policy = universal_lane_policy(LaneId::new(1), Vec::new());
    let lane_catalog = lane_catalog_from_configs(vec![autoscale_elastic_lane_config(
        LaneId::new(1),
        DataSpaceId::UNIVERSAL,
        1,
    )]);
    let mut nexus = nexus_with_routing(policy, lane_catalog, DataSpaceCatalog::default());
    nexus.autoscale.enabled = true;
    nexus.autoscale.min_lanes = nonzero!(1_u32);
    nexus.autoscale.max_lanes = nonzero!(4_u32);

    assert!(
        routable_lane_ids_for_nexus_at_height(&nexus, 1).is_empty(),
        "an autoscale-owned default anchor must not make corrupted no-target routing reachable"
    );
}

#[test]
fn routable_lane_ids_for_nexus_at_height_rejects_off_default_autoscale_owned_rule_lane() {
    let rule_dataspace = DataSpaceId::new(9);
    let policy = universal_single_rule_policy(
        LaneId::SINGLE,
        LaneId::new(1),
        Some(rule_dataspace),
        Some("alice".to_string()),
        None,
    );
    let lane_catalog = lane_catalog_from_configs(vec![
        default_lane_config(),
        autoscale_elastic_lane_config(LaneId::new(1), rule_dataspace, 1),
    ]);
    let mut nexus = nexus_with_routing(
        policy,
        lane_catalog,
        dataspace_catalog(&[(rule_dataspace, "rule-space")]),
    );
    nexus.autoscale.enabled = true;
    nexus.autoscale.min_lanes = nonzero!(1_u32);
    nexus.autoscale.max_lanes = nonzero!(4_u32);

    assert_eq!(
        routable_lane_ids_for_nexus_at_height(&nexus, 1),
        BTreeSet::from([LaneId::SINGLE]),
        "off-default autoscale-owned explicit rule lanes must not inflate proposal lookahead reachability"
    );
}

#[test]
fn canonical_dataspace_route_ignores_autoscale_owned_lanes() {
    let (alice_id, alice_keypair) = gen_account_in("wonderland");
    let policy = universal_lane_policy(LaneId::new(9), Vec::new());
    let mut malformed_autoscale_claim =
        autoscale_elastic_lane_config(LaneId::new(2), DataSpaceId::UNIVERSAL, 7);
    malformed_autoscale_claim.alias = "lane-2".to_string();
    let lane_catalog = lane_catalog_from_configs(vec![
        autoscale_elastic_lane_config(LaneId::new(1), DataSpaceId::UNIVERSAL, 7),
        malformed_autoscale_claim,
        LaneConfig {
            id: LaneId::new(9),
            dataspace_id: DataSpaceId::UNIVERSAL,
            alias: "base-default".to_string(),
            ..LaneConfig::default()
        },
    ]);
    let dataspace_catalog = DataSpaceCatalog::default();
    let expected = RoutingDecision::new(LaneId::new(9), DataSpaceId::UNIVERSAL);

    assert_eq!(
        canonical_dataspace_route(DataSpaceId::UNIVERSAL, &lane_catalog, &dataspace_catalog)
            .expect("canonical universal route should use the non-autoscale base lane"),
        expected
    );

    let router = ConfigLaneRouter::new(policy.clone(), dataspace_catalog, lane_catalog);
    let state = blank_state();
    install_router_nexus(&state, &router);
    set_nexus_autoscale_range(&state, true, 1, 8);
    let tx = sample_transaction(
        &alice_id,
        alice_keypair.private_key(),
        vec![domain_reg("canonical", "universal", "domain")],
    );

    assert_eq!(
        router
            .try_route(&tx)
            .expect("catalog routing should ignore autoscale-owned canonical lanes"),
        expected
    );
    assert_eq!(
        router
            .try_route_with_view(&tx, &state.view())
            .expect("live routing should ignore autoscale-owned canonical lanes"),
        expected
    );
}

#[test]
fn canonical_dataspace_route_fails_closed_with_only_autoscale_owned_lanes() {
    let mut malformed_autoscale_claim =
        autoscale_elastic_lane_config(LaneId::new(2), DataSpaceId::UNIVERSAL, 7);
    malformed_autoscale_claim
        .metadata
        .insert(AUTOSCALE_META_MANAGED.to_string(), "FALSE".to_string());
    malformed_autoscale_claim.alias = "lane-2".to_string();
    let lane_catalog = lane_catalog_from_configs(vec![
        autoscale_elastic_lane_config(LaneId::new(1), DataSpaceId::UNIVERSAL, 7),
        malformed_autoscale_claim,
    ]);

    assert_eq!(
        canonical_dataspace_route(
            DataSpaceId::UNIVERSAL,
            &lane_catalog,
            &DataSpaceCatalog::default()
        ),
        Err(RoutingResolveError::NoLaneForDataspace {
            dataspace_id: DataSpaceId::UNIVERSAL,
        })
    );
}

#[test]
fn canonical_dataspace_route_fails_closed_with_created_height_only_reserved_lane() {
    let mut marker_only = LaneConfig {
        id: LaneId::SINGLE,
        dataspace_id: DataSpaceId::UNIVERSAL,
        alias: "created-height-only".to_string(),
        ..LaneConfig::default()
    };
    marker_only
        .metadata
        .insert(AUTOSCALE_META_CREATED_HEIGHT.to_string(), "42".to_string());
    let lane_catalog = lane_catalog_from_configs(vec![marker_only]);

    assert_eq!(
        canonical_dataspace_route(
            DataSpaceId::UNIVERSAL,
            &lane_catalog,
            &DataSpaceCatalog::default()
        ),
        Err(RoutingResolveError::NoLaneForDataspace {
            dataspace_id: DataSpaceId::UNIVERSAL,
        })
    );
}

#[test]
fn canonical_dataspace_route_fails_closed_for_every_consensus_autoscale_marker() {
    for marker in [AUTOSCALE_META_DRAIN_STATE, AUTOSCALE_META_COMMITTEE] {
        let mut marker_only = LaneConfig {
            id: LaneId::SINGLE,
            dataspace_id: DataSpaceId::UNIVERSAL,
            alias: format!("reserved-{marker}"),
            ..LaneConfig::default()
        };
        marker_only
            .metadata
            .insert(marker.to_owned(), "malformed-but-reserved".to_owned());
        let lane_catalog = lane_catalog_from_configs(vec![marker_only]);

        assert_eq!(
            canonical_dataspace_route(
                DataSpaceId::UNIVERSAL,
                &lane_catalog,
                &DataSpaceCatalog::default()
            ),
            Err(RoutingResolveError::NoLaneForDataspace {
                dataspace_id: DataSpaceId::UNIVERSAL,
            }),
            "presence of reserved marker {marker} must never make a lane look operator-owned"
        );
    }
}

#[test]
fn default_route_shards_no_target_traffic_across_autoscaled_lanes() {
    let (alice_id, alice_keypair) = gen_account_in("wonderland");
    let (policy, router, state) =
        universal_autoscale_router_state(LaneId::SINGLE, LaneId::new(1), true, 1, 8);
    seed_committed_height_for_router_test(&state, 7);

    let mut lanes_seen = BTreeSet::new();
    for idx in 0..256 {
        let tx = role_registration_transaction(
            &alice_id,
            alice_keypair.private_key(),
            &format!("elasticroute{idx}"),
        );
        let with_view = router
            .try_route_with_view(&tx, &state.view())
            .expect("default route should resolve with live catalog");
        assert_eq!(router.route_with_view(&tx, &state.view()), with_view);
        assert_eq!(router.route_with_state(&tx, &state), with_view);
        let with_catalog = evaluate_policy_with_catalog(
            &policy,
            router.lane_catalog.as_ref(),
            router.dataspace_catalog.as_ref(),
            &tx,
        )
        .expect("default route should resolve with configured catalog");

        assert_eq!(
            with_catalog,
            RoutingDecision::new(LaneId::SINGLE, DataSpaceId::UNIVERSAL),
            "catalog-only default routing must not shard over autoscale lanes without live state"
        );
        assert_eq!(
            router
                .try_route(&tx)
                .expect("catalog-only route should resolve to base default lane"),
            with_catalog
        );
        assert_eq!(
            router
                .try_route_plan(&tx)
                .expect("catalog-only route plan should resolve to base default lane"),
            RoutingPlan::single(with_catalog)
        );
        assert_eq!(
            router
                .try_route_without_state(&tx)
                .expect("state-free default-route check should be deterministic"),
            None
        );
        assert_eq!(with_view.dataspace_id, DataSpaceId::UNIVERSAL);
        lanes_seen.insert(with_view.lane_id);
        if lanes_seen.len() == 2 {
            break;
        }
    }

    assert_eq!(lanes_seen, BTreeSet::from([LaneId::SINGLE, LaneId::new(1)]));
}

#[test]
fn default_route_shards_no_target_ivm_traffic_with_state_not_state_free_hint() {
    let (alice_id, alice_keypair) = gen_account_in("wonderland");
    let (_, router, state) =
        universal_autoscale_router_state(LaneId::SINGLE, LaneId::new(1), true, 1, 8);
    seed_committed_height_for_router_test(&state, 7);

    let mut lanes_seen = BTreeSet::new();
    for idx in 0..512_u64 {
        let mut metadata = Metadata::default();
        metadata.insert(
            "nonce".parse().expect("metadata key"),
            iroha_primitives::json::Json::new(idx),
        );
        let tx = sample_executable_transaction_with_metadata(
            &alice_id,
            alice_keypair.private_key(),
            sample_proved_executable(Vec::new()),
            metadata,
        );

        assert_eq!(
            router
                .try_route_without_state(&tx)
                .expect("state-free no-target IVM route should be deterministic"),
            None,
            "state-free no-target IVM routing must defer possible autoscale sharding"
        );
        assert_eq!(
            router.route_without_state(&tx),
            None,
            "non-fallible state-free hint must not pin no-target IVM traffic to the base lane"
        );

        let with_view = router
            .try_route_with_view(&tx, &state.view())
            .expect("live no-target IVM route should resolve");
        assert_eq!(router.route_with_state(&tx, &state), with_view);
        lanes_seen.insert(with_view.lane_id);
        if lanes_seen.len() == 2 {
            break;
        }
    }

    assert_eq!(lanes_seen, BTreeSet::from([LaneId::SINGLE, LaneId::new(1)]));
}

#[test]
fn default_route_sharding_fails_closed_for_future_created_elastic_lane() {
    let (alice_id, alice_keypair) = gen_account_in("wonderland");
    let (_, router, state) =
        universal_autoscale_router_state(LaneId::SINGLE, LaneId::new(1), true, 1, 8);
    seed_committed_height_for_router_test(&state, 6);

    for idx in 0..64 {
        let tx = role_registration_transaction(
            &alice_id,
            alice_keypair.private_key(),
            &format!("futureelasticroute{idx}"),
        );
        let with_view = router
            .try_route_with_view(&tx, &state.view())
            .expect("future-created elastic lane should fail closed to the default route");
        assert_eq!(
            with_view,
            RoutingDecision::new(LaneId::SINGLE, DataSpaceId::UNIVERSAL),
            "future-created elastic lanes must not receive default-route traffic"
        );
        assert_eq!(router.route_with_state(&tx, &state), with_view);
        assert_eq!(
            router
                .try_route_plan_with_view(&tx, &state.view())
                .expect("future-created elastic lane plan should resolve to the default route"),
            RoutingPlan::single(with_view),
            "future-created elastic lanes must not appear in default-route plans"
        );
    }
}

#[test]
fn nexus_world_routing_at_block_height_excludes_future_created_elastic_lane() {
    let (alice_id, alice_keypair) = gen_account_in("wonderland");
    let mut nexus = iroha_config::parameters::actual::Nexus {
        enabled: true,
        ..Default::default()
    };
    nexus.autoscale.enabled = true;
    nexus.autoscale.min_lanes = nonzero!(1_u32);
    nexus.autoscale.max_lanes = nonzero!(8_u32);
    nexus.lane_catalog = lane_catalog_from_configs(vec![
        default_lane_config(),
        autoscale_elastic_lane_config(LaneId::new(1), DataSpaceId::UNIVERSAL, 7),
    ]);
    nexus.lane_config =
        iroha_config::parameters::actual::LaneConfig::from_catalog(&nexus.lane_catalog);
    let state = blank_state();

    let mut saw_active_elastic = false;
    for idx in 0..256 {
        let tx = sample_transaction(
            &alice_id,
            alice_keypair.private_key(),
            vec![role_registration_instruction(
                &alice_id,
                &format!("heightawareelasticroute{idx}"),
            )],
        );
        assert_eq!(
            evaluate_policy_plan_with_nexus_and_world_at_block_height(
                &nexus,
                &tx,
                state.view().world(),
                0,
                6,
            )
            .expect("future-created lane should resolve to the default plan"),
            RoutingPlan::single(RoutingDecision::new(LaneId::SINGLE, DataSpaceId::UNIVERSAL)),
            "future-created elastic lanes must not be selected before their creation height"
        );
        assert_eq!(
            evaluate_policy_plan_with_nexus_and_world_at(&nexus, &tx, state.view().world(), 0,)
                .expect("heightless Nexus/world route should resolve to the default plan"),
            RoutingPlan::single(RoutingDecision::new(LaneId::SINGLE, DataSpaceId::UNIVERSAL)),
            "heightless Nexus/world routing must not shard over autoscale lanes"
        );
        let active_plan = evaluate_policy_plan_with_nexus_and_world_at_block_height(
            &nexus,
            &tx,
            state.view().world(),
            0,
            7,
        )
        .expect("active elastic lane should resolve at its creation height");
        if active_plan.coordinator_route().lane_id == LaneId::new(1) {
            saw_active_elastic = true;
            break;
        }
    }

    assert!(
        saw_active_elastic,
        "fixture should find a transaction assigned to the active elastic lane"
    );
}

#[test]
fn default_route_sharding_fails_closed_with_default_anchor_above_elastic_range() {
    let (alice_id, alice_keypair) = gen_account_in("wonderland");
    let policy = universal_lane_policy(LaneId::new(9), Vec::new());
    let lane_catalog = lane_catalog_from_configs(vec![
        autoscale_elastic_lane_config(LaneId::new(1), DataSpaceId::UNIVERSAL, 7),
        LaneConfig {
            id: LaneId::new(9),
            dataspace_id: DataSpaceId::UNIVERSAL,
            alias: "base-default".to_string(),
            ..LaneConfig::default()
        },
        LaneConfig {
            id: LaneId::new(10),
            dataspace_id: DataSpaceId::UNIVERSAL,
            alias: "manual-sidecar".to_string(),
            ..LaneConfig::default()
        },
    ]);
    let (router, state) = universal_router_state(policy.clone(), lane_catalog);
    set_nexus_autoscale_range(&state, true, 1, 3);
    seed_committed_height_for_router_test(&state, 7);

    let tx = role_registration_transaction(
        &alice_id,
        alice_keypair.private_key(),
        "highdefaultelasticroute",
    );
    let expected = RoutingDecision::new(LaneId::new(9), DataSpaceId::UNIVERSAL);
    assert_eq!(
        router
            .try_route_without_state(&tx)
            .expect("state-free routing should be deterministic"),
        None,
        "state-free no-target routing must defer possible autoscale sharding to live state"
    );
    assert_eq!(
        router
            .try_route(&tx)
            .expect("catalog-only route should resolve to the high default anchor"),
        expected,
        "catalog-only default routing must stay pinned to the configured default anchor"
    );
    assert_eq!(
        router
            .try_route_with_state(&tx, &state)
            .expect("default route should resolve with live Nexus state"),
        expected,
        "runtime high-side default route must fail closed instead of sharding onto elastic lanes"
    );
    assert_eq!(
        router
            .try_route_plan_with_state(&tx, &state)
            .expect("default route plan should resolve with live Nexus state"),
        RoutingPlan::single(expected)
    );
}

#[test]
fn default_route_with_unmatched_rules_still_uses_live_autoscale_range() {
    let (alice_id, alice_keypair) = gen_account_in("wonderland");
    let policy = universal_single_rule_policy(
        LaneId::SINGLE,
        LaneId::new(8),
        None,
        None,
        Some("register::domain".to_string()),
    );
    let lane_catalog = lane_catalog_from_configs(vec![
        default_lane_config(),
        autoscale_elastic_lane_config(LaneId::new(1), DataSpaceId::UNIVERSAL, 7),
        LaneConfig {
            id: LaneId::new(8),
            dataspace_id: DataSpaceId::UNIVERSAL,
            alias: "manual-domain-lane".to_string(),
            ..LaneConfig::default()
        },
    ]);
    let (router, state) = universal_router_state(policy.clone(), lane_catalog);
    set_nexus_autoscale_range(&state, true, 1, 8);
    seed_committed_height_for_router_test(&state, 7);

    let mut lanes_seen = BTreeSet::new();
    for idx in 0..512 {
        let tx = role_registration_transaction(
            &alice_id,
            alice_keypair.private_key(),
            &format!("unmatchedruledefault{idx}"),
        );
        assert_eq!(
            router
                .try_route_without_state(&tx)
                .expect("state-free routing should be deterministic"),
            None,
            "unmatched rules must not make no-target default routing catalog-only"
        );
        assert_eq!(
            router
                .try_route_plan_without_state(&tx)
                .expect("state-free plan routing should be deterministic"),
            None,
            "unmatched rules must not make no-target default plans catalog-only"
        );
        assert_eq!(
            evaluate_policy_with_catalog(
                &policy,
                router.lane_catalog.as_ref(),
                router.dataspace_catalog.as_ref(),
                &tx,
            )
            .expect("catalog-only default route should resolve"),
            RoutingDecision::new(LaneId::SINGLE, DataSpaceId::UNIVERSAL),
            "catalog-only routing remains pinned to the base default lane"
        );

        let with_state = router
            .try_route_with_state(&tx, &state)
            .expect("default route should resolve with live Nexus state");
        assert_eq!(with_state.dataspace_id, DataSpaceId::UNIVERSAL);
        assert_eq!(router.route_with_state(&tx, &state), with_state);
        assert_eq!(
            router
                .try_route_plan_with_state(&tx, &state)
                .expect("default route plan should resolve with live Nexus state"),
            RoutingPlan::single(with_state)
        );
        lanes_seen.insert(with_state.lane_id);
        if lanes_seen.len() == 2 {
            break;
        }
    }

    assert_eq!(
        lanes_seen,
        BTreeSet::from([LaneId::SINGLE, LaneId::new(1)]),
        "live default-route sharding must use the elastic lane even when unrelated rules exist"
    );
}

#[test]
fn default_route_sharding_ignores_autoscale_lanes_outside_enabled_range() {
    let (alice_id, alice_keypair) = gen_account_in("wonderland");
    let policy = universal_lane_policy(LaneId::SINGLE, Vec::new());
    let lane_catalog = lane_catalog_from_configs(vec![
        default_lane_config(),
        autoscale_elastic_lane_config(LaneId::new(1), DataSpaceId::UNIVERSAL, 7),
        autoscale_elastic_lane_config(LaneId::new(8), DataSpaceId::UNIVERSAL, 7),
    ]);
    let (router, state) = universal_router_state(policy, lane_catalog);
    set_nexus_autoscale_range(&state, true, 1, 8);
    seed_committed_height_for_router_test(&state, 7);

    let mut lanes_seen = BTreeSet::new();
    for idx in 0..512 {
        let tx = role_registration_transaction(
            &alice_id,
            alice_keypair.private_key(),
            &format!("rangedefault{idx}"),
        );
        let with_view = router
            .try_route_with_view(&tx, &state.view())
            .expect("default route should resolve with live catalog");
        assert_eq!(router.route_with_view(&tx, &state.view()), with_view);
        assert_eq!(router.route_with_state(&tx, &state), with_view);
        assert_ne!(with_view.lane_id, LaneId::new(8));
        assert_eq!(
            router
                .try_route_plan_with_view(&tx, &state.view())
                .expect("default route plan should resolve with live catalog"),
            RoutingPlan::single(with_view)
        );
        lanes_seen.insert(with_view.lane_id);
        if lanes_seen.len() == 2 {
            break;
        }
    }

    assert_eq!(lanes_seen, BTreeSet::from([LaneId::SINGLE, LaneId::new(1)]));
}

#[test]
fn default_route_sharding_fails_closed_when_elastic_range_contains_corruption() {
    struct CorruptionCase {
        name: &'static str,
        lane: LaneConfig,
    }

    let mut malformed_managed =
        autoscale_elastic_lane_config(LaneId::new(2), DataSpaceId::UNIVERSAL, 7);
    malformed_managed.alias = "malformed-elastic-lane".to_string();

    let cases = [
        CorruptionCase {
            name: "manual-in-range",
            lane: LaneConfig {
                id: LaneId::new(2),
                alias: "manual-elastic-range".to_string(),
                ..LaneConfig::default()
            },
        },
        CorruptionCase {
            name: "malformed-managed-in-range",
            lane: malformed_managed,
        },
        CorruptionCase {
            name: "off-default-managed-in-range",
            lane: autoscale_elastic_lane_config(LaneId::new(2), DataSpaceId::new(9), 7),
        },
    ];

    for case in cases {
        let (alice_id, alice_keypair) = gen_account_in("wonderland");
        let policy = universal_lane_policy(LaneId::SINGLE, Vec::new());
        let lane_catalog = lane_catalog_from_configs(vec![
            default_lane_config(),
            autoscale_elastic_lane_config(LaneId::new(1), DataSpaceId::UNIVERSAL, 7),
            case.lane,
        ]);
        let (router, state) = universal_router_state(policy, lane_catalog);
        set_nexus_autoscale_range(&state, true, 1, 8);
        seed_committed_height_for_router_test(&state, 7);

        for idx in 0..64 {
            let tx = role_registration_transaction(
                &alice_id,
                alice_keypair.private_key(),
                &format!("{}{}", case.name.replace('-', ""), idx),
            );
            let with_view = router
                .try_route_with_view(&tx, &state.view())
                .unwrap_or_else(|err| panic!("{}: default route should resolve: {err}", case.name));
            assert_eq!(
                with_view,
                RoutingDecision::new(LaneId::SINGLE, DataSpaceId::UNIVERSAL),
                "{} corruption must keep default traffic on the base lane until repaired",
                case.name
            );
            assert_eq!(router.route_with_view(&tx, &state.view()), with_view);
            assert_eq!(router.route_with_state(&tx, &state), with_view);
            assert_eq!(
                router
                    .try_route_plan_with_view(&tx, &state.view())
                    .unwrap_or_else(|err| panic!(
                        "{}: default route plan should resolve: {err}",
                        case.name
                    )),
                RoutingPlan::single(with_view),
                "{} corruption must not keep sharding route plans over elastic lanes",
                case.name
            );
        }
    }
}

#[test]
fn default_route_sharding_ignores_managed_lanes_when_autoscale_disabled() {
    let (alice_id, alice_keypair) = gen_account_in("wonderland");
    let (_, router, state) =
        universal_autoscale_router_state(LaneId::SINGLE, LaneId::new(1), false, 1, 8);

    assert_default_role_routes(
        &router,
        &state,
        &alice_id,
        alice_keypair.private_key(),
        "disabledefault",
        RoutingDecision::new(LaneId::SINGLE, DataSpaceId::UNIVERSAL),
        "default route should resolve with live catalog",
        "default route plan should resolve with live catalog",
        true,
        false,
        None,
    );
}

#[test]
fn default_route_sharding_fails_closed_when_nexus_disabled() {
    let (alice_id, alice_keypair) = gen_account_in("wonderland");
    let (_, router, state) =
        universal_autoscale_router_state(LaneId::SINGLE, LaneId::new(1), true, 1, 8);
    state.nexus.write().enabled = false;

    assert_default_role_routes(
        &router,
        &state,
        &alice_id,
        alice_keypair.private_key(),
        "nexusdisabledautoscale",
        RoutingDecision::new(LaneId::SINGLE, DataSpaceId::UNIVERSAL),
        "default route should resolve when nexus is disabled",
        "default route plan should resolve when nexus is disabled",
        false,
        false,
        None,
    );
}

#[test]
fn default_route_sharding_fails_closed_when_default_lane_is_inside_autoscale_range() {
    let (alice_id, alice_keypair) = gen_account_in("wonderland");
    let policy = universal_lane_policy(LaneId::new(1), Vec::new());
    let lane_catalog = lane_catalog_from_configs(vec![
        LaneConfig {
            id: LaneId::new(1),
            alias: "corrupt-default".to_string(),
            ..LaneConfig::default()
        },
        autoscale_elastic_lane_config(LaneId::new(2), DataSpaceId::UNIVERSAL, 7),
    ]);
    let (router, state) = universal_router_state(policy, lane_catalog);
    set_nexus_autoscale_range(&state, true, 1, 8);

    assert_default_role_routes(
        &router,
        &state,
        &alice_id,
        alice_keypair.private_key(),
        "defaultinrange",
        RoutingDecision::new(LaneId::new(1), DataSpaceId::UNIVERSAL),
        "corrupt default route should still resolve to the default lane",
        "corrupt default route plan should still resolve",
        false,
        false,
        None,
    );
}

#[test]
fn default_route_sharding_fails_closed_when_autoscale_max_lanes_exceeds_cap() {
    let (alice_id, alice_keypair) = gen_account_in("wonderland");
    let (_, router, state) = universal_autoscale_router_state(
        LaneId::SINGLE,
        LaneId::new(1),
        true,
        1,
        iroha_config::parameters::defaults::nexus::autoscale::MAX_LANES + 1,
    );

    assert_default_role_routes(
        &router,
        &state,
        &alice_id,
        alice_keypair.private_key(),
        "autoscalecap",
        RoutingDecision::new(LaneId::SINGLE, DataSpaceId::UNIVERSAL),
        "default route should resolve when autoscale bounds are invalid",
        "default route plan should resolve when autoscale bounds are invalid",
        false,
        false,
        None,
    );
}

#[test]
fn default_route_sharding_fails_closed_when_autoscale_min_exceeds_max() {
    let (alice_id, alice_keypair) = gen_account_in("wonderland");
    let (_, router, state) =
        universal_autoscale_router_state(LaneId::SINGLE, LaneId::new(1), true, 4, 2);

    assert_default_role_routes(
        &router,
        &state,
        &alice_id,
        alice_keypair.private_key(),
        "autoscaleinverted",
        RoutingDecision::new(LaneId::SINGLE, DataSpaceId::UNIVERSAL),
        "default route should resolve when autoscale bounds are inverted",
        "default route plan should resolve when autoscale bounds are inverted",
        false,
        true,
        None,
    );
}

#[test]
fn default_route_sharding_fails_closed_when_autoscale_min_equals_max() {
    let (alice_id, alice_keypair) = gen_account_in("wonderland");
    let (_, router, state) =
        universal_autoscale_router_state(LaneId::SINGLE, LaneId::new(4), true, 4, 4);

    assert_default_role_routes(
        &router,
        &state,
        &alice_id,
        alice_keypair.private_key(),
        "autoscaleempty",
        RoutingDecision::new(LaneId::SINGLE, DataSpaceId::UNIVERSAL),
        "default route should resolve when autoscale range is empty",
        "default route plan should resolve when autoscale range is empty",
        false,
        true,
        Some("empty autoscale elastic ranges must fail closed to the default lane"),
    );
}

#[test]
fn default_route_rejects_autoscale_owned_default_lane() {
    let (alice_id, alice_keypair) = gen_account_in("wonderland");
    let (_, router, state) =
        universal_autoscale_router_state(LaneId::new(1), LaneId::new(1), true, 1, 8);
    let tx =
        role_registration_transaction(&alice_id, alice_keypair.private_key(), "autoscaledefault");

    assert_eq!(
        router.try_route(&tx),
        Err(autoscale_default_error(LaneId::new(1)))
    );
    assert_eq!(
        router.try_route_with_view(&tx, &state.view()),
        Err(autoscale_default_error(LaneId::new(1)))
    );
    assert_eq!(
        router.try_route_plan(&tx),
        Err(autoscale_default_error(LaneId::new(1)))
    );
    assert_eq!(
        router.route_with_view(&tx, &state.view()),
        RoutingDecision::new(LaneId::SINGLE, DataSpaceId::UNIVERSAL),
        "non-fallible live routing must not return the autoscale-owned default lane"
    );
    assert_eq!(
        router.route_with_state(&tx, &state),
        RoutingDecision::new(LaneId::SINGLE, DataSpaceId::UNIVERSAL),
        "state-backed non-fallible routing must fail closed to a canonical base route"
    );
    assert_eq!(router.try_route_without_state(&tx), Ok(None));
}

#[test]
fn default_route_rejects_created_height_only_default_lane() {
    let (alice_id, alice_keypair) = gen_account_in("wonderland");
    let policy = universal_lane_policy(LaneId::new(1), Vec::new());
    let mut marker_only = LaneConfig {
        id: LaneId::new(1),
        dataspace_id: DataSpaceId::UNIVERSAL,
        alias: "created-height-only-default".to_string(),
        ..LaneConfig::default()
    };
    marker_only
        .metadata
        .insert(AUTOSCALE_META_CREATED_HEIGHT.to_string(), "42".to_string());
    let lane_catalog = lane_catalog_from_configs(vec![default_lane_config(), marker_only]);
    let router = ConfigLaneRouter::new(policy, DataSpaceCatalog::default(), lane_catalog);
    let tx = role_registration_transaction(
        &alice_id,
        alice_keypair.private_key(),
        "createdheightdefault",
    );

    assert_eq!(
        router.try_route(&tx),
        Err(autoscale_default_error(LaneId::new(1)))
    );
    assert_eq!(
        router.try_route_plan(&tx),
        Err(autoscale_default_error(LaneId::new(1)))
    );
}

#[test]
fn explicit_rule_overrides_autoscaled_default_sharding() {
    let (alice_id, alice_keypair) = gen_account_in("wonderland");
    let policy = universal_single_rule_policy(
        LaneId::SINGLE,
        LaneId::new(2),
        None,
        None,
        Some("register::role".to_string()),
    );
    let lane_catalog = lane_catalog_from_configs(vec![
        default_lane_config(),
        autoscale_elastic_lane_config(LaneId::new(1), DataSpaceId::UNIVERSAL, 7),
        LaneConfig {
            id: LaneId::new(2),
            dataspace_id: DataSpaceId::UNIVERSAL,
            alias: "manual-role-lane".to_string(),
            ..LaneConfig::default()
        },
    ]);
    let (router, state) = universal_router_state(policy, lane_catalog);

    for idx in 0..32 {
        let tx = role_registration_transaction(
            &alice_id,
            alice_keypair.private_key(),
            &format!("manualroute{idx}"),
        );
        assert_eq!(
            router
                .try_route_with_view(&tx, &state.view())
                .expect("explicit rule route should resolve"),
            RoutingDecision::new(LaneId::new(2), DataSpaceId::UNIVERSAL)
        );
        assert_eq!(
            router
                .route_without_state(&tx)
                .expect("explicit rule route should not need state"),
            RoutingDecision::new(LaneId::new(2), DataSpaceId::UNIVERSAL)
        );
    }
}

#[test]
fn explicit_rule_rejects_autoscale_owned_rule_lane() {
    let (alice_id, alice_keypair) = gen_account_in("wonderland");
    let policy = universal_single_rule_policy(
        LaneId::SINGLE,
        LaneId::new(1),
        Some(DataSpaceId::UNIVERSAL),
        None,
        Some("register::role".to_string()),
    );
    let (router, state) =
        universal_router_state(policy, default_elastic_lane_catalog(LaneId::new(1)));
    set_nexus_autoscale_range(&state, true, 1, 8);
    let tx = role_registration_transaction(&alice_id, alice_keypair.private_key(), "autoscalerule");

    assert_eq!(
        router.try_route(&tx),
        Err(autoscale_rule_error(LaneId::new(1)))
    );
    assert_eq!(
        router.try_route_with_view(&tx, &state.view()),
        Err(autoscale_rule_error(LaneId::new(1)))
    );
    assert_eq!(
        router.try_route_plan(&tx),
        Err(autoscale_rule_error(LaneId::new(1)))
    );
    assert_eq!(
        router.route_with_view(&tx, &state.view()),
        RoutingDecision::new(LaneId::SINGLE, DataSpaceId::UNIVERSAL),
        "non-fallible live routing must not return the autoscale-owned rule lane"
    );
    assert_eq!(
        router.route_with_state(&tx, &state),
        RoutingDecision::new(LaneId::SINGLE, DataSpaceId::UNIVERSAL),
        "state-backed non-fallible routing must fail closed to a canonical base route"
    );
    assert_eq!(
        router.try_route_without_state(&tx),
        Err(autoscale_rule_error(LaneId::new(1)))
    );
}

#[test]
fn explicit_rule_rejects_created_height_only_rule_lane() {
    let (alice_id, alice_keypair) = gen_account_in("wonderland");
    let policy = universal_single_rule_policy(
        LaneId::SINGLE,
        LaneId::new(1),
        Some(DataSpaceId::UNIVERSAL),
        None,
        Some("register::role".to_string()),
    );
    let mut marker_only = LaneConfig {
        id: LaneId::new(1),
        dataspace_id: DataSpaceId::UNIVERSAL,
        alias: "created-height-only-rule".to_string(),
        ..LaneConfig::default()
    };
    marker_only
        .metadata
        .insert(AUTOSCALE_META_CREATED_HEIGHT.to_string(), "42".to_string());
    let lane_catalog = lane_catalog_from_configs(vec![default_lane_config(), marker_only]);
    let router = ConfigLaneRouter::new(policy, DataSpaceCatalog::default(), lane_catalog);
    let tx =
        role_registration_transaction(&alice_id, alice_keypair.private_key(), "createdheightrule");

    assert_eq!(
        router.try_route(&tx),
        Err(autoscale_rule_error(LaneId::new(1)))
    );
    assert_eq!(
        router.try_route_without_state(&tx),
        Err(autoscale_rule_error(LaneId::new(1)))
    );
}

#[test]
fn resolve_policy_rejects_rule_dataspace_override_for_target() {
    use iroha_data_model::nexus::DataSpaceMetadata;

    let policy = universal_single_rule_policy(
        LaneId::SINGLE,
        LaneId::new(5),
        Some(DataSpaceId::new(7)),
        None,
        Some("register".to_string()),
    );

    let dataspace_catalog = DataSpaceCatalog::new(vec![
        DataSpaceMetadata::default(),
        DataSpaceMetadata {
            id: DataSpaceId::new(7),
            alias: "alpha".to_string(),
            description: None,
            fault_tolerance: 1,
        },
    ])
    .expect("valid dataspace catalog");

    let lane_catalog = catalog_with_lane_dataspaces(&[
        (LaneId::SINGLE, DataSpaceId::UNIVERSAL),
        (LaneId::new(5), DataSpaceId::new(7)),
    ]);
    assert_eq!(
        resolve_policy_routing_decision(
            &policy,
            Some(&policy.rules[0]),
            Some(DataSpaceId::UNIVERSAL),
            false,
            &lane_catalog,
            &dataspace_catalog,
            None,
            None,
        ),
        Err(RoutingResolveError::LaneDataspaceMismatch {
            lane_id: LaneId::new(5),
            lane_dataspace_id: DataSpaceId::new(7),
            dataspace_id: DataSpaceId::UNIVERSAL,
        })
    );
}

#[test]
fn settlement_routes_to_common_leg_dataspace_before_account_policy() {
    assert_settlement_route(SettlementRouteScenario::CommonDvp);
}

#[test]
fn settlement_with_different_leg_dataspaces_routes_to_universal_coordinator() {
    assert_settlement_route(SettlementRouteScenario::CrossDvp);
}

#[test]
fn settlement_pvp_with_different_leg_dataspaces_routes_to_universal_coordinator() {
    assert_settlement_route(SettlementRouteScenario::CrossPvp);
}

#[test]
fn route_resolution_rejects_lane_dataspace_mismatch() {
    assert_route_resolution_failure(RouteResolutionFailure::LaneDataspaceMismatch);
}

#[test]
fn route_resolution_rejects_unknown_lane() {
    assert_route_resolution_failure(RouteResolutionFailure::UnknownLane);
}
