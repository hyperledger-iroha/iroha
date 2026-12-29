use super::*;
use crate::{
    kura::Kura,
    query,
    state::{State, World},
};
#[cfg(feature = "telemetry")]
use iroha_config::parameters::actual::{GasLiquidity, GasVolatility};
use iroha_crypto::{Algorithm, Hash, HashOf, KeyPair, Signature};
use iroha_data_model::{
    asset::{AssetTransferAvailability, AssetTransferControlWindow},
    executor::{self as data_model_executor, ExecutorDataModel},
    isi::{Grant, SetAssetTransferAvailability, SetAssetTransferControl},
    name::Name,
    parameter::{CustomParameter, CustomParameterId},
    prelude::*,
    query::{QueryRequest, SingularQueryBox, prelude::FindParameters},
    smart_contract::ContractAddress,
    transaction::executable::IvmBytecode,
};
use iroha_executor_data_model::isi::multisig::{
    MultisigApprove, MultisigCancel, MultisigPropose, MultisigRegister, MultisigSpec,
};
use iroha_primitives::json::Json;
use iroha_test_samples::{
    ALICE_ID, ALICE_KEYPAIR, BOB_ID, SAMPLE_GENESIS_ACCOUNT_ID, gen_account_in,
};
#[allow(unused_imports)]
use ivm::instruction;
use mv::storage::StorageReadOnly;
use nonzero_ext::nonzero;

#[test]
fn executor_byte_array_accepts_maximum_byte() {
    let value = json::Value::Array(vec![json::Value::from(u64::from(u8::MAX))]);

    let decoded = decode_executor_bytes(value, "norito").expect("decode byte array");

    assert_eq!(decoded, vec![u8::MAX]);
}

#[test]
fn executor_byte_array_rejects_byte_overflow() {
    let value = json::Value::Array(vec![json::Value::from(u64::from(u8::MAX) + 1)]);

    let error = decode_executor_bytes(value, "norito").expect_err("reject byte overflow");

    match error {
        json::Error::InvalidField { field, message } => {
            assert_eq!(field, "norito");
            assert_eq!(message, "expected byte in range 0..=255");
        }
        other => panic!("unexpected error: {other}"),
    }
}

fn checked_keypair() -> KeyPair {
    KeyPair::try_random().expect("executor fixture key generation should succeed")
}

fn seed_test_asset_supply(world: &mut World, asset_definition_id: &AssetDefinitionId) {
    let total = world
        .assets
        .view()
        .iter()
        .filter(|(asset_id, _)| asset_id.definition() == asset_definition_id)
        .try_fold(Quantity::zero(), |total, (_, value)| {
            total.checked_add(value.as_ref())
        })
        .expect("fixture asset supply must add exactly");
    let mut definition = world
        .asset_definitions
        .view()
        .get(asset_definition_id)
        .cloned()
        .expect("fixture asset definition exists");
    definition.total_quantity = total;
    world
        .asset_definitions
        .insert(asset_definition_id.clone(), definition);
}

fn state_with_committed_bootstrap(world: World) -> State {
    let state = state_with_blank_stores(world);
    state
        .block(BlockHeader::new(nonzero!(1_u64), None, None, None, 0, 0))
        .commit()
        .expect("commit bootstrap block");
    state
}

fn state_with_blank_stores(world: World) -> State {
    State::new(
        world,
        Kura::blank_kura_for_testing(),
        query::store::LiveQueryStore::start_test(),
    )
}

fn test_chain_state(world: World) -> State {
    test_state_with_chain(world, ChainId::from("test-chain"))
}

fn test_state_with_chain(world: World, chain_id: ChainId) -> State {
    State::new_with_chain(
        world,
        Kura::blank_kura_for_testing(),
        query::store::LiveQueryStore::start_test(),
        chain_id,
    )
}

fn state_for_executor_testing(world: World) -> State {
    State::new_for_testing(
        world,
        Kura::blank_kura_for_testing(),
        query::store::LiveQueryStore::start_test(),
    )
}

fn load_test_executor(bytecode: Vec<u8>) -> super::LoadedExecutor {
    let raw = data_model_executor::Executor::new(IvmBytecode::from_compiled(bytecode));
    super::LoadedExecutor::load(raw).expect("load")
}

fn user_provided_test_executor(bytecode: Vec<u8>) -> super::Executor {
    super::Executor::UserProvided(load_test_executor(bytecode))
}

fn alice_domain_state_with_chain(chain_id: ChainId) -> State {
    let domain = Domain::new(DomainId::try_new("wonderland", "universal").expect("domain id"))
        .build(&ALICE_ID);
    let account = Account::new(ALICE_ID.clone()).build(&ALICE_ID);
    test_state_with_chain(World::with([domain], [account], []), chain_id)
}

fn alice_domain_test_state() -> State {
    alice_domain_state_with_chain(ChainId::from("test-chain"))
}

fn alice_test_state() -> State {
    test_chain_state(World::with(
        [],
        [Account::new(ALICE_ID.clone()).build(&ALICE_ID)],
        [],
    ))
}

fn universal_contract_address(authority: &AccountId, nonce: u64) -> ContractAddress {
    ContractAddress::derive(
        iroha_data_model::account::address::chain_discriminant(),
        authority,
        nonce,
        DataSpaceId::UNIVERSAL,
    )
    .expect("derive contract address")
}

fn mainnet_contract_address(authority: &AccountId, nonce: u64) -> ContractAddress {
    ContractAddress::derive(
        iroha_data_model::smart_contract::CHAIN_DISCRIMINANT_MAINNET,
        authority,
        nonce,
        DataSpaceId::UNIVERSAL,
    )
    .expect("derive contract address")
}

fn checked_keypair_with_algorithm(algorithm: Algorithm) -> KeyPair {
    KeyPair::try_random_with_algorithm(algorithm)
        .expect("executor algorithm-specific fixture key generation should succeed")
}

fn checked_account_id() -> AccountId {
    AccountId::new(checked_keypair().public_key().clone())
}

#[test]
fn fee_sponsor_operations_preserve_every_mixed_batch_item() {
    let authority = checked_account_id();
    let contract_address = universal_contract_address(&authority, 31);
    let expected_code_hash = Hash::new(b"sponsored-mixed-batch");
    let executable = Executable::Batch(
        vec![
            ExecutableBatchItem::Instruction(InstructionBox::from(Log::new(
                Level::INFO,
                "sponsored instruction".to_owned(),
            ))),
            ExecutableBatchItem::ContractCall(ContractInvocation {
                contract_address: contract_address.clone(),
                expected_code_hash,
                entrypoint: "main".to_owned(),
                arguments: None,
            }),
        ]
        .into(),
    );

    let operations = fee_sponsor_operations(&executable).expect("resolve sponsor operations");
    assert_eq!(operations.len(), 2);
    assert!(matches!(
        &operations[0],
        FeeSponsorOperation::NativeInstruction { .. }
    ));
    assert!(matches!(
        &operations[1],
        FeeSponsorOperation::ContractCall {
            contract_address: seen_address,
            code_hash: seen_hash,
            entrypoint,
        } if seen_address == &contract_address
            && seen_hash == &expected_code_hash
            && entrypoint == "main"
    ));
}

#[test]
fn fee_sponsor_multisig_operations_decode_variant_and_exact_target_account() {
    let target = checked_account_id();
    let signatory = checked_account_id();
    let proposed_instructions = vec![InstructionBox::from(Log::new(
        Level::INFO,
        "multisig proposal".to_owned(),
    ))];
    let instructions_hash = HashOf::new(&proposed_instructions);
    let spec = MultisigSpec::new(
        BTreeMap::from([(signatory, 1)]),
        nonzero!(1_u16),
        nonzero!(60_000_u64),
    );
    let instructions = [
        InstructionBox::from(MultisigPropose::new(
            target.clone(),
            proposed_instructions,
            None,
        )),
        InstructionBox::from(MultisigApprove::new(
            target.clone(),
            instructions_hash.clone(),
        )),
        InstructionBox::from(MultisigCancel::new(target.clone(), instructions_hash)),
        InstructionBox::from(MultisigRegister::new(target.clone(), None, spec)),
    ];
    let expected = [
        FeeSponsorMultisigOperation::Propose,
        FeeSponsorMultisigOperation::Approve,
        FeeSponsorMultisigOperation::Cancel,
        FeeSponsorMultisigOperation::Register,
    ];

    for (instruction, expected_operation) in instructions.iter().zip(expected) {
        assert_eq!(
            fee_sponsor_instruction_operation(instruction)
                .expect("decode exact multisig sponsor operation"),
            FeeSponsorOperation::Multisig {
                operation: expected_operation,
                account_id: target.clone(),
            }
        );
    }
}

#[test]
fn fee_sponsor_multisig_selector_is_exact_and_register_is_opt_in() {
    let target = checked_account_id();
    let other_target = checked_account_id();
    let propose_instruction =
        InstructionBox::from(MultisigPropose::new(target.clone(), Vec::new(), None));
    assert_eq!(
        iroha_data_model::isi::instruction_wire_id(&propose_instruction),
        Some("iroha.custom"),
        "regression fixture must exercise a custom multisig instruction"
    );
    let propose = fee_sponsor_instruction_operation(&propose_instruction)
        .expect("decode propose sponsor operation");
    let approve = FeeSponsorOperation::Multisig {
        operation: FeeSponsorMultisigOperation::Approve,
        account_id: target.clone(),
    };
    let cancel = FeeSponsorOperation::Multisig {
        operation: FeeSponsorMultisigOperation::Cancel,
        account_id: target.clone(),
    };
    let register = FeeSponsorOperation::Multisig {
        operation: FeeSponsorMultisigOperation::Register,
        account_id: target.clone(),
    };
    let other_account = FeeSponsorOperation::Multisig {
        operation: FeeSponsorMultisigOperation::Propose,
        account_id: other_target,
    };
    let mut selector = iroha_data_model::nexus::FeeSponsorMultisigSelector {
        operations: vec![
            FeeSponsorMultisigOperation::Propose,
            FeeSponsorMultisigOperation::Approve,
            FeeSponsorMultisigOperation::Cancel,
        ],
        account_ids: vec![target],
    };
    let selector_box = FeeSponsorRuleSelector::Multisig(selector.clone());

    assert!(fee_sponsor_selector_matches_operation(
        &selector_box,
        &propose
    ));
    assert!(fee_sponsor_selector_matches_operation(
        &selector_box,
        &approve
    ));
    assert!(fee_sponsor_selector_matches_operation(
        &selector_box,
        &cancel
    ));
    assert!(!fee_sponsor_selector_matches_operation(
        &selector_box,
        &register
    ));
    assert!(!fee_sponsor_selector_matches_operation(
        &selector_box,
        &other_account
    ));

    let broad_custom = FeeSponsorRuleSelector::NativeInstruction(
        iroha_data_model::nexus::FeeSponsorNativeInstructionSelector {
            wire_id: "iroha.custom".to_owned(),
            asset_definition_id: None,
        },
    );
    assert!(
        !fee_sponsor_selector_matches_operation(&broad_custom, &propose),
        "decoded multisig payloads must not fall back to broad iroha.custom sponsorship"
    );

    selector
        .operations
        .push(FeeSponsorMultisigOperation::Register);
    assert!(fee_sponsor_selector_matches_operation(
        &FeeSponsorRuleSelector::Multisig(selector),
        &register
    ));
}

