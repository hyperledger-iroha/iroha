use core::num::{NonZeroU32, NonZeroU64};
use std::{
    collections::{BTreeMap, BTreeSet},
    str::FromStr,
    sync::Arc,
};

use crate::smartcontracts::triggers::set::SetReadOnly;
use iroha_config::parameters::actual::LaneConfig as RuntimeLaneConfig;
use iroha_crypto::{Algorithm, Hash, KeyPair, Signature};
#[allow(unused_imports)]
use iroha_data_model::{
    IntoKeyValue, account as dm_account,
    account::{AccountAddress, AccountId, MultisigMember, MultisigPolicy},
    account::{NewAccount, rekey::AccountAlias},
    asset::{
        ASSET_TRANSFER_CONTROL_METADATA_KEY, Asset, AssetDefinition, AssetDefinitionId, AssetId,
        AssetTransferControlStoreV1, AssetTransferControlWindow, AssetTransferLimit,
    },
    block as dm_block, bridge as dm_bridge,
    bridge::{
        BridgeProof, BridgeProofPayload, BridgeProofRange, BridgeReceipt, BridgeTransparentProof,
        SccpInboundAnchorHighWaterKeyV1, SccpInboundMessageKeyV1, SccpInboundMessageRecordV1,
        SccpLaneIdV1, SccpNativeTrustAnchorV1, SccpOutboundMessageContextV1,
        SccpOutboundMessageIndexKeyV1, SccpOutboundMessageKeyV1,
        SccpOutboundPendingMessageRecordV1, SccpOutboundPendingUsageV1, SccpOutboundProofRecordV1,
    },
    confidential as dm_confidential,
    confidential::ConfidentialStatus,
    consensus::{
        ConsensusKeyId, ConsensusKeyRecord, ConsensusKeyRole, ConsensusKeyStatus, HsmBinding,
    },
    content as dm_content, da as dm_da, events as dm_events,
    events::data::{DataEvent, prelude::BridgeEvent},
    governance as dm_governance, isi as dm_isi,
    isi::asset_transfer_control::{SetAssetTransferBlacklist, SetAssetTransferControl},
    isi::{
        Grant, Revoke, consensus_keys, error::AssetTransferAdmissionError,
        nexus::SetLaneRelayEmergencyValidators, verifying_keys,
    },
    isi::{
        SetParameter,
        bridge::{RecordBridgeReceipt, SubmitBridgeProof},
    },
    metadata::Metadata,
    name, nexus as dm_nexus,
    nexus::{AssetPermissionManifest, ManifestVersion, UniversalAccountId},
    nexus::{
        DataSpaceCatalog, DataSpaceId, DataSpaceMetadata, DomainEndorsement,
        DomainEndorsementPolicy, DomainEndorsementScope, DomainEndorsementSignature, LaneCatalog,
        LaneConfig, LaneId,
    },
    nft::{Nft, NftId},
    oracle as dm_oracle, parameter as dm_parameter,
    parameter::{
        SmartContractParameter,
        system::{SumeragiNposParameters, SumeragiParameter},
    },
    permission::Permission,
    prelude::Parameter,
    privacy::{PRIVACY_RETIRED_PROTOCOL_LABELS_V1, PrivacyProtocolIdV1},
    proof as dm_proof,
    proof::{
        ProofAttachment, ProofBox, ProofId, ProofRecord, ProofStatus, VerifyingKeyBox,
        VerifyingKeyId, VerifyingKeyRecord,
    },
    query as dm_query,
    query::error::FindError,
    repo as dm_repo,
    role::{Role, RoleId},
    runtime as dm_runtime, smart_contract as dm_contract, sns as dm_sns,
    sns::{NameControllerV1, NameRecordV1},
    sorafs as dm_sorafs,
    sorafs::pin_registry,
    validation_fee as dm_validation_fee, zk as dm_zk,
    zk::BackendTag,
    zk::OpenVerifyEnvelope,
};
use iroha_executor_data_model::permission as executor_permission;

const TEST_HALO2_CIRCUIT_ID: &str = crate::zk::IVM_EXECUTION_V1_CIRCUIT_ID;
const TEST_HALO2_CIRCUIT_ALIAS: &str = "halo2/ipa:ivm-execution-v1";
const TEST_HALO2_CIRCUIT_FULL_ID: &str = "halo2/pasta/ipa/ivm-execution-v1";
const TEST_OTHER_HALO2_CIRCUIT_ID: &str = "kaigi-roster-v1";

fn checked_signature(private_key: &iroha_crypto::PrivateKey, payload: &[u8]) -> Signature {
    Signature::try_new(private_key, payload).unwrap()
}

fn checked_keypair() -> KeyPair {
    KeyPair::try_random().unwrap()
}

fn checked_keypair_with_algorithm(algorithm: Algorithm) -> KeyPair {
    KeyPair::try_random_with_algorithm(algorithm).unwrap()
}

fn peer_registration_fixture(
    algorithm: Algorithm,
) -> (KeyPair, PeerId, dm_isi::register::RegisterPeerWithPop) {
    let keypair = checked_keypair_with_algorithm(algorithm);
    let peer = PeerId::new(keypair.public_key().clone());
    let pop = match algorithm {
        Algorithm::BlsNormal => iroha_crypto::bls_normal_pop_prove(keypair.private_key()),
        Algorithm::BlsSmall => iroha_crypto::bls_small_pop_prove(keypair.private_key()),
        other => panic!("{other:?} does not support peer proof-of-possession fixtures"),
    }
    .unwrap();
    let instruction = dm_isi::register::RegisterPeerWithPop::new(peer.clone(), pop);
    (keypair, peer, instruction)
}

fn state_for_testing(world: World) -> State {
    State::new_for_testing(
        world,
        Kura::blank_kura_for_testing(),
        LiveQueryStore::start_test(),
    )
}

fn state_with_default_runtime(world: World) -> State {
    State::new(
        world,
        Kura::blank_kura_for_testing(),
        LiveQueryStore::start_test(),
    )
}

fn test_block_header(height: u64) -> dm_block::BlockHeader {
    dm_block::BlockHeader::new(NonZeroU64::new(height).unwrap(), None, None, None, 0, 0)
}

macro_rules! testing_transaction {
    ($state:ident, $header:ident, $block:ident, $stx:ident) => {
        let $state = state_for_testing(World::default());
        let $header = test_block_header(1);
        let mut $block = $state.block($header);
        let mut $stx = $block.transaction();
    };
}

macro_rules! default_runtime_transaction {
    (@base $state:ident, $block:ident, $state_block:ident, $stx:ident) => {
        let $state = state_with_default_runtime(World::default());
        let $block = new_dummy_block();
        let mut $state_block = $state.block($block.as_ref().header());
        let mut $stx = $state_block.transaction();
    };
    ($state:ident, $block:ident, $state_block:ident, $stx:ident; bootstrap_and_grant_vk) => {
        default_runtime_transaction!(@base $state, $block, $state_block, $stx);
        bootstrap_alice_account(&mut $stx);
        grant_manage_verifying_keys(&mut $stx);
        $stx.apply();
    };
    ($state:ident, $block:ident, $state_block:ident, $stx:ident; bootstrap) => {
        default_runtime_transaction!(@base $state, $block, $state_block, $stx);
        bootstrap_alice_account(&mut $stx);
    };
    ($state:ident, $block:ident, $state_block:ident, $stx:ident) => {
        default_runtime_transaction!(@base $state, $block, $state_block, $stx);
    };
}

fn consensus_parameters_for_test(
    state_block: &mut crate::state::StateBlock<'_>,
    require_hsm: bool,
) -> dm_parameter::system::SumeragiParameters {
    let mut stx = state_block.transaction();
    bootstrap_alice_account(&mut stx);
    grant_manage_consensus_keys(&mut stx);
    if require_hsm {
        stx.world.parameters.get_mut().sumeragi.key_require_hsm = true;
    }
    let params = stx.world.parameters.get().sumeragi.clone();
    stx.apply();
    params
}

macro_rules! emergency_relay_transaction {
    ($state:ident, $block:ident, $state_block:ident, $stx:ident, $authority:ident) => {
        default_runtime_transaction!($state, $block, $state_block, $stx; bootstrap);
        $stx.nexus.enabled = true;
        $stx.nexus.lane_relay_emergency.enabled = true;
        configure_universal_dataspace(&mut $stx);
        let $authority = register_multisig_authority(&mut $stx, 3, 5);
        grant_manage_lane_relay_emergency_permission(&mut $stx, &$authority);
    };
}

macro_rules! active_halo2_verification_fixture {
    (
        $state:ident, $block:ident, $executor:ident, $vk_id:ident, $vk:ident;
        name: $name:expr, key: $key:expr, circuit: $circuit:expr, schema: $schema:expr
    ) => {
        let $state = state_with_default_runtime(World::default());
        let mut $block = $state.block(test_block_header(1));
        let mut setup = $block.transaction();
        bootstrap_alice_account(&mut setup);
        grant_manage_verifying_keys(&mut setup);
        setup.apply();
        let $vk_id = VerifyingKeyId::new("halo2/ipa", $name);
        let $vk = VerifyingKeyBox::new("halo2/ipa".into(), $key);
        let record = active_halo2_vk_record(1, $circuit, $schema, $vk.clone());
        register_verifying_key_for_test($block.transaction(), $vk_id.clone(), record);
    };
}

#[test]
fn validation_fee_activation_delay_enforces_exact_boundary_and_overflow() {
    let enacted_at_height = 40;
    let minimum =
        enacted_at_height + dm_validation_fee::VALIDATION_FEE_POLICY_ACTIVATION_DELAY_BLOCKS;
    assert!(
        super::ensure_validation_fee_policy_activation_delay(
            minimum.saturating_sub(1),
            enacted_at_height,
        )
        .is_err()
    );
    assert_eq!(
        super::ensure_validation_fee_policy_activation_delay(minimum, enacted_at_height).unwrap(),
        minimum
    );
    assert!(
        super::ensure_validation_fee_policy_activation_delay(
            minimum.saturating_add(1),
            enacted_at_height,
        )
        .is_err()
    );
    assert!(
        super::ensure_validation_fee_policy_activation_delay(
            u64::MAX,
            u64::MAX - dm_validation_fee::VALIDATION_FEE_POLICY_ACTIVATION_DELAY_BLOCKS + 1,
        )
        .is_err()
    );
}

#[test]
fn validation_fee_derived_runtime_permission_rejects_preexisting_direct_and_role_holders() {
    use executor_permission::asset::CanTransferAsset;
    use iroha_data_model::permission::Permissions;

    testing_transaction!(state, header, block, stx);
    let asset_definition_id: AssetDefinitionId = "66owaQmAQMuHxPzxUN3bqZ6FJfDa".parse().unwrap();
    let permission: Permission = CanTransferAsset {
        asset: AssetId::new(asset_definition_id, ALICE_ID.clone()),
    }
    .into();

    super::require_absent_validation_fee_runtime_permission(
        &stx,
        &permission,
        "the wrapper SBD asset transfer effect",
    )
    .unwrap();

    stx.world
        .account_permissions
        .insert(BOB_ID.clone(), Permissions::from([permission.clone()]));
    let direct_error = super::require_absent_validation_fee_runtime_permission(
        &stx,
        &permission,
        "the wrapper SBD asset transfer effect",
    )
    .unwrap_err();
    assert!(format!("{direct_error:?}").contains("absent before enactment"));
    stx.world.account_permissions.remove(BOB_ID.clone());

    let role_id: RoleId = "validation_fee_effect_holder".parse().unwrap();
    let role = Role::new(role_id.clone(), ALICE_ID.clone())
        .add_permission(permission.clone())
        .build(&ALICE_ID);
    stx.world.roles.insert(role_id, role);
    let role_error = super::require_absent_validation_fee_runtime_permission(
        &stx,
        &permission,
        "the wrapper SBD asset transfer effect",
    )
    .unwrap_err();
    assert!(format!("{role_error:?}").contains("forbids role ownership"));
    assert!(
        stx.world
            .account_permissions
            .iter()
            .all(|(_, permissions)| !permissions.contains(&permission))
    );
}

