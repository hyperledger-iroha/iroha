use core::time::Duration;
use std::{borrow::Cow, num::NonZeroU64};

use crate::{
    queue as test_queue, settlement as test_settlement,
    sumeragi::{network_topology, status as sumeragi_status},
};
use iroha_crypto::{Hash, HashOf, KeyPair, Signature, bls_normal_aggregate_signatures};
use iroha_data_model::{
    block::{consensus as dm_consensus, consensus_v2 as dm_consensus_v2},
    nexus as dm_nexus, transaction as dm_transaction,
};
use iroha_data_model::{
    errors::AmxStage,
    events::pipeline::{BlockEventFilter, TransactionEventFilter},
    prelude::*,
    transaction::{
        ExecutableBatchItem,
        signed::{
            SealedTransactionCommitmentPayload, SealedTransactionReveal,
            SignedSealedTransactionCommitment, SignedTransaction,
            compute_sealed_transaction_commitment,
        },
    },
};
use iroha_genesis::GENESIS_DOMAIN_ID;
use iroha_primitives::json::Json;
use iroha_primitives::time::TimeSource;
use iroha_test_samples::gen_account_in;
use nonzero_ext::nonzero;

use super::*;
use crate::{
    block::event::map_sig_err_to_reason,
    governance::manifest::{LaneManifestRegistry, LaneManifestStatus},
    kura::Kura,
    query::store::LiveQueryStore,
    smartcontracts::Execute,
    state::{State, World},
    tx::AcceptedTransaction,
};

#[test]
fn merge_capable_validation_paths_source_bind_post_effect_authorization() {
    let source = include_str!("../../block.rs");
    let staged_reference_needle = ["Self::validate_staged_merge_reference", "("].concat();
    let post_effect_authorization_needle =
        ["Self::validate_staged_merge_execution_authorization", "("].concat();
    let staged_reference_calls = source.matches(&staged_reference_needle).count();
    let post_effect_authorization_calls = source.matches(&post_effect_authorization_needle).count();

    assert_eq!(
        post_effect_authorization_calls, 4,
        "validate, validate_with_events, keep-voting, and unchecked must gate merge execution after effects"
    );
    assert_eq!(
        staged_reference_calls,
        post_effect_authorization_calls + 1,
        "the only staged-reference path without the voting gate must remain the test-only SCCP root probe"
    );
}

fn install_test_lane_manifests(state: &State) {
    let statuses = state
        .nexus_snapshot()
        .lane_catalog
        .lanes()
        .iter()
        .map(|lane| {
            let status = LaneManifestStatus {
                lane: lane.id,
                alias: lane.alias.clone(),
                dataspace: lane.dataspace_id,
                visibility: lane.visibility,
                storage: lane.storage,
                governance: None,
                manifest_path: None,
                governance_rules: None,
                privacy_commitments: Vec::new(),
            };
            (lane.id, status)
        })
        .collect();
    state.install_lane_manifests(&Arc::new(LaneManifestRegistry::from_statuses(statuses)));
}

fn test_confidential_features(state: &State, height: u64) -> Option<ConfidentialFeatureDigest> {
    let view = state.query_view();
    let digest =
        compute_confidential_feature_digest(view.world(), view.zk(), view.sccp_registry(), height);
    (!digest.is_empty()).then_some(digest)
}

fn test_world_with_assets(
    domains: Vec<Domain>,
    accounts: Vec<Account>,
    mut asset_definitions: Vec<AssetDefinition>,
    assets: Vec<Asset>,
    nfts: Vec<Nft>,
) -> World {
    let mut totals = BTreeMap::<AssetDefinitionId, Quantity>::new();
    for asset in &assets {
        let total = totals
            .entry(asset.id.definition().clone())
            .or_insert_with(Quantity::zero);
        *total = total
            .checked_add(&asset.value)
            .expect("test asset total must remain in the quantity domain");
    }
    for definition in &mut asset_definitions {
        definition.total_quantity = totals
            .remove(definition.id())
            .unwrap_or_else(Quantity::zero);
    }
    World::with_assets(domains, accounts, asset_definitions, assets, nfts)
}

fn state_with_test_lane_manifests(world: World, chain_id: &ChainId) -> State {
    let state = State::new_with_chain(
        world,
        Kura::blank_kura_for_testing(),
        LiveQueryStore::start_test(),
        chain_id.clone(),
    );
    install_test_lane_manifests(&state);
    state
}

fn state_with_parallel_test_defaults(world: World, chain_id: &ChainId) -> State {
    let state = State::new_with_chain_for_testing(
        world,
        Kura::blank_kura_for_testing(),
        LiveQueryStore::start_test(),
        chain_id.clone(),
    );
    install_test_lane_manifests(&state);
    state
}

fn install_test_contract(
    world: &mut World,
    source: &str,
    authority: &AccountId,
    signer: &KeyPair,
) -> (
    ivm::EmbeddedContractInterfaceV1,
    Hash,
    iroha_data_model::smart_contract::ContractAddress,
) {
    let (program, manifest) = ivm::KotodamaCompiler::new()
        .compile_source_with_manifest(source)
        .expect("compile test contract");
    let interface = ivm::ProgramMetadata::parse(&program)
        .expect("parse compiled test contract")
        .contract_interface
        .expect("compiled contract interface");
    let code_hash = ivm::contract_code_hash(&program);
    let contract_address = iroha_data_model::smart_contract::ContractAddress::derive(
        iroha_data_model::account::address::chain_discriminant(),
        authority,
        0,
        DataSpaceId::UNIVERSAL,
    )
    .expect("derive contract address");
    world.contract_code.insert(code_hash, program);
    world
        .contract_manifests
        .insert(code_hash, manifest.signed(signer));
    world
        .contract_instances
        .insert(contract_address.clone(), code_hash);
    (interface, code_hash, contract_address)
}

fn governance_contract_world(authorities: &[AccountId]) -> World {
    let owner = authorities.first().unwrap();
    let domain_id = DomainId::try_new("wonderland", "universal").expect("valid domain");
    let domain = Domain::new(domain_id).build(owner);
    let accounts = authorities
        .iter()
        .cloned()
        .map(|authority| Account::new(authority).build(owner))
        .collect::<Vec<_>>();
    let mut world = World::with([domain], accounts, []);
    for authority in authorities {
        let mut permissions = iroha_data_model::permission::Permissions::new();
        assert!(
            permissions.insert(iroha_data_model::permission::Permission::new(
                "CanEnactGovernance".to_owned(),
                Json::new(()),
            ))
        );
        world
            .account_permissions_mut_for_testing()
            .insert(authority.clone(), permissions);
    }
    world
}

#[allow(clippy::too_many_arguments)]
fn signed_test_contract_call(
    chain_id: &ChainId,
    contract_interface: &ivm::EmbeddedContractInterfaceV1,
    contract_address: &iroha_data_model::smart_contract::ContractAddress,
    code_hash: Hash,
    authority: AccountId,
    keypair: &KeyPair,
    entrypoint: &str,
    payload: Json,
    metadata: Option<Metadata>,
) -> SignedTransaction {
    let schema = contract_interface
        .entrypoints
        .iter()
        .find(|descriptor| descriptor.name == entrypoint)
        .and_then(|descriptor| descriptor.argument_schema.as_ref());
    let arguments = crate::executor::encode_contract_argument_record(schema, Some(&payload))
        .expect("encode contract arguments")
        .map(dm_transaction::executable::ContractArgumentRecord::try_new)
        .transpose()
        .expect("bounded contract arguments");
    let builder = TransactionBuilder::new(
        chain_id.clone(),
        authority,
        dm_transaction::FeePaymentIntent::authority(
            Vec::new(),
            core::num::NonZeroU64::new(1_000_000),
        ),
    );
    let builder = match metadata {
        Some(metadata) => builder.with_metadata(metadata),
        None => builder,
    };
    builder
        .with_executable(Executable::ContractCall(
            dm_transaction::executable::ContractInvocation {
                contract_address: contract_address.clone(),
                expected_code_hash: code_hash,
                entrypoint: entrypoint.to_owned(),
                arguments,
            },
        ))
        .sign(keypair.private_key())
}

fn enable_parallel_contract_pipeline(state: &mut State, workers: usize) {
    let mut pipeline = state.pipeline.clone();
    pipeline.dynamic_prepass = true;
    pipeline.parallel_overlay = true;
    pipeline.parallel_apply = true;
    pipeline.workers = workers;
    state.set_pipeline(pipeline);
}

fn contract_state_map_path(
    contract_address: &iroha_data_model::smart_contract::ContractAddress,
    map: &str,
    key: i128,
) -> StatePath {
    let encoded_key =
        ivm::numeric_tlv::encode_int(&iroha_primitives::bigint::BigInt::from_i128(key))
            .expect("encode canonical StateMap int key");
    let scope_digest = hex::encode(Hash::new(contract_address.to_string().as_bytes()).as_ref());
    format!("sc/{scope_digest}/{map}/{}", hex::encode(encoded_key))
        .parse()
        .expect("valid scoped StateMap path")
}

fn validate_unchecked_transactions<'state>(
    state: &'state State,
    signer: &iroha_crypto::PrivateKey,
    transactions: Vec<SignedTransaction>,
) -> (crate::state::StateBlock<'state>, ValidBlock) {
    let accepted = transactions
        .into_iter()
        .map(|transaction| AcceptedTransaction::new_unchecked(Cow::Owned(transaction)))
        .collect();
    validate_accepted_transactions(state, signer, accepted)
}

fn validate_accepted_transactions<'state>(
    state: &'state State,
    signer: &iroha_crypto::PrivateKey,
    transactions: Vec<AcceptedTransaction<'static>>,
) -> (crate::state::StateBlock<'state>, ValidBlock) {
    let block = BlockBuilder::new(transactions)
        .chain(0, state.view().latest_block().as_deref())
        .sign(signer)
        .unpack(|_| {});
    let mut state_block = state.block(block.header());
    let valid = block
        .validate_and_record_transactions(&mut state_block)
        .unpack(|_| {});
    (state_block, valid)
}

fn configure_test_nexus_fees(
    state: &mut State,
    enabled: bool,
    fee_asset_id: String,
    fee_sink_account_id: &AccountId,
) {
    let nexus = state.nexus.get_mut();
    nexus.enabled = enabled;
    nexus.fees.base_fee = Quantity::from(1_u32);
    nexus.fees.per_byte_fee = Quantity::zero();
    nexus.fees.per_instruction_fee = Quantity::zero();
    nexus.fees.per_gas_unit_fee = Quantity::zero();
    nexus.fees.fee_asset_id = fee_asset_id;
    nexus.fees.fee_sink_account_id = fee_sink_account_id.to_string();
}

#[allow(clippy::type_complexity)]
fn legacy_fee_sponsor_fixture(
    fees_enabled: bool,
) -> (
    State,
    AssetId,
    AssetId,
    AssetId,
    dm_transaction::signed::TransactionSignatureError,
) {
    let chain_id = ChainId::from(if fees_enabled {
        "legacy-fee-sponsor-metadata-enabled-fees-test"
    } else {
        "legacy-fee-sponsor-metadata-disabled-fees-test"
    });
    let (payer_id, payer_keypair) = gen_account_in("wonderland");
    let (sponsor_id, _) = gen_account_in("wonderland");
    let (recipient_id, _) = gen_account_in("wonderland");
    let (sink_id, _) = gen_account_in("wonderland");
    let domain_id = DomainId::try_new("wonderland", "universal").unwrap();
    let transfer_asset_definition_id =
        AssetDefinitionId::new(domain_id.clone(), "rose".parse().expect("asset name"));
    let fee_asset_definition_id =
        AssetDefinitionId::new(domain_id.clone(), "xor".parse().expect("asset name"));
    let payer_transfer_asset = AssetId::of(transfer_asset_definition_id.clone(), payer_id.clone());
    let recipient_transfer_asset =
        AssetId::of(transfer_asset_definition_id.clone(), recipient_id.clone());
    let sponsor_fee_asset = AssetId::of(fee_asset_definition_id.clone(), sponsor_id.clone());
    let world = test_world_with_assets(
        vec![Domain::new(domain_id).build(&payer_id)],
        vec![
            Account::new(payer_id.clone()).build(&payer_id),
            Account::new(sponsor_id.clone()).build(&sponsor_id),
            Account::new(recipient_id.clone()).build(&recipient_id),
            Account::new(sink_id.clone()).build(&sink_id),
        ],
        vec![
            AssetDefinition::numeric(transfer_asset_definition_id)
                .with_name("rose".to_owned())
                .build(&payer_id),
            AssetDefinition::numeric(fee_asset_definition_id.clone())
                .with_name("xor".to_owned())
                .build(&payer_id),
        ],
        vec![
            Asset::new(payer_transfer_asset.clone(), Quantity::from(5_u32)),
            Asset::new(recipient_transfer_asset.clone(), Quantity::zero()),
            Asset::new(sponsor_fee_asset.clone(), Quantity::from(10_u32)),
        ],
        Vec::new(),
    );
    let mut state = state_with_test_lane_manifests(world, &chain_id);
    configure_test_nexus_fees(
        &mut state,
        fees_enabled,
        fee_asset_definition_id.to_string(),
        &sink_id,
    );
    let mut metadata = Metadata::default();
    metadata.insert(
        Name::from_str("fee_sponsor").expect("metadata key"),
        Json::new(sponsor_id.to_string()),
    );
    let mut builder = TransactionBuilder::new(
        chain_id,
        payer_id,
        dm_transaction::FeePaymentIntent::authority(Vec::new(), None),
    );
    builder.set_creation_time(Duration::from_millis(0));
    let error = builder
        .with_metadata(metadata)
        .with_instructions([Transfer::asset_quantity(
            payer_transfer_asset.clone(),
            1_u32,
            recipient_id,
        )])
        .try_sign(payer_keypair.private_key())
        .expect_err("retired fee_sponsor metadata must fail before block admission");
    (
        state,
        payer_transfer_asset,
        recipient_transfer_asset,
        sponsor_fee_asset,
        error,
    )
}