#[test]
fn initial_account_lineage_requires_live_explicit_account_id_rekey_provenance() {
    use iroha_data_model::{
        account::{
            AccountAddress,
            rekey::{AccountAlias, AccountRekeyRecord, AccountRekeyTransitionProvenance},
        },
        nexus::{DataSpaceCatalog, DataSpaceId},
        sns::{NameControllerV1, NameRecordV1, NameStatus, NameTombstoneStateV1},
    };

    let retired = checked_account_id();
    let active = checked_account_id();
    let unrelated = checked_account_id();
    let mut world = World::with(
        [],
        [
            Account::new(active.clone()).build(&active),
            Account::new(unrelated.clone()).build(&active),
        ],
        [],
    );
    let alias = AccountAlias::domainless(
        "executor-lineage".parse().expect("alias label"),
        DataSpaceId::UNIVERSAL,
    );
    let selector = crate::sns::selector_for_account_alias(&alias, &DataSpaceCatalog::default())
        .expect("alias selector");
    let address = AccountAddress::from_account_id(&active).expect("active account address");
    let mut lease = NameRecordV1::new(
        selector.clone(),
        active.clone(),
        vec![NameControllerV1::account(&address)],
        0,
        0,
        100,
        200,
        300,
        Metadata::default(),
    );
    let storage_key = crate::sns::record_storage_key(&selector);
    world
        .smart_contract_state_mut_for_testing()
        .insert(storage_key.clone(), lease.encode());
    world.account_aliases.insert(alias.clone(), active.clone());
    let canonical = AccountRekeyRecord::new(alias.clone(), retired.clone())
        .repoint_for_account_id_rekey(active.clone())
        .expect("canonical account-id rekey fixture");
    world
        .account_rekey_records
        .insert(alias.clone(), canonical.clone());

    let state = state_for_executor_testing(world);
    let mut block = state.block(BlockHeader::new(nonzero!(2_u64), None, None, None, 50, 0));
    let mut state_transaction = block.transaction();

    assert!(
        initial_accounts_share_active_lineage(&state_transaction, &retired, &active)
            .expect("lineage check")
    );
    assert!(
        initial_accounts_share_active_lineage(&state_transaction, &active, &retired)
            .expect("reverse lineage check")
    );
    assert!(
        !initial_accounts_share_active_lineage(&state_transaction, &unrelated, &active)
            .expect("unrelated lineage check")
    );

    lease.status = NameStatus::Tombstoned(NameTombstoneStateV1 {
        reason: "revoked".to_owned(),
    });
    state_transaction
        .world
        .smart_contract_state
        .insert(storage_key.clone(), lease.encode());
    assert!(
        !initial_accounts_share_active_lineage(&state_transaction, &retired, &active)
            .expect("revoked lineage check")
    );

    lease.status = NameStatus::Active;
    lease.expires_at_ms = 40;
    lease.grace_expires_at_ms = 45;
    lease.redemption_expires_at_ms = 50;
    state_transaction
        .world
        .smart_contract_state
        .insert(storage_key.clone(), lease.encode());
    assert!(
        !initial_accounts_share_active_lineage(&state_transaction, &retired, &active)
            .expect("stale lineage check")
    );

    lease.expires_at_ms = 100;
    lease.grace_expires_at_ms = 200;
    lease.redemption_expires_at_ms = 300;
    state_transaction
        .world
        .smart_contract_state
        .insert(storage_key, lease.encode());
    state_transaction.world.account_rekey_records.insert(
        alias.clone(),
        AccountRekeyRecord::new(alias.clone(), retired.clone())
            .reassign_alias_to_account(active.clone())
            .expect("alias reassignment fixture"),
    );
    assert!(
        !initial_accounts_share_active_lineage(&state_transaction, &retired, &active)
            .expect("alias reassignment lineage check")
    );

    let mut cyclic = canonical;
    cyclic.previous_account_ids.push(active.clone());
    cyclic
        .transition_provenance
        .push(AccountRekeyTransitionProvenance::AccountIdRekey);
    state_transaction
        .world
        .account_rekey_records
        .insert(alias, cyclic);
    assert!(
        !initial_accounts_share_active_lineage(&state_transaction, &retired, &active)
            .expect("malformed lineage check")
    );
}

macro_rules! concrete_instruction_box {
    ($instruction_ty:ty, $instruction:expr) => {{
        let instruction: $instruction_ty = $instruction;
        let registry =
            iroha_data_model::isi::InstructionRegistry::new().register::<$instruction_ty>();
        let (payload, flags) = norito::codec::encode_with_header_flags(&instruction);
        let framed = norito::core::frame_bare_with_header_flags::<$instruction_ty>(&payload, flags)
            .expect("frame concrete instruction");
        let decoded = registry
            .decode(core::any::type_name::<$instruction_ty>(), &framed)
            .expect("concrete instruction type is registered")
            .expect("decode concrete instruction");
        assert!(
            decoded.as_any().is::<$instruction_ty>(),
            "test fixture must preserve the concrete instruction dynamic shape",
        );
        decoded
    }};
}

fn contract_deployment_permission() -> Permission {
    executor_permission::smart_contract::CanRegisterSmartContractCode.into()
}

fn bundled_default_user_provided_executor() -> super::Executor {
    let raw_executor = data_model_executor::Executor::new(IvmBytecode::from_compiled(
        include_bytes!("../../../../../defaults/executor.to").to_vec(),
    ));
    super::Executor::UserProvided(
        super::LoadedExecutor::load(raw_executor).expect("load bundled default executor"),
    )
}

fn contract_upload_instruction(code_hash: Hash, chunk_index: u32) -> InstructionBox {
    UploadSmartContractCodeChunk {
        code_hash,
        total_size: if chunk_index == 0 { 1 } else { 65_537 },
        chunk_index,
        chunk_count: if chunk_index == 0 { 1 } else { 2 },
        chunk: vec![0xA5],
    }
    .into()
}

fn contract_deployment_bootstrap_instructions(
    authority: &AccountId,
    account: iroha_data_model::account::NewAccount,
    permission: Permission,
    deployment: InstructionBox,
) -> Vec<InstructionBox> {
    vec![
        Register::account(account).into(),
        Grant::account_permission(permission, authority.clone()).into(),
        deployment,
    ]
}

fn signed_instruction_transaction(
    chain: ChainId,
    authority: &AccountId,
    keypair: &KeyPair,
    instructions: Vec<InstructionBox>,
) -> SignedTransaction {
    TransactionBuilder::new(
        chain,
        authority.clone(),
        iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
    )
    .with_executable(Executable::Instructions(instructions.into()))
    .sign(keypair.private_key())
}

fn signed_log_transaction(
    chain: ChainId,
    authority: &AccountId,
    keypair: &KeyPair,
    message: &str,
) -> SignedTransaction {
    TransactionBuilder::new(
        chain,
        authority.clone(),
        FeePaymentIntent::authority(Vec::new(), None),
    )
    .with_instructions([Log::new(Level::INFO, message.to_owned())])
    .sign(keypair.private_key())
}

fn assert_deployment_bootstrap_committed(
    block: &crate::state::StateBlock<'_>,
    authority: &AccountId,
    code_hash: &Hash,
) {
    block
        .world
        .account(authority)
        .expect("bootstrap account must be registered");
    let expected_permission = contract_deployment_permission();
    assert!(
        block
            .world
            .account_permissions_iter(authority)
            .expect("bootstrap account permissions")
            .any(|permission| permission == &expected_permission)
    );
    let progress = block
        .world
        .contract_code_upload_progress(authority, code_hash)
        .expect("first upload chunk must be staged");
    assert_eq!(progress.descriptor.total_size, 1);
    assert_eq!(progress.descriptor.chunk_count, 1);
    assert_eq!(progress.received_chunks, 1);
}

#[test]
#[allow(clippy::too_many_lines)]
fn contract_deployment_bootstrap_recognizer_is_exact_and_plain_only() {
    let keypair = checked_keypair();
    let authority = AccountId::new(keypair.public_key().clone());
    let chain = ChainId::from("contract-deployment-bootstrap-shape");
    let code_hash = Hash::new(b"contract deployment bootstrap shape");
    let world = World::new();

    let sign = |instructions| {
        signed_instruction_transaction(chain.clone(), &authority, &keypair, instructions)
    };
    let exact = contract_deployment_bootstrap_instructions(
        &authority,
        Account::new(authority.clone()),
        contract_deployment_permission(),
        contract_upload_instruction(code_hash, 0),
    );
    let exact_transaction = sign(exact.clone());
    assert!(allows_contract_deployment_self_bootstrap(
        &world.view(),
        &authority,
        &exact_transaction
    ));
    let authorization = ContractDeploymentSelfBootstrapAuthorization::derive(
        &world.view(),
        &authority,
        &exact_transaction,
    )
    .expect("exact signed prefix derives scoped authorization");
    authorization
        .validate_instruction_sequence(&authority, &exact)
        .expect("exact signed sequence remains authorized");
    let mut divergent_overlay = exact.clone();
    divergent_overlay.push(Log::new(Level::INFO, "unsigned divergence".to_owned()).into());
    assert!(
        authorization
            .validate_instruction_sequence(&authority, &divergent_overlay)
            .is_err(),
        "authorization must bind the complete signed instruction sequence"
    );

    let manifest = iroha_data_model::smart_contract::manifest::ContractManifest {
        seiyaku_name: None,
        code_hash: Some(code_hash),
        abi_hash: Some(Hash::new(b"contract deployment bootstrap manifest ABI")),
        compiler_fingerprint: None,
        features_bitmap: None,
        access_set_hints: None,
        entrypoints: None,
        states: None,
        error_codes: None,
        kotoba: None,
        provenance: None,
    };
    let manifest_bootstrap = contract_deployment_bootstrap_instructions(
        &authority,
        Account::new(authority.clone()),
        contract_deployment_permission(),
        RegisterSmartContractCode { manifest }.into(),
    );
    assert!(allows_contract_deployment_self_bootstrap(
        &world.view(),
        &authority,
        &sign(manifest_bootstrap)
    ));

    let other = checked_account_id();
    assert!(
        ContractDeploymentSelfBootstrapAuthorization::derive(
            &world.view(),
            &other,
            &exact_transaction,
        )
        .is_none(),
        "derivation must bind the signed transaction authority"
    );
    let wrong_account = contract_deployment_bootstrap_instructions(
        &authority,
        Account::new(other.clone()),
        contract_deployment_permission(),
        contract_upload_instruction(code_hash, 0),
    );
    assert!(!allows_contract_deployment_self_bootstrap(
        &world.view(),
        &authority,
        &sign(wrong_account)
    ));
    let wrong_destination = vec![
        Register::account(Account::new(authority.clone())).into(),
        Grant::account_permission(contract_deployment_permission(), other).into(),
        contract_upload_instruction(code_hash, 0),
    ];
    assert!(!allows_contract_deployment_self_bootstrap(
        &world.view(),
        &authority,
        &sign(wrong_destination)
    ));

    let mut metadata = Metadata::default();
    metadata.insert(
        "bootstrap-note".parse().expect("metadata key"),
        Json::new("x"),
    );
    let decorated = contract_deployment_bootstrap_instructions(
        &authority,
        Account::new(authority.clone()).with_metadata(metadata),
        contract_deployment_permission(),
        contract_upload_instruction(code_hash, 0),
    );
    assert!(!allows_contract_deployment_self_bootstrap(
        &world.view(),
        &authority,
        &sign(decorated)
    ));

    let malformed_permission = Permission::new(
        "CanRegisterSmartContractCode".to_owned(),
        Json::from(norito::json!({ "unexpected": true })),
    );
    let malformed = contract_deployment_bootstrap_instructions(
        &authority,
        Account::new(authority.clone()),
        malformed_permission,
        contract_upload_instruction(code_hash, 0),
    );
    assert!(!allows_contract_deployment_self_bootstrap(
        &world.view(),
        &authority,
        &sign(malformed)
    ));

    let non_initial_chunk = contract_deployment_bootstrap_instructions(
        &authority,
        Account::new(authority.clone()),
        contract_deployment_permission(),
        contract_upload_instruction(code_hash, 1),
    );
    assert!(!allows_contract_deployment_self_bootstrap(
        &world.view(),
        &authority,
        &sign(non_initial_chunk)
    ));

    let mut shifted = exact.clone();
    shifted.insert(
        0,
        Log::new(Level::INFO, "shifted bootstrap".to_owned()).into(),
    );
    assert!(!allows_contract_deployment_self_bootstrap(
        &world.view(),
        &authority,
        &sign(shifted)
    ));

    let mut atomic_deployment = exact.clone();
    atomic_deployment.push(
        iroha_data_model::isi::smart_contract_code::CommitContractDeployment {
            expected_deploy_nonce: 0,
            contract_address: ContractAddress::derive(
                iroha_data_model::account::address::chain_discriminant(),
                &authority,
                0,
                DataSpaceId::UNIVERSAL,
            )
            .expect("atomic deployment address"),
            code_hash,
            contract_alias: "payments::universal".parse().expect("contract alias"),
            lease_expiry_ms: None,
            expected_previous_contract_address: None,
        }
        .into(),
    );
    assert!(
        !allows_contract_deployment_self_bootstrap(
            &world.view(),
            &authority,
            &sign(atomic_deployment)
        ),
        "atomic deployment must require an authority that existed before the transaction"
    );

    let proved_transaction = TransactionBuilder::new(
        chain,
        authority.clone(),
        iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
    )
    .with_executable(Executable::IvmProved(
        iroha_data_model::transaction::IvmProved {
            bytecode: IvmBytecode::from_compiled(vec![0x00]),
            overlay: exact.into(),
            events_commitment: Hash::new(b"bootstrap proved events"),
            gas_policy_commitment: Hash::new(b"bootstrap proved gas"),
        },
    ))
    .sign(keypair.private_key());
    assert!(!allows_contract_deployment_self_bootstrap(
        &world.view(),
        &authority,
        &proved_transaction
    ));

    let existing_world = World::with([], [Account::new(authority.clone()).build(&authority)], []);
    assert!(!allows_contract_deployment_self_bootstrap(
        &existing_world.view(),
        &authority,
        &exact_transaction
    ));
}