#[test]
fn validation_fee_derived_runtime_permissions_roll_back_atomically() {
    use executor_permission::asset::CanTransferAsset;
    use executor_permission::smart_contract::CanInvokeContractEntrypoint;

    testing_transaction!(state, header, block, stx);
    let asset_definition_id: AssetDefinitionId = "66owaQmAQMuHxPzxUN3bqZ6FJfDa".parse().unwrap();
    let effect_permission: Permission = CanTransferAsset {
        asset: AssetId::new(asset_definition_id, ALICE_ID.clone()),
    }
    .into();
    let contract_address: dm_contract::ContractAddress =
        "tairac1qyqqqqqqqqqqqq95fes93ygegsv5enq9mqsz6x4lv4vp9ggff82m7"
            .parse()
            .unwrap();
    let wrapper_permission: Permission = CanInvokeContractEntrypoint {
        contract: contract_address.clone(),
        entrypoint: "autonomous_validation_fee_tick".to_owned(),
    }
    .into();
    let pool_permission: Permission = CanInvokeContractEntrypoint {
        contract: contract_address,
        entrypoint: "swap_exact_in_quote_public".to_owned(),
    }
    .into();
    let permissions = vec![
        (
            wrapper_permission.clone(),
            ALICE_ID.clone(),
            "the wrapper payout selector",
        ),
        (
            pool_permission.clone(),
            ALICE_ID.clone(),
            "the pool swap selector",
        ),
        (
            effect_permission.clone(),
            BOB_ID.clone(),
            "the wrapper SBD asset transfer effect",
        ),
    ];

    let error = super::install_derived_validation_fee_runtime_permissions_with_validation(
        permissions,
        &mut stx,
        |_| {
            Err(InstructionExecutionError::InvariantViolation(
                "forced post-install topology failure".into(),
            ))
        },
    )
    .unwrap_err();
    assert!(format!("{error:?}").contains("forced post-install topology failure"));
    for permission in [wrapper_permission, pool_permission, effect_permission] {
        assert!(
            stx.world
                .account_permissions
                .iter()
                .all(|(_, permissions)| !permissions.contains(&permission))
        );
    }
}

fn fee_sponsor_revision_fixture(
    program_id: dm_nexus::FeeSponsorProgramId,
    asset_definition_id: AssetDefinitionId,
    revision: u64,
) -> dm_nexus::FeeSponsorProgramRevision {
    use dm_nexus::{
        FeeSponsorAssetBudget, FeeSponsorEligibility, FeeSponsorIvmSelector,
        FeeSponsorProgramRevision, FeeSponsorRule, FeeSponsorRuleEffect, FeeSponsorRuleSelector,
    };

    FeeSponsorProgramRevision {
        program_id,
        revision,
        eligibility: FeeSponsorEligibility::EnrolledOnly,
        rules: vec![FeeSponsorRule {
            id: "allow_ivm".parse().unwrap(),
            effect: FeeSponsorRuleEffect::Allow,
            selectors: vec![FeeSponsorRuleSelector::Ivm(FeeSponsorIvmSelector {
                code_hash: Hash::new(b"fee-sponsor-global-scope-test"),
            })],
        }],
        asset_budgets: vec![FeeSponsorAssetBudget {
            asset_definition_id,
            per_transaction: Quantity::from(1_u32),
            per_block: Quantity::from(10_u32),
            per_program_epoch: Quantity::from(100_u32),
            per_beneficiary_epoch: Quantity::from(5_u32),
            reserve_floor: Quantity::zero(),
            epoch_length_blocks: NonZeroU64::new(100).unwrap(),
        }],
    }
}

fn seed_active_fee_sponsor_program(
    stx: &mut StateTransaction<'_, '_>,
    program_id: &dm_nexus::FeeSponsorProgramId,
    asset_definition_id: &AssetDefinitionId,
) {
    use dm_nexus::{FeeSponsorProgram, FeeSponsorProgramLifecycle, FeeSponsorProgramRevisionKey};

    stx.world.fee_sponsor_program_revisions.insert(
        FeeSponsorProgramRevisionKey::new(program_id.clone(), 1),
        fee_sponsor_revision_fixture(program_id.clone(), asset_definition_id.clone(), 1),
    );
    let mut program = FeeSponsorProgram::new(program_id.clone());
    program.lifecycle = FeeSponsorProgramLifecycle::Active;
    program.active_revision = Some(1);
    stx.world
        .fee_sponsor_programs
        .insert(program_id.clone(), program);
}

#[test]
fn fee_sponsor_vault_allocation_requires_program_management_authority() {
    use executor_permission::nexus::CanManageFeeSponsorProgram;
    use iroha_data_model::{
        isi::nexus::RegisterVerifiedFeeSponsorVaultAllocation,
        nexus::{DataSpaceId, FeeSponsorProgramId, ProofBlob},
        permission::Permissions,
    };

    testing_transaction!(state, header, block, stx);
    stx.nexus.enabled = true;

    let asset_definition_id: AssetDefinitionId = "66owaQmAQMuHxPzxUN3bqZ6FJfDa".parse().unwrap();
    let program_id = FeeSponsorProgramId::new(ALICE_ID.clone(), "allocation_auth".parse().unwrap());
    seed_active_fee_sponsor_program(&mut stx, &program_id, &asset_definition_id);

    let error = RegisterVerifiedFeeSponsorVaultAllocation {
        program_id: program_id.clone(),
        program_revision: 1,
        asset_definition_id: asset_definition_id.clone(),
        verified_allocation: Quantity::from(1_u32),
        source_dataspace_id: DataSpaceId::UNIVERSAL,
        source_height: 1,
        source_state_root: Hash::new(b"allocation-auth-source"),
        expires_at_height: 2,
        lease_id: Hash::new(b"allocation-auth-lease"),
        manifest_root: [1; 32],
        proof_blob: ProofBlob {
            payload: vec![1],
            expiry_slot: None,
        },
    }
    .execute(&BOB_ID, &mut stx)
    .unwrap_err();
    assert!(
        error
            .to_string()
            .contains("cannot manage fee sponsor program")
    );

    let mut permissions = Permissions::new();
    permissions.insert(
        CanManageFeeSponsorProgram {
            sponsor: ALICE_ID.clone(),
        }
        .into(),
    );
    stx.world
        .account_permissions
        .insert(BOB_ID.clone(), permissions);
    ensure_fee_sponsor_program_owner(&BOB_ID, &program_id, &stx).unwrap();
}

#[test]
fn fee_sponsor_vault_allocation_rejects_future_source_height() {
    use iroha_data_model::{
        isi::nexus::RegisterVerifiedFeeSponsorVaultAllocation,
        nexus::{DataSpaceId, FeeSponsorProgramId, FeeSponsorVault, FeeSponsorVaultKey, ProofBlob},
    };

    testing_transaction!(state, header, block, stx);
    stx.nexus.enabled = true;

    let asset_definition_id: AssetDefinitionId = "66owaQmAQMuHxPzxUN3bqZ6FJfDa".parse().unwrap();
    stx.world.asset_definitions.insert(
        asset_definition_id.clone(),
        AssetDefinition::numeric(asset_definition_id.clone())
            .with_name("global fee asset".to_owned())
            .with_balance_scope_policy(AssetBalancePolicy::Global)
            .build(&ALICE_ID),
    );
    let program_id = FeeSponsorProgramId::new(ALICE_ID.clone(), "future_source".parse().unwrap());
    seed_active_fee_sponsor_program(&mut stx, &program_id, &asset_definition_id);
    let vault_key = FeeSponsorVaultKey {
        program_id: program_id.clone(),
        asset_definition_id: asset_definition_id.clone(),
    };
    stx.world.fee_sponsor_vaults.insert(
        vault_key.clone(),
        FeeSponsorVault {
            key: vault_key,
            balance: Quantity::from(10_u32),
        },
    );

    let error = RegisterVerifiedFeeSponsorVaultAllocation {
        program_id,
        program_revision: 1,
        asset_definition_id,
        verified_allocation: Quantity::from(10_u32),
        source_dataspace_id: DataSpaceId::UNIVERSAL,
        source_height: 2,
        source_state_root: Hash::new(b"future-source-state"),
        expires_at_height: u64::MAX,
        lease_id: Hash::new(b"future-source-lease"),
        manifest_root: [1; 32],
        proof_blob: ProofBlob {
            payload: vec![1],
            expiry_slot: None,
        },
    }
    .execute(&ALICE_ID, &mut stx)
    .unwrap_err();
    match error {
        InstructionExecutionError::InvalidParameter(InvalidParameterError::SmartContract(
            message,
        )) => assert!(message.contains("invalid source height")),
        other => panic!("unexpected error: {other:?}"),
    }
}

#[test]
fn fee_sponsor_rejects_restricted_assets_at_every_write_boundary() {
    use iroha_data_model::{
        isi::nexus::{
            FundFeeSponsorProgram, RegisterVerifiedFeeSponsorVaultAllocation,
            StageFeeSponsorProgramRevision,
        },
        nexus::{DataSpaceId, FeeSponsorProgramId, FeeSponsorProgramRevisionKey, ProofBlob},
    };

    testing_transaction!(state, header, block, stx);
    stx.nexus.enabled = true;

    let authority = ALICE_ID.clone();
    let asset_definition_id: AssetDefinitionId = "66owaQmAQMuHxPzxUN3bqZ6FJfDa".parse().unwrap();
    let definition = AssetDefinition::numeric(asset_definition_id.clone())
        .with_name("restricted fee asset".to_owned())
        .with_balance_scope_policy(AssetBalancePolicy::DataspaceRestricted)
        .build(&authority);
    stx.world
        .asset_definitions
        .insert(asset_definition_id.clone(), definition);

    let program_id =
        FeeSponsorProgramId::new(authority.clone(), "restricted_asset".parse().unwrap());
    seed_active_fee_sponsor_program(&mut stx, &program_id, &asset_definition_id);

    let stage_error = StageFeeSponsorProgramRevision {
        revision: fee_sponsor_revision_fixture(program_id.clone(), asset_definition_id.clone(), 2),
    }
    .execute(&authority, &mut stx)
    .unwrap_err();
    let is_restricted_asset_error = |error: &Error| {
        matches!(
            error,
            Error::InvalidParameter(InvalidParameterError::SmartContract(message))
                if message.contains("requires global-balance")
        )
    };
    assert!(is_restricted_asset_error(&stage_error));
    assert!(
        stx.world
            .fee_sponsor_program_revisions
            .get(&FeeSponsorProgramRevisionKey::new(program_id.clone(), 2))
            .is_none()
    );

    let fund_error = FundFeeSponsorProgram {
        program_id: program_id.clone(),
        asset_definition_id: asset_definition_id.clone(),
        amount: Quantity::from(1_u32),
    }
    .execute(&authority, &mut stx)
    .unwrap_err();
    assert!(is_restricted_asset_error(&fund_error));

    let allocation_error = RegisterVerifiedFeeSponsorVaultAllocation {
        program_id,
        program_revision: 1,
        asset_definition_id,
        verified_allocation: Quantity::from(1_u32),
        source_dataspace_id: DataSpaceId::new(1),
        source_height: 1,
        source_state_root: Hash::new(b"source-state-root"),
        expires_at_height: 10,
        lease_id: Hash::new(b"restricted-fee-asset-lease"),
        manifest_root: [1; 32],
        proof_blob: ProofBlob {
            payload: vec![1],
            expiry_slot: None,
        },
    }
    .execute(&authority, &mut stx)
    .unwrap_err();
    assert!(is_restricted_asset_error(&allocation_error));
}