fn nexus_fee_payment(
    fee_asset_definition_id: &AssetDefinitionId,
) -> dm_transaction::FeePaymentIntent {
    dm_transaction::FeePaymentIntent::authority(
        vec![dm_transaction::FeeChargeLimit::new(
            dm_transaction::FeeChargeKind::Nexus,
            fee_asset_definition_id.clone(),
            Quantity::from(1_u32),
        )],
        None,
    )
}

fn latest_signed_test_block() -> SignedBlock {
    let leader = checked_keypair_with_algorithm(Algorithm::BlsNormal);
    let (_, private_key) = leader.into_parts();
    ValidBlock::new_dummy_and_modify_header(&private_key, |header| {
        header.set_height(nonzero!(1_u64));
    })
    .into()
}

fn accept_test_transaction(
    state: &State,
    chain_id: &ChainId,
    transaction: SignedTransaction,
) -> AcceptedTransaction<'static> {
    accept_test_transaction_with_message(
        state,
        chain_id,
        transaction,
        "transaction should pass stateless admission",
    )
}

fn accept_test_transaction_with_message(
    state: &State,
    chain_id: &ChainId,
    transaction: SignedTransaction,
    message: &str,
) -> AcceptedTransaction<'static> {
    let state_view = state.world.view();
    let parameters = state_view.parameters();
    AcceptedTransaction::accept(
        transaction,
        chain_id,
        parameters.sumeragi().max_clock_drift(),
        parameters.transaction(),
        state.crypto().as_ref(),
    )
    .expect(message)
}

fn nexus_fee_test_guard(reset_rbc: bool) -> sumeragi_status::NexusFeeTestGuard {
    let guard = sumeragi_status::nexus_fee_test_lock()
        .lock()
        .expect("nexus fee test lock");
    sumeragi_status::reset_nexus_economics_for_tests();
    if reset_rbc {
        sumeragi_status::reset_rbc_backlog_stats_for_tests();
    }
    guard
}

fn signed_transfer_transaction(
    chain_id: &ChainId,
    payer: &AccountId,
    fee_payment: dm_transaction::FeePaymentIntent,
    asset: &AssetId,
    recipient: AccountId,
    keypair: &KeyPair,
) -> SignedTransaction {
    let mut builder = TransactionBuilder::new(chain_id.clone(), payer.clone(), fee_payment);
    builder.set_creation_time(Duration::from_millis(0));
    builder
        .with_instructions([Transfer::asset_quantity(asset.clone(), 1_u32, recipient)])
        .sign(keypair.private_key())
}

fn assert_legacy_fee_sponsor_rejection(
    state: &State,
    payer_asset: &AssetId,
    recipient_asset: &AssetId,
    sponsor_asset: &AssetId,
    error: &dm_transaction::signed::TransactionSignatureError,
) {
    assert!(
        matches!(
            error,
            dm_transaction::signed::TransactionSignatureError::InvalidFeePaymentIntent(message)
                if message.contains("legacy transaction metadata key `fee_sponsor`")
        ),
        "unexpected signing error: {error}"
    );
    let state_view = state.world.view();
    let assets = state_view.assets();
    assert_eq!(
        assets
            .get(payer_asset)
            .expect("payer rose after signing rejection")
            .0,
        Quantity::from(5_u32)
    );
    assert_eq!(
        assets
            .get(recipient_asset)
            .expect("recipient rose after signing rejection")
            .0,
        Quantity::zero()
    );
    assert_eq!(
        assets
            .get(sponsor_asset)
            .expect("sponsor xor after signing rejection")
            .0,
        Quantity::from(10_u32),
        "signing rejection must not debit the legacy sponsor"
    );
}

fn validate_test_transactions<'state>(
    state: &'state State,
    latest: &SignedBlock,
    signer: &iroha_crypto::PrivateKey,
    transactions: Vec<AcceptedTransaction<'static>>,
) -> (crate::state::StateBlock<'state>, ValidBlock) {
    let (_block_handle, block_time_source) = TimeSource::new_mock(Duration::from_millis(10));
    let block = BlockBuilder::new_with_time_source(transactions, block_time_source)
        .chain(1, Some(latest))
        .sign(signer)
        .unpack(|_| {});
    let mut state_block = state.block(block.header);
    let valid_block = block
        .validate_and_record_transactions(&mut state_block)
        .unpack(|_| {});
    (state_block, valid_block)
}

fn validate_signed_test_transaction<'state>(
    state: &'state State,
    chain_id: &ChainId,
    latest: &SignedBlock,
    signer: &iroha_crypto::PrivateKey,
    transaction: SignedTransaction,
) -> (crate::state::StateBlock<'state>, ValidBlock) {
    validate_test_transactions(
        state,
        latest,
        signer,
        vec![accept_test_transaction(state, chain_id, transaction)],
    )
}

fn decode_stored_state_int(stored: &[u8]) -> i64 {
    let record: ivm::state_value::StateValueRecordV1 =
        norito::decode_from_bytes(stored).expect("decode canonical durable-state record");
    assert_eq!(
        norito::to_bytes(&record).expect("re-encode durable-state record"),
        stored,
        "durable-state records must use canonical Norito encoding"
    );
    let [ivm::state_value::StateValueAtomV1::Pointer(envelope)] = record.atoms.as_slice() else {
        panic!("stored Int state must contain one pointer atom");
    };
    let tlv = ivm::pointer_abi::validate_tlv_bytes(envelope)
        .expect("stored Int atom uses a canonical pointer-ABI envelope");
    assert_eq!(tlv.type_id, ivm::PointerType::Int);
    iroha_primitives::numeric_abi::IntValueV1::decode_frame(tlv.payload)
        .expect("decode persisted Int atom")
        .into_int()
        .try_to_i64()
        .expect("stored Int fits i64")
}

fn dummy_accepted_transaction() -> AcceptedTransaction<'static> {
    let chain_id: ChainId = "00000000-0000-0000-0000-000000000000"
        .parse()
        .expect("valid chain id");
    let (account_id, keypair) = gen_account_in("dummy");
    let mut builder = TransactionBuilder::new(
        chain_id,
        account_id,
        dm_transaction::FeePaymentIntent::authority(Vec::new(), None),
    );
    builder.set_creation_time(Duration::from_millis(0));
    let tx = builder
        .with_instructions([Log::new(Level::INFO, "dummy".to_owned())])
        .sign(keypair.private_key());
    AcceptedTransaction::new_unchecked(Cow::Owned(tx))
}

fn signed_transaction_with_quarantine_marker(marker: Json) -> SignedTransaction {
    let chain_id: ChainId = "00000000-0000-0000-0000-000000000000"
        .parse()
        .expect("valid chain id");
    let (account_id, keypair) = gen_account_in("quarantine");
    let mut metadata = Metadata::default();
    metadata.insert(
        QUARANTINE_METADATA_KEY
            .parse()
            .expect("canonical quarantine metadata key"),
        marker,
    );
    TransactionBuilder::new(
        chain_id,
        account_id,
        dm_transaction::FeePaymentIntent::authority(Vec::new(), None),
    )
    .with_instructions([Log::new(Level::INFO, "quarantine marker".to_owned())])
    .with_metadata(metadata)
    .sign(keypair.private_key())
}

#[test]
fn quarantine_classifier_accepts_only_exact_signed_boolean_true() {
    assert!(is_quarantine_transaction(
        &signed_transaction_with_quarantine_marker(Json::new(true))
    ));
    assert!(!is_quarantine_transaction(
        &signed_transaction_with_quarantine_marker(Json::new(false))
    ));
    assert!(!is_quarantine_transaction(
        &signed_transaction_with_quarantine_marker(Json::new("true"))
    ));
    assert!(!is_quarantine_transaction(
        &signed_transaction_with_quarantine_marker(Json::new(1_u64))
    ));
}

#[test]
fn legacy_taira_confidential_policy_hash_is_rejected() {
    let historical_policy_hash = [
        6, 56, 47, 173, 129, 176, 103, 189, 91, 113, 130, 211, 80, 254, 226, 208, 22, 148, 210,
        194, 47, 87, 152, 25, 162, 34, 156, 2, 45, 189, 111, 213,
    ];
    let expected = ConfidentialFeatureDigest::new(
        Some([0x3A; 32]),
        Some(1),
        Some(2),
        Some(1),
        Some([0x7F; 32]),
    );
    let actual = ConfidentialFeatureDigest::new(
        expected.vk_set_hash,
        expected.poseidon_params_id,
        expected.pedersen_params_id,
        expected.conf_rules_version,
        Some(historical_policy_hash),
    );

    assert!(matches!(
        ensure_confidential_features_match(Some(expected), Some(actual)),
        Err(BlockValidationError::ConfidentialFeaturesMismatch {
            expected: Some(reported_expected),
            actual: Some(reported_actual),
        }) if reported_expected == expected && reported_actual == actual
    ));
    assert!(ensure_confidential_features_match(Some(expected), Some(expected)).is_ok());
}

#[test]
fn confidential_feature_presence_is_exact() {
    let digest =
        ConfidentialFeatureDigest::new(Some([0x01; 32]), None, None, Some(1), Some([0x02; 32]));

    assert!(ensure_confidential_features_match(None, None).is_ok());
    assert!(matches!(
        ensure_confidential_features_match(Some(digest), None),
        Err(BlockValidationError::ConfidentialFeaturesMismatch {
            expected: Some(reported),
            actual: None,
        }) if reported == digest
    ));
    assert!(matches!(
        ensure_confidential_features_match(None, Some(digest)),
        Err(BlockValidationError::ConfidentialFeaturesMismatch {
            expected: None,
            actual: Some(reported),
        }) if reported == digest
    ));
}

fn native_amx_test_catalog(paynet: DataSpaceId, cbuae: DataSpaceId) -> dm_nexus::DataSpaceCatalog {
    dm_nexus::DataSpaceCatalog::new(vec![
        dm_nexus::DataSpaceMetadata::default(),
        dm_nexus::DataSpaceMetadata {
            id: paynet,
            alias: "paynet".to_owned(),
            description: None,
            fault_tolerance: 1,
        },
        dm_nexus::DataSpaceMetadata {
            id: cbuae,
            alias: "cbuae".to_owned(),
            description: None,
            fault_tolerance: 1,
        },
    ])
    .expect("dataspace catalog")
}

fn native_amx_test_world_with_keys() -> (World, Vec<KeyPair>) {
    let world = World::new();
    let keypairs = (0..4)
        .map(|_| checked_keypair_with_algorithm(iroha_crypto::Algorithm::BlsNormal))
        .collect::<Vec<_>>();
    let mut world_block = world.block();
    {
        let mut peers = world_block.peers_mut_for_testing().transaction();
        for keypair in &keypairs {
            peers.push(PeerId::new(keypair.public_key().clone()));
        }
        peers.apply();
    }
    for keypair in &keypairs {
        let pop = iroha_crypto::bls_normal_pop_prove(keypair.private_key())
            .expect("generate BLS proof-of-possession");
        let id = crate::state::derive_validator_key_id(keypair.public_key());
        let record = iroha_data_model::consensus::ConsensusKeyRecord {
            id: id.clone(),
            public_key: keypair.public_key().clone(),
            pop: Some(pop),
            activation_height: 0,
            expiry_height: None,
            hsm: None,
            replaces: None,
            status: iroha_data_model::consensus::ConsensusKeyStatus::Active,
        };
        world_block
            .consensus_keys
            .insert(id.clone(), record.clone());
        let pk = record.public_key.to_string();
        let mut by_pk = world_block
            .consensus_keys_by_pk
            .get(&pk)
            .cloned()
            .unwrap_or_default();
        if !by_pk.contains(&id) {
            by_pk.push(id);
        }
        world_block.consensus_keys_by_pk.insert(pk, by_pk);
    }
    world_block.commit();
    (world, keypairs)
}

struct NativeAmxTestAuthority {
    world: World,
    committee: Vec<PeerId>,
}

impl NativeAmxAuthorityContext for NativeAmxTestAuthority {
    fn route_active_at_height(
        &self,
        lane_id: LaneId,
        dataspace_id: DataSpaceId,
        height: u64,
    ) -> bool {
        height == 42 && matches!((lane_id.as_u32(), dataspace_id.as_u64()), (1, 7) | (2, 8))
    }

    fn lane_incarnation_at_height(&self, lane_id: LaneId, height: u64) -> Option<Hash> {
        (height == 42).then(|| Hash::new(lane_id.as_u32().to_be_bytes()))
    }

    fn authoritative_lane_peer_ids_at_height(&self, _lane_id: LaneId, height: u64) -> Vec<PeerId> {
        if height == 42 {
            self.committee.clone()
        } else {
            Vec::new()
        }
    }

    fn consensus_pop_matches_authority(
        &self,
        _lane_id: LaneId,
        peer: &PeerId,
        height: u64,
        presented_pop: &[u8],
    ) -> bool {
        crate::state::live_consensus_key_pop_for_peer(&self.world.view(), peer, height)
            .is_none_or(|live_pop| live_pop == presented_pop)
    }

    fn native_amx_participant_predecessor_is_current(
        &self,
        proposal: &LaneBlockProposalV1,
    ) -> bool {
        let descriptor = &proposal.descriptor;
        descriptor.previous_lane_block_height.checked_add(1) == Some(descriptor.lane_block_height)
            && (descriptor.previous_lane_block_height == 0)
                == descriptor.previous_lane_block_descriptor_hash.is_none()
    }
}