#[test]
fn initial_executor_bootstraps_missing_deployment_authority_and_meters_grant() {
    let keypair = checked_keypair();
    let authority = AccountId::new(keypair.public_key().clone());
    let chain = ChainId::from("contract-deployment-bootstrap-missing");
    let code_hash = Hash::new(b"contract deployment bootstrap missing authority");
    let instructions = contract_deployment_bootstrap_instructions(
        &authority,
        Account::new(authority.clone()),
        contract_deployment_permission(),
        contract_upload_instruction(code_hash, 0),
    );
    let expected_gas = crate::gas::meter_instructions(&instructions);
    let transaction =
        signed_instruction_transaction(chain.clone(), &authority, &keypair, instructions);
    let world = World::new();
    assert!(allows_contract_deployment_self_bootstrap(
        &world.view(),
        &authority,
        &transaction
    ));
    let state = test_state_with_chain(world, chain);
    let mut block = state.block(BlockHeader::new(nonzero!(2_u64), None, None, None, 0, 0));
    let mut state_transaction = block.transaction();
    let mut ivm_cache = IvmCache::new();
    assert!(
        !(state_transaction._curr_block.is_genesis() && state_transaction.block_hashes.is_empty()),
        "bootstrap exception must be exercised outside genesis"
    );

    super::Executor::Initial
        .execute_transaction(
            &mut state_transaction,
            &authority,
            transaction,
            &mut ivm_cache,
        )
        .expect("exact missing-authority bootstrap must execute");
    assert_eq!(state_transaction.last_tx_gas_used, expected_gas);
    state_transaction.apply();

    assert_deployment_bootstrap_committed(&block, &authority, &code_hash);
}

#[test]
fn default_user_provided_executor_bootstraps_missing_deployment_authority() {
    let keypair = checked_keypair();
    let authority = AccountId::new(keypair.public_key().clone());
    let chain = ChainId::from("contract-deployment-bootstrap-user-provided");
    let code_hash = Hash::new(b"default user-provided deployment bootstrap");
    let instructions = contract_deployment_bootstrap_instructions(
        &authority,
        Account::new(authority.clone()),
        contract_deployment_permission(),
        contract_upload_instruction(code_hash, 0),
    );
    let transaction =
        signed_instruction_transaction(chain.clone(), &authority, &keypair, instructions);
    let world = World::new();
    assert!(allows_contract_deployment_self_bootstrap(
        &world.view(),
        &authority,
        &transaction
    ));

    let executor = bundled_default_user_provided_executor();
    let super::Executor::UserProvided(loaded_executor) = &executor else {
        unreachable!("test constructs a user-provided executor")
    };
    let (runtime_stats_before, _) = loaded_executor.runtime_pool_snapshot();

    let state = test_state_with_chain(world, chain);
    let mut block = state.block(BlockHeader::new(nonzero!(2_u64), None, None, None, 0, 0));
    let mut state_transaction = block.transaction();
    let mut ivm_cache = IvmCache::new();
    assert!(
        !(state_transaction._curr_block.is_genesis() && state_transaction.block_hashes.is_empty()),
        "user-provided bootstrap must be exercised outside genesis"
    );

    executor
        .execute_transaction(
            &mut state_transaction,
            &authority,
            transaction,
            &mut ivm_cache,
        )
        .expect("bundled default executor must admit exact missing-authority bootstrap");
    let (runtime_stats_after, _) = loaded_executor.runtime_pool_snapshot();
    assert_eq!(
        runtime_stats_after.hits + runtime_stats_after.misses,
        runtime_stats_before.hits + runtime_stats_before.misses + 2,
        "only register and upload may enter the user-provided runtime; the exact grant is applied directly by Core"
    );
    assert_eq!(
        runtime_stats_after.dirty_resets,
        runtime_stats_before.dirty_resets + 2
    );
    state_transaction.apply();

    assert_deployment_bootstrap_committed(&block, &authority, &code_hash);
}

#[test]
fn default_user_provided_executor_rejects_existing_bootstrap_before_grant_dispatch() {
    let keypair = checked_keypair();
    let authority = AccountId::new(keypair.public_key().clone());
    let chain = ChainId::from("contract-deployment-bootstrap-user-provided-replay");
    let code_hash = Hash::new(b"default user-provided deployment bootstrap replay");
    let transaction = signed_instruction_transaction(
        chain.clone(),
        &authority,
        &keypair,
        contract_deployment_bootstrap_instructions(
            &authority,
            Account::new(authority.clone()),
            contract_deployment_permission(),
            contract_upload_instruction(code_hash, 0),
        ),
    );
    let account = Account::new(authority.clone()).build(&authority);
    let state = test_state_with_chain(World::with([], [account], []), chain);
    let mut block = state.block(BlockHeader::new(nonzero!(2_u64), None, None, None, 0, 0));
    assert!(!allows_contract_deployment_self_bootstrap(
        &block.world,
        &authority,
        &transaction
    ));

    let executor = bundled_default_user_provided_executor();
    let super::Executor::UserProvided(loaded_executor) = &executor else {
        unreachable!("test constructs a user-provided executor")
    };
    let (runtime_stats_before, _) = loaded_executor.runtime_pool_snapshot();
    let error = {
        let mut state_transaction = block.transaction();
        let mut ivm_cache = IvmCache::new();
        executor
            .execute_transaction(
                &mut state_transaction,
                &authority,
                transaction,
                &mut ivm_cache,
            )
            .expect_err("an existing authority cannot replay the bootstrap prefix")
    };
    assert!(matches!(error, ValidationFail::NotPermitted(message) if
        message.contains("CanRegisterSmartContractCode")
            && message.contains("genesis block")));
    let (runtime_stats_after, _) = loaded_executor.runtime_pool_snapshot();
    assert_eq!(
        runtime_stats_after.hits + runtime_stats_after.misses,
        runtime_stats_before.hits + runtime_stats_before.misses + 1,
        "only the idempotent account registration may reach the runtime before Core rejects the grant"
    );

    block
        .world
        .account(&authority)
        .expect("pre-existing account must remain present");
    assert!(
        !block
            .world
            .account_permissions_iter(&authority)
            .expect("pre-existing account permissions")
            .any(|permission| permission.name() == "CanRegisterSmartContractCode")
    );
    assert!(
        block
            .world
            .contract_code_upload_progress(&authority, &code_hash)
            .is_none()
    );
}

#[test]
#[allow(clippy::too_many_lines)]
fn default_user_provided_executor_rejects_noncanonical_bootstrap_without_committing_state() {
    let keypair = checked_keypair();
    let authority = AccountId::new(keypair.public_key().clone());
    let chain = ChainId::from("contract-deployment-bootstrap-user-provided-adversarial");
    let code_hash = Hash::new(b"default user-provided adversarial deployment bootstrap");

    let mut metadata = Metadata::default();
    metadata.insert(
        "bootstrap-note".parse().expect("metadata key"),
        Json::new("decorated"),
    );
    let decorated = contract_deployment_bootstrap_instructions(
        &authority,
        Account::new(authority.clone()).with_metadata(metadata),
        contract_deployment_permission(),
        contract_upload_instruction(code_hash, 0),
    );
    let malformed = contract_deployment_bootstrap_instructions(
        &authority,
        Account::new(authority.clone()),
        Permission::new(
            "CanRegisterSmartContractCode".to_owned(),
            Json::from(norito::json!({ "scope": "malformed" })),
        ),
        contract_upload_instruction(code_hash, 0),
    );
    let reordered = vec![
        Register::account(Account::new(authority.clone())).into(),
        contract_upload_instruction(code_hash, 0),
        Grant::account_permission(contract_deployment_permission(), authority.clone()).into(),
    ];

    for (label, instructions, expected_runtime_checkouts) in [
        ("decorated registration", decorated, 1),
        ("malformed same-name grant", malformed, 1),
        ("reordered prefix", reordered, 2),
    ] {
        let transaction =
            signed_instruction_transaction(chain.clone(), &authority, &keypair, instructions);
        let state = test_state_with_chain(World::new(), chain.clone());
        let mut block = state.block(BlockHeader::new(nonzero!(2_u64), None, None, None, 0, 0));
        assert!(
            !allows_contract_deployment_self_bootstrap(&block.world, &authority, &transaction),
            "{label} must not qualify for the bootstrap exception"
        );

        let executor = bundled_default_user_provided_executor();
        let super::Executor::UserProvided(loaded_executor) = &executor else {
            unreachable!("test constructs a user-provided executor")
        };
        let (runtime_stats_before, _) = loaded_executor.runtime_pool_snapshot();
        let error = {
            let mut state_transaction = block.transaction();
            let mut ivm_cache = IvmCache::new();
            executor
                .execute_transaction(
                    &mut state_transaction,
                    &authority,
                    transaction,
                    &mut ivm_cache,
                )
                .expect_err("noncanonical bootstrap must be rejected")
        };
        let error_debug = format!("{error:?}");
        assert!(
            error_debug.contains("CanRegisterSmartContractCode"),
            "unexpected {label} rejection: {error_debug}"
        );
        let (runtime_stats_after, _) = loaded_executor.runtime_pool_snapshot();
        assert_eq!(
            runtime_stats_after.hits + runtime_stats_after.misses,
            runtime_stats_before.hits + runtime_stats_before.misses + expected_runtime_checkouts,
            "unexpected user-provided runtime dispatch count for {label}"
        );

        assert!(
            block.world.account(&authority).is_err(),
            "rejected {label} must not commit its provisional account"
        );
        assert!(
            block.world.account_permissions.get(&authority).is_none(),
            "rejected {label} must not commit a permission"
        );
        assert!(
            block
                .world
                .contract_code_upload_progress(&authority, &code_hash)
                .is_none(),
            "rejected {label} must not commit upload staging"
        );
    }
}