#[test]
fn set_parameter_rejects_malformed_governed_gas_rates_but_accepts_zero_rate() {
    use dm_parameter::{CustomParameter, CustomParameterId};

    testing_transaction!(state, header, block, stx);
    let parameter_id = CustomParameterId("ivm_gas_units_per_gas".parse().unwrap());

    let invalid_payloads = [
        (
            "invalid twap",
            Json::from(norito::json!([{
                "asset": "66owaQmAQMuHxPzxUN3bqZ6FJfDa",
                "units_per_gas": 1,
                "twap_local_per_xor": "not-a-number",
                "liquidity_profile": "tier1",
                "volatility_class": "stable"
            }])),
            "invalid ivm_gas_units_per_gas twap",
        ),
        (
            "noncanonical asset",
            Json::from(norito::json!([{
                "asset": " 66owaQmAQMuHxPzxUN3bqZ6FJfDa ",
                "units_per_gas": 1,
                "twap_local_per_xor": "1",
                "liquidity_profile": "tier1",
                "volatility_class": "stable"
            }])),
            "not a canonical asset definition address",
        ),
        (
            "duplicate asset",
            Json::from(norito::json!([
                {
                    "asset": "66owaQmAQMuHxPzxUN3bqZ6FJfDa",
                    "units_per_gas": 1,
                    "twap_local_per_xor": "1",
                    "liquidity_profile": "tier1",
                    "volatility_class": "stable"
                },
                {
                    "asset": "66owaQmAQMuHxPzxUN3bqZ6FJfDa",
                    "units_per_gas": 2,
                    "twap_local_per_xor": "1",
                    "liquidity_profile": "tier2",
                    "volatility_class": "elevated"
                }
            ])),
            "duplicate asset",
        ),
    ];

    for (label, payload, expected) in invalid_payloads {
        let error = SetParameter::new(Parameter::Custom(CustomParameter::new(
            parameter_id.clone(),
            payload,
        )))
        .execute(&ALICE_ID, &mut stx)
        .expect_err(label);
        assert!(matches!(
            &error,
            Error::InvalidParameter(InvalidParameterError::SmartContract(message))
                if message.contains(expected)
        ));
        assert!(
            stx.world
                .parameters
                .get()
                .custom()
                .get(&parameter_id)
                .is_none()
        );
    }

    let zero_rate = CustomParameter::new(
        parameter_id.clone(),
        Json::from(norito::json!([{
            "asset": "66owaQmAQMuHxPzxUN3bqZ6FJfDa",
            "units_per_gas": 0,
            "twap_local_per_xor": "1",
            "liquidity_profile": "tier1",
            "volatility_class": "stable"
        }])),
    );
    SetParameter::new(Parameter::Custom(zero_rate.clone()))
        .execute(&ALICE_ID, &mut stx)
        .unwrap();
    assert_eq!(
        stx.world.parameters.get().custom().get(&parameter_id),
        Some(&zero_rate)
    );
}

fn fee_sponsor_relay_allocation_fixture(
    program_id: dm_nexus::FeeSponsorProgramId,
    asset_definition_id: AssetDefinitionId,
    allocation: Quantity,
    dataspace_id: DataSpaceId,
    lease_id: Hash,
    expires_at_height: u64,
) -> VerifiedFeeSponsorVaultAllocation {
    VerifiedFeeSponsorVaultAllocation::new(
        program_id,
        1,
        asset_definition_id,
        allocation,
        dataspace_id,
        1,
        Hash::new(b"fee-sponsor-source-state"),
        expires_at_height,
        lease_id,
        Hash::new(b"fee-sponsor-proof-payload"),
        *Hash::new(b"fee-sponsor-statement").as_ref(),
        Hash::new(b"fee-sponsor-proof"),
        1,
        *Hash::new(b"fee-sponsor-manifest").as_ref(),
        dm_nexus::AxtFastpqBinding {
            parameter: "fastpq-lane-balanced".to_owned(),
            source_dsid: dataspace_id.as_u64(),
            source_dataspace: format!("dataspace-{}", dataspace_id.as_u64()),
            source_receipt_id: "fee-sponsor-allocation".to_owned(),
            source_tx_commitment: "aa".repeat(32),
            claim_type: "authorization".to_owned(),
            claim_digest: "bb".repeat(32),
            witness_commitment: "cc".repeat(32),
            policy_commitment: "dd".repeat(32),
            verified_effect_type: "fee_sponsor_vault_allocation".to_owned(),
            corridor: "fee-sponsor".to_owned(),
            verifier_id: "fastpq".to_owned(),
            verifier_version: "v1".to_owned(),
            target_dsids: vec![DataSpaceId::UNIVERSAL.as_u64()],
            effect_binding: None,
        },
    )
}

fn insert_fee_sponsor_relay_allocation(
    world: &mut World,
    record: &VerifiedFeeSponsorVaultAllocation,
) {
    let key: StatePath = VerifiedFeeSponsorVaultAllocation::state_key_for(
        &record.program_id,
        &record.asset_definition_id,
        &record.lease_id,
    )
    .parse()
    .unwrap();
    let json = Json::try_new(record.clone()).unwrap();
    world
        .smart_contract_state
        .insert(key, norito::to_bytes(&json).unwrap());
}

#[test]
fn fee_sponsor_relay_allocation_allows_only_one_live_lease_per_route() {
    let program_id = dm_nexus::FeeSponsorProgramId::new(
        AccountId::new(checked_keypair().public_key().clone()),
        "relay-route".parse().unwrap(),
    );
    let asset_definition_id: AssetDefinitionId = "66owaQmAQMuHxPzxUN3bqZ6FJfDa".parse().unwrap();
    let existing = fee_sponsor_relay_allocation_fixture(
        program_id.clone(),
        asset_definition_id.clone(),
        Quantity::from(5_u32),
        DataSpaceId::new(1),
        Hash::new(b"fee-sponsor-existing-route"),
        10,
    );
    let candidate = fee_sponsor_relay_allocation_fixture(
        program_id.clone(),
        asset_definition_id.clone(),
        Quantity::from(5_u32),
        DataSpaceId::new(1),
        Hash::new(b"fee-sponsor-conflicting-route"),
        12,
    );
    assert!(fee_sponsor_vault_allocation_conflicts_on_live_route(
        &existing, &candidate, 5
    ));
    assert!(!fee_sponsor_vault_allocation_conflicts_on_live_route(
        &existing, &candidate, 11
    ));
    assert!(!fee_sponsor_vault_allocation_conflicts_on_live_route(
        &existing, &existing, 5
    ));

    let other_route = fee_sponsor_relay_allocation_fixture(
        program_id,
        asset_definition_id,
        Quantity::from(5_u32),
        DataSpaceId::new(2),
        Hash::new(b"fee-sponsor-other-route"),
        12,
    );
    assert!(!fee_sponsor_vault_allocation_conflicts_on_live_route(
        &existing,
        &other_route,
        5
    ));
}

#[test]
fn fee_sponsor_relay_locks_partition_one_vault_without_overlap() {
    let program_id = dm_nexus::FeeSponsorProgramId::new(
        AccountId::new(checked_keypair().public_key().clone()),
        "relay-lock".parse().unwrap(),
    );
    let asset_definition_id: AssetDefinitionId = "66owaQmAQMuHxPzxUN3bqZ6FJfDa".parse().unwrap();
    let first_lease = Hash::new(b"fee-sponsor-first-dataspace");
    let second_lease = Hash::new(b"fee-sponsor-second-dataspace");
    let mut world = World::default();
    for record in [
        fee_sponsor_relay_allocation_fixture(
            program_id.clone(),
            asset_definition_id.clone(),
            Quantity::from(6_u32),
            DataSpaceId::new(1),
            first_lease,
            10,
        ),
        fee_sponsor_relay_allocation_fixture(
            program_id.clone(),
            asset_definition_id.clone(),
            Quantity::from(4_u32),
            DataSpaceId::new(2),
            second_lease,
            10,
        ),
    ] {
        insert_fee_sponsor_relay_allocation(&mut world, &record);
    }
    let usage_key: StatePath = VerifiedFeeSponsorVaultAllocation::usage_state_key_for(&first_lease)
        .parse()
        .unwrap();
    world
        .smart_contract_state
        .insert(usage_key, norito::to_bytes(&Quantity::from(2_u32)).unwrap());
    let world = world.block();

    assert_eq!(
        locked_fee_sponsor_vault_capacity(&world, &program_id, &asset_definition_id, 5,).unwrap(),
        Quantity::from(8_u32)
    );
    assert_eq!(
        locked_fee_sponsor_vault_capacity(&world, &program_id, &asset_definition_id, 11,).unwrap(),
        Quantity::zero()
    );
}

#[test]
fn fee_sponsor_close_detects_unsettled_relay_usage() {
    let program_id = dm_nexus::FeeSponsorProgramId::new(
        AccountId::new(checked_keypair().public_key().clone()),
        "relay-close".parse().unwrap(),
    );
    let asset_definition_id: AssetDefinitionId = "66owaQmAQMuHxPzxUN3bqZ6FJfDa".parse().unwrap();
    let lease_id = Hash::new(b"fee-sponsor-unsettled-lease");
    let record = fee_sponsor_relay_allocation_fixture(
        program_id.clone(),
        asset_definition_id,
        Quantity::from(5_u32),
        DataSpaceId::new(1),
        lease_id,
        10,
    );
    let mut world = World::default();
    insert_fee_sponsor_relay_allocation(&mut world, &record);
    for (settled, amount) in [(false, 3_u32), (true, 2_u32)] {
        let key: StatePath = if settled {
            VerifiedFeeSponsorVaultAllocation::settled_usage_state_key_for(&lease_id)
        } else {
            VerifiedFeeSponsorVaultAllocation::usage_state_key_for(&lease_id)
        }
        .parse()
        .unwrap();
        world
            .smart_contract_state
            .insert(key, norito::to_bytes(&Quantity::from(amount)).unwrap());
    }
    let world = world.block();

    assert!(fee_sponsor_program_has_unsettled_relay_usage(&world, &program_id).unwrap());
}

fn canonical_test_sccp_payload_bytes(payload: &iroha_sccp::SccpPayloadV1) -> Vec<u8> {
    iroha_sccp::canonical_sccp_payload_bytes(payload).unwrap()
}

fn commit_sccp_outbound_for_replay(
    state: &State,
    instruction: &dm_isi::bridge::RecordSccpMessage,
    call_hash_seed: u8,
) {
    let mut block = state.block(test_block_header(1));
    let mut stx = block.transaction();
    enable_sccp_recording_for_test(&mut stx, LaneId::SINGLE);
    seed_sccp_test_tx_call_hash(&mut stx, call_hash_seed);
    instruction.clone().execute(&ALICE_ID, &mut stx).unwrap();
    stx.apply();
    block.commit().unwrap();
}

fn reject_sccp_outbound_replay(
    state: &State,
    instruction: dm_isi::bridge::RecordSccpMessage,
    call_hash_seed: u8,
) -> InstructionExecutionError {
    let mut block = state.block(test_block_header(2));
    let mut stx = block.transaction();
    configure_active_test_lanes(&mut stx, &[LaneId::SINGLE, LaneId::new(7)]);
    enable_sccp_recording_for_test(&mut stx, LaneId::new(7));
    seed_sccp_test_tx_call_hash(&mut stx, call_hash_seed);
    instruction.execute(&ALICE_ID, &mut stx).unwrap_err()
}

fn grant_contract_lifecycle_authority(
    state_transaction: &mut StateTransaction<'_, '_>,
    account: &AccountId,
) {
    let permission: Permission =
        executor_permission::smart_contract::CanRegisterSmartContractCode.into();
    Grant::account_permission(permission, account.clone())
        .execute(account, state_transaction)
        .unwrap();
}

fn protect_governance_namespace(stx: &mut StateTransaction<'_, '_>, namespace: &str) {
    let parameter = dm_parameter::custom::CustomParameter::new(
        dm_parameter::custom::CustomParameterId("gov_protected_namespaces".parse().unwrap()),
        Json::new(vec![namespace.to_owned()]),
    );
    stx.world
        .parameters
        .get_mut()
        .set_parameter(Parameter::Custom(parameter));
}