struct NativeAmxStalePredecessorTestAuthority<'a> {
    inner: &'a NativeAmxTestAuthority,
    stale_lane_id: LaneId,
}

impl NativeAmxAuthorityContext for NativeAmxStalePredecessorTestAuthority<'_> {
    fn route_active_at_height(
        &self,
        lane_id: LaneId,
        dataspace_id: DataSpaceId,
        height: u64,
    ) -> bool {
        self.inner
            .route_active_at_height(lane_id, dataspace_id, height)
    }

    fn lane_incarnation_at_height(&self, lane_id: LaneId, height: u64) -> Option<Hash> {
        self.inner.lane_incarnation_at_height(lane_id, height)
    }

    fn authoritative_lane_peer_ids_at_height(&self, lane_id: LaneId, height: u64) -> Vec<PeerId> {
        self.inner
            .authoritative_lane_peer_ids_at_height(lane_id, height)
    }

    fn consensus_pop_matches_authority(
        &self,
        lane_id: LaneId,
        peer: &PeerId,
        height: u64,
        presented_pop: &[u8],
    ) -> bool {
        self.inner
            .consensus_pop_matches_authority(lane_id, peer, height, presented_pop)
    }

    fn native_amx_participant_predecessor_is_current(
        &self,
        proposal: &LaneBlockProposalV1,
    ) -> bool {
        proposal.descriptor.lane_id != self.stale_lane_id
            && self
                .inner
                .native_amx_participant_predecessor_is_current(proposal)
    }
}

fn native_amx_test_authority(world: World, keypairs: &[KeyPair]) -> NativeAmxTestAuthority {
    let mut committee = keypairs
        .iter()
        .map(|keypair| PeerId::new(keypair.public_key().clone()))
        .collect::<Vec<_>>();
    committee.sort();
    committee.dedup();
    NativeAmxTestAuthority { world, committee }
}

fn checked_signature(private_key: &iroha_crypto::PrivateKey, payload: &[u8]) -> Signature {
    Signature::try_new(private_key, payload).expect("test fixture signing should succeed")
}

fn expected_native_amx_test_context(block_height: u64) -> ExpectedNativeAmxV2Context {
    ExpectedNativeAmxV2Context {
        round: dm_consensus_v2::ConsensusRound {
            context_id: dm_consensus_v2::HeightContextId(HashOf::from_untyped_unchecked(
                Hash::new(b"native-amx-block-test-context"),
            )),
            height: block_height,
            view: 0,
        },
        epoch: 0,
    }
}

fn native_amx_test_validator_set(keypairs: &[KeyPair]) -> Vec<PeerId> {
    let mut validators = keypairs
        .iter()
        .map(|keypair| PeerId::new(keypair.public_key().clone()))
        .collect::<Vec<_>>();
    validators.sort();
    validators
}

fn native_amx_test_coordinator_proposal(
    coordinator: test_queue::RoutingDecision,
    tx_entrypoint_hash: HashOf<TransactionEntrypoint>,
    authority_context_height: u64,
    keypairs: &[KeyPair],
) -> dm_consensus::LaneBlockProposalV1 {
    let validator_set = native_amx_test_validator_set(keypairs);
    let mut descriptor = dm_consensus::LaneBlockDescriptorV1 {
        lane_id: coordinator.lane_id,
        dataspace_id: coordinator.dataspace_id,
        lane_incarnation: Hash::new(coordinator.lane_id.as_u32().to_be_bytes()),
        proposal_height: authority_context_height,
        previous_lane_block_height: 6,
        previous_lane_block_descriptor_hash: Some(Hash::new(b"native-amx-test-previous")),
        lane_block_height: 7,
        lane_block_view: 2,
        subject_hash: Hash::new(b"native-amx-test-subject"),
        payload_ownership_hash: Hash::new(b"native-amx-test-ownership"),
        rbc_instance_hash: Hash::new(b"native-amx-test-rbc"),
        accepted_candidate_indices: vec![0],
        accepted_transaction_hashes: vec![Hash::from(tx_entrypoint_hash)],
        validator_set_hash_version: VALIDATOR_SET_HASH_VERSION_V1,
        validator_set_hash: HashOf::new(&validator_set),
        validator_count: u32::try_from(validator_set.len()).expect("fixture validator count"),
        min_quorum: u32::try_from(
            network_topology::commit_quorum_from_len(validator_set.len()).max(1),
        )
        .expect("fixture quorum"),
        validator_set,
        qc_mode_tag: "native-amx:test-coordinator".to_owned(),
        descriptor_hash: Hash::prehashed([0; Hash::LENGTH]),
    };
    descriptor.descriptor_hash = descriptor.computed_descriptor_hash();
    let mut proposal = dm_consensus::LaneBlockProposalV1 {
        descriptor,
        proposal_hash: Hash::prehashed([0; Hash::LENGTH]),
        payload_block_hint: None,
    };
    proposal.proposal_hash = proposal.computed_proposal_hash();
    proposal
}

fn native_amx_test_participant_proposal(
    body: &NativeAmxAttestationBodyV2,
    validator_set: Vec<PeerId>,
    coordinator_proposal: &dm_consensus::LaneBlockProposalV1,
) -> dm_consensus::LaneBlockProposalV1 {
    if body.participant_lane_id == body.coordinator_lane_id
        && body.participant_dataspace_id == body.coordinator_dataspace_id
        && body.participant_lane_incarnation == body.coordinator_lane_incarnation
    {
        return coordinator_proposal.clone();
    }
    let mut descriptor = dm_consensus::LaneBlockDescriptorV1 {
        lane_id: body.participant_lane_id,
        dataspace_id: body.participant_dataspace_id,
        lane_incarnation: body.participant_lane_incarnation,
        proposal_height: body.authority_context_height,
        previous_lane_block_height: body.participant_previous_block_height,
        previous_lane_block_descriptor_hash: body.participant_previous_block_descriptor_hash,
        lane_block_height: body.participant_lane_block_height,
        lane_block_view: body.participant_lane_block_view,
        subject_hash: Hash::new(b"native-amx-test-participant-subject"),
        payload_ownership_hash: Hash::new(b"native-amx-test-participant-ownership"),
        rbc_instance_hash: Hash::new(b"native-amx-test-participant-rbc"),
        accepted_candidate_indices: vec![0],
        accepted_transaction_hashes: vec![Hash::from(body.tx_entrypoint_hash)],
        validator_set_hash_version: VALIDATOR_SET_HASH_VERSION_V1,
        validator_set_hash: HashOf::new(&validator_set),
        validator_count: body.participant_validator_count,
        min_quorum: body.participant_min_quorum,
        validator_set,
        qc_mode_tag: "native-amx:test-participant".to_owned(),
        descriptor_hash: Hash::prehashed([0; Hash::LENGTH]),
    };
    descriptor.descriptor_hash = descriptor.computed_descriptor_hash();
    let mut proposal = dm_consensus::LaneBlockProposalV1 {
        descriptor,
        proposal_hash: Hash::prehashed([0; Hash::LENGTH]),
        payload_block_hint: None,
    };
    proposal.proposal_hash = proposal.computed_proposal_hash();
    proposal
}

fn signed_native_amx_attestation_qc_with_signer_count(
    phase: NativeAmxPhase,
    source_id: [u8; Hash::LENGTH],
    tx_entrypoint_hash: HashOf<TransactionEntrypoint>,
    plan_digest: iroha_crypto::Hash,
    coordinator_proposal: &dm_consensus::LaneBlockProposalV1,
    participant: test_queue::RoutingDecision,
    keypairs: &[KeyPair],
    signer_count: usize,
) -> NativeAmxAttestationQcV2 {
    let mut ordered_keypairs = keypairs.iter().collect::<Vec<_>>();
    ordered_keypairs.sort_by(|left, right| left.public_key().cmp(right.public_key()));
    let validator_set = ordered_keypairs
        .iter()
        .map(|keypair| PeerId::new(keypair.public_key().clone()))
        .collect::<Vec<_>>();
    let validator_set_pops = ordered_keypairs
        .iter()
        .map(|keypair| {
            iroha_crypto::bls_normal_pop_prove(keypair.private_key())
                .expect("generate fixture BLS proof-of-possession")
        })
        .collect::<Vec<_>>();
    let descriptor = &coordinator_proposal.descriptor;
    let participant_is_coordinator = participant.lane_id == descriptor.lane_id
        && participant.dataspace_id == descriptor.dataspace_id;
    let participant_min_quorum =
        network_topology::commit_quorum_from_len(validator_set.len()).max(1);
    let (
        participant_lane_incarnation,
        participant_previous_block_height,
        participant_previous_block_descriptor_hash,
        participant_lane_block_height,
        participant_lane_block_view,
    ) = if participant_is_coordinator {
        (
            descriptor.lane_incarnation,
            descriptor.previous_lane_block_height,
            descriptor.previous_lane_block_descriptor_hash,
            descriptor.lane_block_height,
            descriptor.lane_block_view,
        )
    } else {
        (
            Hash::new(participant.lane_id.as_u32().to_be_bytes()),
            0,
            None,
            1,
            0,
        )
    };
    let mut body = NativeAmxAttestationBodyV2 {
        round: dm_consensus_v2::ConsensusRound {
            context_id: dm_consensus_v2::HeightContextId(
                HashOf::<dm_consensus_v2::HeightContext>::from_untyped_unchecked(Hash::new(
                    b"native-amx-block-test-context",
                )),
            ),
            height: descriptor.proposal_height,
            view: 0,
        },
        epoch: 0,
        chain_id_hash: Hash::new(b"native-amx-test-chain"),
        source_id,
        tx_entrypoint_hash,
        plan_digest,
        phase,
        coordinator_lane_id: descriptor.lane_id,
        coordinator_dataspace_id: descriptor.dataspace_id,
        coordinator_lane_incarnation: descriptor.lane_incarnation,
        participant_lane_id: participant.lane_id,
        participant_dataspace_id: participant.dataspace_id,
        participant_lane_incarnation,
        participant_previous_block_height,
        participant_previous_block_descriptor_hash,
        participant_lane_block_height,
        participant_lane_block_view,
        participant_proposal_hash: Hash::prehashed([0; Hash::LENGTH]),
        participant_settlement_commitment: Hash::prehashed([0; Hash::LENGTH]),
        participant_validator_set_hash: HashOf::new(&validator_set),
        participant_validator_count: u32::try_from(validator_set.len())
            .expect("fixture validator count"),
        participant_min_quorum: u32::try_from(participant_min_quorum)
            .expect("fixture participant quorum"),
        authority_context_height: descriptor.proposal_height,
        planned_coordinator_block_height: descriptor.lane_block_height,
        coordinator_lane_block_view: descriptor.lane_block_view,
        coordinator_proposal_hash: coordinator_proposal.proposal_hash,
    };
    let participant_proposal =
        native_amx_test_participant_proposal(&body, validator_set.clone(), coordinator_proposal);
    body.participant_proposal_hash = participant_proposal.proposal_hash;
    body.participant_settlement_commitment = body
        .computed_grouped_participant_settlement_commitment(&[body.source_id])
        .expect("single-source test fixture settlement is valid");
    let preimage = body.signature_preimage();
    let signatures = ordered_keypairs
        .iter()
        .take(signer_count)
        .map(|keypair| {
            checked_signature(keypair.private_key(), &preimage)
                .payload()
                .to_vec()
        })
        .collect::<Vec<_>>();
    let signature_refs = signatures.iter().map(Vec::as_slice).collect::<Vec<_>>();
    let bls_aggregate_signature =
        bls_normal_aggregate_signatures(&signature_refs).expect("aggregate AMX signatures");
    let mut signers_bitmap = vec![0_u8; validator_set.len().div_ceil(8)];
    for idx in 0..signer_count.min(validator_set.len()) {
        signers_bitmap[idx / 8] |= 1_u8 << (idx % 8);
    }
    let validator_set_hash = HashOf::new(&validator_set);
    NativeAmxAttestationQcV2::try_new(
        body,
        VALIDATOR_SET_HASH_VERSION_V1,
        validator_set_hash,
        validator_set,
        validator_set_pops,
        signers_bitmap,
        bls_aggregate_signature,
    )
    .expect("fixture validator set and proofs must align")
}

fn signed_native_amx_receipt(
    source_id: [u8; Hash::LENGTH],
    tx_entrypoint_hash: HashOf<TransactionEntrypoint>,
    routing_plan: &test_queue::RoutingPlan,
    block_height: u64,
    keypairs: &[KeyPair],
) -> NativeAmxReceipt {
    signed_native_amx_receipt_with_signer_count(
        source_id,
        tx_entrypoint_hash,
        routing_plan,
        block_height,
        keypairs,
        keypairs.len(),
    )
}