#[test]
fn user_provided_borrowed_overlay_rejects_deployment_permission_before_runtime_dispatch() {
    let authority = checked_account_id();
    let account = Account::new(authority.clone()).build(&authority);
    let state = state_for_executor_testing(World::with([], [account], []));
    let mut block = state.block(BlockHeader::new(nonzero!(2_u64), None, None, None, 0, 0));
    let mut state_transaction = block.transaction();
    let instruction: InstructionBox =
        Grant::account_permission(contract_deployment_permission(), authority.clone()).into();
    let executor = bundled_default_user_provided_executor();
    let super::Executor::UserProvided(loaded_executor) = &executor else {
        unreachable!("test constructs a user-provided executor")
    };
    let (runtime_stats_before, _) = loaded_executor.runtime_pool_snapshot();

    let error = executor
        .execute_borrowed_overlay_instruction(
            &mut state_transaction,
            &authority,
            &instruction,
            None,
        )
        .expect_err("borrowed overlay permission mutation must be consensus-gated");
    assert!(matches!(error, ValidationFail::NotPermitted(message) if
        message.contains("CanRegisterSmartContractCode")
            && message.contains("genesis block")));
    let (runtime_stats_after, _) = loaded_executor.runtime_pool_snapshot();
    assert_eq!(runtime_stats_after, runtime_stats_before);
    assert!(
        !state_transaction
            .world
            .account_permissions_iter(&authority)
            .expect("account permissions")
            .any(|permission| permission.name() == "CanRegisterSmartContractCode")
    );
}

#[test]
fn initial_executor_denies_preexisting_deployment_self_grant_without_state_change() {
    let keypair = checked_keypair();
    let authority = AccountId::new(keypair.public_key().clone());
    let chain = ChainId::from("contract-deployment-bootstrap-existing");
    let code_hash = Hash::new(b"contract deployment bootstrap existing authority");
    let account = Account::new(authority.clone()).build(&authority);
    let state = test_state_with_chain(World::with([], [account], []), chain.clone());
    let transaction = signed_instruction_transaction(
        chain,
        &authority,
        &keypair,
        contract_deployment_bootstrap_instructions(
            &authority,
            Account::new(authority.clone()),
            contract_deployment_permission(),
            contract_upload_instruction(code_hash, 0),
        ),
    );
    let mut block = state.block(BlockHeader::new(nonzero!(2_u64), None, None, None, 0, 0));
    assert!(!allows_contract_deployment_self_bootstrap(
        &block.world,
        &authority,
        &transaction
    ));
    let mut state_transaction = block.transaction();
    let mut ivm_cache = IvmCache::new();
    assert!(
        !(state_transaction._curr_block.is_genesis() && state_transaction.block_hashes.is_empty()),
        "bootstrap replay must be exercised outside genesis"
    );

    let error = super::Executor::Initial
        .execute_transaction(
            &mut state_transaction,
            &authority,
            transaction,
            &mut ivm_cache,
        )
        .expect_err("an existing authority cannot replay the bootstrap prefix");
    assert!(matches!(error, ValidationFail::NotPermitted(message) if
        message.contains("only allowed inside the genesis block")));
    assert!(
        !state_transaction
            .world
            .account_permissions_iter(&authority)
            .expect("existing account permissions")
            .any(|permission| permission.name() == "CanRegisterSmartContractCode")
    );
    assert!(
        state_transaction
            .world
            .contract_code_upload_progress(&authority, &code_hash)
            .is_none()
    );
}

#[test]
fn initial_executor_denies_deployment_permission_grant_revoke_and_malformed_payload() {
    let authority = checked_account_id();
    let canonical = contract_deployment_permission();
    let account = Account::new(authority.clone()).build(&authority);
    let mut world = World::with([], [account], []);
    world
        .account_permissions
        .insert(authority.clone(), BTreeSet::from([canonical.clone()]));
    let state = state_for_executor_testing(world);
    let mut block = state.block(BlockHeader::new(nonzero!(2_u64), None, None, None, 0, 0));
    let mut state_transaction = block.transaction();
    assert!(
        !(state_transaction._curr_block.is_genesis() && state_transaction.block_hashes.is_empty()),
        "permission parity must be exercised outside genesis"
    );
    let malformed = Permission::new(
        "CanRegisterSmartContractCode".to_owned(),
        Json::from(norito::json!({ "scope": "not-canonical" })),
    );
    let role_id: RoleId = "deployment_bootstrap_role".parse().expect("role id");

    for instruction in [
        Grant::account_permission(canonical.clone(), authority.clone()).into(),
        Grant::account_permission(malformed, authority.clone()).into(),
        Revoke::account_permission(canonical.clone(), authority.clone()).into(),
        Grant::role_permission(canonical.clone(), role_id.clone()).into(),
        Revoke::role_permission(canonical.clone(), role_id.clone()).into(),
        concrete_instruction_box!(
            Grant<Permission, Account>,
            Grant::account_permission(canonical.clone(), authority.clone())
        ),
        concrete_instruction_box!(
            Revoke<Permission, Role>,
            Revoke::role_permission(canonical.clone(), role_id)
        ),
    ] {
        let error = super::Executor::Initial
            .execute_instruction(&mut state_transaction, &authority, instruction)
            .expect_err("deployment permission mutation must remain genesis-only");
        assert!(matches!(error, ValidationFail::NotPermitted(message) if
            message.contains("only allowed inside the genesis block")));
    }

    let stored: BTreeSet<_> = state_transaction
        .world
        .account_permissions_iter(&authority)
        .expect("account permissions")
        .cloned()
        .collect();
    assert_eq!(stored, BTreeSet::from([canonical]));
}

#[test]
fn initial_executor_denies_post_genesis_governed_offline_self_grants() {
    let authority = checked_account_id();
    let account = Account::new(authority.clone()).build(&authority);
    let state = state_for_executor_testing(World::with([], [account], []));
    let mut block = state.block(BlockHeader::new(nonzero!(2_u64), None, None, None, 0, 0));
    let mut state_transaction = block.transaction();

    for name in [
        "CanManageOfflineEscrow",
        "CanActivateKagemushaRecursiveReleaseV4",
        "CanManageOfflineDeviceAttestationPolicy",
    ] {
        let permission = Permission::new(name.to_owned(), Json::new(()));
        let instruction = Grant::account_permission(permission.clone(), authority.clone()).into();
        let error = super::Executor::Initial
            .execute_instruction(&mut state_transaction, &authority, instruction)
            .expect_err("an unprivileged account must not self-grant governed offline power");
        assert!(
            matches!(error, ValidationFail::NotPermitted(_)),
            "unexpected {name} self-grant rejection: {error:?}",
        );
        assert!(
            !state_transaction
                .world
                .account_permissions_iter(&authority)
                .expect("authority permissions")
                .any(|stored| stored == &permission),
            "rejected {name} self-grant must not mutate world state",
        );
    }
}

#[test]
fn initial_executor_genesis_rejects_unclassified_oracle_instruction() {
    let authority = checked_account_id();
    let account = Account::new(authority.clone()).build(&authority);
    let state = state_for_executor_testing(World::with([], [account], []));
    let mut block = state.block(BlockHeader::new(nonzero!(1_u64), None, None, None, 0, 0));
    let mut state_transaction = block.transaction();
    assert!(
        state_transaction._curr_block.is_genesis() && state_transaction.block_hashes.is_empty(),
        "the regression must exercise the authenticated genesis context"
    );

    let instruction = iroha_data_model::isi::oracle::AggregateOracleFeed {
        feed_id: "genesis_oracle".parse().expect("feed id"),
        slot: 0,
        request_hash: Hash::new(b"genesis oracle request"),
        evidence_hashes: Vec::new(),
    }
    .into();
    let error = super::Executor::Initial
        .execute_instruction(&mut state_transaction, &authority, instruction)
        .expect_err("genesis must not bypass the native instruction allowlist");

    assert!(
        matches!(
            error,
            ValidationFail::NotPermitted(ref message)
                if message.contains("does not admit unclassified native instruction")
        ),
        "unexpected genesis oracle rejection: {error:?}"
    );
}

#[test]
fn initial_executor_classifies_verifying_key_bootstrap_as_genesis_only() {
    use iroha_data_model::{
        isi::verifying_keys::{RegisterVerifyingKey, UpdateVerifyingKey},
        proof::{VerifyingKeyId, VerifyingKeyRecord},
        zk::BackendTag,
    };

    let id = VerifyingKeyId::new("halo2/ipa", "genesis_vk");
    let record = VerifyingKeyRecord::new(
        1,
        "genesis-vk-circuit",
        BackendTag::Halo2IpaPasta,
        "pallas",
        [0x11; 32],
        [0x22; 32],
    );
    let instructions: [InstructionBox; 2] = [
        RegisterVerifyingKey {
            id: id.clone(),
            record: record.clone(),
        }
        .into(),
        UpdateVerifyingKey { id, record }.into(),
    ];

    for instruction in &instructions {
        assert!(
            initial_genesis_instruction_is_explicitly_admitted(instruction),
            "{} must be admitted during authenticated genesis",
            instruction.id()
        );
        assert!(
            !initial_native_instruction_is_explicitly_admitted(instruction),
            "{} must remain unavailable through the post-genesis Initial executor",
            instruction.id()
        );
    }
}