fn assert_contract_lifecycle_permission_denied(result: Result<(), InstructionExecutionError>) {
    assert!(
        result
            .unwrap_err()
            .to_string()
            .contains("CanRegisterSmartContractCode")
    );
}

const SMALL_ORDER_ED25519_R: [u8; 32] = [
    1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
];

const NONCANONICAL_ED25519_R: [u8; 32] = [
    0xee, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff,
    0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0x7f,
];

fn signature_with_malformed_ed25519_r(
    signature: &Signature,
    replacement_r: &[u8; 32],
) -> Signature {
    let mut payload = signature.payload().to_vec();
    payload[..replacement_r.len()].copy_from_slice(replacement_r);
    Signature::from_bytes(&payload)
}

#[test]
fn verify_signature_for_signer_rejects_malformed_ed25519_signature_r() {
    let key_pair = checked_keypair_with_algorithm(Algorithm::Ed25519);
    let payload = b"world-isi-ed25519-signature-admission";
    let signature = checked_signature(key_pair.private_key(), payload);

    for (label, replacement_r) in [
        ("small-order", SMALL_ORDER_ED25519_R),
        ("noncanonical", NONCANONICAL_ED25519_R),
    ] {
        let malformed_signature = signature_with_malformed_ed25519_r(&signature, &replacement_r);

        assert!(
            verify_signature_for_signer(&malformed_signature, key_pair.public_key(), payload)
                .is_err(),
            "{label} Ed25519 signature R must be rejected"
        );
    }
}

#[test]
fn verify_signature_for_signer_rejects_malformed_mldsa_signature_lengths() {
    let key_pair = checked_keypair_with_algorithm(Algorithm::MlDsa);
    let payload = b"world-isi-mldsa-signature-admission";
    let signature = checked_signature(key_pair.private_key(), payload);
    verify_signature_for_signer(&signature, key_pair.public_key(), payload).unwrap();
    let valid_signature = signature.payload().to_vec();

    for (label, replacement_signature) in [
        (
            "short",
            valid_signature[..valid_signature.len() - 1].to_vec(),
        ),
        ("overlong", {
            let mut payload = valid_signature.clone();
            payload.push(0x67);
            payload
        }),
    ] {
        let malformed_signature = Signature::from_bytes(&replacement_signature);

        assert_eq!(
            verify_signature_for_signer(&malformed_signature, key_pair.public_key(), payload)
                .unwrap_err(),
            iroha_crypto::Error::BadSignature,
            "{label} ML-DSA signature length must be rejected"
        );
    }
}

fn bridge_proof_fixture(seed: u8) -> BridgeProof {
    BridgeProof {
        range: BridgeProofRange {
            start_height: 7 + u64::from(seed),
            end_height: 7 + u64::from(seed),
        },
        payload: BridgeProofPayload::TransparentZk(BridgeTransparentProof {
            verifier_manifest_hash: [0xA0 | (seed & 0x0F); 32],
            proof: ProofBox::new(
                format!("halo2/mock/{seed}").into(),
                vec![0xDE, 0xAD, 0xBE, seed],
            ),
            recursion_depth: Some(2),
        }),
    }
}

fn bridge_proof_hash_for_test(proof: &BridgeProof) -> [u8; 32] {
    let encoded = encode_bridge_proof_identity(proof).unwrap();
    hash_bridge_proof(&proof.backend_label(), &encoded)
}

fn verified_bridge_proof_record(
    id: ProofId,
    proof: BridgeProof,
    commitment: [u8; 32],
    size_bytes: u32,
    verified_at_height: u64,
) -> ProofRecord {
    ProofRecord {
        id,
        vk_ref: None,
        vk_commitment: None,
        status: ProofStatus::Verified,
        verified_at_height: Some(verified_at_height),
        bridge: Some(dm_bridge::BridgeProofRecord {
            proof,
            commitment,
            size_bytes,
        }),
    }
}

#[test]
fn bridge_proof_identity_encoding_ignores_ambient_norito_layout() {
    let proof = bridge_proof_fixture(4);
    let canonical = encode_bridge_proof_identity(&proof).unwrap();
    let canonical_hash = hash_bridge_proof(&proof.backend_label(), &canonical);
    let alternate_flags =
        norito::core::default_encode_flags() ^ norito::core::header_flags::COMPACT_LEN;
    let alternate = {
        let _alternate = norito::core::DecodeFlagsGuard::enter(alternate_flags);
        norito::to_bytes(&proof).unwrap()
    };
    assert_ne!(
        alternate, canonical,
        "fixture must exercise a distinct advertised Norito layout"
    );

    let (ambient_encoded, ambient_hash) = {
        let _ambient = norito::core::DecodeFlagsGuard::enter(alternate_flags);
        let encoded = encode_bridge_proof_identity(&proof).unwrap();
        let hash = hash_bridge_proof(&proof.backend_label(), &encoded);
        (encoded, hash)
    };
    assert_eq!(ambient_encoded, canonical);
    assert_eq!(ambient_hash, canonical_hash);
}

#[test]
fn solana_native_verifier_work_reserves_bytes_and_pairing() {
    let encoded_envelope_len = 1_337;
    assert_eq!(
        sccp_solana_native_verifier_work(encoded_envelope_len).unwrap(),
        crate::state::SccpVerifierWorkV1 {
            native_header_bytes: u64::try_from(encoded_envelope_len).unwrap(),
            bn254_pairing_checks: 1,
            ..crate::state::SccpVerifierWorkV1::default()
        }
    );
}

fn test_active_eth_registry() -> crate::state::SccpOnChainRegistryV1 {
    let (_, source_identity, trust_anchor) =
        iroha_sccp::sccp_native_ethereum_inbound_test_fixture_v1();
    test_active_eth_registry_for(source_identity, trust_anchor)
}

fn test_active_eth_registry_for(
    source_identity: dm_bridge::SccpSourceIdentityV1,
    trust_anchor: SccpNativeTrustAnchorV1,
) -> crate::state::SccpOnChainRegistryV1 {
    let route = iroha_sccp::sccp_exact_evm_governed_route_test_fixture_v1(
        dm_bridge::SccpNetworkV1::EthereumMainnet,
        dm_bridge::SccpRouteActivationV1::Bidirectional,
    );
    assert_eq!(route.source_identity, source_identity);
    route.validate_with_anchor(Some(trust_anchor)).unwrap();
    crate::state::SccpOnChainRegistryV1 {
        version: 1,
        lanes: vec![dm_bridge::SccpGovernedLaneV1 {
            lane_id: route.lane_id,
            native_trust_anchors: vec![trust_anchor],
            current_native_trust_anchor_hash: Some(trust_anchor.anchor_hash),
            routes: vec![route],
        }],
    }
}

#[test]
fn old_sccp_destination_exempts_age_window_but_not_exact_finality_range() {
    let finality_height = 7;
    let mut proof = BridgeProof {
        range: BridgeProofRange {
            start_height: finality_height,
            end_height: finality_height,
        },
        payload: BridgeProofPayload::SccpDestination(dm_bridge::BridgeSccpDestinationProofV1 {
            backend: dm_bridge::BridgeSccpDestinationProofBackendV1::EvmGroth16Bn254,
            route_configuration_hash: [0x92; 32],
            encoded_artifact: vec![0x93],
        }),
    };

    validate_bridge_proof_height_window(&proof, 100_000, 16, 4).unwrap();
    validate_sccp_bridge_proof_range(&proof, finality_height).unwrap();

    proof.range.end_height = finality_height + 1;
    validate_bridge_proof_height_window(&proof, 100_000, 16, 4).unwrap();
    let error = validate_sccp_bridge_proof_range(&proof, finality_height).unwrap_err();
    assert!(format!("{error:?}").contains("range must match finality height"));

    let generic = bridge_proof_fixture(0);
    assert!(validate_bridge_proof_height_window(&generic, 100_000, 16, 4).is_err());
    let (native, _, _) = native_ethereum_bridge_proof_for_test();
    validate_bridge_proof_height_window(&native, 100_000, 16, 4).unwrap();
}

fn native_ethereum_bridge_proof_for_test() -> (
    BridgeProof,
    iroha_sccp::ValidatedSccpNativeInboundMessageV1,
    Arc<ValidatedSccpRegistryV1>,
) {
    let (native, source_identity, trust_anchor) =
        iroha_sccp::sccp_native_ethereum_inbound_test_fixture_v1();
    wrap_native_ethereum_bridge_proof_for_test(native, source_identity, trust_anchor)
}

fn native_ethereum_bridge_proof_for_payload_for_test(
    payload: iroha_sccp::SccpPayloadV1,
) -> (
    BridgeProof,
    iroha_sccp::ValidatedSccpNativeInboundMessageV1,
    Arc<ValidatedSccpRegistryV1>,
) {
    let (native, source_identity, trust_anchor) =
        iroha_sccp::sccp_native_ethereum_inbound_test_fixture_for_payload_v1(payload).unwrap();
    wrap_native_ethereum_bridge_proof_for_test(native, source_identity, trust_anchor)
}

fn wrap_native_ethereum_bridge_proof_for_test(
    native: iroha_sccp::SccpNativeInboundMessageProofV1,
    source_identity: dm_bridge::SccpSourceIdentityV1,
    trust_anchor: SccpNativeTrustAnchorV1,
) -> (
    BridgeProof,
    iroha_sccp::ValidatedSccpNativeInboundMessageV1,
    Arc<ValidatedSccpRegistryV1>,
) {
    let validated = iroha_sccp::verify_sccp_native_inbound_message_proof_v1(
        &native,
        &source_identity,
        trust_anchor,
    )
    .unwrap();
    let backend = native.source.proof.backend();
    let encoded = iroha_sccp::encode_sccp_native_inbound_message_proof_v1(&native).unwrap();
    let route_configuration_hash = iroha_sccp::sccp_exact_evm_governed_route_test_fixture_v1(
        dm_bridge::SccpNetworkV1::EthereumMainnet,
        dm_bridge::SccpRouteActivationV1::Bidirectional,
    )
    .route_configuration_hash()
    .unwrap();
    let proof = BridgeProof {
        range: BridgeProofRange {
            start_height: validated.source_finality.height,
            end_height: validated.source_finality.height,
        },
        payload: BridgeProofPayload::NativeProtocol(dm_bridge::BridgeNativeProtocolProofV1 {
            backend,
            route_configuration_hash,
            encoded_envelope: encoded,
        }),
    };

    let registry = test_active_eth_registry_for(source_identity.clone(), trust_anchor);
    let lane = registry
        .lanes
        .iter()
        .find(|lane| lane.lane_id == native.source.lane)
        .unwrap();
    assert_eq!(lane.current_native_trust_anchor(), Some(trust_anchor));
    assert_eq!(lane.routes[0].source_identity, source_identity);
    let registry = ValidatedSccpRegistryV1::try_from_wire(registry).unwrap();
    (proof, validated, registry)
}

fn replace_native_proof_trust_anchor_for_test(
    mut proof: BridgeProof,
    trust_anchor: SccpNativeTrustAnchorV1,
) -> BridgeProof {
    let BridgeProofPayload::NativeProtocol(container) = &mut proof.payload else {
        panic!("native test proof has the protocol-native payload variant")
    };
    let mut decoded =
        iroha_sccp::decode_sccp_native_inbound_message_proof_v1(&container.encoded_envelope)
            .unwrap();
    decoded.source.trust_anchor = trust_anchor;
    let iroha_sccp::SccpNativeSourceProofV1::EthereumBeacon(ethereum) = &mut decoded.source.proof
    else {
        panic!("native Ethereum fixture carries an Ethereum source proof")
    };
    ethereum.trusted_anchor_hash = trust_anchor.anchor_hash;
    container.encoded_envelope =
        iroha_sccp::encode_sccp_native_inbound_message_proof_v1(&decoded).unwrap();
    proof
}