fn signed_native_amx_receipt_with_signer_count(
    source_id: [u8; Hash::LENGTH],
    tx_entrypoint_hash: HashOf<TransactionEntrypoint>,
    routing_plan: &test_queue::RoutingPlan,
    block_height: u64,
    keypairs: &[KeyPair],
    signer_count: usize,
) -> NativeAmxReceipt {
    let test_queue::RoutingPlan::NativeAmx(plan) = routing_plan else {
        panic!("test expects native AMX plan");
    };
    let coordinator = plan.coordinator.route;
    let coordinator_proposal = native_amx_test_coordinator_proposal(
        coordinator,
        tx_entrypoint_hash,
        block_height,
        keypairs,
    );
    let legs = plan
        .participants
        .iter()
        .map(|leg| {
            let prepare_qc = signed_native_amx_attestation_qc_with_signer_count(
                NativeAmxPhase::Prepare,
                source_id,
                tx_entrypoint_hash,
                routing_plan.digest(),
                &coordinator_proposal,
                leg.route,
                keypairs,
                signer_count,
            );
            let commit_qc = signed_native_amx_attestation_qc_with_signer_count(
                NativeAmxPhase::Commit,
                source_id,
                tx_entrypoint_hash,
                routing_plan.digest(),
                &coordinator_proposal,
                leg.route,
                keypairs,
                signer_count,
            );
            let participant_proposal = native_amx_test_participant_proposal(
                &prepare_qc.body,
                prepare_qc.validator_set().to_vec(),
                &coordinator_proposal,
            );
            let participant_settlement = prepare_qc
                .body
                .computed_grouped_participant_settlement(&[prepare_qc.body.source_id])
                .expect("single-source test fixture settlement is valid");
            let participant_settlement_hash =
                dm_nexus::compute_settlement_hash(&participant_settlement)
                    .expect("fixture participant settlement hashes");
            NativeAmxLegRecordV2 {
                lane_id: leg.route.lane_id,
                dataspace_id: leg.route.dataspace_id,
                participant_proposal,
                participant_settlement,
                participant_settlement_hash,
                prepare_qc,
                commit_qc,
            }
        })
        .collect();
    NativeAmxReceipt {
        version: 2,
        source_id,
        chain_id_hash: Hash::new(b"native-amx-test-chain"),
        plan_digest: routing_plan.digest(),
        lane_id: coordinator.lane_id,
        dataspace_id: coordinator.dataspace_id,
        lane_incarnation: coordinator_proposal.descriptor.lane_incarnation,
        authority_context_height: block_height,
        lane_block_height: coordinator_proposal.descriptor.lane_block_height,
        lane_block_view: coordinator_proposal.descriptor.lane_block_view,
        coordinator_proposal_hash: coordinator_proposal.proposal_hash,
        legs,
    }
}
fn signed_domain_registration_tx(
    domains: &[(&str, &str)],
) -> (SignedTransaction, HashOf<SignedTransaction>) {
    let chain_id: ChainId = "00000000-0000-0000-0000-000000000000"
        .parse()
        .expect("valid chain id");
    let (authority_id, keypair) = gen_account_in("wonderland");
    let instructions = domains
        .iter()
        .map(|(name, dataspace_alias)| {
            InstructionBox::from(Register::domain(Domain::new(
                DomainId::try_new(*name, *dataspace_alias).expect("domain id"),
            )))
        })
        .collect::<Vec<_>>();
    let tx = TransactionBuilder::new(
        chain_id,
        authority_id,
        dm_transaction::FeePaymentIntent::authority(Vec::new(), None),
    )
    .with_instructions(instructions)
    .sign(keypair.private_key());
    let tx_hash = AcceptedTransaction::prepare_signed_metadata(&tx).signed_hash;
    (tx, tx_hash)
}

struct NativeAmxReceiptFixture {
    paynet: DataSpaceId,
    cbuae: DataSpaceId,
    tx_hash: HashOf<SignedTransaction>,
    dataspace_catalog: dm_nexus::DataSpaceCatalog,
    routing_plan: test_queue::RoutingPlan,
    keypairs: Vec<KeyPair>,
    entrypoint_hash: HashOf<TransactionEntrypoint>,
    source_id: [u8; Hash::LENGTH],
    receipt: NativeAmxReceipt,
    coordinator_proposal: LaneBlockProposalV1,
    authority: NativeAmxTestAuthority,
}

impl NativeAmxReceiptFixture {
    fn new(signer_count: Option<usize>) -> Self {
        let paynet = DataSpaceId::new(7);
        let cbuae = DataSpaceId::new(8);
        let (tx, tx_hash) =
            signed_domain_registration_tx(&[("merchant", "paynet"), ("treasury", "cbuae")]);
        let dataspace_catalog = native_amx_test_catalog(paynet, cbuae);
        let routing_plan = test_queue::RoutingPlan::native_amx(
            test_queue::RoutingDecision::new(LaneId::new(1), paynet),
            vec![
                test_queue::RouteLeg::new(
                    test_queue::RoutingDecision::new(LaneId::new(1), paynet),
                    test_queue::RouteLegRole::Participant,
                ),
                test_queue::RouteLeg::new(
                    test_queue::RoutingDecision::new(LaneId::new(2), cbuae),
                    test_queue::RouteLegRole::Participant,
                ),
            ],
        );
        let (world, keypairs) = native_amx_test_world_with_keys();
        let entrypoint_hash = tx.hash_as_entrypoint();
        let mut source_id = [0_u8; Hash::LENGTH];
        source_id.copy_from_slice(tx_hash.as_ref());
        let receipt = signed_native_amx_receipt_with_signer_count(
            source_id,
            entrypoint_hash,
            &routing_plan,
            42,
            &keypairs,
            signer_count.unwrap_or(keypairs.len()),
        );
        let coordinator_proposal = native_amx_test_coordinator_proposal(
            routing_plan.coordinator_route(),
            entrypoint_hash,
            42,
            &keypairs,
        );
        let authority = native_amx_test_authority(world, &keypairs);
        Self {
            paynet,
            cbuae,
            tx_hash,
            dataspace_catalog,
            routing_plan,
            keypairs,
            entrypoint_hash,
            source_id,
            receipt,
            coordinator_proposal,
            authority,
        }
    }

    fn validate_with_policy(
        &self,
        candidate: &NativeAmxReceipt,
        authority: &impl NativeAmxAuthorityContext,
        require_current_predecessor: bool,
    ) -> Result<(), String> {
        validate_native_amx_receipt_against_plan_with_predecessor_policy(
            candidate,
            &self.coordinator_proposal,
            self.entrypoint_hash,
            &self.routing_plan,
            self.source_id,
            Hash::new(b"native-amx-test-chain"),
            &self.dataspace_catalog,
            authority,
            Some(expected_native_amx_test_context(42)),
            require_current_predecessor,
        )
    }

    fn validate(&self, candidate: &NativeAmxReceipt) -> Result<(), String> {
        self.validate_with_policy(candidate, &self.authority, true)
    }

    fn fresh_receipt(&self) -> NativeAmxReceipt {
        signed_native_amx_receipt(
            self.source_id,
            self.entrypoint_hash,
            &self.routing_plan,
            42,
            &self.keypairs,
        )
    }
}

fn native_amx_shared_participant_group_bundle() -> BlockExecutionContextBundle {
    let paynet = DataSpaceId::new(7);
    let cbuae = DataSpaceId::new(8);
    let coordinator = test_queue::RoutingDecision::new(LaneId::new(1), paynet);
    let participant = test_queue::RoutingDecision::new(LaneId::new(2), cbuae);
    let routing_plan = test_queue::RoutingPlan::native_amx(
        coordinator,
        vec![
            test_queue::RouteLeg::new(coordinator, test_queue::RouteLegRole::Participant),
            test_queue::RouteLeg::new(participant, test_queue::RouteLegRole::Participant),
        ],
    );
    let (first_tx, first_hash) = signed_domain_registration_tx(&[("merchant", "paynet")]);
    let (second_tx, second_hash) = signed_domain_registration_tx(&[("treasury", "cbuae")]);
    let first_entrypoint_hash = first_tx.hash_as_entrypoint();
    let second_entrypoint_hash = second_tx.hash_as_entrypoint();
    let mut first_source = [0_u8; Hash::LENGTH];
    first_source.copy_from_slice(first_hash.as_ref());
    let mut second_source = [0_u8; Hash::LENGTH];
    second_source.copy_from_slice(second_hash.as_ref());
    let (_, keypairs) = native_amx_test_world_with_keys();
    let mut first_receipt = signed_native_amx_receipt(
        first_source,
        first_entrypoint_hash,
        &routing_plan,
        42,
        &keypairs,
    );
    let mut second_receipt = signed_native_amx_receipt(
        second_source,
        second_entrypoint_hash,
        &routing_plan,
        42,
        &keypairs,
    );

    let mut participant_proposal = first_receipt
        .legs
        .iter()
        .find(|leg| leg.lane_id == participant.lane_id)
        .expect("participant leg")
        .participant_proposal
        .clone();
    participant_proposal.descriptor.accepted_candidate_indices = vec![0, 1];
    participant_proposal.descriptor.accepted_transaction_hashes = vec![
        Hash::from(first_entrypoint_hash),
        Hash::from(second_entrypoint_hash),
    ];
    participant_proposal.descriptor.descriptor_hash =
        participant_proposal.descriptor.computed_descriptor_hash();
    participant_proposal.proposal_hash = participant_proposal.computed_proposal_hash();
    let participant_settlement = LaneBlockCommitment {
        block_height: participant_proposal.descriptor.lane_block_height,
        lane_id: participant.lane_id,
        lane_incarnation: participant_proposal.descriptor.lane_incarnation,
        dataspace_id: participant.dataspace_id,
        tx_count: 2,
        total_local_amount: Quantity::zero(),
        total_xor_due: Quantity::zero(),
        total_xor_after_haircut: Quantity::zero(),
        total_xor_variance: Quantity::zero(),
        swap_metadata: None,
        receipts: vec![
            LaneSettlementReceipt {
                source_id: first_source,
                local_amount: Quantity::zero(),
                xor_due: Quantity::zero(),
                xor_after_haircut: Quantity::zero(),
                xor_variance: Quantity::zero(),
                timestamp_ms: 42,
            },
            LaneSettlementReceipt {
                source_id: second_source,
                local_amount: Quantity::zero(),
                xor_due: Quantity::zero(),
                xor_after_haircut: Quantity::zero(),
                xor_variance: Quantity::zero(),
                timestamp_ms: 42,
            },
        ],
        nexus_fee_receipts: Vec::new(),
        native_amx_receipts: Vec::new(),
    };
    let participant_settlement_hash = dm_nexus::compute_settlement_hash(&participant_settlement)
        .expect("shared participant settlement hash");
    for receipt in [&mut first_receipt, &mut second_receipt] {
        let leg = receipt
            .legs
            .iter_mut()
            .find(|leg| leg.lane_id == participant.lane_id)
            .expect("participant leg");
        leg.participant_proposal = participant_proposal.clone();
        leg.participant_settlement = participant_settlement.clone();
        leg.participant_settlement_hash = participant_settlement_hash;
        for body in [&mut leg.prepare_qc.body, &mut leg.commit_qc.body] {
            body.participant_proposal_hash = participant_proposal.proposal_hash;
            body.participant_settlement_commitment = Hash::from(participant_settlement_hash);
        }
    }

    BlockExecutionContextBundle::new(vec![
        test_queue::execution_context_for_routing_plan(first_entrypoint_hash, &routing_plan)
            .with_native_amx_receipt(first_receipt),
        test_queue::execution_context_for_routing_plan(second_entrypoint_hash, &routing_plan)
            .with_native_amx_receipt(second_receipt),
    ])
}

#[test]
fn native_amx_group_validation_accepts_shared_members_and_skips_coordinator() {
    let bundle = native_amx_shared_participant_group_bundle();
    let receipt = bundle.external[0]
        .native_amx_receipt
        .as_ref()
        .expect("native AMX receipt");
    let coordinator_leg = receipt
        .legs
        .iter()
        .find(|leg| leg.lane_id == receipt.lane_id && leg.dataspace_id == receipt.dataspace_id)
        .expect("coordinator-route leg");
    let participant_leg = receipt
        .legs
        .iter()
        .find(|leg| leg.lane_id != receipt.lane_id || leg.dataspace_id != receipt.dataspace_id)
        .expect("separate participant leg");
    assert!(
        crate::native_amx::native_amx_participant_application_role(receipt, coordinator_leg,)
            == Ok(crate::native_amx::NativeAmxParticipantApplicationRole::Coordinator)
    );
    assert!(
        crate::native_amx::native_amx_participant_application_role(receipt, participant_leg,)
            == Ok(crate::native_amx::NativeAmxParticipantApplicationRole::SeparateParticipant)
    );
    ValidBlock::validate_native_amx_participant_groups(&bundle)
        .expect("one exact two-member participant control should validate");
}

#[test]
fn native_amx_group_validation_rejects_stale_same_route_identity() {
    let mut bundle = native_amx_shared_participant_group_bundle();
    let receipt = bundle.external[0]
        .native_amx_receipt
        .as_mut()
        .expect("native AMX receipt");
    let coordinator_leg = receipt
        .legs
        .iter_mut()
        .find(|leg| leg.lane_id == receipt.lane_id && leg.dataspace_id == receipt.dataspace_id)
        .expect("coordinator-route leg");
    coordinator_leg
        .participant_proposal
        .descriptor
        .lane_incarnation = Hash::new(b"stale coordinator incarnation");
    coordinator_leg
        .participant_proposal
        .descriptor
        .descriptor_hash = coordinator_leg
        .participant_proposal
        .descriptor
        .computed_descriptor_hash();
    coordinator_leg.participant_proposal.proposal_hash = coordinator_leg
        .participant_proposal
        .computed_proposal_hash();
    coordinator_leg.participant_settlement.lane_incarnation = coordinator_leg
        .participant_proposal
        .descriptor
        .lane_incarnation;
    coordinator_leg.participant_settlement_hash =
        dm_nexus::compute_settlement_hash(&coordinator_leg.participant_settlement)
            .expect("stale same-route settlement hashes");
    for body in [
        &mut coordinator_leg.prepare_qc.body,
        &mut coordinator_leg.commit_qc.body,
    ] {
        body.participant_lane_incarnation = coordinator_leg
            .participant_proposal
            .descriptor
            .lane_incarnation;
        body.participant_proposal_hash = coordinator_leg.participant_proposal.proposal_hash;
        body.participant_settlement_commitment =
            Hash::from(coordinator_leg.participant_settlement_hash);
    }
    assert!(matches!(
        ValidBlock::validate_native_amx_participant_groups(&bundle),
        Err(BlockValidationError::ExecutionContextInvalid(message))
            if message.contains("same-route leg differs from the coordinator identity")
    ));
}