#[test]
fn initial_executor_denies_chain_and_foreign_controller_takeover_paths() {
    let attacker = checked_account_id();
    let victim = checked_account_id();
    let world = World::with(
        [],
        [
            Account::new(attacker.clone()).build(&attacker),
            Account::new(victim.clone()).build(&victim),
        ],
        [],
    );
    let state = state_for_executor_testing(world);
    let mut block = state.block(BlockHeader::new(nonzero!(2_u64), None, None, None, 0, 0));
    let mut state_transaction = block.transaction();
    let custom_id: CustomParameterId = "attacker_parameter".parse().expect("parameter id");
    let set_parameter =
        iroha_data_model::isi::SetParameter::new(iroha_data_model::parameter::Parameter::Custom(
            CustomParameter::new(custom_id, Json::new(1_u32)),
        ));
    let upgrade = iroha_data_model::isi::Upgrade::new(data_model_executor::Executor::new(
        IvmBytecode::from_compiled(generate_denied_program("attacker executor")),
    ));
    let foreign_signatory = checked_keypair().public_key().clone();

    let instructions: Vec<InstructionBox> = vec![
        set_parameter.into(),
        upgrade.into(),
        iroha_data_model::isi::AddSignatory::new(victim.clone(), foreign_signatory.clone()).into(),
        iroha_data_model::isi::RemoveSignatory::new(victim.clone(), foreign_signatory).into(),
        iroha_data_model::isi::SetAccountQuorum::new(
            victim.clone(),
            std::num::NonZeroU16::new(1).expect("quorum"),
        )
        .into(),
    ];

    for instruction in instructions {
        let error = super::Executor::Initial
            .execute_instruction(&mut state_transaction, &attacker, instruction)
            .expect_err("an ordinary account must not mutate chain policy or a foreign controller");
        assert!(
            matches!(error, ValidationFail::NotPermitted(_)),
            "{error:?}"
        );
    }

    // Referendum finalization is intentionally permissionless once its
    // authenticated governance records exist. A fabricated identifier must
    // instead fail closed on the missing proposal before any finalization.
    let forced_proposal_id = [0xA5; 32];
    let error = super::Executor::Initial
        .execute_instruction(
            &mut state_transaction,
            &attacker,
            iroha_data_model::isi::governance::FinalizeReferendum {
                referendum_id: hex::encode(forced_proposal_id),
                proposal_id: forced_proposal_id,
            }
            .into(),
        )
        .expect_err("a fabricated referendum must not mutate governance state");
    assert!(
        matches!(
            error,
            ValidationFail::InstructionFailed(
                InstructionExecutionError::InvariantViolation(ref message)
            ) if message.as_ref() == "governance proposal not found"
        ),
        "{error:?}"
    );
    assert!(matches!(
        &*state_transaction.world.executor,
        super::Executor::Initial
    ));
    assert!(state_transaction.world.account(&victim).is_ok());
}

#[test]
#[allow(clippy::too_many_lines)]
fn initial_executor_enforces_capability_roots_for_every_scoped_permission() {
    use iroha_data_model::{
        account::rekey::AccountAliasDomain,
        events::execute_trigger::ExecuteTriggerEventFilter,
        nexus::UniversalAccountId,
        trigger::action::{Action, Repeats},
    };
    use iroha_executor_data_model::permission::account::AccountAliasPermissionScope;

    let legitimate_root = checked_account_id();
    let adjacent_owner = checked_account_id();
    let governed_domain = DomainId::try_new("grant_policy", "universal").expect("governed domain");
    let adjacent_domain =
        DomainId::try_new("adjacent_owner", "universal").expect("adjacent domain");
    let asset_definition = AssetDefinitionId::new(
        governed_domain.clone(),
        "root_asset".parse().expect("asset name"),
    );
    let root_asset = AssetId::new(asset_definition.clone(), legitimate_root.clone());
    // The exact mint permission deliberately names the attacker's balance bucket. Mint
    // authority belongs to the definition owner, never to the bucket account.
    let adjacent_asset = AssetId::new(asset_definition.clone(), adjacent_owner.clone());
    let nft_id = NftId::new(
        governed_domain.clone(),
        "root_nft".parse().expect("NFT name"),
    );
    let trigger_id: TriggerId = "grant_policy_trigger".parse().expect("trigger id");
    // The address deliberately embeds the attacker as its subject. Contract subjects are
    // not registrar authorities and therefore cannot mint invocation permissions.
    let contract = ContractAddress::derive(
        iroha_data_model::account::address::chain_discriminant(),
        &adjacent_owner,
        77,
        DataSpaceId::UNIVERSAL,
    )
    .expect("contract address");
    let dataspace = DataSpaceId::new(7);
    let manifest_root: Permission =
        executor_permission::nexus::CanPublishSpaceDirectoryManifest { dataspace }.into();
    let mut world = World::with_assets(
        [
            Domain::new(governed_domain.clone()).build(&legitimate_root),
            Domain::new(adjacent_domain.clone()).build(&adjacent_owner),
        ],
        [
            Account::new(legitimate_root.clone()).build(&legitimate_root),
            Account::new(adjacent_owner.clone()).build(&adjacent_owner),
        ],
        [AssetDefinition::numeric(asset_definition.clone())
            .with_name("root asset".to_owned())
            .build(&legitimate_root)],
        [],
        [Nft::new(nft_id.clone(), Metadata::default()).build(&legitimate_root)],
    );
    world.account_permissions.insert(
        legitimate_root.clone(),
        BTreeSet::from([
            executor_permission::smart_contract::CanRegisterSmartContractCode.into(),
            executor_permission::settlement::CanManageFxCorridors.into(),
            manifest_root,
            executor_permission::sccp::CanManageSccpGovernance.into(),
        ]),
    );
    let state = state_for_executor_testing(world);
    let mut block = state.block(BlockHeader::new(nonzero!(2_u64), None, None, None, 0, 0));
    let mut state_transaction = block.transaction();
    Register::trigger(Trigger::new(
        trigger_id.clone(),
        Action::new(
            Vec::<InstructionBox>::new(),
            Repeats::Indefinitely,
            legitimate_root.clone(),
            ExecuteTriggerEventFilter::new()
                .for_trigger(trigger_id.clone())
                .under_authority(legitimate_root.clone()),
        ),
    ))
    .execute(&legitimate_root, &mut state_transaction)
    .expect("seed trigger authority");

    let alias_scope = AccountAliasPermissionScope::Domain(governed_domain.clone());
    let program_id = FeeSponsorProgramId::new(
        legitimate_root.clone(),
        "root_program".parse().expect("program name"),
    );
    let policy_id: Name = "root_policy".parse().expect("policy name");
    // `false` means that the permission intentionally has no ownership-derived root and must
    // be bootstrapped once, after which only exact holders may propagate it.
    let cases: Vec<(&str, Permission, bool)> = vec![
        (
            "CanUnregisterDomain",
            executor_permission::domain::CanUnregisterDomain {
                domain: governed_domain.clone(),
            }
            .into(),
            true,
        ),
        (
            "CanModifyDomainMetadata",
            executor_permission::domain::CanModifyDomainMetadata {
                domain: governed_domain.clone(),
            }
            .into(),
            true,
        ),
        (
            "CanRegisterAccount",
            executor_permission::account::CanRegisterAccount {
                domain: governed_domain.clone(),
            }
            .into(),
            true,
        ),
        (
            "CanUnregisterAccount",
            executor_permission::account::CanUnregisterAccount {
                account: legitimate_root.clone(),
            }
            .into(),
            true,
        ),
        (
            "CanModifyAccountMetadata",
            executor_permission::account::CanModifyAccountMetadata {
                account: legitimate_root.clone(),
            }
            .into(),
            true,
        ),
        (
            "CanReplaceAccountController",
            executor_permission::account::CanReplaceAccountController {
                account: legitimate_root.clone(),
            }
            .into(),
            true,
        ),
        (
            "CanResolveAccountAlias",
            executor_permission::account::CanResolveAccountAlias {
                scope: alias_scope.clone(),
            }
            .into(),
            true,
        ),
        (
            "CanDelegateAccountAliasResolution",
            executor_permission::account::CanDelegateAccountAliasResolution {
                scope: alias_scope.clone(),
            }
            .into(),
            true,
        ),
        (
            "CanManageAccountAlias",
            executor_permission::account::CanManageAccountAlias { scope: alias_scope }.into(),
            true,
        ),
        (
            "CanUnregisterAssetDefinition",
            executor_permission::asset_definition::CanUnregisterAssetDefinition {
                asset_definition: asset_definition.clone(),
            }
            .into(),
            true,
        ),
        (
            "CanModifyAssetDefinitionMetadata",
            executor_permission::asset_definition::CanModifyAssetDefinitionMetadata {
                asset_definition: asset_definition.clone(),
            }
            .into(),
            true,
        ),
        (
            "CanMintAssetWithDefinition",
            executor_permission::asset::CanMintAssetWithDefinition {
                asset_definition: asset_definition.clone(),
            }
            .into(),
            true,
        ),
        (
            "CanBurnAssetWithDefinition",
            executor_permission::asset::CanBurnAssetWithDefinition {
                asset_definition: asset_definition.clone(),
            }
            .into(),
            true,
        ),
        (
            "CanTransferAssetWithDefinition",
            executor_permission::asset::CanTransferAssetWithDefinition {
                asset_definition: asset_definition.clone(),
            }
            .into(),
            true,
        ),
        (
            "CanModifyAssetMetadataWithDefinition",
            executor_permission::asset::CanModifyAssetMetadataWithDefinition {
                asset_definition: asset_definition.clone(),
            }
            .into(),
            true,
        ),
        (
            "CanSetAssetTransferAvailability",
            executor_permission::asset::CanSetAssetTransferAvailability {
                account: adjacent_owner.clone(),
                asset_definition: asset_definition.clone(),
            }
            .into(),
            true,
        ),
        (
            "CanSetAssetTransferDailyLimit",
            executor_permission::asset::CanSetAssetTransferDailyLimit {
                asset_definition: asset_definition.clone(),
                account_domain: AccountAliasDomain::new(
                    "retail".parse().expect("account alias domain"),
                ),
                account_dataspace: dataspace,
            }
            .into(),
            true,
        ),
        (
            "CanSetAssetHoldingLimit",
            executor_permission::asset::CanSetAssetHoldingLimit {
                account: adjacent_owner.clone(),
                asset_definition: asset_definition.clone(),
            }
            .into(),
            true,
        ),
        (
            "CanMintAsset",
            executor_permission::asset::CanMintAsset {
                asset: adjacent_asset,
            }
            .into(),
            true,
        ),
        (
            "CanBurnAsset",
            executor_permission::asset::CanBurnAsset {
                asset: root_asset.clone(),
            }
            .into(),
            true,
        ),
        (
            "CanTransferAsset",
            executor_permission::asset::CanTransferAsset {
                asset: root_asset.clone(),
            }
            .into(),
            true,
        ),
        (
            "CanModifyAssetMetadata",
            executor_permission::asset::CanModifyAssetMetadata {
                asset: root_asset.clone(),
            }
            .into(),
            true,
        ),
        (
            "CanRegisterNft",
            executor_permission::nft::CanRegisterNft {
                domain: governed_domain.clone(),
            }
            .into(),
            true,
        ),
        (
            "CanUnregisterNft",
            executor_permission::nft::CanUnregisterNft {
                nft: nft_id.clone(),
            }
            .into(),
            true,
        ),
        (
            "CanTransferNft",
            executor_permission::nft::CanTransferNft {
                nft: nft_id.clone(),
            }
            .into(),
            true,
        ),
        (
            "CanModifyNftMetadata",
            executor_permission::nft::CanModifyNftMetadata {
                nft: nft_id.clone(),
            }
            .into(),
            true,
        ),
        (
            "CanRegisterTrigger",
            executor_permission::trigger::CanRegisterTrigger {
                authority: legitimate_root.clone(),
            }
            .into(),
            true,
        ),
        (
            "CanUnregisterTrigger",
            executor_permission::trigger::CanUnregisterTrigger {
                trigger: trigger_id.clone(),
            }
            .into(),
            true,
        ),
        (
            "CanModifyTrigger",
            executor_permission::trigger::CanModifyTrigger {
                trigger: trigger_id.clone(),
            }
            .into(),
            true,
        ),
        (
            "CanExecuteTrigger",
            executor_permission::trigger::CanExecuteTrigger {
                trigger: trigger_id.clone(),
            }
            .into(),
            true,
        ),
        (
            "CanModifyTriggerMetadata",
            executor_permission::trigger::CanModifyTriggerMetadata {
                trigger: trigger_id,
            }
            .into(),
            true,
        ),
        (
            "CanInvokeContractEntrypoint",
            executor_permission::smart_contract::CanInvokeContractEntrypoint {
                contract,
                entrypoint: "main".to_owned(),
            }
            .into(),
            true,
        ),
        (
            "CanExecuteSettlement",
            executor_permission::settlement::CanExecuteSettlement {
                debited_asset: root_asset,
                settlement_id: "grant_policy_settlement".parse().expect("settlement id"),
                intent_hash: Hash::new(b"grant-policy-settlement"),
            }
            .into(),
            true,
        ),
        (
            "CanSetFxCorridorPolicy",
            executor_permission::settlement::CanSetFxCorridorPolicy {
                policy_id: policy_id.clone(),
            }
            .into(),
            true,
        ),
        (
            "CanSettleFxCorridor",
            executor_permission::settlement::CanSettleFxCorridor { policy_id }.into(),
            true,
        ),
        (
            "CanPublishSpaceDirectoryManifest",
            executor_permission::nexus::CanPublishSpaceDirectoryManifest { dataspace }.into(),
            false,
        ),
        (
            "CanPublishSpaceDirectoryManifestForUaid",
            executor_permission::nexus::CanPublishSpaceDirectoryManifestForUaid {
                dataspace,
                uaid: UniversalAccountId::from_hash(Hash::new(b"grant-policy-uaid")),
            }
            .into(),
            true,
        ),
        (
            "CanPublishSpaceDirectoryManifestForAccountDomain",
            executor_permission::nexus::CanPublishSpaceDirectoryManifestForAccountDomain {
                dataspace,
                // The attacker owns this domain, but only the explicit dataspace-wide parent
                // is a delegation root for this permission.
                domain: adjacent_domain,
            }
            .into(),
            true,
        ),
        (
            "CanManageFeeSponsorProgram",
            executor_permission::nexus::CanManageFeeSponsorProgram {
                sponsor: legitimate_root.clone(),
            }
            .into(),
            true,
        ),
        (
            "CanEnrollFeeSponsorProgram",
            executor_permission::nexus::CanEnrollFeeSponsorProgram {
                program_id: program_id.clone(),
            }
            .into(),
            true,
        ),
        (
            "CanWithdrawFeeSponsorProgram",
            executor_permission::nexus::CanWithdrawFeeSponsorProgram { program_id }.into(),
            true,
        ),
        (
            "CanProposeSccpRouteGovernance",
            executor_permission::sccp::CanProposeSccpRouteGovernance.into(),
            true,
        ),
    ];

    assert_eq!(cases.len(), 42, "update this table for every scoped arm");
    assert_eq!(
        cases
            .iter()
            .map(|(name, _, _)| *name)
            .collect::<BTreeSet<_>>()
            .len(),
        cases.len(),
        "permission cases must be unique",
    );

    for (name, permission, expected_root) in &cases {
        assert_eq!(permission.name(), *name);
        assert_eq!(
            initial_permission_capability_root_authority(
                &state_transaction,
                &legitimate_root,
                permission,
                None,
            )
            .expect("legitimate root lookup"),
            Some(*expected_root),
            "wrong capability root decision for {name}",
        );
        assert!(
            initial_permission_delegation_allowed(
                &state_transaction,
                &legitimate_root,
                permission,
                None,
            )
            .expect("legitimate delegation lookup"),
            "legitimate authority must be able to grant {name}",
        );
        assert_eq!(
            initial_permission_capability_root_authority(
                &state_transaction,
                &adjacent_owner,
                permission,
                None,
            )
            .expect("adjacent-owner root lookup"),
            Some(false),
            "adjacent ownership must not root {name}",
        );
        assert!(
            !initial_permission_delegation_allowed(
                &state_transaction,
                &adjacent_owner,
                permission,
                None,
            )
            .expect("adjacent-owner delegation lookup"),
            "unprivileged authority must not self-grant {name}",
        );
        super::Executor::Initial
            .execute_instruction(
                &mut state_transaction,
                &adjacent_owner,
                Grant::account_permission(permission.clone(), adjacent_owner.clone()).into(),
            )
            .expect_err("adjacent owner must not self-grant a scoped permission");
    }

    for (name, permission, _) in &cases {
        super::Executor::Initial
            .execute_instruction(
                &mut state_transaction,
                &legitimate_root,
                Grant::account_permission(permission.clone(), adjacent_owner.clone()).into(),
            )
            .unwrap_or_else(|error| panic!("legitimate root could not grant {name}: {error}"));
        assert!(
            initial_permission_delegation_allowed(
                &state_transaction,
                &adjacent_owner,
                permission,
                None,
            )
            .expect("exact-holder delegation lookup"),
            "an exact holder must be able to propagate {name}",
        );
        super::Executor::Initial
            .execute_instruction(
                &mut state_transaction,
                &legitimate_root,
                Revoke::account_permission(permission.clone(), adjacent_owner.clone()).into(),
            )
            .unwrap_or_else(|error| panic!("legitimate root could not revoke {name}: {error}"));
    }
}