fn retire_native_registry_route_for_test(
    registry: &ValidatedSccpRegistryV1,
    cutoff: dm_bridge::SccpInboundFinalityCutoffV1,
) -> Arc<ValidatedSccpRegistryV1> {
    let mut wire = registry.registry().clone();
    let route = wire
        .lanes
        .first_mut()
        .and_then(|lane| lane.routes.first_mut())
        .unwrap();
    route.activation = dm_bridge::SccpRouteActivationV1::Retired;
    route.inbound_finality_cutoff = Some(cutoff);
    ValidatedSccpRegistryV1::try_from_wire(wire).unwrap()
}

fn rotate_native_registry_for_test(
    registry: &ValidatedSccpRegistryV1,
    next: SccpNativeTrustAnchorV1,
) -> Arc<ValidatedSccpRegistryV1> {
    let mut wire = registry.registry().clone();
    let lane = wire.lanes.first_mut().unwrap();
    lane.native_trust_anchors.push(next);
    lane.current_native_trust_anchor_hash = Some(next.anchor_hash);
    ValidatedSccpRegistryV1::try_from_wire(wire).unwrap()
}

fn sccp_native_inbound_transfer_payload_for_test(
    nonce: u64,
    amount: u128,
) -> iroha_sccp::SccpPayloadV1 {
    iroha_sccp::SccpPayloadV1::Transfer(iroha_sccp::TransferPayloadV1 {
        version: 1,
        source_domain: iroha_sccp::SCCP_DOMAIN_ETH,
        dest_domain: iroha_sccp::SCCP_DOMAIN_SORA,
        nonce,
        route_revision: 1,
        asset_home_domain: iroha_sccp::SCCP_DOMAIN_SORA,
        asset_id_codec: iroha_sccp::SCCP_CODEC_CANONICAL_TEXT,
        asset_id: b"xor".to_vec(),
        amount,
        sender_codec: iroha_sccp::SCCP_CODEC_EVM_ADDRESS20,
        sender: vec![0x31; 20],
        recipient_codec: iroha_sccp::SCCP_CODEC_CANONICAL_TEXT,
        recipient: ALICE_ID
            .to_i105_for_discriminant(dm_contract::CHAIN_DISCRIMINANT_TAIRA)
            .unwrap()
            .into_bytes(),
        route_id_codec: iroha_sccp::SCCP_CODEC_CANONICAL_TEXT,
        route_id: b"taira_eth_xor".to_vec(),
    })
}

#[test]
fn sccp_taira_recipient_requires_exact_single_ed25519_i105() {
    let taira = ALICE_ID
        .to_i105_for_discriminant(dm_contract::CHAIN_DISCRIMINANT_TAIRA)
        .unwrap();
    assert_eq!(
        parse_sccp_taira_recipient_v1(&taira).unwrap(),
        ALICE_ID.clone()
    );

    let wrong_network = ALICE_ID
        .to_i105_for_discriminant(dm_contract::CHAIN_DISCRIMINANT_MAINNET)
        .unwrap();
    let custom_network = ALICE_ID.to_i105_for_discriminant(42).unwrap();
    for (label, invalid) in [
        ("printable alias", "alice@wonderland".to_owned()),
        ("mainnet discriminant", wrong_network),
        ("custom discriminant", custom_network),
        ("noncanonical whitespace", format!(" {taira}")),
    ] {
        assert!(
            parse_sccp_taira_recipient_v1(&invalid).is_err(),
            "accepted {label} as a Taira settlement recipient"
        );
    }

    let multisig_policy = MultisigPolicy::new(
        1,
        vec![MultisigMember::new(checked_keypair().public_key().clone(), 1).unwrap()],
    )
    .unwrap();
    let multisig = AccountId::new_multisig(multisig_policy)
        .to_i105_for_discriminant(dm_contract::CHAIN_DISCRIMINANT_TAIRA)
        .unwrap();
    assert!(parse_sccp_taira_recipient_v1(&multisig).is_err());

    let secp = AccountId::new(
        checked_keypair_with_algorithm(Algorithm::Secp256k1)
            .public_key()
            .clone(),
    )
    .to_i105_for_discriminant(dm_contract::CHAIN_DISCRIMINANT_TAIRA)
    .unwrap();
    assert!(parse_sccp_taira_recipient_v1(&secp).is_err());
}

fn seed_generic_receipt_proof(
    stx: &mut StateTransaction<'_, '_>,
    seed: u8,
) -> (BridgeProof, [u8; 32]) {
    let proof = bridge_proof_fixture(seed);
    let proof_hash = bridge_proof_hash_for_test(&proof);
    let backend = proof.backend_label();
    let size_bytes = norito::to_bytes(&proof).unwrap().len();
    let id = ProofId {
        backend,
        proof_hash,
    };
    let verified_at_height = stx._curr_block.height.get();
    stx.world.insert_proof_record(verified_bridge_proof_record(
        id,
        proof.clone(),
        proof_hash,
        u32::try_from(size_bytes).unwrap_or(u32::MAX),
        verified_at_height,
    ));
    // Generic proofs cannot be submitted in production. This test-only
    // seed models a pre-existing verified record so receipt invariants
    // can be exercised independently from proof admission.
    stx.bridge_receipt_proofs_available_in_tx.insert(proof_hash);
    assert_receipt_proof_available(&stx, proof_hash, true);
    (proof, proof_hash)
}

fn bridge_receipt_for_test(proof_hash: [u8; 32]) -> BridgeReceipt {
    BridgeReceipt {
        lane: LaneId::SINGLE,
        direction: b"mint".to_vec(),
        source_tx: [0x11; 32],
        dest_tx: None,
        proof_hash,
        amount: 1_u64.into(),
        asset_id: b"wBTC#btc".to_vec(),
        recipient: b"alice@main".to_vec(),
    }
}

fn set_current_lane_for_test(stx: &mut StateTransaction<'_, '_>, lane_id: LaneId) {
    stx.nexus.enabled = true;
    stx.current_lane_id = Some(lane_id);
}

#[derive(Clone)]
struct SccpReceiptArtifactFixture {
    call: iroha_sccp::SccpVerifiedDestinationCallV1,
    destination_proof: dm_bridge::BridgeSccpDestinationProofV1,
    proof_seed: u8,
}

impl core::ops::Deref for SccpReceiptArtifactFixture {
    type Target = iroha_sccp::SccpVerifiedDestinationCallV1;

    fn deref(&self) -> &Self::Target {
        &self.call
    }
}

impl core::ops::DerefMut for SccpReceiptArtifactFixture {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.call
    }
}

fn sccp_receipt_transfer(nonce: u64) -> iroha_sccp::SccpPayloadV1 {
    iroha_sccp::sccp_exact_outbound_test_fixture_for_nonce_v1(nonce)
        .bundle
        .payload
}

fn sccp_receipt_artifact(
    payload: iroha_sccp::SccpPayloadV1,
    proof_seed: u8,
) -> SccpReceiptArtifactFixture {
    let iroha_sccp::SccpPayloadV1::Transfer(transfer) = &payload;
    let exact = iroha_sccp::sccp_exact_outbound_test_fixture_for_nonce_v1(transfer.nonce);
    assert_eq!(exact.bundle.payload, payload);
    let call = iroha_sccp::verify_sccp_destination_proof_v1(
        &exact.bridge_proof,
        &exact.bundle,
        &exact.route,
    )
    .unwrap();
    SccpReceiptArtifactFixture {
        call,
        destination_proof: exact.bridge_proof,
        proof_seed,
    }
}

fn sccp_outbound_proof_key_for_test(
    artifact: &SccpReceiptArtifactFixture,
) -> dm_bridge::SccpOutboundMessageKeyV1 {
    dm_bridge::SccpOutboundMessageKeyV1::new(
        artifact.bundle.commitment.context.lane,
        artifact.bundle.commitment.message_id,
    )
    .unwrap()
}

fn sccp_outbound_proof_record_for_test(
    artifact: &SccpReceiptArtifactFixture,
    proof_commitment: [u8; 32],
) -> dm_bridge::SccpOutboundProofRecordV1 {
    let record = dm_bridge::SccpOutboundProofRecordV1 {
        payload_hash: artifact.bundle.commitment.payload_hash,
        destination_binding_hash: artifact.destination_binding_hash,
        route_configuration_hash: artifact.route_configuration_hash,
        finality_block_hash: artifact.public_inputs.finality_block_hash,
        destination_proof_commitment: proof_commitment,
        finality_height: artifact.public_inputs.finality_height,
        commitment_index: 0,
        accepted_at_height: artifact.public_inputs.finality_height + 1,
    };
    assert!(record.is_well_formed_for_key(&sccp_outbound_proof_key_for_test(artifact)));
    record
}

fn sccp_receipt_proof(artifact: &SccpReceiptArtifactFixture) -> BridgeProof {
    let height = artifact.public_inputs.finality_height;
    BridgeProof {
        range: BridgeProofRange {
            start_height: height.saturating_add(u64::from(artifact.proof_seed)),
            end_height: height.saturating_add(u64::from(artifact.proof_seed)),
        },
        payload: BridgeProofPayload::SccpDestination(artifact.destination_proof.clone()),
    }
}

fn insert_receipt_proof(stx: &mut StateTransaction<'_, '_>, proof: BridgeProof) -> [u8; 32] {
    let proof_hash = bridge_proof_hash_for_test(&proof);
    let backend = proof.backend_label();
    let size_bytes = norito::to_bytes(&proof).unwrap().len();
    let id = ProofId {
        backend: backend.clone().into(),
        proof_hash,
    };
    let record = verified_bridge_proof_record(
        id.clone(),
        proof,
        proof_hash,
        u32::try_from(size_bytes).unwrap_or(u32::MAX),
        stx._curr_block.height.get(),
    );
    stx.world.insert_proof_record(record);
    stx.bridge_receipt_proofs_available_in_tx.insert(proof_hash);
    proof_hash
}

fn sccp_receipt(proof_hash: [u8; 32], artifact: &SccpReceiptArtifactFixture) -> BridgeReceipt {
    let iroha_sccp::SccpPayloadV1::Transfer(payload) = &artifact.bundle.payload;
    let direction = if payload.asset_home_domain == iroha_sccp::SCCP_DOMAIN_SORA {
        b"release".to_vec()
    } else {
        b"mint".to_vec()
    };
    BridgeReceipt {
        lane: LaneId::SINGLE,
        direction,
        source_tx: artifact.bundle.commitment.message_id,
        dest_tx: None,
        proof_hash,
        amount: payload.amount.into(),
        asset_id: payload.asset_id.clone(),
        recipient: payload.recipient.clone(),
    }
}

fn sccp_bridge_receipt_for_proof_test(proof_hash: [u8; 32], proof: &BridgeProof) -> BridgeReceipt {
    derive_bridge_receipt_projection(LaneId::SINGLE, proof_hash, proof).unwrap()
}

#[test]
fn checked_keypair_helpers_preserve_requested_algorithms() {
    assert_eq!(checked_keypair().algorithm(), Algorithm::default());
    for algorithm in [
        Algorithm::Ed25519,
        Algorithm::BlsNormal,
        Algorithm::BlsSmall,
    ] {
        assert_eq!(
            checked_keypair_with_algorithm(algorithm).algorithm(),
            algorithm
        );
    }
}

#[test]
fn derive_ballot_nullifier_is_unambiguous_for_delimiters() {
    let commit = [0x42; 32];
    let chain_left: iroha_data_model::ChainId = "c".parse().unwrap();
    let chain_right: iroha_data_model::ChainId = "bc".parse().unwrap();
    let first = derive_ballot_nullifier("ab", &chain_left, "d", &commit);
    let second = derive_ballot_nullifier("a", &chain_right, "d", &commit);
    assert_ne!(first, second);
}

#[test]
fn extract_vote_public_inputs_rejects_invalid_payload() {
    let result = super::extract_vote_public_inputs("halo2/kzg", &[]);
    assert!(result.is_err());
}

#[test]
fn parse_hex32_hint_accepts_scheme_and_prefix() {
    let raw = format!("BlAkE2B32:0x{}", "Aa".repeat(32));
    let parsed = super::parse_hex32_hint(&raw).unwrap();
    assert_eq!(parsed, [0xaa; 32]);
}