#[test]
fn native_amx_group_validation_rejects_partial_membership() {
    let mut bundle = native_amx_shared_participant_group_bundle();
    bundle.external.pop();
    assert!(matches!(
        ValidBlock::validate_native_amx_participant_groups(&bundle),
        Err(BlockValidationError::ExecutionContextInvalid(message))
            if message.contains("does not exactly cover its grouped block members")
    ));
}

#[test]
fn native_amx_group_validation_rejects_conflicting_control() {
    let mut bundle = native_amx_shared_participant_group_bundle();
    let receipt = bundle.external[1]
        .native_amx_receipt
        .as_mut()
        .expect("native AMX receipt");
    let leg = receipt
        .legs
        .iter_mut()
        .find(|leg| leg.lane_id == LaneId::new(2))
        .expect("participant leg");
    leg.participant_proposal
        .descriptor
        .qc_mode_tag
        .push_str("-conflicting-group");
    leg.participant_proposal.descriptor.descriptor_hash = leg
        .participant_proposal
        .descriptor
        .computed_descriptor_hash();
    leg.participant_proposal.proposal_hash = leg.participant_proposal.computed_proposal_hash();
    for body in [&mut leg.prepare_qc.body, &mut leg.commit_qc.body] {
        body.participant_proposal_hash = leg.participant_proposal.proposal_hash;
    }
    assert!(matches!(
        ValidBlock::validate_native_amx_participant_groups(&bundle),
        Err(BlockValidationError::ExecutionContextInvalid(message))
            if message.contains("conflicting grouped control evidence")
    ));
}

#[test]
fn native_amx_autoscale_pop_policy_requires_the_exact_incarnation_pin() {
    let lane_id = LaneId::new(1);
    let mut elastic_lane = LaneConfig {
        id: lane_id,
        alias: "elastic-lane-1".to_owned(),
        ..LaneConfig::default()
    };
    elastic_lane
        .metadata
        .insert("autoscale.managed".to_owned(), "true".to_owned());
    elastic_lane
        .metadata
        .insert("autoscale.created_height".to_owned(), "1".to_owned());
    crate::state::attach_synthetic_autoscale_committee_for_test(&mut elastic_lane);
    let pinned = crate::state::autoscale_lane_pinned_committee_with_pops(&elastic_lane)
        .expect("synthetic autoscale lane carries a pin");
    let (peer, exact_pop) = pinned[0].clone();

    let mut nexus = iroha_config::parameters::actual::Nexus::default();
    nexus.lane_catalog = LaneCatalog::new(
        nonzero!(2_u32),
        vec![LaneConfig::default(), elastic_lane.clone()],
    )
    .expect("autoscale Native AMX policy fixture catalog");
    let world = World::new();
    assert!(consensus_pop_matches_lane_authority(
        &nexus,
        &world.view(),
        lane_id,
        &peer,
        42,
        &exact_pop,
    ));

    let wrong_pop = &pinned[1].1;
    assert!(!consensus_pop_matches_lane_authority(
        &nexus,
        &world.view(),
        lane_id,
        &peer,
        42,
        wrong_pop,
    ));

    elastic_lane.metadata.remove("autoscale.committee_v1");
    nexus.lane_catalog =
        LaneCatalog::new(nonzero!(2_u32), vec![LaneConfig::default(), elastic_lane])
            .expect("missing-pin Native AMX policy fixture catalog");
    assert!(
        !consensus_pop_matches_lane_authority(
            &nexus,
            &world.view(),
            lane_id,
            &peer,
            42,
            &exact_pop,
        ),
        "an autoscale lane must never fall back to an absent live-key record"
    );
}

#[test]
fn native_amx_receipt_validation_accepts_signed_participant_qcs() {
    let fixture = NativeAmxReceiptFixture::new(None);
    fixture
        .validate(&fixture.receipt)
        .expect("signed AMX QCs should validate");
    let receipt = &fixture.receipt;
    let tx_hash = &fixture.tx_hash;
    let paynet = fixture.paynet;
    let cbuae = fixture.cbuae;
    let routing_plan = &fixture.routing_plan;

    assert_eq!(receipt.version, 2);
    assert_eq!(receipt.source_id.as_slice(), tx_hash.as_ref());
    assert_eq!(receipt.lane_id, LaneId::new(1));
    assert_eq!(receipt.dataspace_id, paynet);
    assert_eq!(receipt.plan_digest, routing_plan.digest());
    assert_eq!(receipt.authority_context_height, 42);
    assert_eq!(receipt.lane_block_height, 7);
    assert_eq!(
        receipt
            .legs
            .iter()
            .map(|leg| {
                (
                    leg.dataspace_id,
                    leg.prepare_qc.body.phase,
                    leg.commit_qc.body.phase,
                )
            })
            .collect::<Vec<_>>(),
        vec![
            (paynet, NativeAmxPhase::Prepare, NativeAmxPhase::Commit),
            (cbuae, NativeAmxPhase::Prepare, NativeAmxPhase::Commit)
        ]
    );
}

#[test]
fn historical_native_amx_validation_checks_later_forged_leg_after_stale_predecessor() {
    let fixture = NativeAmxReceiptFixture::new(None);
    let stale_first_predecessor = NativeAmxStalePredecessorTestAuthority {
        inner: &fixture.authority,
        stale_lane_id: fixture.receipt.legs[0].lane_id,
    };

    let current_error = fixture
        .validate_with_policy(&fixture.receipt, &stale_first_predecessor, true)
        .expect_err("admission must reject the stale first participant predecessor");
    assert!(
        current_error.contains("does not extend the exact durable predecessor"),
        "unexpected stale-predecessor rejection: {current_error}"
    );
    fixture
        .validate_with_policy(&fixture.receipt, &stale_first_predecessor, false)
        .expect("historical validation should relax only current-predecessor freshness");

    let mut forged_later_leg = fixture.receipt.clone();
    forged_later_leg.legs[1].commit_qc.bls_aggregate_signature[0] ^= 0x80;
    let current_error = fixture
        .validate_with_policy(&forged_later_leg, &stale_first_predecessor, true)
        .expect_err("admission still stops at the stale first participant predecessor");
    assert!(
        current_error.contains("does not extend the exact durable predecessor"),
        "unexpected admission rejection for the forged receipt: {current_error}"
    );
    let historical_error = fixture
        .validate_with_policy(&forged_later_leg, &stale_first_predecessor, false)
        .expect_err("historical validation must authenticate the later participant leg");
    assert!(
        historical_error.contains("aggregate signature invalid"),
        "unexpected historical rejection for the forged later leg: {historical_error}"
    );
}

#[test]
fn native_amx_receipt_retains_pop_evidence_after_key_retirement() {
    let fixture = NativeAmxReceiptFixture::new(None);
    let historical_authority = NativeAmxTestAuthority {
        world: World::new(),
        committee: fixture.receipt.legs[0].prepare_qc.validator_set().to_vec(),
    };

    fixture
        .validate_with_policy(&fixture.receipt, &historical_authority, true)
        .expect("embedded historical PoPs survive live-key retirement");

    let mut tampered = fixture.receipt.clone();
    let qc = &mut tampered.legs[0].prepare_qc;
    let mut validator_set_pops = qc.validator_set_pops().to_vec();
    validator_set_pops[0][0] ^= 0x80;
    *qc = NativeAmxAttestationQcV2::try_new(
        qc.body,
        qc.validator_set_hash_version,
        qc.validator_set_hash,
        qc.validator_set().to_vec(),
        validator_set_pops,
        qc.signers_bitmap.clone(),
        qc.bls_aggregate_signature.clone(),
    )
    .expect("tampered fixture validator set and proofs remain aligned");
    assert!(
        fixture
            .validate_with_policy(&tampered, &historical_authority, true)
            .is_err(),
        "tampered historical PoP must fail closed"
    );
}

#[test]
fn native_amx_receipt_validation_accepts_quorum_signed_four_member_qcs() {
    let fixture = NativeAmxReceiptFixture::new(Some(3));
    fixture
        .validate(&fixture.receipt)
        .expect("3-of-4 AMX QCs should validate");
    let receipt = &fixture.receipt;

    assert_eq!(receipt.legs[0].prepare_qc.validator_set().len(), 4);
    assert_eq!(receipt.legs[0].prepare_qc.signers_bitmap, vec![0b0000_0111]);
}

#[test]
fn native_amx_receipt_validation_rejects_malformed_qcs() {
    let fixture = NativeAmxReceiptFixture::new(None);
    let receipt = fixture.receipt.clone();
    let validate = |receipt: &NativeAmxReceipt| fixture.validate(receipt);

    let mut missing_leg = receipt.clone();
    missing_leg.legs.pop();
    assert!(
        validate(&missing_leg)
            .expect_err("missing leg must fail")
            .contains("missing or extra")
    );

    let mut wrong_phase = receipt.clone();
    wrong_phase.legs[0].prepare_qc = wrong_phase.legs[0].commit_qc.clone();
    let error = validate(&wrong_phase).expect_err("wrong phase must fail");
    assert!(
        error.contains("attestation phase mismatch"),
        "unexpected wrong-phase rejection: {error}"
    );

    let mut wrong_digest = receipt.clone();
    let mut digest = [0_u8; Hash::LENGTH];
    digest[0] = 0x42;
    digest[Hash::LENGTH - 1] = 0x01;
    let wrong_plan_digest = Hash::prehashed(digest);
    wrong_digest.legs[0].prepare_qc.body.plan_digest = wrong_plan_digest;
    wrong_digest.legs[0].commit_qc.body.plan_digest = wrong_plan_digest;
    let error = validate(&wrong_digest).expect_err("wrong digest must fail");
    assert!(
        error.contains("plan digest mismatch"),
        "unexpected wrong-digest rejection: {error}"
    );

    let mut excessive_participants = receipt.clone();
    excessive_participants.legs =
        vec![receipt.legs[0].clone(); crate::native_amx::MAX_NATIVE_AMX_PLAN_LEGS];
    assert!(
        validate(&excessive_participants)
            .expect_err("coordinator-inclusive leg cap must reject 256 participants")
            .contains("participant-leg cap")
    );

    let mut bad_bitmap = receipt;
    bad_bitmap.legs[0].prepare_qc.signers_bitmap.push(0);
    assert!(
        validate(&bad_bitmap)
            .expect_err("bad signer bitmap must fail")
            .contains("signer bitmap length mismatch")
    );

    let assert_context_replay_rejected = |replayed: NativeAmxReceipt, label: &str| {
        let error = validate(&replayed).expect_err(label);
        assert!(
            error.contains("attestation context mismatch"),
            "unexpected {label} rejection: {error}"
        );
    };

    let mut foreign_context = fixture.fresh_receipt();
    for leg in &mut foreign_context.legs {
        for body in [&mut leg.prepare_qc.body, &mut leg.commit_qc.body] {
            body.round.context_id = dm_consensus_v2::HeightContextId(
                HashOf::from_untyped_unchecked(Hash::new(b"foreign-native-amx-context")),
            );
        }
    }
    assert_context_replay_rejected(foreign_context, "foreign context must fail");

    let mut foreign_height = fixture.fresh_receipt();
    for leg in &mut foreign_height.legs {
        leg.prepare_qc.body.round.height = 41;
        leg.commit_qc.body.round.height = 41;
    }
    assert_context_replay_rejected(foreign_height, "foreign height must fail");

    let mut foreign_view = fixture.fresh_receipt();
    for leg in &mut foreign_view.legs {
        leg.prepare_qc.body.round.view = 1;
        leg.commit_qc.body.round.view = 1;
    }
    assert_context_replay_rejected(foreign_view, "foreign origin view must fail");

    let mut foreign_epoch = fixture.fresh_receipt();
    for leg in &mut foreign_epoch.legs {
        leg.prepare_qc.body.epoch = 1;
        leg.commit_qc.body.epoch = 1;
    }
    assert_context_replay_rejected(foreign_epoch, "foreign epoch must fail");

    let mut stale_participant_incarnation = fixture.fresh_receipt();
    let stale_leg = &mut stale_participant_incarnation.legs[1];
    let stale_incarnation = Hash::new(b"retired-native-amx-participant-incarnation");
    stale_leg.participant_proposal.descriptor.lane_incarnation = stale_incarnation;
    stale_leg.participant_proposal.descriptor.descriptor_hash = stale_leg
        .participant_proposal
        .descriptor
        .computed_descriptor_hash();
    stale_leg.participant_proposal.proposal_hash =
        stale_leg.participant_proposal.computed_proposal_hash();
    stale_leg.participant_settlement.lane_incarnation = stale_incarnation;
    stale_leg.participant_settlement_hash =
        dm_nexus::compute_settlement_hash(&stale_leg.participant_settlement)
            .expect("stale participant settlement hashes");
    for body in [
        &mut stale_leg.prepare_qc.body,
        &mut stale_leg.commit_qc.body,
    ] {
        body.participant_lane_incarnation = stale_incarnation;
        body.participant_proposal_hash = stale_leg.participant_proposal.proposal_hash;
        body.participant_settlement_commitment = Hash::from(stale_leg.participant_settlement_hash);
    }
    let error = validate(&stale_participant_incarnation)
        .expect_err("retired participant incarnation must fail");
    assert!(
        error.contains("unexpected participant lane 2 dataspace 8"),
        "unexpected participant-incarnation rejection: {error}"
    );

    let mut foreign_committee = fixture.fresh_receipt();
    for leg in &mut foreign_committee.legs {
        for qc in [&mut leg.prepare_qc, &mut leg.commit_qc] {
            let mut validator_set = qc.validator_set().to_vec();
            let mut validator_set_pops = qc.validator_set_pops().to_vec();
            validator_set.pop();
            validator_set_pops.pop();
            let validator_set_hash = HashOf::new(&validator_set);
            let mut body = qc.body;
            body.participant_validator_set_hash = validator_set_hash;
            body.participant_validator_count =
                u32::try_from(validator_set.len()).expect("fixture validator count");
            body.participant_min_quorum =
                u32::try_from(network_topology::commit_quorum_from_len(validator_set.len()).max(1))
                    .expect("fixture participant quorum");
            *qc = NativeAmxAttestationQcV2::try_new(
                body,
                qc.validator_set_hash_version,
                validator_set_hash,
                validator_set,
                validator_set_pops,
                qc.signers_bitmap.clone(),
                qc.bls_aggregate_signature.clone(),
            )
            .expect("foreign committee fixture validator set and proofs remain aligned");
        }
    }
    let error = validate(&foreign_committee).expect_err("foreign committee must fail");
    assert!(
        error.contains("not the authoritative height committee"),
        "unexpected committee rejection: {error}"
    );

    let old_origin_receipt = fixture.fresh_receipt();
    validate(&old_origin_receipt)
        .expect("the receipt must validate against the immutable block-origin view");
    // This helper deliberately receives only the immutable body-origin
    // round. Later proposal-view admission is exercised separately by the
    // body-store locked-reproposal tests; it must not be threaded into this
    // comparison or old locked bodies would be rejected.
}