#[test]
#[allow(clippy::too_many_lines)]
fn initial_executor_authorizes_every_permission_and_role_mutation_path() {
    let attacker = checked_account_id();
    let administrator = checked_account_id();
    let attacker_account = Account::new(attacker.clone()).build(&attacker);
    let administrator_account = Account::new(administrator.clone()).build(&administrator);
    let ordinary_permission: Permission = executor_permission::parameter::CanSetParameters.into();
    let offline_permission: Permission =
        executor_permission::offline::CanManageOfflineEscrow.into();
    let mut world = World::with([], [attacker_account, administrator_account], []);
    world.account_permissions.insert(
        administrator.clone(),
        BTreeSet::from([ordinary_permission.clone(), offline_permission.clone()]),
    );
    let state = state_for_executor_testing(world);
    let mut block = state.block(BlockHeader::new(nonzero!(2_u64), None, None, None, 0, 0));
    let mut state_transaction = block.transaction();

    let ordinary_role: RoleId = "initial_executor_ordinary_role".parse().expect("role id");
    Register::role(
        Role::new(ordinary_role.clone(), administrator.clone())
            .add_permission(ordinary_permission.clone()),
    )
    .execute(&administrator, &mut state_transaction)
    .expect("seed ordinary role fixture");
    let offline_role: RoleId = "initial_executor_offline_role".parse().expect("role id");
    Register::role(
        Role::new(offline_role.clone(), administrator.clone())
            .add_permission(offline_permission.clone()),
    )
    .execute(&administrator, &mut state_transaction)
    .expect("seed governed role fixture");

    let denied = [
        Grant::account_permission(ordinary_permission.clone(), attacker.clone()).into(),
        Revoke::account_permission(ordinary_permission.clone(), administrator.clone()).into(),
        Grant::role_permission(ordinary_permission.clone(), ordinary_role.clone()).into(),
        Revoke::role_permission(ordinary_permission.clone(), ordinary_role.clone()).into(),
        Grant::account_role(ordinary_role.clone(), attacker.clone()).into(),
        Revoke::account_role(ordinary_role.clone(), administrator.clone()).into(),
        Unregister::role(ordinary_role.clone()).into(),
    ];
    for instruction in denied {
        super::Executor::Initial
            .execute_instruction(&mut state_transaction, &attacker, instruction)
            .expect_err("an unprivileged authority must not mutate permissions or roles");
    }
    assert!(
        !state_transaction
            .world
            .account_permissions_iter(&attacker)
            .expect("attacker permissions")
            .any(|permission| permission == &ordinary_permission)
    );
    assert!(!authority_has_role(
        &state_transaction.world,
        &attacker,
        &ordinary_role
    ));

    super::Executor::Initial
        .execute_instruction(
            &mut state_transaction,
            &administrator,
            Grant::account_permission(ordinary_permission.clone(), attacker.clone()).into(),
        )
        .expect("an exact holder may delegate an ordinary exact permission");
    assert!(
        state_transaction
            .world
            .account_permissions_iter(&attacker)
            .expect("attacker permissions")
            .any(|permission| permission == &ordinary_permission)
    );

    for instruction in [
        Grant::account_permission(offline_permission.clone(), attacker.clone()).into(),
        Grant::account_role(offline_role.clone(), attacker.clone()).into(),
    ] {
        super::Executor::Initial
            .execute_instruction(&mut state_transaction, &administrator, instruction)
            .expect_err("genesis-only authority must not be delegated directly or through a role");
    }
    assert!(
        !state_transaction
            .world
            .account_permissions_iter(&attacker)
            .expect("attacker permissions")
            .any(|permission| permission == &offline_permission)
    );
    assert!(!authority_has_role(
        &state_transaction.world,
        &attacker,
        &offline_role
    ));
}