#[test]
fn parse_hex32_hint_rejects_unknown_scheme() {
    let raw = format!("sha256:{}", "aa".repeat(32));
    assert!(super::parse_hex32_hint(&raw).is_none());
}

use executor_permission::{
    account::{AccountAliasPermissionScope, CanManageAccountAlias},
    domain::CanModifyDomainMetadata,
};
use iroha_primitives::{
    json::Json,
    numeric::{Numeric, Quantity},
};
#[allow(unused_imports)]
use iroha_schema::Ident;
use iroha_test_samples::{ALICE_ID, ALICE_KEYPAIR, BOB_ID, gen_account_in};

use super::*;
use crate::{
    block::ValidBlock,
    bridge::{test_record_sccp_message, test_sccp_outbound_message_key},
    executor::Executor,
    kura::Kura,
    nexus::space_directory::{SpaceDirectoryManifestRecord, SpaceDirectoryManifestSet},
    query::store::LiveQueryStore,
    state::{State, StateTransaction, SumeragiPolicyConfig, ValidatedSccpRegistryV1, World},
    sumeragi::status as sumeragi_status,
    zk::{confidential_v2, hash_vk},
};

fn new_dummy_block_at_height(height: NonZeroU64) -> crate::block::CommittedBlock {
    let (leader_public_key, leader_private_key) =
        checked_keypair_with_algorithm(Algorithm::BlsNormal).into_parts();
    let peer_id = crate::PeerId::new(leader_public_key);
    let topology = crate::sumeragi::network_topology::Topology::new(vec![peer_id]);
    ValidBlock::new_dummy_and_modify_header(&leader_private_key, |h| {
        h.set_height(height);
    })
    .commit(&topology)
    .unpack(|_| {})
    .unwrap()
}

fn new_dummy_block() -> crate::block::CommittedBlock {
    new_dummy_block_at_height(NonZeroU64::new(1).unwrap())
}

#[test]
fn register_zk_asset_requires_owner_or_exact_scoped_grant() {
    let state = state_for_testing(World::default());
    let block = new_dummy_block();
    let mut state_block = state.block(block.as_ref().header());
    let mut stx = state_block.transaction();
    let domain_id = DomainId::try_new("confidential", "universal").unwrap();
    let asset_definition_id = AssetDefinitionId::new(domain_id.clone(), "coin".parse().unwrap());

    Register::domain(Domain::new(domain_id))
        .execute(&ALICE_ID, &mut stx)
        .unwrap();
    for account in [ALICE_ID.clone(), BOB_ID.clone()] {
        Register::account(Account::new(account))
            .execute(&ALICE_ID, &mut stx)
            .unwrap();
    }
    Register::asset_definition(
        AssetDefinition::numeric(asset_definition_id.clone())
            .with_name("Confidential coin".to_owned()),
    )
    .execute(&ALICE_ID, &mut stx)
    .unwrap();

    let registration = zk::RegisterZkAsset::new(
        asset_definition_id.clone(),
        zk::ZkAssetMode::Hybrid,
        true,
        true,
        None,
        None,
        None,
    );
    let error = registration.clone().execute(&BOB_ID, &mut stx).unwrap_err();
    assert_isi_error_contains(
        error,
        "exact CanModifyAssetDefinitionMetadata grant required",
    );
    assert!(stx.world.zk_assets.get(&asset_definition_id).is_none());
    assert_eq!(
        stx.world
            .asset_definition(&asset_definition_id)
            .unwrap()
            .confidential_policy()
            .mode(),
        ConfidentialPolicyMode::TransparentOnly
    );

    let delegated: Permission = CanModifyAssetDefinitionMetadata {
        asset_definition: asset_definition_id.clone(),
    }
    .into();
    Grant::account_permission(delegated, BOB_ID.clone())
        .execute(&ALICE_ID, &mut stx)
        .unwrap();
    registration.execute(&BOB_ID, &mut stx).unwrap();
    assert_eq!(
        stx.world
            .asset_definition(&asset_definition_id)
            .unwrap()
            .confidential_policy()
            .mode(),
        ConfidentialPolicyMode::Convertible
    );
}

#[test]
fn public_quantity_proof_scalar_boundary_is_exact() {
    let maximum = Quantity::from(u128::MAX);
    assert_eq!(
        quantity_to_u128_proof_scalar(&maximum, "test amount").unwrap(),
        u128::MAX
    );

    for (literal, expected_message) in [
        ("0.1", "must have scale 0"),
        (
            "340282366920938463463374607431768211456",
            "exceeds the u128 proof-scalar range",
        ),
    ] {
        let amount: Quantity = literal.parse().unwrap();
        let error = quantity_to_u128_proof_scalar(&amount, "test amount").unwrap_err();
        assert!(smart_contract_instruction_error_message(error).contains(expected_message));
    }
}

#[test]
fn unshield_audit_summary_preserves_quantity_above_u64() {
    let amount: Quantity = "18446744073709551616".parse().unwrap();
    let summary = unshield_audit_summary(
        2,
        &amount,
        "proof".to_owned(),
        "envelope".to_owned(),
        "call".to_owned(),
    );
    assert_eq!(
        summary.as_ref(),
        r#"{"call_hash":"call","envelope_hash":"envelope","inputs":2,"proof_hash":"proof","public_amount":"18446744073709551616"}"#
    );
}

#[test]
fn invalid_public_proof_quantities_fail_before_world_effects() {
    let state = state_for_testing(World::default());
    let block = new_dummy_block();
    let mut state_block = state.block(block.as_ref().header());
    let mut stx = state_block.transaction();
    let asset = AssetDefinitionId::new(
        DomainId::try_new("missing", "universal").unwrap(),
        "asset".parse().unwrap(),
    );
    let proof = ProofAttachment::new_ref(
        "halo2/ipa".into(),
        ProofBox::new("halo2/ipa".into(), vec![0xA5]),
        VerifyingKeyId::new("halo2/ipa", "missing"),
    );

    for (literal, expected_message) in [
        ("1.5", "must have scale 0"),
        (
            "340282366920938463463374607431768211456",
            "exceeds the u128 proof-scalar range",
        ),
    ] {
        let amount: Quantity = literal.parse().unwrap();
        let unshield = dm_isi::zk::Unshield::new(
            asset.clone(),
            ALICE_ID.clone(),
            amount.clone(),
            vec![[0x11; 32]],
            proof.clone(),
            None,
        );
        let error = unshield.execute(&ALICE_ID, &mut stx).unwrap_err();
        assert!(smart_contract_instruction_error_message(error).contains(expected_message));
    }

    assert!(stx.world.asset_definitions.is_empty());
    assert!(stx.world.assets.is_empty());
    assert!(stx.world.zk_assets.is_empty());
    assert!(stx.world.take_external_events().is_empty());
}

#[test]
fn record_sccp_message_rejects_non_sora_origin_payloads() {
    testing_transaction!(state, header, block, stx);
    enable_sccp_recording_for_test(&mut stx, LaneId::SINGLE);

    let payload = iroha_sccp::SccpPayloadV1::Transfer(iroha_sccp::TransferPayloadV1 {
        version: 1,
        source_domain: iroha_sccp::SCCP_DOMAIN_ETH,
        dest_domain: iroha_sccp::SCCP_DOMAIN_SORA,
        nonce: 42,
        route_revision: 1,
        asset_home_domain: iroha_sccp::SCCP_DOMAIN_ETH,
        asset_id_codec: iroha_sccp::SCCP_CODEC_CANONICAL_TEXT,
        asset_id: b"weth#eth".to_vec(),
        amount: 1,
        sender_codec: iroha_sccp::SCCP_CODEC_EVM_ADDRESS20,
        sender: vec![0x11; 20],
        recipient_codec: iroha_sccp::SCCP_CODEC_CANONICAL_TEXT,
        recipient: b"alice@universal".to_vec(),
        route_id_codec: iroha_sccp::SCCP_CODEC_CANONICAL_TEXT,
        route_id: b"eth:sora:weth".to_vec(),
    });
    let instruction = test_record_sccp_message(canonical_test_sccp_payload_bytes(&payload));

    let err = instruction.execute(&ALICE_ID, &mut stx).unwrap_err();
    assert!(format!("{err:?}").contains("only accepts SORA-origin payloads"));
}

fn sora_outbound_sccp_payload(nonce: u64) -> iroha_sccp::SccpPayloadV1 {
    iroha_sccp::SccpPayloadV1::Transfer(iroha_sccp::TransferPayloadV1 {
        version: 1,
        source_domain: iroha_sccp::SCCP_DOMAIN_SORA,
        dest_domain: iroha_sccp::SCCP_DOMAIN_ETH,
        nonce,
        route_revision: 1,
        asset_home_domain: iroha_sccp::SCCP_DOMAIN_SORA,
        asset_id_codec: iroha_sccp::SCCP_CODEC_CANONICAL_TEXT,
        asset_id: b"xor".to_vec(),
        amount: 7,
        sender_codec: iroha_sccp::SCCP_CODEC_CANONICAL_TEXT,
        sender: ALICE_ID
            .to_i105_for_discriminant(iroha_sccp::SCCP_TAIRA_I105_DISCRIMINANT_V1)
            .unwrap()
            .into_bytes(),
        recipient_codec: iroha_sccp::SCCP_CODEC_EVM_ADDRESS20,
        recipient: vec![0x22; 20],
        route_id_codec: iroha_sccp::SCCP_CODEC_CANONICAL_TEXT,
        route_id: b"taira_eth_xor".to_vec(),
    })
}

fn assert_sccp_message_rejected(
    stx: &mut StateTransaction<'_, '_>,
    payload: &iroha_sccp::SccpPayloadV1,
    expectation: &str,
    expected_error: &str,
) {
    let key = test_sccp_outbound_message_key(payload);
    let error = test_record_sccp_message(canonical_test_sccp_payload_bytes(payload))
        .execute(&ALICE_ID, stx)
        .expect_err(expectation);
    let message = format!("{error:?}");
    assert!(message.contains(expected_error));
    assert!(stx.world.sccp_outbound_pending_messages.get(&key).is_none());
}

fn future_autoscale_lane_catalog(lane: LaneId) -> LaneCatalog {
    let mut elastic = LaneConfig {
        id: lane,
        dataspace_id: DataSpaceId::UNIVERSAL,
        alias: "elastic-lane-1".to_owned(),
        ..LaneConfig::default()
    };
    elastic.metadata.insert(
        dm_nexus::AUTOSCALE_META_MANAGED.to_owned(),
        "true".to_owned(),
    );
    elastic.metadata.insert(
        dm_nexus::AUTOSCALE_META_CREATED_HEIGHT.to_owned(),
        "7".to_owned(),
    );
    crate::state::attach_synthetic_autoscale_committee_for_test(&mut elastic);
    LaneCatalog::new(
        NonZeroU32::new(2).unwrap(),
        vec![LaneConfig::default(), elastic],
    )
    .unwrap()
}

fn sccp_outbound_context(
    lane: SccpLaneIdV1,
    destination_binding_hash: [u8; 32],
    route_configuration_hash: [u8; 32],
) -> SccpOutboundMessageContextV1 {
    SccpOutboundMessageContextV1::new(lane, destination_binding_hash, route_configuration_hash)
        .unwrap()
}

#[derive(Clone, Copy)]
enum SccpContextRejection {
    MissingProof,
    NexusDisabled,
    MissingLane,
    MissingDataspace,
    LaneDataspaceMismatch,
    WorldDataspaceMismatch,
}