#[test]
fn native_amx_receipt_validation_rejects_participant_set_drift() {
    let fixture = NativeAmxReceiptFixture::new(None);
    let receipt = fixture.receipt.clone();
    let validate = |receipt: &NativeAmxReceipt| fixture.validate(receipt);

    let mut duplicate_participant = receipt.clone();
    duplicate_participant.legs[1] = duplicate_participant.legs[0].clone();
    assert!(
        validate(&duplicate_participant)
            .expect_err("duplicate participant leg must fail")
            .contains("duplicates participant"),
        "duplicate native AMX participant legs must fail before QC material can be reused"
    );

    let mut reordered_participants = receipt.clone();
    reordered_participants.legs.swap(0, 1);
    assert!(
        validate(&reordered_participants)
            .expect_err("reordered participant legs must fail")
            .contains("reordered"),
        "native AMX participant legs must retain canonical routing-plan order"
    );

    let mut unexpected_participant = receipt;
    let unexpected_leg = &mut unexpected_participant.legs[1];
    unexpected_leg.lane_id = LaneId::new(99);
    unexpected_leg.dataspace_id = DataSpaceId::new(99);
    unexpected_leg.participant_proposal.descriptor.lane_id = unexpected_leg.lane_id;
    unexpected_leg.participant_proposal.descriptor.dataspace_id = unexpected_leg.dataspace_id;
    unexpected_leg
        .participant_proposal
        .descriptor
        .descriptor_hash = unexpected_leg
        .participant_proposal
        .descriptor
        .computed_descriptor_hash();
    unexpected_leg.participant_proposal.proposal_hash =
        unexpected_leg.participant_proposal.computed_proposal_hash();
    unexpected_leg.participant_settlement.lane_id = unexpected_leg.lane_id;
    unexpected_leg.participant_settlement.dataspace_id = unexpected_leg.dataspace_id;
    unexpected_leg.participant_settlement_hash =
        dm_nexus::compute_settlement_hash(&unexpected_leg.participant_settlement)
            .expect("unexpected participant settlement hashes");
    for body in [
        &mut unexpected_leg.prepare_qc.body,
        &mut unexpected_leg.commit_qc.body,
    ] {
        body.participant_lane_id = unexpected_leg.lane_id;
        body.participant_dataspace_id = unexpected_leg.dataspace_id;
        body.participant_proposal_hash = unexpected_leg.participant_proposal.proposal_hash;
        body.participant_settlement_commitment =
            Hash::from(unexpected_leg.participant_settlement_hash);
    }
    assert!(
        validate(&unexpected_participant)
            .expect_err("unexpected participant leg must fail")
            .contains("unexpected participant lane 99 dataspace 99"),
        "native AMX receipts must not add participant legs outside the canonical routing plan"
    );
}

#[test]
fn native_amx_receipt_survives_into_lane_settlement_status() {
    let _guard = sumeragi_status::nexus_fee_test_lock()
        .lock()
        .expect("nexus status test lock");
    sumeragi_status::set_lane_settlement_commitments(Vec::new());
    sumeragi_status::set_lane_relay_envelopes(Vec::new());

    let paynet = DataSpaceId::new(7);
    let cbuae = DataSpaceId::new(8);
    let chain_id = ChainId::from("native-amx-test-chain");
    let (authority, signer) = gen_account_in("wonderland");
    let authority_domain = DomainId::try_new("wonderland", "universal").expect("domain id");
    let domain = Domain::new(authority_domain.clone()).build(&authority);
    let (mut world, keypairs) = native_amx_test_world_with_keys();
    world.domains.insert(authority_domain, domain);
    world.accounts.insert(
        authority.clone(),
        iroha_data_model::account::AccountValue::new(
            iroha_data_model::account::AccountDetails::default(),
        ),
    );
    let kura = Kura::blank_kura_for_testing();
    let query_handle = LiveQueryStore::start_test();
    let mut state = State::new_with_chain(world, kura, query_handle, chain_id.clone());
    {
        let nexus = state.nexus.get_mut();
        nexus.enabled = true;
        nexus.lane_catalog = LaneCatalog::new(
            nonzero!(4_u32),
            vec![
                LaneConfig::default(),
                LaneConfig {
                    id: LaneId::new(1),
                    dataspace_id: paynet,
                    alias: "paynet".to_owned(),
                    ..LaneConfig::default()
                },
                LaneConfig {
                    id: LaneId::new(2),
                    dataspace_id: cbuae,
                    alias: "cbuae".to_owned(),
                    ..LaneConfig::default()
                },
            ],
        )
        .expect("lane catalog");
        nexus.lane_config =
            iroha_config::parameters::actual::LaneConfig::from_catalog(&nexus.lane_catalog);
        nexus.dataspace_catalog = native_amx_test_catalog(paynet, cbuae);
    }
    install_test_lane_manifests(&state);

    let (time_handle, time_source) = TimeSource::new_mock(Duration::from_millis(1));
    let tx = TransactionBuilder::new_with_time_source(
        chain_id.clone(),
        authority.clone(),
        &time_source,
        dm_transaction::FeePaymentIntent::authority(Vec::new(), None),
    )
    .with_instructions([
        InstructionBox::from(Register::domain(Domain::new(
            DomainId::try_new("merchant", "paynet").expect("domain id"),
        ))),
        InstructionBox::from(Register::domain(Domain::new(
            DomainId::try_new("treasury", "cbuae").expect("domain id"),
        ))),
    ])
    .sign(signer.private_key());
    let accepted_for_plan = AcceptedTransaction::new_unchecked(Cow::Owned(tx.clone()));
    let plan = {
        let view = state.view();
        test_queue::evaluate_policy_plan_with_nexus_and_world_at_block_height(
            &view.nexus,
            &accepted_for_plan,
            view.world(),
            u64::try_from(time_source.get_unix_time().as_millis()).unwrap_or(u64::MAX),
            1,
        )
        .expect("mixed dataspace write targets should build a native AMX plan")
    };
    assert!(matches!(plan, test_queue::RoutingPlan::NativeAmx(_)));
    let block_height = 1;
    let mut source_id = [0_u8; Hash::LENGTH];
    source_id.copy_from_slice(tx.hash().as_ref());
    let receipt = signed_native_amx_receipt(
        source_id,
        tx.hash_as_entrypoint(),
        &plan,
        block_height,
        &keypairs,
    );
    let context = test_queue::execution_context_for_routing_plan(tx.hash_as_entrypoint(), &plan)
        .with_native_amx_receipt(receipt.clone());
    let mut validator_set = keypairs
        .iter()
        .map(|keypair| PeerId::new(keypair.public_key().clone()))
        .collect::<Vec<_>>();
    validator_set.sort();
    let mut ownership = dm_consensus::SumeragiLanePayloadOwnership {
        proposal_height: block_height,
        proposal_view: 0,
        lane_id: receipt.lane_id,
        dataspace_id: receipt.dataspace_id,
        lane_incarnation: receipt.lane_incarnation,
        lane_block_height: receipt.lane_block_height,
        lane_block_view: receipt.lane_block_view,
        subject_hash: Hash::new(b"native AMX settlement subject placeholder"),
        qc_mode_tag: LaneRelayEnvelope::lane_qc_mode_tag_for(
            receipt.lane_id,
            receipt.dataspace_id,
            "native-amx-settlement-test",
        ),
        accepted_candidate_indices: vec![0],
        accepted_transaction_hashes: vec![Hash::from(tx.hash_as_entrypoint())],
        previous_lane_block_height: receipt.lane_block_height.saturating_sub(1),
        previous_lane_block_descriptor_hash: Some(Hash::new(
            b"native AMX settlement predecessor descriptor",
        )),
        lane_block_descriptor_hash: Some(Hash::new(
            b"native AMX settlement descriptor placeholder",
        )),
        lane_block_descriptor_validator_count: u32::try_from(validator_set.len())
            .expect("test validator count fits u32"),
        lane_block_descriptor_min_quorum: u32::try_from(network_topology::commit_quorum_from_len(
            validator_set.len(),
        ))
        .expect("test validator quorum fits u32"),
        lane_block_descriptor_validator_set: validator_set,
        payload_ownership_hash: Hash::new(b"native AMX settlement ownership placeholder"),
        rbc_instance_hash: Hash::new(b"native AMX settlement RBC placeholder"),
    };
    let replay_hashes = ownership
        .compute_replay_hashes()
        .expect("native AMX settlement ownership replay hashes");
    ownership.subject_hash = replay_hashes.subject_hash;
    ownership.payload_ownership_hash = replay_hashes.payload_ownership_hash;
    ownership.rbc_instance_hash = replay_hashes.rbc_instance_hash;
    ownership.lane_block_descriptor_hash = Some(replay_hashes.lane_block_descriptor_hash);
    let execution_context = BlockExecutionContextBundle::new(vec![context])
        .with_lane_payload_ownerships(vec![ownership]);
    let accepted = AcceptedTransaction::new_unchecked(Cow::Owned(tx));
    time_handle.advance(Duration::from_millis(1));

    let block = BlockBuilder::new_with_time_source(vec![accepted], time_source)
        .chain(0, state.view().latest_block().as_deref())
        .with_execution_context(Some(execution_context))
        .sign(keypairs[0].private_key())
        .unpack(|_| {});
    assert_eq!(block.header().height().get(), block_height);
    let mut state_block = state.block(block.header());
    let valid_block = block
        .validate_and_record_transactions(&mut state_block)
        .unpack(|_| {});
    assert!(
        valid_block
            .as_ref()
            .entrypoint_results()
            .all(|(_, _, result)| result.0.is_ok()),
        "native AMX transaction should execute successfully: {:?}",
        valid_block
            .as_ref()
            .entrypoint_results()
            .collect::<Vec<_>>()
    );

    let snapshot = sumeragi_status::snapshot();
    assert_eq!(snapshot.lane_settlement_commitments.len(), 1);
    let commitment = &snapshot.lane_settlement_commitments[0];
    assert_eq!(commitment.tx_count, 1);
    assert_eq!(commitment.native_amx_receipts, vec![receipt]);
    assert_eq!(
        commitment.lane_id,
        plan.coordinator_route().lane_id,
        "settlement status must use the native AMX coordinator lane"
    );
    assert_eq!(
        commitment.dataspace_id,
        plan.coordinator_route().dataspace_id,
        "settlement status must use the native AMX coordinator dataspace"
    );

    sumeragi_status::set_lane_settlement_commitments(Vec::new());
    sumeragi_status::set_lane_relay_envelopes(Vec::new());
}

fn seed_domain_name_lease(world: &mut World, owner: &AccountId, domain_id: &DomainId) {
    let selector = crate::sns::selector_for_domain(domain_id).expect("selector");
    let address =
        iroha_data_model::account::AccountAddress::from_account_id(owner).expect("address");
    let record = iroha_data_model::sns::NameRecordV1::new(
        selector.clone(),
        owner.clone(),
        vec![iroha_data_model::sns::NameControllerV1::account(&address)],
        0,
        0,
        u64::MAX,
        u64::MAX,
        u64::MAX,
        Metadata::default(),
    );
    world.smart_contract_state_mut_for_testing().insert(
        crate::sns::record_storage_key(&selector),
        norito::codec::Encode::encode(&record),
    );
}

#[allow(dead_code)]
fn commit_block_at_height(
    state: &State,
    kura: &Arc<Kura>,
    topology: &Topology,
    leader_private: &PrivateKey,
    height: u64,
    prev_hash: Option<HashOf<BlockHeader>>,
    creation_time_ms: u64,
) -> HashOf<BlockHeader> {
    let valid = ValidBlock::new_dummy_and_modify_header(leader_private, |header| {
        header.set_height(NonZeroU64::new(height).expect("non-zero height in commit helper"));
        header.set_prev_block_hash(prev_hash);
        header.creation_time_ms = creation_time_ms;
    });
    let committed = valid.commit_unchecked().unpack(|_| {});
    {
        let mut state_block = state.block(committed.as_ref().header());
        let _ = state_block.apply_without_execution(&committed, topology.as_ref().to_owned());
        state_block.commit().unwrap();
    }
    kura.store_block(committed.clone())
        .expect("store committed block");
    committed.as_ref().hash()
}