#[test]
fn initial_executor_restricted_reader_cannot_mutate_direct_or_role_grants() {
    let holder = checked_account_id();
    let grant_destination = checked_account_id();
    let revoke_destination = checked_account_id();
    let exact: Permission = executor_permission::query::CanReadRestrictedDataspace {
        dataspace: DataSpaceId::new(10),
    }
    .into();
    let can_manage_roles: Permission = executor_permission::role::CanManageRoles.into();
    let mut world = World::with(
        [],
        [
            Account::new(holder.clone()).build(&holder),
            Account::new(grant_destination.clone()).build(&grant_destination),
            Account::new(revoke_destination.clone()).build(&revoke_destination),
        ],
        [],
    );
    world.account_permissions.insert(
        holder.clone(),
        BTreeSet::from([exact.clone(), can_manage_roles]),
    );
    let state = state_for_executor_testing(world);
    let mut block = state.block(BlockHeader::new(nonzero!(2_u64), None, None, None, 0, 0));
    let mut state_transaction = block.transaction();

    let reader_role: RoleId = "restricted_reader_role".parse().expect("role id");
    Register::role(Role::new(reader_role.clone(), holder.clone()).add_permission(exact.clone()))
        .execute(&holder, &mut state_transaction)
        .expect("seed restricted-reader role fixture");
    Grant::account_role(reader_role.clone(), revoke_destination.clone())
        .execute(&holder, &mut state_transaction)
        .expect("seed revocation membership fixture");

    let empty_role: RoleId = "empty_reader_role".parse().expect("role id");
    Register::role(Role::new(empty_role.clone(), holder.clone()))
        .execute(&holder, &mut state_transaction)
        .expect("seed empty role fixture");

    let attempted_registration: RoleId =
        "attempted_restricted_reader_role".parse().expect("role id");
    let denied = [
        (
            "direct grant",
            Grant::account_permission(exact.clone(), grant_destination.clone()).into(),
        ),
        (
            "direct revoke",
            Revoke::account_permission(exact.clone(), holder.clone()).into(),
        ),
        (
            "role membership grant",
            Grant::account_role(reader_role.clone(), grant_destination.clone()).into(),
        ),
        (
            "role membership revoke",
            Revoke::account_role(reader_role.clone(), revoke_destination.clone()).into(),
        ),
        (
            "role permission grant",
            Grant::role_permission(exact.clone(), empty_role.clone()).into(),
        ),
        (
            "role permission revoke",
            Revoke::role_permission(exact.clone(), reader_role.clone()).into(),
        ),
        (
            "role registration",
            InstructionBox::from(RegisterBox::Role(Register::role(
                Role::new(attempted_registration.clone(), holder.clone())
                    .add_permission(exact.clone()),
            ))),
        ),
    ];

    for (path, instruction) in denied {
        let error = super::Executor::Initial
            .execute_instruction(&mut state_transaction, &holder, instruction)
            .expect_err("restricted-read permission mutations must be genesis-only");
        assert!(matches!(error, ValidationFail::NotPermitted(_)));
        assert!(
            error.to_string().contains("CanReadRestrictedDataspace"),
            "unexpected rejection for {path}: {error}",
        );
    }

    let grant_destination_permissions = state_transaction
        .world
        .account_permissions_iter(&grant_destination)
        .expect("grant destination permissions")
        .cloned()
        .collect::<BTreeSet<_>>();
    assert!(!grant_destination_permissions.contains(&exact));
    assert!(
        state_transaction
            .world
            .account_permissions_iter(&holder)
            .expect("holder permissions")
            .any(|permission| permission == &exact),
        "rejected direct revoke must leave the exact permission in place",
    );
    assert!(!authority_has_role(
        &state_transaction.world,
        &grant_destination,
        &reader_role,
    ));
    assert!(
        authority_has_role(&state_transaction.world, &revoke_destination, &reader_role,),
        "rejected role revoke must leave membership in place",
    );
    assert!(
        !state_transaction
            .world
            .roles()
            .get(&empty_role)
            .expect("empty role")
            .permissions()
            .any(|permission| permission == &exact),
        "rejected role-permission grant must not mutate the role",
    );
    assert!(
        state_transaction
            .world
            .roles()
            .get(&reader_role)
            .expect("reader role")
            .permissions()
            .any(|permission| permission == &exact),
        "rejected role-permission revoke must leave the token in place",
    );
    assert!(
        state_transaction
            .world
            .roles()
            .get(&attempted_registration)
            .is_none(),
        "rejected role registration must not create the role",
    );
}

#[test]
fn lifecycle_runtime_context_rejects_binding_mutations_for_every_executor_path() {
    let subject = checked_account_id();
    let contract_address = ContractAddress::derive(
        iroha_data_model::account::address::chain_discriminant(),
        &subject,
        404,
        DataSpaceId::UNIVERSAL,
    )
    .expect("contract address");
    let instructions = [
        InstructionBox::from(
            iroha_data_model::isi::smart_contract_code::ActivateContractInstance {
                contract_address: contract_address.clone(),
                code_hash: Hash::new(b"executor-lifecycle-activation"),
            },
        ),
        InstructionBox::from(
            iroha_data_model::isi::smart_contract_code::DeactivateContractInstance {
                contract_address: contract_address.clone(),
                reason: Some("executor lifecycle guard".to_owned()),
            },
        ),
        InstructionBox::from(
            iroha_data_model::isi::smart_contract_code::CommitContractDeployment {
                expected_deploy_nonce: 404,
                contract_address: contract_address.clone(),
                code_hash: Hash::new(b"executor-lifecycle-atomic-deployment"),
                contract_alias: "payments::universal".parse().expect("contract alias"),
                lease_expiry_ms: None,
                expected_previous_contract_address: None,
            },
        ),
    ];

    for entrypoint in ["hajimari", "始まり", "kaizen", "改善"] {
        let context = ContractRuntimeExecutionContext {
            contract_address: contract_address.clone(),
            contract_subject: contract_address.subject_id(),
            contract_alias: None,
            entrypoint: entrypoint.to_owned(),
        };
        for instruction in &instructions {
            assert!(matches!(
                ensure_lifecycle_hook_cannot_mutate_contract_binding(Some(&context), instruction,),
                Err(ValidationFail::NotPermitted(_))
            ));
        }
    }

    let ordinary_context = ContractRuntimeExecutionContext {
        contract_address,
        contract_subject: subject,
        contract_alias: None,
        entrypoint: "kotoage".to_owned(),
    };
    for instruction in &instructions {
        ensure_lifecycle_hook_cannot_mutate_contract_binding(Some(&ordinary_context), instruction)
            .expect("ordinary kotoage dispatch is governed by the instruction permission layer");
    }
}

#[test]
fn contract_runtime_permission_boundary_precedes_user_executor_dispatch() {
    let deployer = checked_account_id();
    let destination = checked_account_id();
    let contract_address = ContractAddress::derive(
        iroha_data_model::account::address::chain_discriminant(),
        &deployer,
        505,
        DataSpaceId::UNIVERSAL,
    )
    .expect("contract address");
    let contract_subject = contract_address.subject_id();
    let context = ContractRuntimeExecutionContext {
        contract_subject: contract_subject.clone(),
        contract_address: contract_address.clone(),
        contract_alias: None,
        entrypoint: "main".to_owned(),
    };
    let world = World::with(
        [],
        [
            Account::new(contract_subject.clone()).build(&contract_subject),
            Account::new(destination.clone()).build(&destination),
        ],
        [],
    );
    let state = state_for_executor_testing(world);
    let mut block = state.block(BlockHeader::new(nonzero!(2_u64), None, None, None, 0, 0));
    let mut state_transaction = block.transaction();
    state_transaction.tx_call_hash = Some(Hash::prehashed([0xD8; Hash::LENGTH]));
    let raw = data_model_executor::Executor::new(IvmBytecode::from_compiled(
        generate_denied_program("user executor reached"),
    ));
    let executor = super::Executor::UserProvided(
        super::LoadedExecutor::load(raw).expect("load denying executor"),
    );
    let role_id: RoleId = "contract_forbidden_role".parse().expect("role id");
    let role = Role::new(role_id.clone(), destination.clone())
        .add_permission(executor_permission::parameter::CanSetParameters);
    let register_role = Register::role(role);
    let unregister_role = Unregister::role(role_id.clone());
    let ordinary_permission: Permission = executor_permission::parameter::CanSetParameters.into();
    let boxed_forbidden = vec![
        InstructionBox::from(RegisterBox::Role(register_role.clone())),
        InstructionBox::from(UnregisterBox::Role(unregister_role.clone())),
        Grant::account_role(role_id.clone(), destination.clone()).into(),
        Revoke::account_role(role_id.clone(), destination.clone()).into(),
        Grant::role_permission(ordinary_permission.clone(), role_id.clone()).into(),
        Revoke::role_permission(ordinary_permission.clone(), role_id.clone()).into(),
        Grant::account_permission(ordinary_permission.clone(), destination.clone()).into(),
        Revoke::account_permission(ordinary_permission.clone(), destination.clone()).into(),
    ];
    let concrete_forbidden = vec![
        concrete_instruction_box!(Register<Role>, register_role),
        concrete_instruction_box!(Unregister<Role>, unregister_role),
        concrete_instruction_box!(
            Grant<RoleId, Account>,
            Grant::account_role(role_id.clone(), destination.clone())
        ),
        concrete_instruction_box!(
            Revoke<RoleId, Account>,
            Revoke::account_role(role_id.clone(), destination.clone())
        ),
        concrete_instruction_box!(
            Grant<Permission, Role>,
            Grant::role_permission(ordinary_permission.clone(), role_id.clone())
        ),
        concrete_instruction_box!(
            Revoke<Permission, Role>,
            Revoke::role_permission(ordinary_permission.clone(), role_id.clone())
        ),
        concrete_instruction_box!(
            Grant<Permission, Account>,
            Grant::account_permission(ordinary_permission.clone(), destination.clone())
        ),
        concrete_instruction_box!(
            Revoke<Permission, Account>,
            Revoke::account_permission(ordinary_permission, destination.clone())
        ),
    ];

    for instruction in boxed_forbidden.into_iter().chain(concrete_forbidden) {
        let error = executor
            .execute_instruction_with_contract_runtime_context(
                &mut state_transaction,
                &contract_subject,
                instruction,
                Some(&context),
            )
            .expect_err("the common contract boundary must reject before user executor IVM");
        assert!(
            !error.to_string().contains("user executor reached"),
            "forbidden mutation reached the user executor: {error}",
        );
        assert!(matches!(error, ValidationFail::NotPermitted(_)));
    }

    let borrowed_role_grant: InstructionBox =
        Grant::account_role(role_id, destination.clone()).into();
    let error = executor
        .execute_borrowed_overlay_instruction(
            &mut state_transaction,
            &contract_subject,
            &borrowed_role_grant,
            Some(&context),
        )
        .expect_err("the borrowed path must apply the same common contract boundary");
    assert!(
        !error.to_string().contains("user executor reached"),
        "borrowed role mutation reached the user executor: {error}",
    );

    let exact: Permission = executor_permission::smart_contract::CanInvokeContractEntrypoint {
        contract: contract_address.clone(),
        entrypoint: "main".to_owned(),
    }
    .into();
    let error = executor
        .execute_instruction_with_contract_runtime_context(
            &mut state_transaction,
            &contract_subject,
            Grant::account_permission(exact, destination.clone()).into(),
            Some(&context),
        )
        .expect_err("the denying user executor must receive an exact bound token");
    assert!(
        error.to_string().contains("user executor reached"),
        "an exact bound token should pass the common boundary: {error}",
    );

    let inconsistent_context = ContractRuntimeExecutionContext {
        contract_subject: destination.clone(),
        contract_address: contract_address.clone(),
        contract_alias: None,
        entrypoint: "main".to_owned(),
    };
    let inconsistent_exact: Permission =
        executor_permission::smart_contract::CanInvokeContractEntrypoint {
            contract: contract_address.clone(),
            entrypoint: "main".to_owned(),
        }
        .into();
    let error = executor
        .execute_instruction_with_contract_runtime_context(
            &mut state_transaction,
            &destination,
            Grant::account_permission(inconsistent_exact, destination.clone()).into(),
            Some(&inconsistent_context),
        )
        .expect_err("an inconsistent contract subject/address context must fail closed");
    assert!(
        !error.to_string().contains("user executor reached"),
        "inconsistent contract context reached the user executor: {error}",
    );

    let sibling_address = ContractAddress::derive(
        iroha_data_model::account::address::chain_discriminant(),
        &deployer,
        506,
        DataSpaceId::UNIVERSAL,
    )
    .expect("sibling contract address");
    let sibling: Permission = executor_permission::smart_contract::CanInvokeContractEntrypoint {
        contract: sibling_address,
        entrypoint: "main".to_owned(),
    }
    .into();
    let error = executor
        .execute_instruction_with_contract_runtime_context(
            &mut state_transaction,
            &contract_subject,
            Grant::account_permission(sibling, destination).into(),
            Some(&context),
        )
        .expect_err("a contract may not delegate a sibling contract token");
    assert!(
        !error.to_string().contains("user executor reached"),
        "sibling token reached the user executor: {error}",
    );
}