fn assert_sccp_context_rejected(case: SccpContextRejection) {
    testing_transaction!(state, header, block, stx);
    let (nonce, expected_error) = match case {
        SccpContextRejection::MissingProof => {
            configure_active_test_lanes(&mut stx, &[LaneId::SINGLE]);
            enable_sccp_recording_for_test(&mut stx, LaneId::SINGLE);
            stx.sccp_ivm_proved_execution_binding = None;
            (49, "structured verified IVM execution binding")
        }
        SccpContextRejection::NexusDisabled => {
            enable_sccp_recording_for_test(&mut stx, LaneId::SINGLE);
            stx.nexus.enabled = false;
            (50, "requires nexus.enabled=true")
        }
        SccpContextRejection::MissingLane => {
            stx.sccp_ivm_proved_execution_binding = Some(test_sccp_ivm_proved_execution_binding());
            (47, "active transaction lane")
        }
        SccpContextRejection::MissingDataspace => {
            stx.sccp_ivm_proved_execution_binding = Some(test_sccp_ivm_proved_execution_binding());
            configure_active_test_lanes(&mut stx, &[LaneId::SINGLE]);
            stx.current_lane_id = Some(LaneId::SINGLE);
            (53, "active transaction dataspace")
        }
        SccpContextRejection::LaneDataspaceMismatch => {
            stx.sccp_ivm_proved_execution_binding = Some(test_sccp_ivm_proved_execution_binding());
            configure_active_test_lanes(&mut stx, &[LaneId::SINGLE]);
            stx.current_lane_id = Some(LaneId::SINGLE);
            let wrong = DataSpaceId::new(7);
            stx.current_dataspace_id = Some(wrong);
            stx.world.current_dataspace_id = Some(wrong);
            (54, "does not match active Nexus lane")
        }
        SccpContextRejection::WorldDataspaceMismatch => {
            stx.sccp_ivm_proved_execution_binding = Some(test_sccp_ivm_proved_execution_binding());
            configure_active_test_lanes(&mut stx, &[LaneId::SINGLE]);
            stx.current_lane_id = Some(LaneId::SINGLE);
            stx.current_dataspace_id = Some(DataSpaceId::UNIVERSAL);
            stx.world.current_dataspace_id = Some(DataSpaceId::new(7));
            (55, "does not match world dataspace")
        }
    };
    assert_sccp_message_rejected(
        &mut stx,
        &sora_outbound_sccp_payload(nonce),
        "invalid SCCP transaction context must fail closed",
        expected_error,
    );
}

#[derive(Clone, Copy)]
enum SccpTransferRejection {
    RouteDomain,
    RouteAsset,
    NonTextRoute,
    EmptyAssetScope,
    ScopedAssetAlias,
    CrossDomainHome,
    DestinationHome,
}

fn assert_sccp_transfer_rejected(case: SccpTransferRejection) {
    testing_transaction!(state, header, block, stx);
    enable_sccp_recording_for_test(&mut stx, LaneId::SINGLE);
    let (nonce, expected_error) = match case {
        SccpTransferRejection::RouteDomain => (56, "route_id"),
        SccpTransferRejection::RouteAsset => (57, "no enabled exact route revision"),
        SccpTransferRejection::NonTextRoute => (58, "route_id must use canonical_text codec"),
        SccpTransferRejection::EmptyAssetScope => (65, "asset scope must not be empty"),
        SccpTransferRejection::ScopedAssetAlias => {
            (67, "asset_id must be canonical route-local key")
        }
        SccpTransferRejection::CrossDomainHome | SccpTransferRejection::DestinationHome => (
            if matches!(case, SccpTransferRejection::CrossDomainHome) {
                59
            } else {
                60
            },
            "asset home domain",
        ),
    };
    let mut payload = sora_outbound_sccp_payload(nonce);
    let iroha_sccp::SccpPayloadV1::Transfer(transfer) = &mut payload;
    match case {
        SccpTransferRejection::RouteDomain => transfer.route_id = b"nexus:bsc:xor".to_vec(),
        SccpTransferRejection::RouteAsset => transfer.asset_id = b"rose".to_vec(),
        SccpTransferRejection::NonTextRoute => {
            transfer.route_id_codec = iroha_sccp::SCCP_CODEC_EVM_ADDRESS20;
            transfer.route_id = vec![0x11; 20];
        }
        SccpTransferRejection::EmptyAssetScope => {
            transfer.asset_id = b"xor#".to_vec();
            transfer.route_id = b"nexus:eth:xor".to_vec();
        }
        SccpTransferRejection::ScopedAssetAlias => {
            transfer.asset_id = b"xor#universal".to_vec();
            transfer.route_id = b"nexus:eth:xor".to_vec();
        }
        SccpTransferRejection::CrossDomainHome => {
            transfer.asset_home_domain = iroha_sccp::SCCP_DOMAIN_BSC;
            transfer.route_id = b"bsc:sora:xor".to_vec();
        }
        SccpTransferRejection::DestinationHome => {
            transfer.asset_home_domain = iroha_sccp::SCCP_DOMAIN_ETH;
            transfer.asset_id = b"weth".to_vec();
            transfer.route_id = b"eth:sora:weth".to_vec();
        }
    }
    assert_sccp_message_rejected(
        &mut stx,
        &payload,
        "invalid outbound SCCP transfer must fail closed",
        expected_error,
    );
}

#[test]
fn record_sccp_message_rejects_stale_binding_route_and_cross_profile_contexts() {
    use dm_bridge::SccpNetworkV1;

    testing_transaction!(state, header, block, stx);
    enable_sccp_recording_for_test(&mut stx, LaneId::SINGLE);
    let payload = sora_outbound_sccp_payload(88);
    let payload_bytes = canonical_test_sccp_payload_bytes(&payload);
    let exact_context = crate::bridge::test_sccp_outbound_context_for_payload_bytes(&payload_bytes);

    for (context, expected) in [
        (
            sccp_outbound_context(
                exact_context.lane,
                [0x99; 32],
                exact_context.route_configuration_hash,
            ),
            "destination binding is stale",
        ),
        (
            sccp_outbound_context(
                SccpLaneIdV1 {
                    source: SccpNetworkV1::SoraTaira,
                    target: SccpNetworkV1::EthereumSepolia,
                },
                [0x36; 32],
                [0x37; 32],
            ),
            "no active exact governed reverse lane",
        ),
        (
            sccp_outbound_context(
                exact_context.lane,
                exact_context.destination_binding_hash,
                [0x37; 32],
            ),
            "route configuration is stale",
        ),
    ] {
        let instruction = dm_isi::bridge::RecordSccpMessage::new(context, payload_bytes.clone());
        let error = instruction.execute(&ALICE_ID, &mut stx).unwrap_err();
        assert!(format!("{error:?}").contains(expected));
    }
}

#[test]
fn record_sccp_message_rejects_invalid_transaction_contexts() {
    for case in [
        SccpContextRejection::MissingProof,
        SccpContextRejection::NexusDisabled,
        SccpContextRejection::MissingLane,
        SccpContextRejection::MissingDataspace,
        SccpContextRejection::LaneDataspaceMismatch,
        SccpContextRejection::WorldDataspaceMismatch,
    ] {
        assert_sccp_context_rejected(case);
    }
}

#[test]
fn record_sccp_message_rejects_wrong_proved_material_and_unpinned_revision() {
    for case in [
        "wrong_artifact",
        "wrong_vk_id",
        "wrong_vk_version",
        "wrong_vk_commitment",
        "wrong_gas_limit",
        "missing_enabled_route",
        "alternate_revision",
    ] {
        testing_transaction!(state, header, block, stx);
        enable_sccp_recording_for_test(&mut stx, LaneId::SINGLE);
        let mut payload = sora_outbound_sccp_payload(90);

        match case {
            "wrong_artifact" => {
                stx.sccp_ivm_proved_execution_binding
                    .as_mut()
                    .unwrap()
                    .contract_artifact_sha256 = [0x7a; 32];
            }
            "wrong_vk_id" => {
                stx.sccp_ivm_proved_execution_binding
                    .as_mut()
                    .unwrap()
                    .vk_ref = dm_proof::VerifyingKeyId::new("stark/fri/v1", "rotated-key");
            }
            "wrong_vk_version" => {
                stx.sccp_ivm_proved_execution_binding
                    .as_mut()
                    .unwrap()
                    .vk_version = 2;
            }
            "wrong_vk_commitment" => {
                stx.sccp_ivm_proved_execution_binding
                    .as_mut()
                    .unwrap()
                    .vk_commitment = [0x7b; 32];
            }
            "wrong_gas_limit" => {
                stx.sccp_ivm_proved_execution_binding
                    .as_mut()
                    .unwrap()
                    .gas_limit = 49_999_999;
            }
            "missing_enabled_route" => {
                stx.sccp_registry = ValidatedSccpRegistryV1::try_from_wire(
                    crate::state::SccpOnChainRegistryV1::default(),
                )
                .unwrap();
            }
            "alternate_revision" => {
                let iroha_sccp::SccpPayloadV1::Transfer(transfer) = &mut payload;
                transfer.route_revision = 2;
            }
            _ => unreachable!("closed proof-policy test case"),
        }

        let key = test_sccp_outbound_message_key(&payload);
        let error = test_record_sccp_message(canonical_test_sccp_payload_bytes(&payload))
            .execute(&ALICE_ID, &mut stx)
            .unwrap_err();
        let message = format!("{error:?}");
        if case.starts_with("wrong_") {
            assert!(
                message.contains("governed contract artifact, verification key, and gas policy")
            );
        } else {
            assert!(
                message.contains("no active exact governed reverse lane")
                    || message.contains("no enabled exact route revision")
            );
        }
        assert!(stx.world.sccp_outbound_pending_messages.get(&key).is_none());
    }
}

#[test]
fn record_sccp_message_rejects_recreated_lane_stale_dataspace_context() {
    testing_transaction!(state, header, block, stx);
    stx.sccp_ivm_proved_execution_binding = Some(test_sccp_ivm_proved_execution_binding());

    let recreated_lane = LaneId::new(4);
    let retired_dataspace = DataSpaceId::new(20);
    let recreated_dataspace = DataSpaceId::new(21);
    let dataspace_catalog = DataSpaceCatalog::new(vec![
        DataSpaceMetadata::default(),
        DataSpaceMetadata {
            id: retired_dataspace,
            alias: "retired-sccp".to_owned(),
            ..DataSpaceMetadata::default()
        },
        DataSpaceMetadata {
            id: recreated_dataspace,
            alias: "recreated-sccp".to_owned(),
            ..DataSpaceMetadata::default()
        },
    ])
    .unwrap();
    let lane_catalog = LaneCatalog::new(
        NonZeroU32::new(recreated_lane.as_u32().saturating_add(1)).unwrap(),
        vec![
            LaneConfig::default(),
            LaneConfig {
                id: recreated_lane,
                dataspace_id: recreated_dataspace,
                alias: "recreated-sccp-lane".to_owned(),
                ..LaneConfig::default()
            },
        ],
    )
    .unwrap();
    stx.nexus.enabled = true;
    stx.nexus.dataspace_catalog = dataspace_catalog.clone();
    stx.world.dataspace_catalog = dataspace_catalog;
    stx.nexus.lane_config = RuntimeLaneConfig::from_catalog(&lane_catalog);
    stx.nexus.lane_catalog = lane_catalog;
    stx.current_lane_id = Some(recreated_lane);
    stx.current_dataspace_id = Some(retired_dataspace);
    stx.world.current_dataspace_id = Some(retired_dataspace);

    let payload = sora_outbound_sccp_payload(68);
    assert_sccp_message_rejected(
        &mut stx,
        &payload,
        "SCCP outbox recording must reject a recreated lane with stale dataspace context",
        "transaction dataspace 20 does not match active Nexus lane 4 dataspace 21",
    );
}

#[test]
fn record_sccp_message_rejects_stale_geometry_lane_context() {
    testing_transaction!(state, header, block, stx);
    let stale_lane = LaneId::new(1);
    let stale_geometry_catalog = LaneCatalog::new(
        NonZeroU32::new(2).unwrap(),
        vec![
            LaneConfig {
                id: LaneId::SINGLE,
                alias: "lane-0".to_owned(),
                ..LaneConfig::default()
            },
            LaneConfig {
                id: stale_lane,
                alias: "stale-sccp".to_owned(),
                ..LaneConfig::default()
            },
        ],
    )
    .unwrap();
    stx.nexus.lane_config = RuntimeLaneConfig::from_catalog(&stale_geometry_catalog);
    enable_sccp_recording_for_test(&mut stx, stale_lane);
    let payload = sora_outbound_sccp_payload(48);
    assert_sccp_message_rejected(
        &mut stx,
        &payload,
        "stale lane geometry must not authorize SCCP outbox recording",
        "active Nexus lane 1",
    );
}

