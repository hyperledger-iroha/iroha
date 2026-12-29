use super::*;
use axum::response::IntoResponse as _;
use http_body_util::BodyExt as _;
use iroha_core::{
    kura::Kura,
    query::store::LiveQueryStore,
    queue::{ConfigLaneRouter, LaneRouter, Queue, QueueLimits},
    smartcontracts::Execute,
    smartcontracts::code::{activate_instance, register_code_bytes, register_manifest},
    state::{State, World},
};
use iroha_crypto::Algorithm;
use iroha_data_model::{
    ValidationFail,
    account::{MultisigMember, MultisigPolicy},
    events::{
        EventBox,
        pipeline::{PipelineEventBox, TransactionStatus},
    },
    isi::Grant,
    nexus::{DataSpaceCatalog, DataSpaceId, DataSpaceMetadata, LaneCatalog, LaneConfig, LaneId},
    permission, prelude as dm,
    query::error::QueryExecutionFail,
};
use iroha_executor_data_model::isi::multisig::{
    MultisigAccountState, MultisigApprove, MultisigProposalValue, MultisigPropose, MultisigSpec,
};
use iroha_executor_data_model::permission::{
    governance::CanEnactGovernance, smart_contract::CanRegisterSmartContractCode,
};
use iroha_primitives::const_vec::ConstVec;
use std::num::{NonZeroU16, NonZeroU32, NonZeroU64};
fn checked_multisig_selector_keypair(seed: u8) -> KeyPair {
    super::checked_routing_fixture_keypair(
        seed,
        iroha_crypto::Algorithm::Ed25519,
        "multisig test fixture",
    )
}
fn checked_multisig_selector_account_id(seed: u8) -> dm::AccountId {
    dm::AccountId::new(checked_multisig_selector_keypair(seed).public_key().clone())
}
fn multisig_json_selector_identity() -> (dm::AccountId, String) {
    (
        checked_multisig_selector_account_id(0x73),
        "cbdc@banka.universal".to_owned(),
    )
}
fn alias_selector(alias: &str) -> MultisigAccountSelectorDto {
    MultisigAccountSelectorDto {
        multisig_account_id: None,
        multisig_account_alias: Some(alias.to_owned()),
    }
}
fn concrete_selector(multisig_account_id: dm::AccountId) -> MultisigAccountSelectorDto {
    MultisigAccountSelectorDto {
        multisig_account_id: Some(multisig_account_id),
        multisig_account_alias: None,
    }
}
fn multisig_spec_request(selector: MultisigAccountSelectorDto) -> MultisigSpecRequestDto {
    MultisigSpecRequestDto { selector }
}
fn multisig_proposals_query_request(
    selector: MultisigAccountSelectorDto,
    status: Vec<String>,
    cursor: Option<String>,
    limit: Option<u64>,
) -> MultisigProposalsQueryRequestDto {
    MultisigProposalsQueryRequestDto {
        selector,
        status,
        cursor,
        limit,
    }
}
fn multisig_proposals_resolve_request(
    selector: MultisigAccountSelectorDto,
    proposal_id: Option<String>,
    instructions_hash: Option<String>,
) -> MultisigProposalsResolveRequestDto {
    MultisigProposalsResolveRequestDto {
        selector,
        proposal_id,
        instructions_hash,
    }
}
fn multisig_propose_request(
    selector: MultisigAccountSelectorDto,
    signer_account_id: dm::AccountId,
    instructions: Vec<dm::InstructionBox>,
) -> MultisigProposeDto {
    MultisigProposeDto {
        selector,
        signer_account_id,
        public_key_hex: None,
        signature_b64: None,
        creation_time_ms: Some(1_700_000_000_345),
        fee_payment: dm::FeePaymentIntent::authority(Vec::new(), None),
        memo: None,
        validation_fee_policy_version: None,
        validation_fee_policy_hash: None,
        instructions,
        validation_fee_instruction_index: None,
        validation_fee_transfer_entry_index: None,
    }
}
fn contract_call_request(
    authority: dm::AccountId,
    contract_address: Option<iroha_data_model::smart_contract::ContractAddress>,
    contract_alias: Option<iroha_data_model::smart_contract::ContractAlias>,
) -> ContractCallDto {
    ContractCallDto {
        authority,
        public_key_hex: None,
        signature_b64: None,
        contract_address,
        contract_alias,
        entrypoint: "main".to_owned(),
        payload: None,
        metadata: Metadata::default(),
        creation_time_ms: Some(1_700_000_000_234),
        transaction_ttl_ms: None,
        fee_payment: dm::FeePaymentIntent::authority(Vec::new(), NonZeroU64::new(10_000)),
    }
}
fn build_queue() -> Arc<Queue> {
    let events: iroha_core::EventsSender = tokio::sync::broadcast::channel(8).0;
    Arc::new(Queue::from_config(
        iroha_config::parameters::actual::Queue::default(),
        events,
    ))
}
fn paynet_routing_policy() -> iroha_config::parameters::actual::LaneRoutingPolicy {
    iroha_config::parameters::actual::LaneRoutingPolicy {
        default_lane: LaneId::SINGLE,
        default_dataspace: DataSpaceId::UNIVERSAL,
        rules: Vec::new(),
    }
}
fn paynet_routing_catalogs() -> (LaneCatalog, DataSpaceCatalog) {
    let paynet_dataspace_id = DataSpaceId::new(10);
    let paynet_lane_id = LaneId::new(2);
    let dataspace_catalog = DataSpaceCatalog::new(vec![
        DataSpaceMetadata::default(),
        DataSpaceMetadata {
            id: paynet_dataspace_id,
            alias: "paynet".to_owned(),
            description: None,
            fault_tolerance: 1,
        },
    ])
    .unwrap();
    let lane_catalog = LaneCatalog::new(
        NonZeroU32::new(3).unwrap(),
        vec![
            LaneConfig::default(),
            LaneConfig {
                id: paynet_lane_id,
                dataspace_id: paynet_dataspace_id,
                alias: "paynet".to_owned(),
                ..LaneConfig::default()
            },
        ],
    )
    .unwrap();
    (lane_catalog, dataspace_catalog)
}
fn build_paynet_routing_queue() -> (
    Arc<Queue>,
    tokio::sync::broadcast::Receiver<iroha_data_model::events::EventBox>,
) {
    let (lane_catalog, dataspace_catalog) = paynet_routing_catalogs();
    let lane_catalog = Arc::new(lane_catalog);
    let dataspace_catalog = Arc::new(dataspace_catalog);
    let router: Arc<dyn LaneRouter> = Arc::new(ConfigLaneRouter::new(
        paynet_routing_policy(),
        dataspace_catalog.as_ref().clone(),
        lane_catalog.as_ref().clone(),
    ));
    let (events, receiver) = tokio::sync::broadcast::channel(8);
    (
        Arc::new(Queue::from_config_with_router_limits_and_catalogs(
            iroha_config::parameters::actual::Queue::default(),
            events,
            router,
            QueueLimits::default(),
            &lane_catalog,
            &dataspace_catalog,
            None,
        )),
        receiver,
    )
}
fn install_paynet_routing_state(state: &State) {
    let (lane_catalog, dataspace_catalog) = paynet_routing_catalogs();
    let mut nexus = state.nexus.write();
    nexus.enabled = true;
    nexus.routing_policy = paynet_routing_policy();
    nexus.lane_config = iroha_config::parameters::actual::LaneConfig::from_catalog(&lane_catalog);
    nexus.lane_catalog = lane_catalog;
    nexus.dataspace_catalog = dataspace_catalog;
}
fn install_sbp_routing_state(state: &State) {
    let sbp_dataspace_id = DataSpaceId::new(10);
    let sbp_lane_id = LaneId::new(1);
    let dataspace_catalog = DataSpaceCatalog::new(vec![
        DataSpaceMetadata::default(),
        DataSpaceMetadata {
            id: sbp_dataspace_id,
            alias: "sbp".to_owned(),
            description: None,
            fault_tolerance: 1,
        },
    ])
    .unwrap();
    let lane_catalog = LaneCatalog::new(
        NonZeroU32::new(2).unwrap(),
        vec![
            LaneConfig::default(),
            LaneConfig {
                id: sbp_lane_id,
                dataspace_id: sbp_dataspace_id,
                alias: "sbp".to_owned(),
                ..LaneConfig::default()
            },
        ],
    )
    .unwrap();
    let mut nexus = state.nexus.write();
    nexus.enabled = true;
    nexus.routing_policy = paynet_routing_policy();
    nexus.lane_config = iroha_config::parameters::actual::LaneConfig::from_catalog(&lane_catalog);
    nexus.lane_catalog = lane_catalog;
    nexus.dataspace_catalog = dataspace_catalog;
}
fn test_asset_definition_id() -> dm::AssetDefinitionId {
    test_asset_definition_id_from_hex("550e8400e29b41d4a7164466554400aa")
}
fn build_state(world: World) -> Arc<State> {
    let kura = Kura::blank_kura_for_testing();
    let query = LiveQueryStore::start_test();
    Arc::new(State::new_for_testing(world, kura, query))
}
fn test_asset_id_for(account_id: &dm::AccountId) -> dm::AssetId {
    dm::AssetId::new(test_asset_definition_id(), account_id.clone())
}
fn insert_active_multisig_proposal(
    world: &mut World,
    multisig_account_id: &dm::AccountId,
    instructions: Vec<dm::InstructionBox>,
    proposed_at_ms: u64,
    expires_at_ms: u64,
    approvals: BTreeSet<dm::AccountId>,
    is_relayed: Option<bool>,
) -> String {
    let instructions_hash = HashOf::new(&instructions);
    world.smart_contract_state_mut_for_testing().insert(
        multisig_proposal_state_contract_key(multisig_account_id, &instructions_hash),
        norito::to_bytes(
            &iroha_executor_data_model::isi::multisig::MultisigProposalState::new(
                multisig_account_id.clone(),
                instructions_hash,
                instructions,
                proposed_at_ms,
                expires_at_ms,
                approvals,
                is_relayed,
            ),
        )
        .unwrap(),
    );
    instructions_hash.to_string()
}
fn insert_native_multisig_account_state(
    world: &mut World,
    multisig_account_id: &dm::AccountId,
    home_domain: Option<DomainId>,
    spec: &MultisigSpec,
) {
    world.smart_contract_state_mut_for_testing().insert(
        multisig_account_state_contract_key(multisig_account_id),
        norito::to_bytes(&MultisigAccountState::new(
            multisig_account_id.clone(),
            home_domain,
            spec.clone(),
        ))
        .unwrap(),
    );
}
struct BareMultisigFixture {
    world: World,
    multisig_account_id: dm::AccountId,
    signer_ids: Vec<dm::AccountId>,
    signer_keypairs: Vec<KeyPair>,
    alias_literal: String,
    spec: MultisigSpec,
}
fn bare_multisig_fixture(seeds: &[u8], quorum: u16, include_metadata: bool) -> BareMultisigFixture {
    let domain_id = DomainId::try_new("banka", "universal").unwrap();
    let alias_literal = format!("cbdc@{domain_id}");
    let signer_keypairs: Vec<_> = seeds
        .iter()
        .map(|seed| checked_multisig_selector_keypair(*seed))
        .collect();
    let signer_ids: Vec<_> = signer_keypairs
        .iter()
        .map(|keypair| dm::AccountId::new(keypair.public_key().clone()))
        .collect();
    let policy = MultisigPolicy::new(
        quorum,
        signer_keypairs
            .iter()
            .map(|keypair| MultisigMember::new(keypair.public_key().clone(), 1).unwrap())
            .collect(),
    )
    .unwrap();
    let multisig_id = dm::AccountId::new_multisig(policy);
    let multisig_account_id: dm::AccountId = multisig_id.clone().into();
    let spec = MultisigSpec {
        signatories: signer_ids
            .iter()
            .cloned()
            .map(|signer| (signer, 1_u8))
            .collect(),
        quorum: NonZeroU16::new(quorum).unwrap(),
        transaction_ttl_ms: NonZeroU64::new(60_000).unwrap(),
    };
    let mut metadata = Metadata::default();
    metadata.insert(
        Name::from_str(MULTISIG_SPEC_METADATA_KEY).unwrap(),
        IrohaJson::new(spec.clone()),
    );
    let authority = signer_ids[0].account().clone();
    let multisig_account = if include_metadata {
        Account::new(multisig_id.account().clone())
            .with_metadata(metadata)
            .build(&authority)
    } else {
        Account::new(multisig_id.account().clone()).build(&authority)
    };
    let mut accounts = vec![multisig_account];
    accounts.extend(
        signer_ids
            .iter()
            .map(|signer| Account::new(signer.account().clone()).build(&authority)),
    );
    let mut world = World::with(
        [Domain::new(domain_id.clone()).build(&authority)],
        accounts,
        [],
    );
    insert_native_multisig_account_state(&mut world, &multisig_account_id, Some(domain_id), &spec);
    BareMultisigFixture {
        world,
        multisig_account_id,
        signer_ids,
        signer_keypairs,
        alias_literal,
        spec,
    }
}
fn multisig_test_world() -> (
    World,
    dm::AccountId,
    dm::AccountId,
    dm::AccountId,
    String,
    String,
) {
    let BareMultisigFixture {
        mut world,
        multisig_account_id,
        signer_ids,
        alias_literal,
        ..
    } = bare_multisig_fixture(&[0x60, 0x61], 2, true);
    let signer_one_id = signer_ids[0].clone();
    let signer_two_id = signer_ids[1].clone();
    let active_instructions = vec![dm::Log::new(dm::Level::INFO, "active".to_owned()).into()];
    let active_hash = HashOf::new(&active_instructions);
    let executed_instructions = vec![dm::Log::new(dm::Level::INFO, "executed".to_owned()).into()];
    let executed_hash = HashOf::new(&executed_instructions);
    let expired_instructions = vec![dm::Log::new(dm::Level::INFO, "expired".to_owned()).into()];
    let expired_hash = HashOf::new(&expired_instructions);
    bind_universal_account_alias_on_world_for_test(&world, &multisig_account_id, &alias_literal);
    world.smart_contract_state_mut_for_testing().insert(
        multisig_proposal_state_contract_key(&multisig_account_id, &active_hash),
        norito::to_bytes(
            &iroha_executor_data_model::isi::multisig::MultisigProposalState::new(
                multisig_account_id.clone(),
                active_hash,
                active_instructions,
                1_700_000_000_000,
                4_000_000_000_000,
                BTreeSet::from([signer_one_id.clone().into()]),
                None,
            ),
        )
        .unwrap(),
    );
    world.smart_contract_state_mut_for_testing().insert(
        multisig_proposal_state_contract_key(&multisig_account_id, &executed_hash),
        norito::to_bytes(
            &iroha_executor_data_model::isi::multisig::MultisigProposalState::new(
                multisig_account_id.clone(),
                executed_hash,
                executed_instructions,
                1_700_000_000_001,
                4_000_000_000_000,
                BTreeSet::from([signer_one_id.clone().into(), signer_two_id.clone().into()]),
                Some(true),
            ),
        )
        .unwrap(),
    );
    world.smart_contract_state_mut_for_testing().insert(
        multisig_proposal_state_contract_key(&multisig_account_id, &expired_hash),
        norito::to_bytes(
            &iroha_executor_data_model::isi::multisig::MultisigProposalState::new(
                multisig_account_id.clone(),
                expired_hash,
                expired_instructions,
                1_600_000_000_000,
                1_600_000_000_001,
                BTreeSet::new(),
                None,
            ),
        )
        .unwrap(),
    );
    for signatory in [signer_one_id.clone().into(), signer_two_id.clone().into()] {
        world.smart_contract_state_mut_for_testing().insert(
            multisig_signatory_index_contract_key(&signatory),
            norito::to_bytes(&BTreeSet::from([multisig_account_id.clone()])).unwrap(),
        );
    }
    (
        world,
        multisig_account_id,
        signer_one_id.into(),
        signer_two_id.into(),
        alias_literal,
        active_hash.to_string(),
    )
}
fn quorum_one_multisig_world() -> (World, dm::AccountId, dm::AccountId, String, KeyPair) {
    let BareMultisigFixture {
        world,
        multisig_account_id,
        signer_ids,
        mut signer_keypairs,
        alias_literal,
        ..
    } = bare_multisig_fixture(&[0x62], 1, true);
    bind_universal_account_alias_on_world_for_test(&world, &multisig_account_id, &alias_literal);
    (
        world,
        multisig_account_id,
        signer_ids[0].clone(),
        alias_literal,
        signer_keypairs.remove(0),
    )
}
fn minimal_ivm_program(abi_version: u8) -> Vec<u8> {
    let meta = ivm::ProgramMetadata {
        version_major: 1,
        version_minor: 1,
        mode: 0,
        vector_length: 0,
        max_cycles: 1,
        abi_version,
    };
    let mut out = meta.encode();
    let interface = ivm::EmbeddedContractInterfaceV1 {
        seiyaku_name: "TestContract".to_owned(),
        compiler_fingerprint: "torii-tests".to_owned(),
        abi_hash: ivm::syscalls::compute_abi_hash(ivm::SyscallPolicy::AbiV1),
        features_bitmap: 0,
        access_set_hints: None,
        kotoba: Vec::new(),
        entrypoints: vec![ivm::EmbeddedEntrypointDescriptor {
            name: "main".to_owned(),
            kind: iroha_data_model::smart_contract::manifest::EntryPointKind::Kotoage,
            params: Vec::new(),
            argument_schema: None,
            return_type: None,
            return_schema: None,
            permission: Some("CanEnactGovernance".to_owned()),
            read_keys: Vec::new(),
            write_keys: Vec::new(),
            access_hints_complete: Some(true),
            access_hints_skipped: Vec::new(),
            triggers: Vec::new(),
            entry_pc: 0,
        }],
        error_codes: Vec::new(),
        states: Vec::new(),
    };
    out.extend_from_slice(&interface.encode_section());
    out.extend_from_slice(&ivm::encoding::wide::encode_halt().to_le_bytes());
    out
}
fn multisig_contract_test_fixture() -> (
    Arc<State>,
    dm::AccountId,
    dm::AccountId,
    dm::AccountId,
    String,
    KeyPair,
) {
    let BareMultisigFixture {
        world,
        multisig_account_id,
        signer_ids,
        mut signer_keypairs,
        alias_literal,
        ..
    } = bare_multisig_fixture(&[0x65, 0x66], 2, true);
    let state = build_state(world);
    bind_account_alias_for_test(&state, &multisig_account_id, &alias_literal);
    (
        state,
        multisig_account_id,
        signer_ids[0].clone(),
        signer_ids[1].clone(),
        alias_literal,
        signer_keypairs.remove(0),
    )
}
fn install_contract_instance(
    state: &State,
    authority: &dm::AccountId,
    authority_keypair: &KeyPair,
    contract_address: &iroha_data_model::smart_contract::ContractAddress,
) {
    install_contract_instance_with_code(
        state,
        authority,
        authority_keypair,
        contract_address,
        minimal_ivm_program(1),
        None,
    );
}
fn derived_universal_contract_address(
    authority: &dm::AccountId,
    deploy_nonce: u64,
) -> iroha_data_model::smart_contract::ContractAddress {
    iroha_data_model::smart_contract::ContractAddress::derive(
        0,
        authority,
        deploy_nonce,
        iroha_data_model::nexus::DataSpaceId::new(0),
    )
    .unwrap()
}
fn install_contract_instance_with_code(
    state: &State,
    authority: &dm::AccountId,
    authority_keypair: &KeyPair,
    contract_address: &iroha_data_model::smart_contract::ContractAddress,
    code: Vec<u8>,
    contract_alias: Option<iroha_data_model::smart_contract::ContractAlias>,
) {
    let mut block = state.block(dm::BlockHeader::new(
        NonZeroU64::new(1).unwrap(),
        None,
        None,
        None,
        0,
        0,
    ));
    let mut stx = block.transaction();
    let register_permission: permission::Permission = CanRegisterSmartContractCode.into();
    Grant::account_permission(register_permission, authority.clone())
        .execute(authority, &mut stx)
        .unwrap();
    let enact_permission: permission::Permission = CanEnactGovernance.into();
    Grant::account_permission(enact_permission, authority.clone())
        .execute(authority, &mut stx)
        .unwrap();
    let verified = ivm::verify_contract_artifact(&code).unwrap();
    let code_hash = register_code_bytes(authority, code, &mut stx).unwrap();
    assert_eq!(verified.code_hash, code_hash);
    let manifest = verified.manifest.signed(authority_keypair);
    register_manifest(authority, manifest, &mut stx).unwrap();
    activate_instance(authority, contract_address.clone(), code_hash, &mut stx).unwrap();
    if let Some(contract_alias) = contract_alias {
        let alias_dataspace = contract_address.dataspace_id().unwrap();
        Grant::account_permission(
                Permission::from(
                    iroha_executor_data_model::permission::account::CanManageAccountAlias {
                        scope: iroha_executor_data_model::permission::account::AccountAliasPermissionScope::Dataspace(
                            alias_dataspace,
                        ),
                    },
                ),
                authority.clone(),
            )
            .execute(authority, &mut stx)
            .unwrap();
        iroha_data_model::isi::contract_alias::SetContractAlias::bind(
            contract_address.clone(),
            contract_alias,
            None,
        )
        .execute(authority, &mut stx)
        .unwrap();
    }
    stx.apply();
    block.commit().unwrap();
}
fn expect_not_found(err: Error) {
    match err {
        Error::Query(ValidationFail::QueryFailed(QueryExecutionFail::NotFound)) => {}
        other => panic!("expected not found error, got {other:?}"),
    }
}
fn expect_conversion(err: Error) -> String {
    match err {
        Error::Query(ValidationFail::QueryFailed(QueryExecutionFail::Conversion(message))) => {
            message
        }
        other => panic!("expected conversion error, got {other:?}"),
    }
}
fn expect_app_validation(err: Error, expected_code: &str) -> String {
    match err {
        Error::AppQueryValidation { code, message } => {
            assert_eq!(code, expected_code);
            message
        }
        other => panic!("expected app validation error, got {other:?}"),
    }
}
fn expect_app_not_found(err: Error, expected_code: &str) -> String {
    match err {
        Error::AppNotFound { code, message } => {
            assert_eq!(code, expected_code);
            message
        }
        other => panic!("expected app not-found error, got {other:?}"),
    }
}
fn expect_app_conflict(err: Error, expected_code: &str) -> String {
    match err {
        Error::AppConflict { code, message } => {
            assert_eq!(code, expected_code);
            message
        }
        other => panic!("expected app conflict error, got {other:?}"),
    }
}
async fn decode_json_response(resp: Response) -> norito::json::Value {
    let body = resp.into_body().collect().await.unwrap().to_bytes();
    norito::json::from_slice(&body).unwrap()
}