#[test]
fn map_overlay_error_labels_all_amx_budget_variants() {
    let cases = [
        (
            crate::pipeline::overlay::OverlayBuildError::IvmRun(ivm::VMError::AmxBudgetExceeded {
                dataspace: DataSpaceId::new(5),
                stage: AmxStage::Commit,
                elapsed_ms: 42,
                budget_ms: 30,
            }),
            "dataspace=5",
        ),
        (
            crate::pipeline::overlay::OverlayBuildError::AmxBudgetViolation(
                crate::smartcontracts::ivm::host::AmxBudgetViolation {
                    dataspace: DataSpaceId::new(7),
                    stage: AmxStage::Prepare,
                    elapsed_ms: 99,
                    budget_ms: 10,
                },
            ),
            "dataspace=7",
        ),
    ];
    for (error, dataspace_label) in cases {
        let rejection = super::map_overlay_error(&error);
        let TransactionRejectionReason::Validation(iroha_data_model::ValidationFail::NotPermitted(
            message,
        )) = rejection
        else {
            panic!("unexpected rejection: {rejection:?}");
        };
        assert!(
            message.contains("AMX_TIMEOUT"),
            "message missing AMX_TIMEOUT label: {message}"
        );
        assert!(
            message.contains(dataspace_label),
            "message missing dataspace label: {message}"
        );
        assert!(
            message.contains(
                &iroha_data_model::errors::CanonicalErrorKind::AMX_TIMEOUT_CODE.to_string()
            ),
            "message missing canonical code: {message}"
        );
    }
}

#[test]
pub fn committed_and_valid_block_hashes_are_equal() {
    let peer_key_pair = checked_keypair_with_algorithm(iroha_crypto::Algorithm::BlsNormal);
    let peer_id = PeerId::new(peer_key_pair.public_key().clone());
    let topology = Topology::new(vec![peer_id]);
    let valid_block = ValidBlock::new_dummy(peer_key_pair.private_key());
    let committed_block = valid_block
        .clone()
        .commit(&topology)
        .unpack(|_| {})
        .unwrap();

    assert_eq!(valid_block.as_ref().hash(), committed_block.as_ref().hash())
}

#[test]
fn merkle_root_matches_header() {
    use std::borrow::Cow;
    let chain_id = ChainId::from("00000000-0000-0000-0000-000000000000");
    let (alice_id, alice_keypair) = gen_account_in("wonderland");

    let log = Log::new(Level::INFO, "test".to_string());

    let tx1 = Box::new(
        TransactionBuilder::new(
            chain_id.clone(),
            alice_id.clone(),
            dm_transaction::FeePaymentIntent::authority(Vec::new(), None),
        )
        .with_instructions([log.clone()])
        .sign(alice_keypair.private_key()),
    );
    let tx1: &'static SignedTransaction = Box::leak(tx1);
    let tx1 = AcceptedTransaction::new_unchecked(Cow::Borrowed(tx1));

    let tx2 = Box::new(
        TransactionBuilder::new(
            chain_id,
            alice_id.clone(),
            dm_transaction::FeePaymentIntent::authority(Vec::new(), None),
        )
        .with_instructions([log])
        .sign(alice_keypair.private_key()),
    );
    let tx2: &'static SignedTransaction = Box::leak(tx2);
    let tx2 = AcceptedTransaction::new_unchecked(Cow::Borrowed(tx2));

    let block = BlockBuilder::new(vec![tx1, tx2])
        .chain(0, None)
        .sign(alice_keypair.private_key())
        .unpack(|_| {});

    let block: Box<SignedBlock> = Box::new(block.into());
    let mut tree: Box<MerkleTree<TransactionEntrypoint>> = Box::default();
    for tx in block.external_transactions() {
        tree.add(tx.hash_as_entrypoint());
    }

    assert_eq!(tree.root(), block.header().merkle_root());
}

#[test]
fn entrypoint_merkle_bottom_up_matches_incremental_root_shapes() {
    fn sample_leaf(idx: u8) -> HashOf<TransactionEntrypoint> {
        let mut bytes = [0_u8; Hash::LENGTH];
        bytes[0] = idx;
        bytes[Hash::LENGTH - 1] = idx.wrapping_mul(17);
        HashOf::from_untyped_unchecked(Hash::prehashed(bytes))
    }

    fn incremental_root(
        leaves: &[HashOf<TransactionEntrypoint>],
    ) -> Option<HashOf<MerkleTree<TransactionEntrypoint>>> {
        let mut tree = MerkleTree::default();
        for leaf in leaves {
            tree.add(*leaf);
        }
        tree.root()
    }

    fn bottom_up_root(
        leaves: Vec<HashOf<TransactionEntrypoint>>,
    ) -> Option<HashOf<MerkleTree<TransactionEntrypoint>>> {
        let tree = MerkleTree::from_typed_leaves_parallel(leaves);
        tree.root()
    }

    for count in [1_usize, 2, 3, 4, 5, 8] {
        let leaves = (0..count)
            .map(|idx| sample_leaf(u8::try_from(idx + 1).expect("small test index")))
            .collect::<Vec<_>>();
        assert_eq!(
            bottom_up_root(leaves.clone()),
            incremental_root(&leaves),
            "bottom-up Merkle root must match incremental insertion for {count} leaves"
        );
    }
}

struct LaneRelayTestFixture {
    block_header: BlockHeader,
    da_hash: Option<HashOf<iroha_data_model::da::commitment::DaCommitmentBundle>>,
    lane_id: dm_nexus::LaneId,
    dataspace_id: dm_nexus::DataSpaceId,
    settlement: dm_consensus::LaneBlockCommitment,
    lane_summaries: BTreeMap<dm_nexus::LaneId, LaneSummary>,
}

fn lane_relay_test_fixture(rbc_bytes_total: u64) -> LaneRelayTestFixture {
    let da_hash = Some(HashOf::from_untyped_unchecked(Hash::prehashed(
        [0xAB; Hash::LENGTH],
    )));
    let mut block_header = BlockHeader::new(
        core::num::NonZeroU64::new(5).expect("non-zero height"),
        None,
        None,
        None,
        1_700_000_000_000,
        0,
    );
    block_header.set_da_commitments_hash(da_hash);
    let lane_id = dm_nexus::LaneId::new(2);
    let dataspace_id = dm_nexus::DataSpaceId::new(1);
    let receipt = dm_consensus::LaneSettlementReceipt {
        source_id: [0x11; 32],
        local_amount: "0.00001".parse().expect("valid settlement quantity"),
        xor_due: "0.00002".parse().expect("valid settlement quantity"),
        xor_after_haircut: "0.000018".parse().expect("valid settlement quantity"),
        xor_variance: "0.000002".parse().expect("valid settlement quantity"),
        timestamp_ms: 1_700_000_100,
    };
    let settlement = dm_consensus::LaneBlockCommitment {
        block_height: 3,
        lane_id,
        lane_incarnation: Hash::new(b"lane-block-commitment-incarnation"),
        dataspace_id,
        tx_count: 1,
        total_local_amount: receipt.local_amount.clone(),
        total_xor_due: receipt.xor_due.clone(),
        total_xor_after_haircut: receipt.xor_after_haircut.clone(),
        total_xor_variance: receipt.xor_variance.clone(),
        swap_metadata: None,
        receipts: vec![receipt],
        nexus_fee_receipts: Vec::new(),
        native_amx_receipts: Vec::new(),
    };
    let lane_summaries = BTreeMap::from([(
        lane_id,
        LaneSummary {
            rbc_bytes_total,
            ..LaneSummary::default()
        },
    )]);
    LaneRelayTestFixture {
        block_header,
        da_hash,
        lane_id,
        dataspace_id,
        settlement,
        lane_summaries,
    }
}

#[test]
fn lane_relay_helper_emits_pending_relay_and_rbc_bytes() {
    let fixture = lane_relay_test_fixture(2048);

    let descriptor_hash = Hash::new(b"lane-relay-helper-descriptor");
    let lane_payload_coordinates = BTreeMap::from([(
        (fixture.lane_id, fixture.dataspace_id),
        LanePayloadCoordinate {
            lane_incarnation: fixture.settlement.lane_incarnation,
            lane_block_height: fixture.settlement.block_height,
            lane_block_descriptor_hash: descriptor_hash,
        },
    )]);

    let missing_coordinate = lane_relay_envelopes_for_block(
        &fixture.block_header,
        fixture.da_hash,
        std::slice::from_ref(&fixture.settlement),
        &fixture.lane_summaries,
        &BTreeMap::new(),
    )
    .expect_err("settled lanes must have exact payload ownership coordinates");
    assert!(matches!(
        missing_coordinate,
        BlockValidationError::ExecutionContextInvalid(_)
    ));

    let relays = lane_relay_envelopes_for_block(
        &fixture.block_header,
        fixture.da_hash,
        std::slice::from_ref(&fixture.settlement),
        &fixture.lane_summaries,
        &lane_payload_coordinates,
    )
    .expect("exact lane payload coordinates build a relay");
    assert_eq!(relays.len(), 1);
    let envelope = &relays[0];
    assert!(
        envelope.qc.is_none(),
        "block-level commit QC must not be copied into lane relay QC"
    );
    assert_eq!(envelope.rbc_bytes_total, 2048);
    assert_eq!(envelope.block_height, 3);
    assert_eq!(envelope.block_header.height().get(), 5);
    assert_eq!(envelope.lane_block_descriptor_hash, Some(descriptor_hash));
    envelope.verify().expect("envelope should validate");
}

#[test]
fn lane_relay_envelopes_attach_manifest_roots() {
    let fixture = lane_relay_test_fixture(512);

    let lane_payload_coordinates = BTreeMap::from([(
        (fixture.lane_id, fixture.dataspace_id),
        LanePayloadCoordinate {
            lane_incarnation: fixture.settlement.lane_incarnation,
            lane_block_height: fixture.settlement.block_height,
            lane_block_descriptor_hash: Hash::new(b"manifest-relay-descriptor"),
        },
    )]);

    let mut envelopes = lane_relay_envelopes_for_block(
        &fixture.block_header,
        fixture.da_hash,
        std::slice::from_ref(&fixture.settlement),
        &fixture.lane_summaries,
        &lane_payload_coordinates,
    )
    .expect("exact lane payload coordinates build a relay");
    let manifest_root = [0x44; 32];
    let manifest_roots: BTreeMap<dm_nexus::DataSpaceId, [u8; 32]> =
        core::iter::once((fixture.dataspace_id, manifest_root)).collect();
    attach_manifest_roots_to_relays(&mut envelopes, &manifest_roots);

    assert_eq!(envelopes.len(), 1);
    envelopes[0].fastpq_proof = Some(dm_nexus::LaneFastpqProofMaterial {
        proof_digest: Hash::new(b"test-fastpq-proof"),
        verified_at_height: envelopes[0].block_header.height().get(),
    });
    assert_eq!(envelopes[0].manifest_root, Some(manifest_root));
    assert!(envelopes[0].fastpq_proof.is_some());
    envelopes[0]
        .validate_fastpq_proof_metadata()
        .expect("FastPQ proof material must validate");
}

#[test]
fn dag_fingerprint_stability_smoke() {
    // Build a small world and a block with two independent txs to exercise access-set derivation
    let chain_id = ChainId::from("chain");
    let (alice_id, alice_keypair) = iroha_test_samples::gen_account_in("wonderland");
    let (bob_id, bob_keypair) = iroha_test_samples::gen_account_in("wonderland");
    let domain_id: DomainId =
        DomainId::try_new("wonderland", "universal").expect("wonderland domain");
    let domain: Domain = Domain::new(domain_id.clone()).build(&alice_id);
    let ad: AssetDefinition = {
        let __asset_definition_id = iroha_data_model::asset::AssetDefinitionId::new(
            DomainId::try_new("wonderland", "universal").unwrap(),
            "coin".parse().unwrap(),
        );
        AssetDefinition::new(__asset_definition_id.clone(), NumericSpec::default())
            .with_name(__asset_definition_id.name().to_string())
    }
    .build(&alice_id);
    let acc_a = Account::new(alice_id.clone()).build(&alice_id);
    let acc_b = Account::new(bob_id.clone()).build(&alice_id);
    let world = crate::state::World::with([domain], [acc_a, acc_b], [ad]);
    let kura = Kura::blank_kura_for_testing();
    let query = LiveQueryStore::start_test();
    let state = State::new(world, kura, query);

    let rose: AssetDefinitionId = iroha_data_model::asset::AssetDefinitionId::new(
        DomainId::try_new("wonderland", "universal").unwrap(),
        "coin".parse().unwrap(),
    );
    let a_coin = AssetId::of(rose.clone(), alice_id.clone());
    let tx1 = TransactionBuilder::new(
        chain_id.clone(),
        alice_id.clone(),
        dm_transaction::FeePaymentIntent::authority(Vec::new(), None),
    )
    .with_instructions([Mint::asset_quantity(5_u32, a_coin.clone())])
    .sign(alice_keypair.private_key());
    let tx2 = TransactionBuilder::new(
        chain_id.clone(),
        bob_id.clone(),
        dm_transaction::FeePaymentIntent::authority(Vec::new(), None),
    )
    .with_instructions([SetKeyValue::account(
        bob_id.clone(),
        "k".parse().unwrap(),
        iroha_primitives::json::Json::new("v"),
    )])
    .sign(bob_keypair.private_key());
    let acc: Vec<_> = vec![tx1, tx2]
        .into_iter()
        .map(|t| crate::tx::AcceptedTransaction::new_unchecked(Cow::Owned(t)))
        .collect();

    // Run twice and ensure both runs succeed (determinism covered by other tests);
    // pipeline persistence is best-effort in tests without a store dir.
    let new_block = BlockBuilder::new(acc.clone())
        .chain(0, None)
        .sign(iroha_test_samples::ALICE_KEYPAIR.private_key())
        .unpack(|_| {});
    assert!(
        new_block
            .execution_context
            .as_ref()
            .and_then(|context| context.lane_payload_ownerships.first())
            .is_some_and(is_default_test_execution_context_ownership),
        "the state-free block builder must mark its lane ownership as validation-only"
    );
    let mut sb = state.block(new_block.header());
    let vb = ValidBlock::validate_unchecked(new_block.into(), &mut sb).unpack(|_| {});
    let cb = vb.commit_unchecked().unpack(|_| {});
    let _ = sb.apply_without_execution(&cb, Vec::new());
    drop(sb);

    let new_block2 = BlockBuilder::new(acc)
        .chain(0, None)
        .sign(iroha_test_samples::ALICE_KEYPAIR.private_key())
        .unpack(|_| {});
    let mut sb2 = state.block(new_block2.header());
    let vb2 = ValidBlock::validate_unchecked(new_block2.into(), &mut sb2).unpack(|_| {});
    let cb2 = vb2.commit_unchecked().unpack(|_| {});
    let _ = sb2.apply_without_execution(&cb2, Vec::new());
}