#[test]
fn record_sccp_message_rejects_future_created_autoscale_lane_context() {
    let state = state_for_testing(World::default());
    let header = test_block_header(6);
    let mut block = state.block(header);
    let mut stx = block.transaction();
    let future_lane = LaneId::new(1);
    let lane_catalog = future_autoscale_lane_catalog(future_lane);
    configure_universal_dataspace(&mut stx);
    stx.nexus.enabled = true;
    stx.nexus.autoscale.enabled = true;
    stx.nexus.autoscale.min_lanes = NonZeroU32::new(1).unwrap();
    stx.nexus.autoscale.max_lanes = NonZeroU32::new(8).unwrap();
    stx.nexus.lane_config = RuntimeLaneConfig::from_catalog(&lane_catalog);
    stx.nexus.lane_catalog = lane_catalog;
    enable_sccp_recording_for_test(&mut stx, future_lane);

    let payload = sora_outbound_sccp_payload(52);
    assert_sccp_message_rejected(
        &mut stx,
        &payload,
        "future-created autoscale lane must not authorize SCCP outbox recording",
        "active Nexus lane 1",
    );
}

#[test]
fn record_sccp_message_rejects_invalid_outbound_transfer_routes() {
    for case in [
        SccpTransferRejection::RouteDomain,
        SccpTransferRejection::RouteAsset,
        SccpTransferRejection::NonTextRoute,
        SccpTransferRejection::EmptyAssetScope,
        SccpTransferRejection::ScopedAssetAlias,
        SccpTransferRejection::CrossDomainHome,
        SccpTransferRejection::DestinationHome,
    ] {
        assert_sccp_transfer_rejected(case);
    }
}

#[test]
fn record_sccp_message_records_outbound_key() {
    testing_transaction!(state, header, block, stx);
    enable_sccp_recording_for_test(&mut stx, LaneId::SINGLE);
    seed_sccp_test_tx_call_hash(&mut stx, 0x81);

    let payload = sora_outbound_sccp_payload(43);
    let key = test_sccp_outbound_message_key(&payload);
    let payload_bytes = canonical_test_sccp_payload_bytes(&payload);
    let instruction = test_record_sccp_message(payload_bytes.clone());
    let (settlement_asset, custody) = sccp_test_settlement_ids(&stx);
    let sender_asset = AssetId::new(settlement_asset.clone(), ALICE_ID.clone());
    let custody_asset = AssetId::new(settlement_asset, custody);
    let sender_before = sccp_asset_balance(&stx, &sender_asset);
    let custody_before = sccp_asset_balance(&stx, &custody_asset);
    let locked_amount = sccp_test_transfer_quantity();

    instruction.execute(&ALICE_ID, &mut stx).unwrap();
    let record = stx
        .world
        .sccp_outbound_pending_messages
        .get(&key)
        .cloned()
        .unwrap();

    assert_eq!(
        record.payload_hash,
        iroha_sccp::payload_hash(&payload_bytes)
    );
    assert_eq!(record.payload_bytes, payload_bytes);
    assert_eq!(
        record.destination_binding_hash,
        crate::bridge::test_sccp_outbound_context_for_payload_bytes(&payload_bytes)
            .destination_binding_hash
    );
    assert_eq!(
        key.lane,
        dm_bridge::SccpLaneIdV1 {
            source: dm_bridge::SccpNetworkV1::SoraTaira,
            target: dm_bridge::SccpNetworkV1::EthereumMainnet,
        }
    );
    assert_eq!(record.recorded_at_height, 1);
    assert_eq!(
        sccp_asset_balance(&stx, &sender_asset),
        sender_before.checked_sub(&locked_amount).unwrap()
    );
    assert_eq!(
        sccp_asset_balance(&stx, &custody_asset),
        custody_before.checked_add(&locked_amount).unwrap()
    );
}

#[test]
fn record_sccp_message_pending_count_limit_is_exact_and_atomic() {
    testing_transaction!(state, header, block, stx);
    enable_sccp_recording_for_test(&mut stx, LaneId::SINGLE);
    seed_sccp_test_tx_call_hash(&mut stx, 0x82);
    stx.zk.sccp.max_pending_outbound_messages = NonZeroU64::new(1).unwrap();

    let first = sora_outbound_sccp_payload(140);
    test_record_sccp_message(canonical_test_sccp_payload_bytes(&first))
        .execute(&ALICE_ID, &mut stx)
        .unwrap();
    assert_eq!(stx.world.sccp_outbound_pending_usage.get().message_count, 1);
    let at_limit = sccp_outbound_mutation_snapshot(&stx, &ALICE_ID);

    let second = sora_outbound_sccp_payload(141);
    let error = test_record_sccp_message(canonical_test_sccp_payload_bytes(&second))
        .execute(&ALICE_ID, &mut stx)
        .unwrap_err();
    assert!(format!("{error:?}").contains("pending outbound capacity exceeded"));
    assert_eq!(sccp_outbound_mutation_snapshot(&stx, &ALICE_ID), at_limit);
}

#[test]
fn record_sccp_message_pending_payload_byte_limit_is_exact_and_atomic() {
    testing_transaction!(state, header, block, stx);
    enable_sccp_recording_for_test(&mut stx, LaneId::SINGLE);
    seed_sccp_test_tx_call_hash(&mut stx, 0x83);
    stx.zk.sccp.max_pending_outbound_messages = NonZeroU64::new(2).unwrap();

    let first = sora_outbound_sccp_payload(142);
    let first_bytes = canonical_test_sccp_payload_bytes(&first);
    let first_len = u64::try_from(first_bytes.len()).unwrap();
    stx.zk.sccp.max_pending_outbound_payload_bytes = NonZeroU64::new(first_len).unwrap();
    test_record_sccp_message(first_bytes)
        .execute(&ALICE_ID, &mut stx)
        .unwrap();
    assert_eq!(
        stx.world.sccp_outbound_pending_usage.get().payload_bytes,
        first_len
    );

    let second = sora_outbound_sccp_payload(143);
    let second_bytes = canonical_test_sccp_payload_bytes(&second);
    let requested_bytes = first_len
        .checked_add(u64::try_from(second_bytes.len()).unwrap())
        .unwrap();
    stx.zk.sccp.max_pending_outbound_payload_bytes =
        NonZeroU64::new(requested_bytes.checked_sub(1).unwrap()).unwrap();
    let before_one_byte_over = sccp_outbound_mutation_snapshot(&stx, &ALICE_ID);

    let error = test_record_sccp_message(second_bytes)
        .execute(&ALICE_ID, &mut stx)
        .unwrap_err();
    assert!(format!("{error:?}").contains("pending outbound capacity exceeded"));
    assert_eq!(
        sccp_outbound_mutation_snapshot(&stx, &ALICE_ID),
        before_one_byte_over
    );
}

#[test]
fn record_sccp_message_rejects_missing_call_hash_before_lock_or_outbox() {
    testing_transaction!(state, header, block, stx);
    enable_sccp_recording_for_test(&mut stx, LaneId::SINGLE);
    assert!(stx.tx_call_hash.is_none());
    let payload = sora_outbound_sccp_payload(148);
    let before = sccp_outbound_mutation_snapshot(&stx, &ALICE_ID);

    let error = test_record_sccp_message(canonical_test_sccp_payload_bytes(&payload))
        .execute(&ALICE_ID, &mut stx)
        .unwrap_err();
    assert!(format!("{error:?}").contains("transaction call_hash"));
    assert_eq!(sccp_outbound_mutation_snapshot(&stx, &ALICE_ID), before);
}

#[test]
fn replay_sccp_message_skips_call_hash_and_transfer_transcript() {
    let state = state_for_testing(World::default());
    let header = test_block_header(1);
    let mut block = state.block(header);
    block.replay_compatibility = true;
    let mut stx = block.transaction();
    enable_sccp_recording_for_test(&mut stx, LaneId::SINGLE);
    assert!(stx.tx_call_hash.is_none());
    let payload = sora_outbound_sccp_payload(149);
    let before = sccp_outbound_mutation_snapshot(&stx, &ALICE_ID);

    test_record_sccp_message(canonical_test_sccp_payload_bytes(&payload))
        .execute(&ALICE_ID, &mut stx)
        .unwrap();

    let after = sccp_outbound_mutation_snapshot(&stx, &ALICE_ID);
    assert_eq!(after.pending.len(), before.pending.len() + 1);
    assert_eq!(after.locators.len(), before.locators.len() + 1);
    assert_eq!(after.ordered_index.len(), before.ordered_index.len() + 1);
    assert_eq!(after.usage.message_count, before.usage.message_count + 1);
    assert_ne!(after.sender_balance, before.sender_balance);
    assert_ne!(after.custody_balance, before.custody_balance);
    assert_eq!(stx.pending_transfer_transcript_count_for_testing(), 0);
}

#[test]
fn record_sccp_message_rejects_corrupt_or_overflowing_usage_before_mutation() {
    testing_transaction!(state, header, block, stx);
    enable_sccp_recording_for_test(&mut stx, LaneId::SINGLE);
    let payload = sora_outbound_sccp_payload(147);
    let instruction = test_record_sccp_message(canonical_test_sccp_payload_bytes(&payload));

    for ((message_count, payload_bytes), expected_error) in [
        ((0, 1), "structurally corrupt"),
        ((u64::MAX, u64::MAX), "usage overflow"),
    ] {
        let hostile_usage = SccpOutboundPendingUsageV1 {
            message_count,
            payload_bytes,
        };
        *stx.world.sccp_outbound_pending_usage.get_mut() = hostile_usage;
        let before = sccp_outbound_mutation_snapshot(&stx, &ALICE_ID);
        let error = instruction
            .clone()
            .execute(&ALICE_ID, &mut stx)
            .unwrap_err();
        assert!(format!("{error:?}").contains(expected_error));
        assert_eq!(sccp_outbound_mutation_snapshot(&stx, &ALICE_ID), before);
    }
}

#[test]
fn rejected_later_instruction_rolls_back_pending_usage_custody_and_indexes() {
    let state = state_for_testing(World::default());
    let header = test_block_header(1);
    let mut block = state.block(header);
    {
        let mut setup = block.transaction();
        enable_sccp_recording_for_test(&mut setup, LaneId::SINGLE);
        setup.apply();
    }

    let payload = sora_outbound_sccp_payload(144);
    let instruction = test_record_sccp_message(canonical_test_sccp_payload_bytes(&payload));
    let baseline = {
        let mut failed = block.transaction();
        enable_sccp_recording_for_test(&mut failed, LaneId::SINGLE);
        seed_sccp_test_tx_call_hash(&mut failed, 0x84);
        let baseline = sccp_outbound_mutation_snapshot(&failed, &ALICE_ID);
        instruction.clone().execute(&ALICE_ID, &mut failed).unwrap();
        assert_ne!(
            sccp_outbound_mutation_snapshot(&failed, &ALICE_ID),
            baseline,
            "the first instruction must make observable overlay changes"
        );
        instruction
            .clone()
            .execute(&ALICE_ID, &mut failed)
            .unwrap_err();
        baseline
    };

    let mut retry = block.transaction();
    enable_sccp_recording_for_test(&mut retry, LaneId::SINGLE);
    seed_sccp_test_tx_call_hash(&mut retry, 0x85);
    assert_eq!(sccp_outbound_mutation_snapshot(&retry, &ALICE_ID), baseline);
    instruction.execute(&ALICE_ID, &mut retry).unwrap();
    assert_eq!(
        retry.world.sccp_outbound_pending_usage.get().message_count,
        1
    );
}