struct GenericProposeSignatureFixture {
    state: Arc<State>,
    multisig_account_id: dm::AccountId,
    signer_account_id: dm::AccountId,
    instruction: dm::InstructionBox,
}

impl GenericProposeSignatureFixture {
    fn new() -> Self {
        let (state, multisig_account_id, _, signer_account_id, _, _) =
            multisig_contract_test_fixture();
        Self {
            state,
            multisig_account_id,
            signer_account_id,
            instruction: dm::Log::new(dm::Level::INFO, "multisig propose".to_owned()).into(),
        }
    }

    async fn rejected_signature(
        &self,
        public_key_hex: Option<String>,
        signature_b64: Option<String>,
    ) -> String {
        let error = handle_post_multisig_propose(
            Arc::new("multisig-generic-propose-test".parse().unwrap()),
            build_queue(),
            Arc::clone(&self.state),
            MaybeTelemetry::disabled(),
            NoritoJson(MultisigProposeDto {
                public_key_hex,
                signature_b64,
                ..multisig_propose_request(
                    concrete_selector(self.multisig_account_id.clone()),
                    self.signer_account_id.clone(),
                    vec![self.instruction.clone()],
                )
            }),
        )
        .await
        .unwrap_err();
        expect_conversion(error)
    }
}
#[test]
fn multisig_selector_requires_exactly_one_field() {
    let state = build_state(World::default());
    for selector in [
        MultisigAccountSelectorDto {
            multisig_account_id: Some(checked_multisig_selector_account_id(0x67)),
            multisig_account_alias: Some("cbdc@banka.universal".to_owned()),
        },
        MultisigAccountSelectorDto::default(),
    ] {
        let error = resolve_multisig_account_selector(state.as_ref(), &selector, None).unwrap_err();
        let message = expect_app_validation(error, "multisig_selector_invalid");
        assert!(message.contains("exactly one of multisig_account_id or multisig_account_alias"));
    }
}
#[test]
fn multisig_read_json_contracts_reject_unknown_top_level_fields() {
    let cases = [
        (
            "spec",
            r#"{"multisig_account_alias":"cbdc@banka.universal","unexpected":true}"#,
        ),
        (
            "query",
            r#"{"multisig_account_alias":"cbdc@banka.universal","status":[],"unexpected":true}"#,
        ),
        (
            "resolve",
            r#"{"multisig_account_alias":"cbdc@banka.universal","proposal_id":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa","unexpected":true}"#,
        ),
    ];
    for (kind, body) in cases {
        let rejected = match kind {
            "spec" => norito::json::from_str::<MultisigSpecRequestDto>(body).is_err(),
            "query" => norito::json::from_str::<MultisigProposalsQueryRequestDto>(body).is_err(),
            "resolve" => {
                norito::json::from_str::<MultisigProposalsResolveRequestDto>(body).is_err()
            }
            _ => unreachable!(),
        };
        assert!(rejected);
    }
}
#[test]
fn multisig_read_json_contracts_reject_duplicate_selectors() {
    let proposal_id = "a".repeat(64);
    let cases = [
            (
                "spec authority",
                r#"{"multisig_account_alias":"cbdc@banka.universal","multisig_account_alias":"cbdc@banka.universal"}"#.to_owned(),
            ),
            (
                "query authority",
                r#"{"multisig_account_alias":"cbdc@banka.universal","multisig_account_alias":"cbdc@banka.universal","status":[]}"#.to_owned(),
            ),
            (
                "resolve proposal",
                format!(
                    r#"{{"multisig_account_alias":"cbdc@banka.universal","proposal_id":"{proposal_id}","proposal_id":"{proposal_id}"}}"#,
                ),
            ),
        ];
    for (kind, body) in cases {
        let rejected = match kind {
            "spec authority" => norito::json::from_str::<MultisigSpecRequestDto>(&body).is_err(),
            "query authority" => {
                norito::json::from_str::<MultisigProposalsQueryRequestDto>(&body).is_err()
            }
            "resolve proposal" => {
                norito::json::from_str::<MultisigProposalsResolveRequestDto>(&body).is_err()
            }
            _ => unreachable!(),
        };
        assert!(rejected);
    }
}
#[test]
fn multisig_contract_call_json_contracts_reject_unknown_top_level_fields() {
    let account = checked_multisig_selector_account_id(0x76).to_string();
    let propose = format!(
        r#"{{"multisig_account_id":"{account}","signer_account_id":"{account}","contract_alias":"pkdeploy_issuance_swap_sbp::sbp","entrypoint":"swap","payload":{{"swap_id":"swap_1","pkr_amount":"7600","treasury_amount":"100"}},"fee_payment":{{"payer":"authority","value":{{"charge_limits":[],"gas_limit":10000}}}},"fee_sponsor":"{account}"}}"#,
    );
    assert!(norito::json::from_str::<MultisigContractCallProposeDto>(&propose).is_err(),);
    let approve = format!(
        r#"{{"multisig_account_id":"{account}","signer_account_id":"{account}","proposal_id":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa","fee_payment":{{"payer":"authority","value":{{"charge_limits":[]}}}},"gas_asset_id":"xor#sora"}}"#,
    );
    assert!(norito::json::from_str::<MultisigContractCallApproveDto>(&approve).is_err(),);
    let direct = format!(
        r#"{{"authority":"{account}","contract_alias":"pkdeploy_issuance_swap_sbp::sbp","entrypoint":"swap","fee_payment":{{"payer":"authority","value":{{"charge_limits":[],"gas_limit":10000}}}},"gas_limit":10000}}"#,
    );
    assert!(norito::json::from_str::<ContractCallDto>(&direct).is_err(),);
    let simulate = format!(
        r#"{{"authority":"{account}","contract_alias":"pkdeploy_issuance_swap_sbp::sbp","entrypoint":"swap","gas_limit":10000,"fee_sponsor":"{account}"}}"#,
    );
    assert!(norito::json::from_str::<ContractCallSimulateDto>(&simulate).is_err(),);
}
#[test]
fn multisig_selector_rejects_noncanonical_alias_whitespace() {
    let state = build_state(World::default());
    let authority = checked_multisig_selector_account_id(0x77);
    for alias in ["", " ", " cbdc@banka.universal", "cbdc@banka.universal "] {
        let err = resolve_multisig_account_selector(
            state.as_ref(),
            &alias_selector(alias),
            Some(&authority),
        )
        .unwrap_err();
        let message = expect_app_validation(err, "multisig_selector_invalid");
        assert!(message.contains("exact non-empty canonical literal"));
    }
}
#[test]
fn multisig_proposal_selector_requires_one_canonical_consistent_hash() {
    let instructions: Vec<dm::InstructionBox> =
        vec![dm::Log::new(dm::Level::INFO, "strict".to_owned()).into()];
    let canonical = HashOf::new(&instructions).to_string();
    assert_eq!(
        resolve_multisig_proposal_hash(Some(canonical.clone()), None)
            .unwrap()
            .0,
        canonical
    );
    let (_, parsed) = resolve_multisig_proposal_hash(None, Some(canonical.clone())).unwrap();
    assert_eq!(parsed.to_string(), canonical);
    let other_instructions: Vec<dm::InstructionBox> =
        vec![dm::Log::new(dm::Level::INFO, "other".to_owned()).into()];
    let other = HashOf::new(&other_instructions).to_string();
    for (proposal_id, instructions_hash, expected) in [
        (
            Some(canonical.clone()),
            Some(canonical.clone()),
            "exactly one",
        ),
        (Some(canonical.clone()), Some(other), "exactly one"),
        (
            Some(format!(" {canonical}")),
            None,
            "canonical instruction hash",
        ),
        (
            Some("not-a-hash".to_owned()),
            None,
            "canonical instruction hash",
        ),
        (
            None,
            Some(format!("{canonical} ")),
            "canonical instruction hash",
        ),
        (None, None, "is required"),
    ] {
        let err = resolve_multisig_proposal_hash(proposal_id, instructions_hash).unwrap_err();
        let message = expect_app_validation(err, "multisig_selector_invalid");
        assert!(message.contains(expected));
    }
}
#[test]
fn active_proposal_with_quorum_is_not_reported_as_finalized() {
    let signer_one = checked_multisig_selector_account_id(0x73);
    let signer_two = checked_multisig_selector_account_id(0x74);
    let spec = MultisigSpec {
        signatories: BTreeMap::from([(signer_one.clone(), 1_u8), (signer_two.clone(), 1_u8)]),
        quorum: NonZeroU16::new(2).unwrap(),
        transaction_ttl_ms: NonZeroU64::new(60_000).unwrap(),
    };
    let proposal = MultisigProposalValue::new(
        Vec::new(),
        1,
        10_000,
        BTreeSet::from([signer_one, signer_two]),
        None,
    );
    assert_eq!(
        classify_active_multisig_proposal_status(&spec, &proposal, 2),
        MultisigProposalStatus::CollectingSignatures,
    );
}
#[test]
fn terminal_proposal_projection_rejects_impossible_status_timestamps() {
    use iroha_executor_data_model::isi::multisig::{
        MultisigProposalTerminalState, MultisigProposalTerminalStatus,
    };
    let account = checked_multisig_selector_account_id(0x75);
    let instructions = vec![dm::Log::new(dm::Level::INFO, "terminal".to_owned()).into()];
    let instructions_hash = HashOf::new(&instructions);
    let proposal = MultisigProposalValue::new(instructions, 100, 200, BTreeSet::new(), None);
    let finalized_after_expiry = MultisigProposalTerminalState::new(
        account.clone(),
        instructions_hash,
        proposal.clone(),
        MultisigProposalTerminalStatus::Finalized,
        200,
    );
    assert!(
        validate_multisig_terminal_proposal_binding(
            &account,
            &instructions_hash,
            &finalized_after_expiry,
        )
        .is_err(),
    );
    let expired_before_expiry = MultisigProposalTerminalState::new(
        account.clone(),
        instructions_hash,
        proposal.clone(),
        MultisigProposalTerminalStatus::Expired,
        199,
    );
    assert!(
        validate_multisig_terminal_proposal_binding(
            &account,
            &instructions_hash,
            &expired_before_expiry,
        )
        .is_err(),
    );
    let canceled = MultisigProposalTerminalState::new(
        account.clone(),
        instructions_hash,
        proposal,
        MultisigProposalTerminalStatus::Canceled,
        150,
    );
    validate_multisig_terminal_proposal_binding(&account, &instructions_hash, &canceled).unwrap();
}
#[tokio::test]
async fn multisig_spec_returns_not_found_for_unknown_alias() {
    let (world, _multisig, resolve_authority, _signer_two, alias_literal, _active_hash) =
        multisig_test_world();
    let state = build_state(world);
    grant_account_alias_resolve_for_test(&state, &resolve_authority, &alias_literal);
    let err = handle_post_multisig_spec_for_authority(
        state,
        multisig_spec_request(alias_selector("missing@banka.universal")),
        resolve_authority,
    )
    .await
    .unwrap_err();
    let message = expect_app_not_found(err, "multisig_authority_alias_not_found");
    assert!(message.contains("missing@banka.universal"));
}
#[tokio::test]
async fn multisig_spec_rejects_alias_bound_non_multisig_account() {
    let domain_id: DomainId = DomainId::try_new("banka", "universal").unwrap();
    let keypair = checked_multisig_selector_keypair(0x68);
    let scoped = dm::AccountId::new(keypair.public_key().clone());
    let authority = scoped.account().clone();
    let domain = Domain::new(domain_id.clone()).build(&authority);
    let account = Account::new(scoped.account().clone()).build(&authority);
    let state = build_state(World::with([domain], [account], []));
    bind_account_alias_for_test(&state, &scoped, "cbdc@banka.universal");
    grant_account_alias_resolve_for_test(&state, &scoped, "cbdc@banka.universal");
    let err = handle_post_multisig_spec_for_authority(
        state,
        multisig_spec_request(alias_selector("cbdc@banka.universal")),
        scoped,
    )
    .await
    .unwrap_err();
    let message = expect_app_conflict(err, "multisig_account_not_authority");
    assert!(message.contains("resolved account is not a multisig authority"));
}
#[tokio::test]
async fn contract_call_accepts_contract_address_target() {
    let authority_keypair = checked_multisig_selector_keypair(0x69);
    let authority = dm::AccountId::new(authority_keypair.public_key().clone());
    let authority_account = Account::new(authority.clone()).build(&authority);
    let state = build_state(World::with([], [authority_account], []));
    let contract_address = derived_universal_contract_address(&authority, 1);
    install_contract_instance(
        state.as_ref(),
        &authority,
        &authority_keypair,
        &contract_address,
    );
    let response = handle_post_contract_call(
        Arc::new("contract-call-address-target".parse().unwrap()),
        build_queue(),
        state,
        MaybeTelemetry::disabled(),
        NoritoJson(contract_call_request(
            authority.clone(),
            Some(contract_address.clone()),
            None,
        )),
    )
    .await
    .unwrap();
    let payload = decode_json_response(response.into_response()).await;
    assert_eq!(payload["ok"].as_bool(), Some(true));
    assert_eq!(payload["submitted"].as_bool(), Some(false));
    assert_eq!(payload["dataspace"].as_str(), Some("universal"));
    assert!(payload.get("contract_id").is_none() || payload["contract_id"].is_null());
    assert_eq!(
        payload["contract_address"].as_str(),
        Some(contract_address.as_ref())
    );
    assert!(payload["signing_message_b64"].as_str().is_some());
}
#[tokio::test]
async fn contract_call_rejects_missing_target() {
    let authority = checked_multisig_selector_account_id(0x6a);
    let result = handle_post_contract_call(
        Arc::new("contract-call-missing-target".parse().unwrap()),
        build_queue(),
        build_state(World::default()),
        MaybeTelemetry::disabled(),
        NoritoJson(contract_call_request(authority, None, None)),
    )
    .await;
    let err = match result {
        Ok(_) => panic!("missing canonical contract target must fail"),
        Err(err) => err,
    };
    let message = expect_conversion(err);
    assert!(message.contains("provide exactly one contract target"));
}
#[tokio::test]
async fn contract_call_returns_specific_not_found_for_missing_alias() {
    let authority = checked_multisig_selector_account_id(0x6b);
    let result = handle_post_contract_call(
        Arc::new("contract-call-missing-alias".parse().unwrap()),
        build_queue(),
        build_state(World::default()),
        MaybeTelemetry::disabled(),
        NoritoJson(contract_call_request(
            authority,
            None,
            Some("boi-preauth-ret-01::is".parse().unwrap()),
        )),
    )
    .await;
    let err = match result {
        Ok(_) => panic!("missing contract alias must fail"),
        Err(err) => err,
    };
    let message = expect_app_not_found(err, "contract_alias_not_found");
    assert!(message.contains("boi-preauth-ret-01::is"));
}
#[tokio::test]
async fn multisig_contract_propose_rejects_signer_missing_from_live_spec() {
    let (
        state,
        multisig_account_id,
        authority_account_id,
        _signer_two_id,
        _alias_literal,
        authority_keypair,
    ) = multisig_contract_test_fixture();
    install_contract_instance(
        state.as_ref(),
        &authority_account_id,
        &authority_keypair,
        &derived_universal_contract_address(&authority_account_id, 1),
    );
    let contract_address = derived_universal_contract_address(&authority_account_id, 1);
    let outsider = checked_multisig_selector_account_id(0x6b);
    let err = handle_post_contract_call_multisig_propose(
        Arc::new("multisig-selector-test".parse().unwrap()),
        build_queue(),
        state,
        MaybeTelemetry::disabled(),
        NoritoJson(MultisigContractCallProposeDto {
            selector: MultisigAccountSelectorDto {
                multisig_account_id: Some(multisig_account_id.clone()),
                multisig_account_alias: None,
            },
            signer_account_id: outsider.clone(),
            public_key_hex: None,
            signature_b64: None,
            creation_time_ms: Some(1_700_000_000_234),
            contract_address: Some(contract_address),
            contract_alias: None,
            entrypoint: "main".to_owned(),
            payload: None,
            fee_payment: dm::FeePaymentIntent::authority(Vec::new(), NonZeroU64::new(10_000)),
        }),
    )
    .await
    .unwrap_err();
    let message = expect_app_conflict(err, "multisig_signer_not_in_spec");
    assert!(message.contains(&outsider.to_string()));
    assert!(message.contains(&multisig_account_id.to_string()));
}
#[tokio::test]
async fn multisig_spec_uses_native_account_state_when_metadata_is_missing() {
    let BareMultisigFixture {
        world,
        multisig_account_id,
        signer_ids,
        alias_literal,
        spec,
        ..
    } = bare_multisig_fixture(&[0x6c, 0x6d], 2, false);
    let state = build_state(world);
    bind_account_alias_for_test(&state, &multisig_account_id, &alias_literal);
    let resolve_authority = signer_ids[0].clone();
    grant_account_alias_resolve_for_test(&state, &resolve_authority, &alias_literal);
    let JsonBody(response) = handle_post_multisig_spec_for_authority(
        state,
        multisig_spec_request(alias_selector(&alias_literal)),
        resolve_authority,
    )
    .await
    .unwrap();
    assert_eq!(response.resolved_multisig_account_id, multisig_account_id);
    assert_eq!(response.spec, spec);
}
#[tokio::test]
async fn multisig_spec_rejects_metadata_without_native_account_state() {
    let (mut world, multisig_account_id, _signer_one, _signer_two, _alias, _active_hash) =
        multisig_test_world();
    let mut smart_contract_state = world.smart_contract_state_mut_for_testing().block();
    assert!(
        smart_contract_state
            .remove(multisig_account_state_contract_key(&multisig_account_id))
            .is_some()
    );
    smart_contract_state.commit();
    let error = handle_post_multisig_spec(
        build_state(world),
        NoritoJson(multisig_spec_request(concrete_selector(
            multisig_account_id,
        ))),
    )
    .await
    .unwrap_err();
    let message = expect_app_conflict(error, "multisig_account_not_authority");
    assert!(message.contains("not a multisig authority"));
}
#[tokio::test]
async fn multisig_spec_rejects_metadata_native_state_disagreement() {
    let (mut world, multisig_account_id, signer_one, signer_two, _alias, _active_hash) =
        multisig_test_world();
    let divergent_spec = MultisigSpec {
        signatories: BTreeMap::from([(signer_one, 1_u8), (signer_two, 1_u8)]),
        quorum: NonZeroU16::new(2).unwrap(),
        transaction_ttl_ms: NonZeroU64::new(120_000).unwrap(),
    };
    insert_native_multisig_account_state(
        &mut world,
        &multisig_account_id,
        Some(DomainId::try_new("banka", "universal").unwrap()),
        &divergent_spec,
    );
    let error = handle_post_multisig_spec(
        build_state(world),
        NoritoJson(multisig_spec_request(concrete_selector(
            multisig_account_id,
        ))),
    )
    .await
    .unwrap_err();
    let message = expect_conversion(error);
    assert!(message.contains("disagrees with canonical native account state"));
}
#[test]
fn multisig_status_filters_are_canonical_and_fail_closed() {
    let statuses =
        requested_multisig_statuses(&["COLLECTING_SIGNATURES".to_owned(), "CANCELED".to_owned()])
            .unwrap();
    assert_eq!(
        statuses,
        BTreeSet::from(["CANCELED".to_owned(), "COLLECTING_SIGNATURES".to_owned(),])
    );
    for status in [
        "READY_TO_SUBMIT",
        " ",
        "collecting_signatures",
        " CANCELED ",
    ] {
        let error = requested_multisig_statuses(&[status.to_owned()]).unwrap_err();
        assert!(matches!(
            error,
            Error::AppQueryValidation {
                code: "multisig_status_invalid",
                ..
            }
        ));
    }
    for statuses in [
        vec!["FINALIZED".to_owned(), "FINALIZED".to_owned()],
        vec![
            "COLLECTING_SIGNATURES".to_owned(),
            "FINALIZED".to_owned(),
            "CANCELED".to_owned(),
            "EXPIRED".to_owned(),
            "FINALIZED".to_owned(),
        ],
    ] {
        assert!(requested_multisig_statuses(&statuses).is_err());
    }
}
#[tokio::test]
async fn multisig_read_endpoints_match_alias_and_concrete_resolution() {
    let (world, multisig_account_id, signer_one_id, _signer_two_id, alias_literal, active_hash) =
        multisig_test_world();
    let state = build_state(world);
    grant_account_alias_resolve_for_test(&state, &signer_one_id, &alias_literal);
    let JsonBody(alias_spec) = handle_post_multisig_spec_for_authority(
        state.clone(),
        multisig_spec_request(alias_selector(&alias_literal)),
        signer_one_id.clone(),
    )
    .await
    .unwrap();
    let JsonBody(concrete_spec) = handle_post_multisig_spec(
        state.clone(),
        NoritoJson(multisig_spec_request(concrete_selector(
            multisig_account_id.clone(),
        ))),
    )
    .await
    .unwrap();
    assert_eq!(
        alias_spec.resolved_multisig_account_id,
        concrete_spec.resolved_multisig_account_id
    );
    assert_eq!(alias_spec.spec, concrete_spec.spec);
    let JsonBody(alias_query) = handle_post_multisig_proposals_query_for_authority(
        state.clone(),
        multisig_proposals_query_request(
            alias_selector(&alias_literal),
            vec!["COLLECTING_SIGNATURES".to_owned()],
            None,
            None,
        ),
        signer_one_id.clone(),
    )
    .await
    .unwrap();
    let JsonBody(concrete_query) = handle_post_multisig_proposals_query(
        state.clone(),
        NoritoJson(multisig_proposals_query_request(
            concrete_selector(multisig_account_id.clone()),
            vec!["COLLECTING_SIGNATURES".to_owned()],
            None,
            None,
        )),
    )
    .await
    .unwrap();
    assert_eq!(
        alias_query.resolved_multisig_account_id,
        concrete_query.resolved_multisig_account_id
    );
    assert_eq!(alias_query.proposals.len(), 1);
    assert_eq!(alias_query.proposals, concrete_query.proposals);
    assert_eq!(alias_query.proposals[0].proposal_id, active_hash);
    let JsonBody(alias_resolve) = handle_post_multisig_proposals_resolve_for_authority(
        state.clone(),
        multisig_proposals_resolve_request(
            alias_selector(&alias_literal),
            Some(active_hash.clone()),
            None,
        ),
        signer_one_id,
    )
    .await
    .unwrap();
    let JsonBody(concrete_resolve) = handle_post_multisig_proposals_resolve(
        state,
        NoritoJson(multisig_proposals_resolve_request(
            concrete_selector(multisig_account_id),
            None,
            Some(active_hash.clone()),
        )),
    )
    .await
    .unwrap();
    assert_eq!(
        alias_resolve.resolved_multisig_account_id,
        concrete_resolve.resolved_multisig_account_id
    );
    assert_eq!(alias_resolve.instructions_hash, active_hash);
    assert_eq!(alias_resolve.proposal, concrete_resolve.proposal);
}
#[tokio::test]
async fn multisig_proposals_query_is_bounded_and_cursor_is_context_bound() {
    let (world, multisig_account_id, signer_one, _signer_two, alias_literal, active_hash) =
        multisig_test_world();
    let state = build_state(world);
    grant_account_alias_resolve_for_test(&state, &signer_one, &alias_literal);
    let JsonBody(first) = handle_post_multisig_proposals_query_for_authority(
        state.clone(),
        multisig_proposals_query_request(alias_selector(&alias_literal), Vec::new(), None, Some(1)),
        signer_one,
    )
    .await
    .unwrap();
    assert_eq!(first.proposals.len(), 1);
    assert_eq!(first.proposals[0].instructions_hash, active_hash);
    let cursor = first.next_cursor.unwrap();
    assert!(cursor.len() <= MULTISIG_PROPOSALS_CURSOR_MAX_BYTES);
    let JsonBody(second) = handle_post_multisig_proposals_query(
        state.clone(),
        NoritoJson(multisig_proposals_query_request(
            concrete_selector(multisig_account_id.clone()),
            Vec::new(),
            Some(cursor.clone()),
            Some(1),
        )),
    )
    .await
    .unwrap();
    assert_eq!(second.proposals.len(), 1);
    assert_ne!(second.proposals[0].instructions_hash, active_hash);
    assert!(second.next_cursor.is_none());
    for (cursor, statuses) in [
        (format!("A{}", &cursor[1..]), Vec::new()),
        (
            "A".repeat(MULTISIG_PROPOSALS_CURSOR_MAX_BYTES + 1),
            Vec::new(),
        ),
        (cursor.clone(), vec!["EXPIRED".to_owned()]),
    ] {
        let error = handle_post_multisig_proposals_query(
            state.clone(),
            NoritoJson(multisig_proposals_query_request(
                concrete_selector(multisig_account_id.clone()),
                statuses,
                Some(cursor),
                Some(1),
            )),
        )
        .await
        .unwrap_err();
        assert!(matches!(
            error,
            Error::AppQueryValidation {
                code: "multisig_cursor_invalid",
                ..
            }
        ));
    }
    let other_account = checked_multisig_selector_account_id(0x6e);
    assert!(decode_multisig_proposals_cursor(&cursor, &other_account, &BTreeSet::new()).is_err());
    let nonexistent_hash = HashOf::new(&vec![dm::InstructionBox::from(dm::Log::new(
        dm::Level::INFO,
        "nonexistent cursor boundary".to_owned(),
    ))])
    .to_string();
    let expired_statuses = BTreeSet::from(["EXPIRED".to_owned()]);
    for forged in [
        MultisigProposalsCursor {
            multisig_account_fingerprint: multisig_account_fingerprint(&multisig_account_id),
            proposed_at_ms: 1_700_000_000_000,
            instructions_hash: nonexistent_hash,
            status_fingerprint: multisig_status_fingerprint(&BTreeSet::new()),
        },
        MultisigProposalsCursor {
            multisig_account_fingerprint: multisig_account_fingerprint(&multisig_account_id),
            proposed_at_ms: 1_700_000_000_001,
            instructions_hash: active_hash.clone(),
            status_fingerprint: multisig_status_fingerprint(&BTreeSet::new()),
        },
    ] {
        let error = handle_post_multisig_proposals_query(
            state.clone(),
            NoritoJson(multisig_proposals_query_request(
                concrete_selector(multisig_account_id.clone()),
                Vec::new(),
                Some(encode_multisig_proposals_cursor(&forged)),
                Some(1),
            )),
        )
        .await
        .unwrap_err();
        let message = expect_app_validation(error, "multisig_cursor_invalid");
        assert!(message.contains("boundary is not present"));
    }
    let filter_rebound_cursor = encode_multisig_proposals_cursor(&MultisigProposalsCursor {
        multisig_account_fingerprint: multisig_account_fingerprint(&multisig_account_id),
        proposed_at_ms: 1_700_000_000_000,
        instructions_hash: active_hash,
        status_fingerprint: multisig_status_fingerprint(&expired_statuses),
    });
    let error = handle_post_multisig_proposals_query(
        state.clone(),
        NoritoJson(multisig_proposals_query_request(
            concrete_selector(multisig_account_id.clone()),
            vec!["EXPIRED".to_owned()],
            Some(filter_rebound_cursor),
            Some(1),
        )),
    )
    .await
    .expect_err(
        "recomputing the filter fingerprint must not admit a boundary excluded by that filter",
    );
    let message = expect_app_validation(error, "multisig_cursor_invalid");
    assert!(message.contains("boundary is not present"));
    for limit in [0, MULTISIG_PROPOSALS_MAX_PAGE_LIMIT + 1] {
        let error = handle_post_multisig_proposals_query(
            state.clone(),
            NoritoJson(multisig_proposals_query_request(
                concrete_selector(multisig_account_id.clone()),
                Vec::new(),
                None,
                Some(limit),
            )),
        )
        .await
        .unwrap_err();
        assert!(matches!(
            error,
            Error::AppQueryValidation {
                code: "multisig_limit_invalid",
                ..
            }
        ));
    }
}
#[tokio::test]
async fn multisig_reads_fail_closed_on_cross_account_proposal_state_tamper() {
    let (mut world, multisig_account_id, _signer_one, _signer_two, _alias, active_hash) =
        multisig_test_world();
    let instructions = vec![dm::Log::new(dm::Level::INFO, "active".to_owned()).into()];
    let instructions_hash = active_hash
        .parse::<HashOf<Vec<dm::InstructionBox>>>()
        .unwrap();
    assert_eq!(HashOf::new(&instructions), instructions_hash);
    let foreign_account = checked_multisig_selector_account_id(0x6f);
    world.smart_contract_state_mut_for_testing().insert(
        multisig_proposal_state_contract_key(&multisig_account_id, &instructions_hash),
        norito::to_bytes(
            &iroha_executor_data_model::isi::multisig::MultisigProposalState::new(
                foreign_account,
                instructions_hash,
                instructions,
                1_700_000_000_000,
                4_000_000_000_000,
                BTreeSet::new(),
                None,
            ),
        )
        .unwrap(),
    );
    let error = handle_post_multisig_proposals_resolve(
        build_state(world),
        NoritoJson(multisig_proposals_resolve_request(
            concrete_selector(multisig_account_id),
            Some(active_hash),
            None,
        )),
    )
    .await
    .unwrap_err();
    assert!(matches!(
        error,
        Error::Query(iroha_data_model::ValidationFail::QueryFailed(
            iroha_data_model::query::error::QueryExecutionFail::Conversion(_)
        ))
    ));
}
#[tokio::test]
async fn multisig_get_fails_closed_on_conflicting_active_and_terminal_state() {
    use iroha_executor_data_model::isi::multisig::{
        MultisigProposalTerminalState, MultisigProposalTerminalStatus,
    };
    let (mut world, multisig_account_id, signer_one, _signer_two, _alias, active_hash) =
        multisig_test_world();
    let instructions = vec![dm::Log::new(dm::Level::INFO, "active".to_owned()).into()];
    let instructions_hash = active_hash
        .parse::<HashOf<Vec<dm::InstructionBox>>>()
        .unwrap();
    assert_eq!(HashOf::new(&instructions), instructions_hash);
    let terminal = MultisigProposalTerminalState::new(
        multisig_account_id.clone(),
        instructions_hash,
        MultisigProposalValue::new(
            instructions,
            1_700_000_000_000,
            4_000_000_000_000,
            BTreeSet::from([signer_one]),
            None,
        ),
        MultisigProposalTerminalStatus::Canceled,
        1_700_000_000_010,
    );
    world.smart_contract_state_mut_for_testing().insert(
        multisig_proposal_terminal_state_contract_key(&multisig_account_id, &instructions_hash),
        norito::to_bytes(&terminal).unwrap(),
    );
    let error = handle_post_multisig_proposals_resolve(
        build_state(world),
        NoritoJson(multisig_proposals_resolve_request(
            concrete_selector(multisig_account_id),
            Some(active_hash),
            None,
        )),
    )
    .await
    .unwrap_err();
    let message = expect_conversion(error);
    assert!(message.contains("conflicting active and terminal state"));
}
#[tokio::test]
async fn multisig_read_endpoints_return_terminal_canceled_state() {
    let (
        mut world,
        multisig_account_id,
        signer_one_id,
        _signer_two_id,
        alias_literal,
        _active_hash,
    ) = multisig_test_world();
    let canceled_instructions = vec![dm::Log::new(dm::Level::INFO, "canceled".to_owned()).into()];
    let canceled_hash = HashOf::new(&canceled_instructions).to_string();
    let canceled_value = iroha_executor_data_model::isi::multisig::MultisigProposalValue::new(
        canceled_instructions,
        1_700_000_000_222,
        4_000_000_000_000,
        BTreeSet::from([signer_one_id.clone()]),
        None,
    );
    world.smart_contract_state_mut_for_testing().insert(
        multisig_proposal_terminal_state_contract_key(
            &multisig_account_id,
            &canceled_hash
                .parse::<HashOf<Vec<dm::InstructionBox>>>()
                .unwrap(),
        ),
        norito::to_bytes(
            &iroha_executor_data_model::isi::multisig::MultisigProposalTerminalState::new(
                multisig_account_id.clone(),
                canceled_hash
                    .parse::<HashOf<Vec<dm::InstructionBox>>>()
                    .unwrap(),
                canceled_value.clone(),
                iroha_executor_data_model::isi::multisig::MultisigProposalTerminalStatus::Canceled,
                1_700_000_000_333,
            ),
        )
        .unwrap(),
    );
    let state = build_state(world);
    grant_account_alias_resolve_for_test(&state, &signer_one_id, &alias_literal);
    let JsonBody(query_response) = handle_post_multisig_proposals_query_for_authority(
        state.clone(),
        multisig_proposals_query_request(
            alias_selector(&alias_literal),
            vec!["CANCELED".to_owned()],
            None,
            None,
        ),
        signer_one_id.clone(),
    )
    .await
    .unwrap();
    assert_eq!(query_response.proposals.len(), 1);
    assert_eq!(query_response.proposals[0].proposal_id, canceled_hash);
    assert_eq!(query_response.proposals[0].status, "CANCELED");
    assert_eq!(
        query_response.proposals[0].terminal_at_ms,
        Some(1_700_000_000_333)
    );
    let JsonBody(resolve_response) = handle_post_multisig_proposals_resolve_for_authority(
        state,
        multisig_proposals_resolve_request(
            alias_selector(&alias_literal),
            Some(canceled_hash.clone()),
            None,
        ),
        signer_one_id,
    )
    .await
    .unwrap();
    assert_eq!(resolve_response.proposal_id, canceled_hash);
    assert_eq!(resolve_response.status, "CANCELED");
    assert_eq!(resolve_response.terminal_at_ms, Some(1_700_000_000_333));
    assert_eq!(resolve_response.proposal, canceled_value);
}
#[tokio::test]
async fn multisig_proposals_query_and_resolve_include_asset_transfer_control_intent() {
    let (
        mut world,
        multisig_account_id,
        _signer_one_id,
        signer_two_id,
        _alias_literal,
        _active_hash,
    ) = multisig_test_world();
    let asset_definition_id = test_asset_definition_id();
    let freeze_hash = insert_active_multisig_proposal(
        &mut world,
        &multisig_account_id,
        vec![
            dm::SetAssetTransferAvailability::new(
                signer_two_id.clone(),
                asset_definition_id.clone(),
                3,
                dm::AssetTransferAvailability::Disabled,
                dm::AssetTransferAvailability::Disabled,
                Some("risk review".to_owned()),
            )
            .into(),
        ],
        1_700_000_000_190,
        4_000_000_000_000,
        BTreeSet::new(),
        None,
    );
    let state = build_state(world);
    let JsonBody(query_response) = handle_post_multisig_proposals_query(
        state.clone(),
        NoritoJson(multisig_proposals_query_request(
            concrete_selector(multisig_account_id.clone()),
            vec!["COLLECTING_SIGNATURES".to_owned()],
            None,
            None,
        )),
    )
    .await
    .unwrap();
    let query_item = query_response
        .proposals
        .iter()
        .find(|item| item.instructions_hash == freeze_hash)
        .unwrap();
    assert_eq!(query_item.operation_type, "ASSET_TRANSFER_AVAILABILITY");
    let query_intent = query_item
        .intent
        .clone()
        .unwrap()
        .try_into_any_norito::<norito::json::Value>()
        .unwrap();
    assert_eq!(
        query_intent["account_id"].as_str(),
        Some(signer_two_id.to_string().as_str())
    );
    assert_eq!(query_intent["expected_revision"].as_u64(), Some(3));
    assert_eq!(query_intent["incoming"].as_str(), Some("Disabled"));
    assert_eq!(query_intent["outgoing"].as_str(), Some("Disabled"));
    assert_eq!(query_intent["reason"].as_str(), Some("risk review"));
    let JsonBody(resolve_response) = handle_post_multisig_proposals_resolve(
        state,
        NoritoJson(multisig_proposals_resolve_request(
            concrete_selector(multisig_account_id),
            Some(freeze_hash),
            None,
        )),
    )
    .await
    .unwrap();
    assert_eq!(
        resolve_response.operation_type,
        "ASSET_TRANSFER_AVAILABILITY"
    );
    let resolve_intent = resolve_response
        .intent
        .unwrap()
        .try_into_any_norito::<norito::json::Value>()
        .unwrap();
    assert_eq!(
        resolve_intent["asset_definition_id"].as_str(),
        Some(asset_definition_id.to_string().as_str())
    );
    assert_eq!(resolve_intent["outgoing"].as_str(), Some("Disabled"));
}
#[tokio::test]
async fn multisig_proposals_query_and_resolve_do_not_project_retired_pacs009_markers() {
    let (
        mut world,
        multisig_account_id,
        _signer_one_id,
        _signer_two_id,
        _alias_literal,
        _active_hash,
    ) = multisig_test_world();
    let asset_definition_id = test_asset_definition_id().to_string();
    let pacs009_marker_payload = norito::json::to_string_pretty(&norito::json!({
        "instruction_id": "pacs-1",
        "asset_id": (asset_definition_id),
        "amount": "25",
        "to_account_id": (multisig_account_id.to_string()),
        "mint_intent": "pacs009",
    }))
    .unwrap();
    let pacs009_hash = insert_active_multisig_proposal(
        &mut world,
        &multisig_account_id,
        vec![
            dm::Mint::asset_quantity(25_u32, test_asset_id_for(&multisig_account_id)).into(),
            dm::Log::new(
                dm::Level::INFO,
                format!("PAYNET_PACS009_MINT_V1:{pacs009_marker_payload}"),
            )
            .into(),
        ],
        1_700_000_000_195,
        4_000_000_000_000,
        BTreeSet::new(),
        None,
    );
    let state = build_state(world);
    let JsonBody(query_response) = handle_post_multisig_proposals_query(
        state.clone(),
        NoritoJson(multisig_proposals_query_request(
            concrete_selector(multisig_account_id.clone()),
            vec!["COLLECTING_SIGNATURES".to_owned()],
            None,
            None,
        )),
    )
    .await
    .unwrap();
    let query_item = query_response
        .proposals
        .iter()
        .find(|item| item.instructions_hash == pacs009_hash)
        .unwrap();
    assert_eq!(query_item.operation_type, "MINT");
    assert!(query_item.intent.is_none(),);
    let JsonBody(resolve_response) = handle_post_multisig_proposals_resolve(
        state,
        NoritoJson(multisig_proposals_resolve_request(
            concrete_selector(multisig_account_id.clone()),
            Some(pacs009_hash),
            None,
        )),
    )
    .await
    .unwrap();
    assert_eq!(resolve_response.operation_type, "MINT");
    assert!(resolve_response.intent.is_none());
}
#[tokio::test]
async fn asset_transfer_control_get_returns_stored_state_and_usage() {
    let authority = checked_multisig_selector_account_id(0x70);
    let domain_id: DomainId = DomainId::try_new("banka", "universal").unwrap();
    let scoped_account_id = checked_multisig_selector_account_id(0x71);
    let controlled_account_id: dm::AccountId = scoped_account_id.clone().into();
    let asset_definition_id = test_asset_definition_id();
    let definition = dm::AssetDefinition::numeric(asset_definition_id.clone()).build(&authority);
    let domain = Domain::new(domain_id).build(&authority);
    let record = dm::AssetTransferControlRecord {
        asset_definition_id: asset_definition_id.clone(),
        availability_revision: 5,
        incoming_availability: dm::AssetTransferAvailability::Disabled,
        outgoing_availability: dm::AssetTransferAvailability::Enabled,
        availability_reason: Some("inbound review".to_owned()),
        blacklisted: false,
        holding_limit: Some(1_000_u32.into()),
        limits: vec![
            dm::AssetTransferLimit {
                window: dm::AssetTransferControlWindow::Day,
                cap_amount: Some(100_u32.into()),
            },
            dm::AssetTransferLimit {
                window: dm::AssetTransferControlWindow::Week,
                cap_amount: Some(500_u32.into()),
            },
        ],
        usages: vec![dm::AssetTransferUsageBucket {
            window: dm::AssetTransferControlWindow::Day,
            bucket_start_ms: 1_700_000_000_000,
            spent_amount: 25_u32.into(),
        }],
        updated_at_ms: Some(1_700_000_100_000),
    };
    let mut metadata = Metadata::default();
    metadata.insert(
        Name::from_str(dm::ASSET_TRANSFER_CONTROL_METADATA_KEY).unwrap(),
        IrohaJson::new(dm::AssetTransferControlStoreV1 {
            controls: vec![record],
        }),
    );
    let account = Account::new(scoped_account_id.account().clone())
        .with_metadata(metadata)
        .build(&authority);
    let state = build_state(World::with([domain], [account], [definition]));
    let JsonBody(response) = handle_post_asset_transfer_control_get(
        state,
        NoritoJson(AssetTransferControlGetRequestDto {
            account_id: controlled_account_id,
            asset_definition_id,
        }),
    )
    .await
    .unwrap();
    assert_eq!(response.control.availability_revision, 5);
    assert_eq!(
        response.control.incoming,
        dm::AssetTransferAvailability::Disabled
    );
    assert_eq!(
        response.control.outgoing,
        dm::AssetTransferAvailability::Enabled
    );
    assert_eq!(
        response.control.availability_reason.as_deref(),
        Some("inbound review")
    );
    assert!(!response.control.blacklisted);
    assert_eq!(response.control.limits.len(), 2);
    assert_eq!(response.control.limits[0].window, "DAY");
    assert_eq!(
        response.control.limits[0].cap_amount.as_ref(),
        Some(&Quantity::from(100_u32))
    );
    assert_eq!(response.usages.len(), 1);
    assert_eq!(response.usages[0].window, "DAY");
    assert_eq!(response.usages[0].spent_amount, Quantity::from(25_u32));
    assert_eq!(
        response.usages[0].cap_amount.as_ref(),
        Some(&Quantity::from(100_u32))
    );
    assert_eq!(
        response.usages[0].bucket_start,
        format_unix_timestamp_ms_rfc3339(1_700_000_000_000).unwrap()
    );
    assert_eq!(
        response.control.updated_at.as_deref(),
        Some(
            format_unix_timestamp_ms_rfc3339(1_700_000_100_000)
                .unwrap()
                .as_str()
        )
    );
}
#[tokio::test]
async fn multisig_approve_prepares_with_concrete_selector_and_returns_resolved_account_id() {
    let (world, multisig_account_id, _signer_one_id, signer_two_id, _alias_literal, active_hash) =
        multisig_test_world();
    let state = build_state(world);
    let response = handle_post_contract_call_multisig_approve(
        Arc::new("multisig-selector-test".parse().unwrap()),
        build_queue(),
        state,
        MaybeTelemetry::disabled(),
        NoritoJson(MultisigContractCallApproveDto {
            selector: concrete_selector(multisig_account_id.clone()),
            signer_account_id: signer_two_id.clone(),
            public_key_hex: None,
            signature_b64: None,
            creation_time_ms: Some(1_700_000_000_123),
            fee_payment: dm::FeePaymentIntent::authority(Vec::new(), None),
            proposal_id: Some(active_hash.clone()),
            instructions_hash: None,
        }),
    )
    .await
    .unwrap();
    let payload = decode_json_response(response).await;
    assert_eq!(payload["ok"].as_bool(), Some(true));
    assert_eq!(payload["submitted"].as_bool(), Some(false));
    assert_eq!(
        payload["resolved_multisig_account_id"].as_str(),
        Some(multisig_account_id.to_string().as_str())
    );
    assert_eq!(payload["proposal_id"].as_str(), Some(active_hash.as_str()));
    assert_eq!(
        payload["instructions_hash"].as_str(),
        Some(active_hash.as_str())
    );
    assert!(payload["signing_message_b64"].as_str().is_some());
}
#[tokio::test]
async fn multisig_cancel_prepares_with_concrete_selector_and_returns_cancel_proposal_hash() {
    let (world, multisig_account_id, _signer_one_id, signer_two_id, _alias_literal, active_hash) =
        multisig_test_world();
    let state = build_state(world);
    let response = handle_post_multisig_cancel(
        Arc::new("multisig-selector-test".parse().unwrap()),
        build_queue(),
        state,
        MaybeTelemetry::disabled(),
        NoritoJson(MultisigCancelRequestDto {
            selector: concrete_selector(multisig_account_id.clone()),
            signer_account_id: signer_two_id.clone(),
            public_key_hex: None,
            signature_b64: None,
            creation_time_ms: Some(1_700_000_000_124),
            fee_payment: dm::FeePaymentIntent::authority(Vec::new(), None),
            proposal_id: Some(active_hash.clone()),
            instructions_hash: None,
        }),
    )
    .await
    .unwrap();
    let payload = decode_json_response(response).await;
    assert_eq!(payload["ok"].as_bool(), Some(true));
    assert_eq!(payload["submitted"].as_bool(), Some(false));
    assert_eq!(payload["action"].as_str(), Some("PROPOSE"));
    assert_eq!(
        payload["resolved_multisig_account_id"].as_str(),
        Some(multisig_account_id.to_string().as_str())
    );
    assert_eq!(
        payload["target_proposal_id"].as_str(),
        Some(active_hash.as_str())
    );
    assert_eq!(
        payload["target_instructions_hash"].as_str(),
        Some(active_hash.as_str())
    );
    assert!(payload["cancel_proposal_id"].as_str().is_some());
    assert!(payload["cancel_instructions_hash"].as_str().is_some());
    assert!(payload["signing_message_b64"].as_str().is_some());
}
#[tokio::test]
async fn multisig_cancel_approves_existing_cancel_proposal() {
    let (mut world, multisig_account_id, signer_one_id, signer_two_id, _alias_literal, active_hash) =
        multisig_test_world();
    let target_hash = active_hash
        .parse::<HashOf<Vec<dm::InstructionBox>>>()
        .unwrap();
    let cancel_instructions = vec![dm::InstructionBox::from(
        iroha_executor_data_model::isi::multisig::MultisigCancel::new(
            multisig_account_id.clone(),
            target_hash,
        ),
    )];
    let cancel_hash = HashOf::new(&cancel_instructions);
    world.smart_contract_state_mut_for_testing().insert(
        multisig_proposal_state_contract_key(&multisig_account_id, &cancel_hash),
        norito::to_bytes(
            &iroha_executor_data_model::isi::multisig::MultisigProposalState::new(
                multisig_account_id.clone(),
                cancel_hash,
                cancel_instructions,
                1_700_000_000_100,
                4_000_000_000_000,
                BTreeSet::from([signer_one_id]),
                None,
            ),
        )
        .unwrap(),
    );
    let state = build_state(world);
    let response = handle_post_multisig_cancel(
        Arc::new("multisig-selector-test".parse().unwrap()),
        build_queue(),
        state,
        MaybeTelemetry::disabled(),
        NoritoJson(MultisigCancelRequestDto {
            selector: concrete_selector(multisig_account_id.clone()),
            signer_account_id: signer_two_id,
            public_key_hex: None,
            signature_b64: None,
            creation_time_ms: Some(1_700_000_000_125),
            fee_payment: dm::FeePaymentIntent::authority(Vec::new(), None),
            proposal_id: Some(active_hash),
            instructions_hash: None,
        }),
    )
    .await
    .unwrap();
    let payload = decode_json_response(response).await;
    assert_eq!(payload["ok"].as_bool(), Some(true));
    assert_eq!(payload["submitted"].as_bool(), Some(false));
    assert_eq!(payload["action"].as_str(), Some("APPROVE"));
    assert_eq!(
        payload["cancel_proposal_id"].as_str(),
        Some(cancel_hash.to_string().as_str())
    );
    assert_eq!(
        payload["cancel_instructions_hash"].as_str(),
        Some(cancel_hash.to_string().as_str())
    );
    assert!(payload["signing_message_b64"].as_str().is_some());
}
#[tokio::test]
async fn multisig_propose_prepares_with_concrete_selector_and_returns_resolved_account_id() {
    let (
        state,
        multisig_account_id,
        authority_account_id,
        signer_two_id,
        _alias_literal,
        authority_keypair,
    ) = multisig_contract_test_fixture();
    install_contract_instance(
        state.as_ref(),
        &authority_account_id,
        &authority_keypair,
        &derived_universal_contract_address(&authority_account_id, 1),
    );
    let contract_address = derived_universal_contract_address(&authority_account_id, 1);
    let response = handle_post_contract_call_multisig_propose(
        Arc::new("multisig-selector-test".parse().unwrap()),
        build_queue(),
        state,
        MaybeTelemetry::disabled(),
        NoritoJson(MultisigContractCallProposeDto {
            selector: concrete_selector(multisig_account_id.clone()),
            signer_account_id: signer_two_id,
            public_key_hex: None,
            signature_b64: None,
            creation_time_ms: Some(1_700_000_000_234),
            contract_address: Some(contract_address),
            contract_alias: None,
            entrypoint: "main".to_owned(),
            payload: None,
            fee_payment: dm::FeePaymentIntent::authority(Vec::new(), NonZeroU64::new(10_000)),
        }),
    )
    .await
    .unwrap();
    let payload = decode_json_response(response).await;
    assert_eq!(payload["ok"].as_bool(), Some(true));
    assert_eq!(payload["submitted"].as_bool(), Some(false));
    assert_eq!(
        payload["resolved_multisig_account_id"].as_str(),
        Some(multisig_account_id.to_string().as_str())
    );
    let proposal_id = payload["proposal_id"].as_str().unwrap().to_owned();
    assert_eq!(
        payload["instructions_hash"].as_str(),
        Some(proposal_id.as_str())
    );
    assert!(payload["signing_message_b64"].as_str().is_some());
}
#[tokio::test]
async fn multisig_contract_propose_validates_payload_before_hashing() {
    let (
        state,
        multisig_account_id,
        authority_account_id,
        signer_two_id,
        _alias_literal,
        authority_keypair,
    ) = multisig_contract_test_fixture();
    let code = ivm::KotodamaCompiler::new()
        .compile_source(
            r#"
seiyaku BytesPayloadNormalizeTest {
  kotoage fn create(bytes alias_literal) authorize("CanEnactGovernance") {}
}
"#,
        )
        .unwrap();
    install_contract_instance_with_code(
        state.as_ref(),
        &authority_account_id,
        &authority_keypair,
        &derived_universal_contract_address(&authority_account_id, 1),
        code,
        None,
    );
    let contract_address = derived_universal_contract_address(&authority_account_id, 1);
    let request_payload = IrohaJson::new(norito::json!({
        "alias_literal": "0x62616e6b696e674063656e7472616c62616e6b"
    }));
    let response = handle_post_contract_call_multisig_propose(
        Arc::new("multisig-selector-test".parse().unwrap()),
        build_queue(),
        Arc::clone(&state),
        MaybeTelemetry::disabled(),
        NoritoJson(MultisigContractCallProposeDto {
            selector: concrete_selector(multisig_account_id.clone()),
            signer_account_id: signer_two_id,
            public_key_hex: None,
            signature_b64: None,
            creation_time_ms: Some(1_700_000_000_345),
            contract_address: Some(contract_address.clone()),
            contract_alias: None,
            entrypoint: "create".to_owned(),
            payload: Some(request_payload.clone()),
            fee_payment: dm::FeePaymentIntent::authority(Vec::new(), NonZeroU64::new(10_000)),
        }),
    )
    .await
    .unwrap();
    let response_payload = decode_json_response(response).await;
    let proposal_id = response_payload["proposal_id"].as_str().unwrap().to_owned();
    let PreparedContractCall {
        program,
        code_hash,
        manifest,
        ..
    } = prepare_contract_call(state.as_ref(), &contract_address, None).unwrap();
    let entrypoint = ensure_public_contract_entrypoint(&manifest, "create").unwrap();
    let normalized_payload = normalize_contract_payload(entrypoint, Some(&request_payload))
        .unwrap()
        .unwrap();
    let arguments = encode_contract_argument_record(
        program.prepared_contract(),
        "create",
        Some(&normalized_payload),
    )
    .unwrap();
    let (_, expected_hash) = build_multisig_contract_call_instructions(
        &multisig_account_id,
        &contract_address,
        None,
        "create",
        Some(&normalized_payload),
        arguments.as_deref(),
        &manifest,
        &code_hash,
    )
    .unwrap();
    let expected_hash = expected_hash.to_string();
    assert_eq!(proposal_id, expected_hash);
    assert_eq!(
        response_payload["instructions_hash"].as_str(),
        Some(expected_hash.as_str())
    );
}
#[tokio::test]
async fn multisig_generic_propose_prepares_with_concrete_selector() {
    let (
        state,
        multisig_account_id,
        _authority_account_id,
        signer_two_id,
        _alias_literal,
        _authority_keypair,
    ) = multisig_contract_test_fixture();
    let instruction: dm::InstructionBox =
        dm::Log::new(dm::Level::INFO, "multisig propose".to_owned()).into();
    let response = handle_post_multisig_propose(
        Arc::new("multisig-generic-propose-test".parse().unwrap()),
        build_queue(),
        state,
        MaybeTelemetry::disabled(),
        NoritoJson(multisig_propose_request(
            concrete_selector(multisig_account_id.clone()),
            signer_two_id,
            vec![instruction],
        )),
    )
    .await
    .unwrap();
    let payload = decode_json_response(response).await;
    assert_eq!(payload["ok"].as_bool(), Some(true));
    assert_eq!(payload["submitted"].as_bool(), Some(false));
    assert_eq!(
        payload["resolved_multisig_account_id"].as_str(),
        Some(multisig_account_id.to_string().as_str())
    );
    let proposal_id = payload["proposal_id"].as_str().unwrap().to_owned();
    assert_eq!(
        payload["instructions_hash"].as_str(),
        Some(proposal_id.as_str())
    );
    assert!(payload["signing_message_b64"].as_str().is_some());
}
#[tokio::test]
async fn multisig_generic_propose_rejects_incomplete_detached_signature_fields() {
    let fixture = GenericProposeSignatureFixture::new();
    assert!(
        fixture
            .rejected_signature(None, Some("AQID".to_owned()))
            .await
            .contains("public_key_hex is required")
    );
    assert!(
        fixture
            .rejected_signature(Some("00".repeat(32)), None)
            .await
            .contains("signature_b64 is required")
    );
    assert!(
        fixture
            .rejected_signature(Some("  ".to_owned()), Some("  ".to_owned()))
            .await
            .contains("public_key_hex is required")
    );
}
#[tokio::test]
async fn multisig_generic_propose_rejects_malformed_detached_signature_fields() {
    use base64::Engine as _;
    const SMALL_ORDER_PUBLIC_KEY: [u8; 32] = [
        1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        0, 0,
    ];
    const NONCANONICAL_PUBLIC_KEY: [u8; 32] = [
        0xee, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff,
        0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff,
        0xff, 0x7f,
    ];
    let fixture = GenericProposeSignatureFixture::new();
    assert!(
        fixture
            .rejected_signature(Some("not hex".to_owned()), Some("AQID".to_owned()))
            .await
            .contains("invalid public_key_hex")
    );
    for (label, public_key) in [
        ("all-zero", [0_u8; 32]),
        ("small-order", SMALL_ORDER_PUBLIC_KEY),
        ("noncanonical", NONCANONICAL_PUBLIC_KEY),
    ] {
        assert!(
            fixture
                .rejected_signature(Some(hex::encode(public_key)), Some("AQID".to_owned()))
                .await
                .contains("invalid public_key_hex"),
            "{label}"
        );
    }
    let other_keypair = checked_multisig_selector_keypair(0x72);
    let other_public_key_hex = hex::encode(other_keypair.public_key().try_to_bytes().unwrap().1);
    assert!(
        fixture
            .rejected_signature(Some(other_public_key_hex), Some("AQID".to_owned()))
            .await
            .contains("public_key_hex does not match signer_account_id")
    );
    let (_, signer_public_key) = fixture
        .signer_account_id
        .expect_single_signatory()
        .try_to_bytes()
        .unwrap();
    let signer_public_key_hex = hex::encode(signer_public_key);
    assert!(
        fixture
            .rejected_signature(
                Some(signer_public_key_hex.clone()),
                Some("not base64".to_owned()),
            )
            .await
            .contains("invalid signature_b64")
    );
    let forged_signature_b64 = base64::engine::general_purpose::STANDARD.encode([0_u8; 64]);
    assert!(
        fixture
            .rejected_signature(Some(signer_public_key_hex), Some(forged_signature_b64))
            .await
            .contains("signature payload must not be all zero")
    );
}
#[tokio::test]
async fn multisig_generic_immediate_propose_routes_inner_dataspace() {
    use base64::Engine as _;
    let (mut world, multisig_account_id, signer_account_id, _alias_literal, signer_keypair) =
        quorum_one_multisig_world();
    let chain_id: Arc<ChainId> = Arc::new("multisig-generic-immediate-route-test".parse().unwrap());
    let creation_time_ms = current_time_millis();
    let paynet_dataspace_id = DataSpaceId::new(10);
    let paynet_lane_id = LaneId::new(2);
    let inner_instructions = vec![dm::InstructionBox::from(dm::Register::domain(
        dm::Domain::new(DomainId::try_new("merchant", "paynet").unwrap()),
    ))];
    let proposal_hash = HashOf::new(&inner_instructions);
    insert_active_multisig_proposal(
        &mut world,
        &multisig_account_id,
        inner_instructions.clone(),
        creation_time_ms,
        creation_time_ms + 60_000,
        BTreeSet::new(),
        None,
    );
    let state = build_state(world);
    install_paynet_routing_state(state.as_ref());
    let (queue, mut event_receiver) = build_paynet_routing_queue();
    let fee_payment = dm::FeePaymentIntent::authority(Vec::new(), None);
    let direct_plan = multisig_immediate_execution_routing_plan(
        chain_id.as_ref(),
        queue.as_ref(),
        state.as_ref(),
        &signer_account_id,
        creation_time_ms,
        fee_payment.clone(),
        build_multisig_propose_metadata_with_validation_fee(None, None),
        dm::Executable::Instructions(ConstVec::from(inner_instructions.clone())),
        ENDPOINT_MULTISIG_PROPOSE,
    )
    .unwrap();
    assert_eq!(
        direct_plan.coordinator_route(),
        RoutingDecision::new(paynet_lane_id, paynet_dataspace_id),
    );
    let mut transaction_instructions = vec![dm::InstructionBox::from(MultisigPropose::new(
        multisig_account_id.clone(),
        inner_instructions.clone(),
        None,
    ))];
    transaction_instructions.push(dm::InstructionBox::from(MultisigApprove::new(
        multisig_account_id.clone(),
        proposal_hash,
    )));
    let mut builder = dm::TransactionBuilder::new(
        chain_id.as_ref().clone(),
        signer_account_id.clone(),
        iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
    );
    builder.set_creation_time(Duration::from_millis(creation_time_ms));
    let signed = sign_app_api_transaction(
        builder
            .with_fee_payment_intent(fee_payment.clone())
            .with_metadata(build_multisig_propose_metadata_with_validation_fee(
                None, None,
            ))
            .with_instructions(transaction_instructions),
        signer_keypair.private_key(),
        ENDPOINT_MULTISIG_PROPOSE,
    )
    .unwrap();
    let (_, public_key_bytes) = signer_keypair.public_key().to_bytes();
    let public_key_hex = hex::encode(public_key_bytes);
    let signature_b64 =
        base64::engine::general_purpose::STANDARD.encode(signed.signature().payload().payload());
    let response = handle_post_multisig_propose(
        Arc::clone(&chain_id),
        Arc::clone(&queue),
        Arc::clone(&state),
        MaybeTelemetry::disabled(),
        NoritoJson(MultisigProposeDto {
            public_key_hex: Some(public_key_hex),
            signature_b64: Some(signature_b64),
            creation_time_ms: Some(creation_time_ms),
            fee_payment,
            ..multisig_propose_request(
                concrete_selector(multisig_account_id.clone()),
                signer_account_id,
                inner_instructions,
            )
        }),
    )
    .await
    .unwrap();
    let payload = decode_json_response(response).await;
    assert_eq!(payload["submitted"].as_bool(), Some(true));
    let submitted_hash = payload["tx_hash_hex"].as_str().unwrap();
    assert_eq!(
        payload["executed_tx_hash_hex"].as_str(),
        Some(submitted_hash),
    );
    let mut queued_event = None;
    while let Ok(event) = event_receiver.try_recv() {
        let EventBox::Pipeline(PipelineEventBox::Transaction(event)) = event else {
            continue;
        };
        if matches!(event.status, TransactionStatus::Queued) {
            queued_event = Some(event);
            break;
        }
    }
    let queued_event = queued_event.unwrap();
    assert_eq!(
        RoutingDecision::new(queued_event.lane_id, queued_event.dataspace_id),
        RoutingDecision::new(paynet_lane_id, paynet_dataspace_id),
    );
}
#[tokio::test]
async fn multisig_generic_proposal_only_response_has_no_executed_hash() {
    use base64::Engine as _;
    let (
        mut world,
        multisig_account_id,
        signer_one_id,
        _signer_two_id,
        _alias_literal,
        _active_hash,
    ) = multisig_test_world();
    let signer_keypair = checked_multisig_selector_keypair(0x60);
    assert_eq!(
        signer_one_id.expect_single_signatory(),
        signer_keypair.public_key(),
    );
    let chain_id: Arc<ChainId> = Arc::new("multisig-generic-proposal-only-test".parse().unwrap());
    let creation_time_ms = current_time_millis();
    let instructions = vec![dm::InstructionBox::from(dm::Log::new(
        dm::Level::INFO,
        "proposal requires another signature".to_owned(),
    ))];
    insert_active_multisig_proposal(
        &mut world,
        &multisig_account_id,
        instructions.clone(),
        creation_time_ms,
        creation_time_ms + 60_000,
        BTreeSet::new(),
        None,
    );
    let state = build_state(world);
    let fee_payment = dm::FeePaymentIntent::authority(Vec::new(), None);
    let mut builder = dm::TransactionBuilder::new(
        chain_id.as_ref().clone(),
        signer_one_id.clone(),
        iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
    );
    builder.set_creation_time(Duration::from_millis(creation_time_ms));
    let signed = sign_app_api_transaction(
        builder
            .with_fee_payment_intent(fee_payment.clone())
            .with_metadata(build_multisig_propose_metadata_with_validation_fee(
                None, None,
            ))
            .with_instructions([dm::InstructionBox::from(MultisigPropose::new(
                multisig_account_id.clone(),
                instructions.clone(),
                None,
            ))]),
        signer_keypair.private_key(),
        ENDPOINT_MULTISIG_PROPOSE,
    )
    .unwrap();
    let (_, public_key_bytes) = signer_keypair.public_key().to_bytes();
    let public_key_hex = hex::encode(public_key_bytes);
    let signature_b64 =
        base64::engine::general_purpose::STANDARD.encode(signed.signature().payload().payload());
    let response = handle_post_multisig_propose(
        chain_id,
        build_queue(),
        state,
        MaybeTelemetry::disabled(),
        NoritoJson(MultisigProposeDto {
            public_key_hex: Some(public_key_hex),
            signature_b64: Some(signature_b64),
            creation_time_ms: Some(creation_time_ms),
            fee_payment,
            ..multisig_propose_request(
                concrete_selector(multisig_account_id.clone()),
                signer_one_id,
                instructions,
            )
        }),
    )
    .await
    .unwrap();
    let payload = decode_json_response(response).await;
    assert_eq!(payload["submitted"].as_bool(), Some(true));
    assert!(payload["tx_hash_hex"].as_str().is_some());
    assert!(payload["executed_tx_hash_hex"].is_null(),);
}
#[test]
fn multisig_immediate_contract_call_plan_routes_contract_dataspace() {
    let (world, _multisig_account_id, signer_account_id, _alias_literal, _signer_keypair) =
        quorum_one_multisig_world();
    let state = build_state(world);
    install_paynet_routing_state(state.as_ref());
    let (queue, _event_receiver) = build_paynet_routing_queue();
    let chain_id: ChainId = "multisig-contract-immediate-route-test".parse().unwrap();
    let paynet_dataspace_id = DataSpaceId::new(10);
    let paynet_lane_id = LaneId::new(2);
    let contract_address = iroha_data_model::smart_contract::ContractAddress::derive(
        0,
        &signer_account_id,
        7,
        paynet_dataspace_id,
    )
    .unwrap();
    let plan = multisig_immediate_execution_routing_plan(
        &chain_id,
        queue.as_ref(),
        state.as_ref(),
        &signer_account_id,
        current_time_millis(),
        dm::FeePaymentIntent::authority(Vec::new(), None),
        Metadata::default(),
        dm::Executable::ContractCall(
            iroha_data_model::transaction::executable::ContractInvocation {
                contract_address,
                expected_code_hash: Hash::prehashed([0_u8; 32]),
                entrypoint: "main".to_owned(),
                arguments: None,
            },
        ),
        ENDPOINT_CONTRACTS_CALL_MULTISIG_PROPOSE,
    )
    .unwrap();
    assert_eq!(
        plan.coordinator_route(),
        RoutingDecision::new(paynet_lane_id, paynet_dataspace_id),
    );
}
#[test]
fn multisig_generic_propose_does_not_deserialize_private_keys() {
    norito::json::from_str::<MultisigProposeDto>(
            r#"{"private_key":"ed01200000000000000000000000000000000000000000000000000000000000000000"}"#,
        )
        .unwrap_err();
}
#[test]
fn multisig_generic_propose_json_accepts_native_norito_instruction_strings() {
    let (signer_two_id, alias_literal) = multisig_json_selector_identity();
    let instruction: dm::InstructionBox =
        dm::Log::new(dm::Level::INFO, "native norito instruction".to_owned()).into();
    let request = multisig_propose_request(
        alias_selector(&alias_literal),
        signer_two_id,
        vec![instruction.clone()],
    );
    let raw = norito::json::to_string(&request).unwrap();
    let value: norito::json::Value = norito::json::from_str(&raw).unwrap();
    assert!(value["instructions"][0].as_str().is_some());
    let decoded: MultisigProposeDto = norito::json::from_str(&raw).unwrap();
    assert_eq!(
        norito::to_bytes(&decoded.instructions[0]).unwrap(),
        norito::to_bytes(&instruction).unwrap()
    );
}
#[test]
fn multisig_generic_propose_json_rejects_malformed_instruction_shapes_and_scalars() {
    use base64::Engine as _;
    let (signer_two_id, alias_literal) = multisig_json_selector_identity();
    let instruction: dm::InstructionBox =
        dm::Log::new(dm::Level::INFO, "valid instruction".to_owned()).into();
    let request = multisig_propose_request(
        alias_selector(&alias_literal),
        signer_two_id.clone(),
        vec![instruction],
    );
    let raw = norito::json::to_string(&request).unwrap();
    let value: norito::json::Value = norito::json::from_str(&raw).unwrap();
    let valid_instruction = value["instructions"][0].as_str().unwrap();
    let malformed_frame =
        base64::engine::general_purpose::STANDARD.encode([b'N', b'R', b'T', b'0', 0, 0]);
    for raw in [
        format!(
            "{{\"multisig_account_alias\":\"{alias_literal}\",\"signer_account_id\":\"{signer_two_id}\",\"instructions\":[\"not base64!!\"]}}"
        ),
        format!(
            "{{\"multisig_account_alias\":\"{alias_literal}\",\"signer_account_id\":\"{signer_two_id}\",\"instructions\":[{{\"unknown_instruction\":true}}]}}"
        ),
        format!(
            "{{\"multisig_account_alias\":\"{alias_literal}\",\"signer_account_id\":\"{signer_two_id}\",\"creation_time_ms\":-1,\"instructions\":[\"AQID\"]}}"
        ),
        format!(
            "{{\"multisig_account_alias\":\"{alias_literal}\",\"signer_account_id\":\"{signer_two_id}\",\"instructions\":[null]}}"
        ),
        format!(
            "{{\"multisig_account_alias\":\"{alias_literal}\",\"signer_account_id\":\"{signer_two_id}\",\"instructions\":[\"{valid_instruction}\",\"{malformed_frame}\"]}}"
        ),
    ] {
        norito::json::from_str::<MultisigProposeDto>(&raw).unwrap_err();
    }
}
#[tokio::test]
async fn multisig_generic_approve_prepares_with_concrete_selector() {
    let (world, multisig_account_id, _signer_one_id, signer_two_id, _alias_literal, active_hash) =
        multisig_test_world();
    let state = build_state(world);
    let response = handle_post_multisig_approve(
        Arc::new("multisig-generic-approve-test".parse().unwrap()),
        build_queue(),
        state,
        MaybeTelemetry::disabled(),
        NoritoJson(MultisigApproveDto {
            selector: concrete_selector(multisig_account_id.clone()),
            signer_account_id: signer_two_id,
            public_key_hex: None,
            signature_b64: None,
            creation_time_ms: Some(1_700_000_000_456),
            fee_payment: dm::FeePaymentIntent::authority(Vec::new(), None),
            proposal_id: Some(active_hash.clone()),
            instructions_hash: None,
        }),
    )
    .await
    .unwrap();
    let payload = decode_json_response(response).await;
    assert_eq!(payload["ok"].as_bool(), Some(true));
    assert_eq!(payload["submitted"].as_bool(), Some(false));
    assert_eq!(
        payload["resolved_multisig_account_id"].as_str(),
        Some(multisig_account_id.to_string().as_str())
    );
    assert_eq!(payload["proposal_id"].as_str(), Some(active_hash.as_str()));
    assert_eq!(
        payload["instructions_hash"].as_str(),
        Some(active_hash.as_str())
    );
    assert!(payload["signing_message_b64"].as_str().is_some());
}