fn state_with_transaction_policy(
    chain_id: &ChainId,
    authority: &AccountId,
    require_height_ttl: bool,
    require_sequence: bool,
) -> State {
    let domain_id = DomainId::try_new("wonderland", "universal").expect("valid domain");
    let domain = Domain::new(domain_id).build(authority);
    let account = Account::new(authority.clone()).build(authority);
    let mut world = World::with([domain], [account], []);
    let mut params = iroha_data_model::parameter::system::Parameters::default();
    params.transaction = params
        .transaction
        .with_ingress_enforcement(require_height_ttl, require_sequence);
    world.parameters = mv::cell::Cell::new(params);
    let kura = Kura::blank_kura_for_testing();
    let query_handle = LiveQueryStore::start_test();
    let state = State::new_with_chain(world, kura, query_handle, chain_id.clone());
    install_test_lane_manifests(&state);
    state
}

fn add_pipeline_metadata_trigger(
    world: &mut World,
    authority: &AccountId,
    trigger_id: &str,
    key: Name,
    filter: PipelineEventFilterBox,
) {
    let action = crate::smartcontracts::triggers::specialized::SpecializedAction::new(
        vec![InstructionBox::from(SetKeyValue::account(
            authority.clone(),
            key,
            Json::new("ok"),
        ))],
        Repeats::Exactly(1),
        authority.clone(),
        filter,
    );
    let mut trigger_block = world.triggers.block();
    let mut trigger_transaction = trigger_block.transaction();
    trigger_transaction
        .add_pipeline_trigger(
            crate::smartcontracts::triggers::specialized::SpecializedTrigger::new(
                trigger_id.parse().expect("trigger id"),
                action,
            ),
        )
        .expect("add pipeline trigger");
    trigger_transaction.apply();
    trigger_block.commit();
}

fn previous_block_at_height(height: u64) -> SignedBlock {
    let leader = checked_keypair_with_algorithm(Algorithm::BlsNormal);
    let (_leader_public, leader_private) = leader.into_parts();
    let latest_valid = ValidBlock::new_dummy_and_modify_header(&leader_private, |header| {
        header.set_height(NonZeroU64::new(height).expect("non-zero height"));
    });
    latest_valid.into()
}

fn validation_error_message(block: &SignedBlock) -> String {
    block
        .errors()
        .next()
        .map(|(_, err)| format!("{err:?}"))
        .expect("block must contain a transaction error")
}

fn policy_rejection_message(
    state: &State,
    chain_id: &ChainId,
    authority: &AccountId,
    keypair: &KeyPair,
    metadata: Metadata,
    log_message: &str,
) -> String {
    let mut builder = TransactionBuilder::new(
        chain_id.clone(),
        authority.clone(),
        dm_transaction::FeePaymentIntent::authority(Vec::new(), None),
    );
    builder.set_creation_time(Duration::ZERO);
    let transaction = builder
        .with_instructions([Log::new(Level::INFO, log_message.to_owned())])
        .with_metadata(metadata)
        .sign(keypair.private_key());
    let accepted = AcceptedTransaction::new_unchecked(Cow::Owned(transaction));
    let (_handle, time_source) = TimeSource::new_mock(Duration::from_millis(10));
    let previous = previous_block_at_height(1);
    let block = BlockBuilder::new_with_time_source(vec![accepted], time_source)
        .chain(0, Some(&previous))
        .sign(keypair.private_key())
        .unpack(|_| {});
    let mut state_block = state.block(block.header);
    validation_error_message(
        block
            .validate_and_record_transactions(&mut state_block)
            .unpack(|_| {})
            .as_ref(),
    )
}

fn sealed_set_key_entrypoints(
    chain_id: &ChainId,
    authority: &AccountId,
    keypair: &KeyPair,
    reveal_after_height: u64,
    reveal_deadline_height: u64,
    metadata_key: Name,
) -> (TransactionEntrypoint, TransactionEntrypoint) {
    let mut builder = TransactionBuilder::new(
        chain_id.clone(),
        authority.clone(),
        dm_transaction::FeePaymentIntent::authority(Vec::new(), None),
    );
    builder.set_creation_time(Duration::ZERO);
    let signed = builder
        .with_instructions([SetKeyValue::account(
            authority.clone(),
            metadata_key,
            Json::new("revealed"),
        )])
        .sign(keypair.private_key());
    let salt = [0x5A; 32];
    let commitment =
        compute_sealed_transaction_commitment(chain_id, &signed, salt, reveal_deadline_height);
    let payload = SealedTransactionCommitmentPayload::new(
        chain_id.clone(),
        authority.clone(),
        commitment,
        reveal_after_height,
        reveal_deadline_height,
        None,
    );
    let signed_commitment = SignedSealedTransactionCommitment::sign(payload, keypair.private_key());
    let reveal = SealedTransactionReveal::new(commitment, signed, salt);

    (
        TransactionEntrypoint::SealedCommitment(signed_commitment),
        TransactionEntrypoint::SealedReveal(reveal),
    )
}

#[test]
fn block_validation_external_only_records_entrypoint_hash_without_fallback() {
    let chain_id = ChainId::from("external-only-borrowed-validation");
    let (authority, keypair) = gen_account_in("wonderland");
    let state = state_with_transaction_policy(&chain_id, &authority, false, false);
    let signed = TransactionBuilder::new(
        chain_id.clone(),
        authority.clone(),
        dm_transaction::FeePaymentIntent::authority(Vec::new(), None),
    )
    .with_instructions([Log::new(Level::INFO, "external-only".to_owned())])
    .sign(keypair.private_key());
    let entrypoint_hash = TransactionEntrypoint::External(signed.clone()).hash();
    let accepted = AcceptedTransaction::new_unchecked(Cow::Owned(signed));
    let block = BlockBuilder::new(vec![accepted])
        .chain(0, state.view().latest_block().as_deref())
        .sign(keypair.private_key())
        .unpack(|_| {});
    let mut state_block = state.block(block.header());

    let valid_block = block
        .validate_and_record_transactions(&mut state_block)
        .unpack(|_| {});
    let results: Vec<_> = valid_block.as_ref().entrypoint_results().collect();

    assert_eq!(results.len(), 1);
    assert_eq!(results[0].1.hash(), entrypoint_hash);
    assert!(
        results[0].2.0.is_ok(),
        "external-only transaction must execute successfully: {:?}",
        results[0].2
    );
}

#[test]
fn block_validation_external_vm_entrypoints_use_overlay_scheduler() {
    let chain_id = ChainId::from("external-vm-overlay-routing");
    let (authority, keypair) = gen_account_in("wonderland");
    let make_block = |tx: SignedTransaction| {
        BlockBuilder::new(vec![AcceptedTransaction::new_unchecked(Cow::Owned(tx))])
            .chain(0, None)
            .sign(keypair.private_key())
            .unpack(|_| {})
            .into()
    };

    let instructions_tx = TransactionBuilder::new(
        chain_id.clone(),
        authority.clone(),
        dm_transaction::FeePaymentIntent::authority(Vec::new(), None),
    )
    .with_instructions([Log::new(Level::INFO, "plain".to_owned())])
    .sign(keypair.private_key());
    let instructions_block: SignedBlock = make_block(instructions_tx);
    assert!(
        ValidBlock::sequential_entrypoints_for_live_execution(&instructions_block).is_none(),
        "plain instruction batches should remain eligible for overlay scheduling"
    );

    let contract_address = iroha_data_model::smart_contract::ContractAddress::derive(
        0,
        &authority,
        0,
        DataSpaceId::UNIVERSAL,
    )
    .expect("contract address");
    let contract_tx = TransactionBuilder::new(
        chain_id.clone(),
        authority.clone(),
        dm_transaction::FeePaymentIntent::authority(Vec::new(), None),
    )
    .with_executable(Executable::ContractCall(
        dm_transaction::executable::ContractInvocation {
            contract_address,
            expected_code_hash: Hash::new(b"overlay-routing-contract-code"),
            entrypoint: "increment".to_owned(),
            arguments: None,
        },
    ))
    .sign(keypair.private_key());
    let contract_block: SignedBlock = make_block(contract_tx);
    assert!(
        ValidBlock::sequential_entrypoints_for_live_execution(&contract_block).is_none(),
        "contract calls use the overlay scheduler; durable reads are validated before merge"
    );

    let ivm_tx = TransactionBuilder::new(
        chain_id.clone(),
        authority.clone(),
        dm_transaction::FeePaymentIntent::authority(Vec::new(), None),
    )
    .with_executable(Executable::Ivm(IvmBytecode::from_compiled(vec![0x01])))
    .sign(keypair.private_key());
    let ivm_block: SignedBlock = make_block(ivm_tx);
    assert!(
        ValidBlock::sequential_entrypoints_for_live_execution(&ivm_block).is_none(),
        "raw IVM calls use the same durable-read validation as deployed contracts"
    );

    let proved_tx = TransactionBuilder::new(
        chain_id,
        authority,
        dm_transaction::FeePaymentIntent::authority(Vec::new(), None),
    )
    .with_executable(Executable::IvmProved(IvmProved {
        bytecode: IvmBytecode::from_compiled(vec![0x01, 0x02, 0x03]),
        overlay: Vec::<InstructionBox>::new().into(),
        events_commitment: Hash::new(b"events"),
        gas_policy_commitment: Hash::new(b"gas"),
    }))
    .sign(keypair.private_key());
    let proved_block: SignedBlock = make_block(proved_tx);
    assert!(
        ValidBlock::sequential_entrypoints_for_live_execution(&proved_block).is_none(),
        "proved overlays are transaction-supplied and should keep their existing path"
    );
}

#[test]
fn block_overlay_rejects_protected_contract_call_without_persisting_state() {
    let chain_id = ChainId::from("protected-contract-overlay");
    let (authority, keypair) = gen_account_in("wonderland");
    let domain = Domain::new(DomainId::try_new("wonderland", "universal").expect("valid domain"))
        .build(&authority);
    let account = Account::new(authority.clone()).build(&authority);
    let mut world = World::with([domain], [account], []);

    let source = r#"
seiyaku GuardedOverlay {
  state StateMap<int, int> Values;

  kotoage fn write(int value) authorize("CanWriteGuardedOverlay") {
Values[0] = value;
  }
}
"#;
    let (interface, code_hash, contract_address) =
        install_test_contract(&mut world, source, &authority, &keypair);

    let state = State::new_with_chain_for_testing(
        world,
        Kura::blank_kura_for_testing(),
        LiveQueryStore::start_test(),
        chain_id.clone(),
    );
    install_test_lane_manifests(&state);
    let payload = Json::new(norito::json!({ "value": "9" }));
    let schema = interface
        .entrypoints
        .iter()
        .find(|descriptor| descriptor.name == "write")
        .and_then(|descriptor| descriptor.argument_schema.as_ref());
    let arguments = crate::executor::encode_contract_argument_record(schema, Some(&payload))
        .expect("encode guarded arguments")
        .map(dm_transaction::executable::ContractArgumentRecord::try_new)
        .transpose()
        .expect("bounded guarded arguments");
    let transaction = TransactionBuilder::new(
        chain_id,
        authority.clone(),
        dm_transaction::FeePaymentIntent::authority(
            Vec::new(),
            core::num::NonZeroU64::new(100_000),
        ),
    )
    .with_executable(Executable::ContractCall(
        dm_transaction::executable::ContractInvocation {
            contract_address,
            expected_code_hash: code_hash,
            entrypoint: "write".to_owned(),
            arguments,
        },
    ))
    .sign(keypair.private_key());
    let block = BlockBuilder::new(vec![AcceptedTransaction::new_unchecked(Cow::Owned(
        transaction,
    ))])
    .chain(0, state.view().latest_block().as_deref())
    .sign(keypair.private_key())
    .unpack(|_| {});
    let mut state_block = state.block(block.header());
    let initial_smart_contract_state = state_block
        .world
        .smart_contract_state
        .iter()
        .map(|(key, value)| (key.clone(), value.clone()))
        .collect::<BTreeMap<_, _>>();
    let valid = block
        .validate_and_record_transactions(&mut state_block)
        .unpack(|_| {});
    let results = valid
        .as_ref()
        .entrypoint_results()
        .map(|(_, _, result)| result.0.clone())
        .collect::<Vec<_>>();

    assert_eq!(results.len(), 1);
    assert!(
        results[0].as_ref().is_err_and(|error| matches!(
            error,
            TransactionRejectionReason::Validation(ValidationFail::NotPermitted(message))
                if message.contains("CanWriteGuardedOverlay")
        )),
        "protected overlay call must be rejected with its stable permission name: {results:?}"
    );
    let final_smart_contract_state = state_block
        .world
        .smart_contract_state
        .iter()
        .map(|(key, value)| (key.clone(), value.clone()))
        .collect::<BTreeMap<_, _>>();
    assert_eq!(
        final_smart_contract_state, initial_smart_contract_state,
        "a denied overlay must not persist any contract state"
    );
}