fn proved_replay_transaction_fixture() -> (State, SignedTransaction, AccountId) {
    let keypair = checked_keypair();
    let authority = AccountId::new(keypair.public_key().clone());
    let state = state_for_executor_testing(World::default());
    let tx = signed_log_transaction(state.chain_id.clone(), &authority, &keypair, "gas fixture");
    (state, tx, authority)
}

fn execute_proved_replay(
    state_transaction: &mut StateTransaction<'_, '_>,
    authority: &AccountId,
    transaction: &SignedTransaction,
    replay: crate::pipeline::overlay::IvmProvedReplay,
    runtime_context: Option<&ContractRuntimeExecutionContext>,
    authorization: Option<&ContractEntrypointAuthorizationSnapshot>,
) -> Result<(), ValidationFail> {
    super::Executor::Initial.execute_metered_instructions(
        state_transaction,
        authority,
        transaction,
        Vec::new(),
        Some(replay),
        runtime_context,
        authorization,
        0,
        [0_u8; Hash::LENGTH],
        transaction.hash(),
        Some(50_000),
        true,
        None,
        None,
        None,
        true,
    )
}

#[test]
fn proved_empty_overlay_accounts_verified_replay_gas() {
    let (state, tx, authority) = proved_replay_transaction_fixture();
    let replay_gas = 40_000;
    let (axt_descriptor, axt_binding) = ivm::axt::AxtDescriptor::builder()
        .dataspace(DataSpaceId::UNIVERSAL)
        .build_with_binding()
        .expect("AXT descriptor");
    let mut completed_axt = ivm::axt::HostAxtState::new(axt_descriptor, axt_binding);
    completed_axt
        .record_proof(
            DataSpaceId::UNIVERSAL,
            Some(ivm::axt::ProofBlob {
                payload: vec![1],
                expiry_slot: None,
            }),
            None,
        )
        .expect("record AXT proof");
    completed_axt
        .validate_commit()
        .expect("completed AXT fixture");
    let replay = crate::pipeline::overlay::IvmProvedReplay {
        queued: Vec::new(),
        completed_axt: vec![completed_axt],
        durable_state_overlay: BTreeMap::new(),
        durable_state_authorizations: BTreeMap::new(),
        access_log: None,
        events_commitment: Hash::new(b"events"),
        gas_used: replay_gas,
        trace_hash: Hash::new(b"trace"),
    };

    let header = BlockHeader::new(nonzero!(1_u64), None, None, None, 0, 0);
    let mut block = state.block(header);
    let mut state_tx = block.transaction();
    execute_proved_replay(&mut state_tx, &authority, &tx, replay, None, None)
        .expect("empty proved overlay should retain replay gas");
    assert_eq!(state_tx.last_tx_gas_used, replay_gas);
    state_tx.apply();
    assert_eq!(
        block.axt_envelopes().len(),
        1,
        "direct proved replay must persist completed AXT envelopes"
    );
    assert_eq!(block.axt_envelopes()[0].binding.as_bytes(), &axt_binding);
}

#[test]
fn proved_replay_applies_durable_state_with_exact_per_path_authorization() {
    let keypair = checked_keypair();
    let authority = AccountId::new(keypair.public_key().clone());
    let domain =
        Domain::new(DomainId::try_new("wonderland", "universal").expect("valid test domain"))
            .build(&authority);
    let account = Account::new(authority.clone()).build(&authority);
    let contract_address = ContractAddress::derive(
        iroha_data_model::account::address::chain_discriminant(),
        &authority,
        405,
        DataSpaceId::UNIVERSAL,
    )
    .expect("contract address");
    let code_hash = Hash::new(b"proved durable-state contract");
    let mut world = World::with([domain], [account], []);
    world
        .contract_instances
        .insert(contract_address.clone(), code_hash);
    let state = state_for_executor_testing(world);
    let tx = signed_log_transaction(
        state.chain_id.clone(),
        &authority,
        &keypair,
        "proved durable fixture",
    );

    let authorization = ContractEntrypointAuthorizationSnapshot::new(
        authority.clone(),
        "write".to_owned(),
        None,
        &code::BoundContractIdentity {
            contract_address: contract_address.clone(),
            contract_alias: None,
            contract_alias_binding: None,
            code_hash,
        },
    );
    let runtime_context = ContractRuntimeExecutionContext {
        contract_subject: contract_address.subject_id(),
        contract_address: contract_address.clone(),
        contract_alias: None,
        entrypoint: "write".to_owned(),
    };
    let digest = hex::encode(Hash::new(contract_address.to_string().as_bytes()).as_ref());
    let marker: StatePath = format!("sc/{digest}/Values/fixture")
        .parse()
        .expect("scoped durable state marker");
    let stored = vec![0xA5];
    let replay = crate::pipeline::overlay::IvmProvedReplay {
        queued: Vec::new(),
        completed_axt: Vec::new(),
        durable_state_overlay: BTreeMap::from([(marker.clone(), Some(stored.clone()))]),
        durable_state_authorizations: BTreeMap::from([(
            marker.clone(),
            Some(authorization.clone()),
        )]),
        access_log: None,
        events_commitment: Hash::new(b"events"),
        gas_used: 0,
        trace_hash: Hash::new(b"trace"),
    };

    let header = BlockHeader::new(nonzero!(1_u64), None, None, None, 0, 0);
    let mut block = state.block(header);
    let mut state_tx = block.transaction();
    execute_proved_replay(
        &mut state_tx,
        &authority,
        &tx,
        replay,
        Some(&runtime_context),
        Some(&authorization),
    )
    .expect("proved replay applies its authorized durable write");
    assert_eq!(
        state_tx.world.smart_contract_state.get(&marker),
        Some(&stored)
    );
    drop(state_tx);
    drop(block);

    let malformed_replay = crate::pipeline::overlay::IvmProvedReplay {
        queued: Vec::new(),
        completed_axt: Vec::new(),
        durable_state_overlay: BTreeMap::from([(marker.clone(), Some(stored))]),
        durable_state_authorizations: BTreeMap::new(),
        access_log: None,
        events_commitment: Hash::new(b"malformed-events"),
        gas_used: 0,
        trace_hash: Hash::new(b"malformed-trace"),
    };
    let header = BlockHeader::new(nonzero!(1_u64), None, None, None, 0, 0);
    let mut malformed_block = state.block(header);
    let mut malformed_tx = malformed_block.transaction();
    let error = execute_proved_replay(
        &mut malformed_tx,
        &authority,
        &tx,
        malformed_replay,
        Some(&runtime_context),
        Some(&authorization),
    )
    .expect_err("post-verification replay metadata must retain an exact authorization map");
    assert!(matches!(
        error,
        ValidationFail::InternalError(message)
            if message.contains("structurally inconsistent")
    ));
    assert!(
        malformed_tx
            .world
            .smart_contract_state
            .get(&marker)
            .is_none(),
        "malformed replay authorization metadata must apply zero durable writes"
    );
    drop(malformed_tx);
    drop(malformed_block);

    let foreign_digest = hex::encode(Hash::new(b"foreign contract namespace").as_ref());
    let foreign_path: StatePath = format!("sc/{foreign_digest}/Values/fixture")
        .parse()
        .expect("foreign scoped durable state marker");
    let foreign_replay = crate::pipeline::overlay::IvmProvedReplay {
        queued: Vec::new(),
        completed_axt: Vec::new(),
        durable_state_overlay: BTreeMap::from([(foreign_path.clone(), Some(vec![0x5A]))]),
        durable_state_authorizations: BTreeMap::from([(
            foreign_path.clone(),
            Some(authorization.clone()),
        )]),
        access_log: None,
        events_commitment: Hash::new(b"foreign-events"),
        gas_used: 0,
        trace_hash: Hash::new(b"foreign-trace"),
    };
    let header = BlockHeader::new(nonzero!(1_u64), None, None, None, 0, 0);
    let mut foreign_block = state.block(header);
    let mut foreign_tx = foreign_block.transaction();
    let error = execute_proved_replay(
        &mut foreign_tx,
        &authority,
        &tx,
        foreign_replay,
        Some(&runtime_context),
        Some(&authorization),
    )
    .expect_err("one contract's snapshot must not authorize another state namespace");
    assert!(matches!(
        error,
        ValidationFail::NotPermitted(message)
            if message.contains("does not belong to its contract authorization snapshot")
    ));
    assert!(
        foreign_tx
            .world
            .smart_contract_state
            .get(&foreign_path)
            .is_none(),
        "a foreign per-path snapshot must apply zero durable writes"
    );
}

#[test]
fn proved_replay_rejects_durable_state_without_root_authorization_before_effects() {
    let (state, tx, authority) = proved_replay_transaction_fixture();
    let marker: StatePath = "proved_replay_forbidden_marker"
        .parse()
        .expect("durable state marker");
    let replay = crate::pipeline::overlay::IvmProvedReplay {
        queued: Vec::new(),
        completed_axt: Vec::new(),
        durable_state_overlay: BTreeMap::from([(marker.clone(), Some(vec![0xA5]))]),
        durable_state_authorizations: BTreeMap::from([(marker.clone(), None)]),
        access_log: None,
        events_commitment: Hash::new(b"events"),
        gas_used: 0,
        trace_hash: Hash::new(b"trace"),
    };

    let header = BlockHeader::new(nonzero!(1_u64), None, None, None, 0, 0);
    let mut block = state.block(header);
    let mut state_tx = block.transaction();
    let error = execute_proved_replay(&mut state_tx, &authority, &tx, replay, None, None)
        .expect_err("proved replay durable state writes require root authorization");

    assert!(matches!(
        error,
        ValidationFail::NotPermitted(message)
            if message.contains("missing its root authorization snapshot")
    ));
    assert!(
        state_tx.world.smart_contract_state.get(&marker).is_none(),
        "rejected proved replay must apply no durable state"
    );
}

fn make_peer_id() -> crate::PeerId {
    let kp = checked_keypair_with_algorithm(Algorithm::BlsNormal);
    crate::PeerId::new(kp.public_key().clone())
}

#[test]
fn checked_keypair_helpers_preserve_requested_algorithm() {
    assert_eq!(checked_keypair().algorithm(), Algorithm::default());
    assert_eq!(
        checked_keypair_with_algorithm(Algorithm::Ed25519).algorithm(),
        Algorithm::Ed25519
    );
    assert_eq!(
        checked_keypair_with_algorithm(Algorithm::BlsNormal).algorithm(),
        Algorithm::BlsNormal
    );
}

fn alice() -> AccountId {
    iroha_test_samples::ALICE_ID.clone()
}
