use super::*;
use iroha_core::{
    block::{BlockBuilder, ValidBlock},
    kura::Kura,
    query::store::LiveQueryStore,
    queue::{Queue, TransactionGuard},
    smartcontracts::Execute,
    smartcontracts::ivm::cache::IvmCache,
    state::{State, World},
};
use iroha_crypto::{Algorithm, KeyPair, blake2::Blake2b512};
use iroha_data_model::{
    account::AccountId,
    asset::{Asset, AssetDefinition, AssetDefinitionId, AssetId},
    block::BlockHeader,
    domain::DomainId,
    events::{
        EventFilterBox,
        time::{ExecutionTime, TimeEventFilter},
    },
    isi::Transfer,
    metadata::Metadata,
    nexus::DataSpaceId,
    prelude::*,
    smart_contract::{
        ContractAddress,
        manifest::{TriggerCallback, TriggerDescriptor},
    },
    transaction::SignedTransaction,
    trigger::action::Repeats,
    validation_fee::{
        VALIDATION_FEE_DS_SCALE, VALIDATION_FEE_INSTRUCTION_INDEX_METADATA_KEY,
        VALIDATION_FEE_POLICY_ACTIVATION_DELAY_BLOCKS, VALIDATION_FEE_POLICY_HASH_METADATA_KEY,
        VALIDATION_FEE_POLICY_SCHEMA_VERSION, VALIDATION_FEE_POLICY_VERSION_METADATA_KEY,
        VALIDATION_FEE_TREASURY_PAYOUT_EXEMPTION_CLASS, ValidationFeeChargingMode,
        ValidationFeeFinalizationEvidenceV1, ValidationFeeGovernanceVotingModeV1,
        ValidationFeeGovernanceWindowV1, ValidationFeeMultisigMarkerV1,
        ValidationFeeParliamentAuthorizationV1, ValidationFeePayoutLifecycleReferenceV1,
        ValidationFeePlainElectorateEligibilityRuleV1, ValidationFeePlainElectorateMemberV1,
        ValidationFeePlainElectorateRulesV1, ValidationFeePlainElectorateSnapshotV1,
        ValidationFeePolicyRegistryEntryV1, ValidationFeePolicyRegistryV1, ValidationFeePolicyV1,
        ValidationFeeTreasuryPayoutBindingV1, ValidationFeeTreasuryPayoutRecipientV1,
    },
};
use iroha_executor_data_model::isi::multisig::MultisigPropose;
use iroha_primitives::{
    json::Json,
    numeric::{NumericSpec, Quantity},
};
use sha2::{Digest as _, Sha256};
use std::{
    num::{NonZeroU64, NonZeroUsize},
    sync::Arc,
    time::Duration,
};
const TEST_VALIDATION_FEE_ASSET_SCALE: u8 = VALIDATION_FEE_DS_SCALE;
const TEST_VALIDATION_FEE_MINOR_UNITS: u64 = 10;
const TEST_REFERENDUM_START_HEIGHT: u64 = 1;
const TEST_REFERENDUM_DURATION_BLOCKS: u64 = 3_600;
const TEST_REFERENDUM_END_HEIGHT: u64 =
    TEST_REFERENDUM_START_HEIGHT + TEST_REFERENDUM_DURATION_BLOCKS - 1;
const TEST_POLICY_ENACTMENT_HEIGHT: u64 = TEST_REFERENDUM_END_HEIGHT + 1;
const TEST_POLICY_EFFECTIVE_HEIGHT: u64 =
    TEST_POLICY_ENACTMENT_HEIGHT + VALIDATION_FEE_POLICY_ACTIVATION_DELAY_BLOCKS;
const TEST_ACTIVE_VALIDATION_HEIGHT: u64 = TEST_POLICY_EFFECTIVE_HEIGHT + 1;
fn fixture_key_pair(seed: u8, algorithm: Algorithm, context: &'static str) -> KeyPair {
    checked_routing_fixture_keypair(seed, algorithm, context)
}
fn ed25519_key_pair(seed: u8, context: &'static str) -> KeyPair {
    fixture_key_pair(seed, Algorithm::Ed25519, context)
}
fn block_header(height: u64, timestamp_ms: u64) -> BlockHeader {
    BlockHeader::new(
        NonZeroU64::new(height).unwrap(),
        None,
        None,
        None,
        timestamp_ms,
        0,
    )
}
fn account(seed: u8, context: &'static str) -> (AccountId, KeyPair) {
    let key_pair = ed25519_key_pair(seed, context);
    (AccountId::new(key_pair.public_key().clone()), key_pair)
}
fn fee_asset_definition_id() -> AssetDefinitionId {
    AssetDefinitionId::new(
        DomainId::try_new("fees", "paynet").unwrap(),
        "fee_token".parse().unwrap(),
    )
}
fn xor_asset_definition_id() -> AssetDefinitionId {
    AssetDefinitionId::new(
        DomainId::try_new("fees", "paynet").unwrap(),
        "xor".parse().unwrap(),
    )
}
fn payout_contract_address(user: &AccountId) -> ContractAddress {
    ContractAddress::derive(
        iroha_config::parameters::defaults::common::chain_discriminant(),
        user,
        42,
        DataSpaceId::UNIVERSAL,
    )
    .unwrap()
}
fn pool_contract_address() -> ContractAddress {
    let (deployer, _) = account(4, "derive validation-fee pool deployer");
    ContractAddress::derive(
        iroha_config::parameters::defaults::common::chain_discriminant(),
        &deployer,
        43,
        DataSpaceId::UNIVERSAL,
    )
    .unwrap()
}
fn payout_pool_vault_account() -> AccountId {
    pool_contract_address().subject_id()
}
fn payout_recipient_accounts() -> Vec<AccountId> {
    (5..=8)
        .map(|seed| account(seed, "derive validation-fee payout recipient").0)
        .collect()
}
fn validation_fee_contract_artifact(
    seiyaku_name: &str,
    compiler_fingerprint: &str,
    entrypoint_name: &str,
    triggers: Vec<TriggerDescriptor>,
) -> (
    Vec<u8>,
    iroha_data_model::smart_contract::manifest::ContractManifest,
) {
    let metadata = ivm::ProgramMetadata {
        version_major: 1,
        version_minor: 1,
        mode: 0,
        vector_length: 0,
        max_cycles: 1,
        abi_version: 1,
    };
    let entrypoint = iroha_data_model::smart_contract::manifest::EntrypointDescriptor {
        name: entrypoint_name.to_owned(),
        kind: iroha_data_model::smart_contract::manifest::EntryPointKind::Kotoage,
        params: Vec::new(),
        argument_schema: None,
        return_type: None,
        return_schema: None,
        permission: Some("CanInvokeContractEntrypoint".to_owned()),
        read_keys: Vec::new(),
        write_keys: Vec::new(),
        access_hints_complete: None,
        access_hints_skipped: Vec::new(),
        triggers,
    };
    let interface = ivm::EmbeddedContractInterfaceV1 {
        seiyaku_name: seiyaku_name.to_owned(),
        compiler_fingerprint: compiler_fingerprint.to_owned(),
        abi_hash: ivm::syscalls::compute_abi_hash(ivm::SyscallPolicy::AbiV1),
        features_bitmap: 0,
        access_set_hints: None,
        kotoba: Vec::new(),
        entrypoints: vec![ivm::EmbeddedEntrypointDescriptor {
            name: entrypoint.name.clone(),
            kind: entrypoint.kind,
            params: entrypoint.params.clone(),
            argument_schema: entrypoint.argument_schema.clone(),
            return_type: entrypoint.return_type.clone(),
            return_schema: entrypoint.return_schema.clone(),
            permission: entrypoint.permission.clone(),
            read_keys: entrypoint.read_keys.clone(),
            write_keys: entrypoint.write_keys.clone(),
            access_hints_complete: entrypoint.access_hints_complete,
            access_hints_skipped: entrypoint.access_hints_skipped.clone(),
            triggers: entrypoint.triggers.clone(),
            entry_pc: 0,
        }],
        error_codes: Vec::new(),
        states: Vec::new(),
    };
    let mut artifact = metadata.encode();
    artifact.extend_from_slice(&interface.encode_section());
    artifact.extend_from_slice(&ivm::encoding::wide::encode_halt().to_le_bytes());
    let verified = ivm::verify_contract_artifact(&artifact).unwrap();
    (artifact, verified.manifest)
}
fn payout_contract_artifact() -> (
    Vec<u8>,
    iroha_data_model::smart_contract::manifest::ContractManifest,
) {
    validation_fee_contract_artifact(
        "ValidationFeePayout",
        "validation-fee-torii-ingress-test",
        "autonomous_validation_fee_tick",
        vec![TriggerDescriptor {
            id: "validation_fee_payout_tick".parse().unwrap(),
            repeats: Repeats::Indefinitely,
            filter: EventFilterBox::Time(TimeEventFilter(ExecutionTime::PreCommit)),
            authority: None,
            metadata: Metadata::default(),
            callback: TriggerCallback {
                namespace: None,
                entrypoint: "autonomous_validation_fee_tick".to_owned(),
            },
        }],
    )
}
fn pool_contract_artifact() -> (
    Vec<u8>,
    iroha_data_model::smart_contract::manifest::ContractManifest,
) {
    validation_fee_contract_artifact(
        "ValidationFeePool",
        "validation-fee-pool-torii-ingress-test",
        "swap_exact_in_quote_public",
        Vec::new(),
    )
}
fn payout_binding(
    user: &AccountId,
    fee_asset: &AssetDefinitionId,
) -> ValidationFeeTreasuryPayoutBindingV1 {
    let contract_address = payout_contract_address(user);
    let (contract_artifact, _) = payout_contract_artifact();
    ValidationFeeTreasuryPayoutBindingV1 {
        treasury_account_id: contract_address.subject_id(),
        contract_address,
        code_hash: <[u8; 32]>::from(Sha256::digest(contract_artifact)),
        entrypoint: "autonomous_validation_fee_tick".parse().unwrap(),
        sbd_asset_id: fee_asset.clone(),
        xor_asset_id: xor_asset_definition_id(),
        pool_vault_account_id: payout_pool_vault_account(),
        batch_sbd: iroha_data_model::validation_fee::validation_fee_payout_batch_sbd(),
        min_xor_out: iroha_data_model::validation_fee::validation_fee_payout_min_xor(),
        max_xor_out: iroha_data_model::validation_fee::validation_fee_payout_max_xor(),
        recipients: payout_recipient_accounts()
            .into_iter()
            .map(|account_id| ValidationFeeTreasuryPayoutRecipientV1 {
                account_id,
                share: iroha_data_model::validation_fee::validation_fee_payout_recipient_share(),
            })
            .collect(),
    }
}
fn test_world(
    user: &AccountId,
    recipient: &AccountId,
    treasury: &AccountId,
    fee_asset: &AssetDefinitionId,
) -> World {
    let domain_id = DomainId::try_new("fees", "paynet").unwrap();
    let domain = Domain::new(domain_id).build(user);
    let asset_definition = AssetDefinition::new(
        fee_asset.clone(),
        NumericSpec::fractional(u32::from(TEST_VALIDATION_FEE_ASSET_SCALE)),
    )
    .build(user);
    let xor_asset_definition = AssetDefinition::new(
        xor_asset_definition_id(),
        NumericSpec::fractional(u32::from(TEST_VALIDATION_FEE_ASSET_SCALE)),
    )
    .build(user);
    let user_asset = Asset::new(
        AssetId::new(fee_asset.clone(), user.clone()),
        Quantity::from(100_u32),
    );
    let mut accounts = vec![
        Account::new(user.clone()).build(user),
        Account::new(recipient.clone()).build(user),
        Account::new(treasury.clone()).build(user),
        Account::new(payout_pool_vault_account()).build(user),
        Account::new(account(4, "derive validation-fee multisig account").0).build(user),
    ];
    accounts.extend(
        payout_recipient_accounts()
            .into_iter()
            .map(|account_id| Account::new(account_id).build(user)),
    );
    World::with_assets(
        [domain],
        accounts,
        [asset_definition, xor_asset_definition],
        [user_asset],
        [],
    )
}
fn test_state() -> (
    Arc<State>,
    AccountId,
    KeyPair,
    AccountId,
    AccountId,
    AssetDefinitionId,
) {
    let (user, user_key_pair) = account(1, "derive validation-fee Torii user key");
    let (recipient, _) = account(2, "derive validation-fee Torii recipient key");
    let treasury = payout_contract_address(&user).subject_id();
    let fee_asset = fee_asset_definition_id();
    let state = State::new_for_testing(
        test_world(&user, &recipient, &treasury, &fee_asset),
        Kura::blank_kura_for_testing(),
        LiveQueryStore::start_test(),
    );
    (
        Arc::new(state),
        user,
        user_key_pair,
        recipient,
        treasury,
        fee_asset,
    )
}
fn test_app_state() -> (
    crate::SharedAppState,
    AccountId,
    KeyPair,
    AccountId,
    AccountId,
    AssetDefinitionId,
) {
    let (user, user_key_pair) = account(1, "derive validation-fee Torii user key");
    let (recipient, _) = account(2, "derive validation-fee Torii recipient key");
    let treasury = payout_contract_address(&user).subject_id();
    let fee_asset = fee_asset_definition_id();
    let app = crate::tests_runtime_handlers::mk_app_state_for_tests_with_world(test_world(
        &user, &recipient, &treasury, &fee_asset,
    ));
    (app, user, user_key_pair, recipient, treasury, fee_asset)
}
fn queue() -> Arc<Queue> {
    let events: iroha_core::EventsSender = tokio::sync::broadcast::channel(8).0;
    Arc::new(Queue::from_config(
        iroha_config::parameters::actual::Queue {
            capacity: NonZeroUsize::new(32).unwrap(),
            capacity_per_user: NonZeroUsize::new(32).unwrap(),
            transaction_time_to_live: Duration::from_secs(60),
            ..Default::default()
        },
        events,
    ))
}
fn commit_empty_genesis_like_block(state: &Arc<State>) -> [u8; 32] {
    let block_signer = fixture_key_pair(
        240,
        Algorithm::BlsNormal,
        "derive validation-fee Torii genesis block signer",
    );
    let new_block = BlockBuilder::new(Vec::new())
        .chain(0, None)
        .sign(block_signer.private_key())
        .unpack(|_| {});
    let mut state_block = state.block(new_block.header());
    let valid_block =
        ValidBlock::validate_unchecked(new_block.into(), &mut state_block).unpack(|_| {});
    let committed_block = valid_block.commit_unchecked().unpack(|_| {});
    let genesis_hash = committed_block.as_ref().hash();
    let _events = state_block.apply_without_execution(&committed_block, Vec::new());
    state_block.commit().unwrap();
    *genesis_hash.as_ref()
}
fn validation_fee_policy(
    state: &Arc<State>,
    user: &AccountId,
    fee_asset: AssetDefinitionId,
    treasury: AccountId,
    genesis_hash: [u8; 32],
) -> ValidationFeePolicyV1 {
    let payout_binding = payout_binding(user, &fee_asset);
    assert_eq!(treasury, payout_binding.treasury_account_id);
    ValidationFeePolicyV1 {
        schema_version: VALIDATION_FEE_POLICY_SCHEMA_VERSION,
        chain_id: state.chain_id.clone(),
        genesis_hash,
        policy_version: 1,
        previous_policy_hash: None,
        ds_asset_id: fee_asset,
        ds_scale: TEST_VALIDATION_FEE_ASSET_SCALE,
        fee: iroha_data_model::validation_fee::initial_validation_fee_amount(),
        treasury_account_id: treasury,
        charging_mode: ValidationFeeChargingMode::PerQualifyingTransferInstruction,
        effective_from_height: TEST_POLICY_EFFECTIVE_HEIGHT,
        expires_after_height: TEST_POLICY_EFFECTIVE_HEIGHT.checked_add(100),
        exemption_classes: vec![VALIDATION_FEE_TREASURY_PAYOUT_EXEMPTION_CLASS.to_owned()],
        treasury_payout_binding: Some(payout_binding),
    }
}
fn validation_fee_policy_asset(policy: &ValidationFeePolicyV1) -> AssetDefinitionId {
    policy.ds_asset_id.clone()
}
fn validation_fee_policy_treasury(policy: &ValidationFeePolicyV1) -> AccountId {
    policy.treasury_account_id.clone()
}
fn install_validation_fee_policy(
    state: &Arc<State>,
    authority: &AccountId,
    authority_key_pair: &KeyPair,
    policy: ValidationFeePolicyV1,
) {
    use iroha_data_model::{
        governance::types::{
            GovernanceFinalizationEvidence, ParliamentBodies, ParliamentBody, ParliamentRoster,
            ProposalKind, ValidationFeePayoutLifecycleProposal, ValidationFeePolicyProposal,
        },
        isi::governance::VotingMode,
    };
    let member = authority.clone();
    let rosters = [
        ParliamentBody::RulesCommittee,
        ParliamentBody::AgendaCouncil,
        ParliamentBody::InterestPanel,
        ParliamentBody::ReviewPanel,
        ParliamentBody::PolicyJury,
        ParliamentBody::OversightCommittee,
        ParliamentBody::FmaCommittee,
    ]
    .into_iter()
    .map(|body| {
        (
            body,
            ParliamentRoster {
                body,
                epoch: 1,
                members: vec![member.clone()],
                alternates: Vec::new(),
                candidate_count: 1,
                derived_by: Default::default(),
            },
        )
    })
    .collect();
    let bodies = ParliamentBodies {
        selection_epoch: 1,
        rosters,
    };
    let roster_digest = Blake2b512::digest(norito::to_bytes(&bodies).unwrap());
    let mut roster_root = [0; 32];
    roster_root.copy_from_slice(&roster_digest[..32]);
    let plain_electorate_rules = ValidationFeePlainElectorateRulesV1 {
            voting_asset_id: policy.ds_asset_id.clone(),
            bond_escrow_account: state.gov.bond_escrow_account.clone(),
            slash_receiver_account: state.gov.slash_receiver_account.clone(),
            ballot_amount: 150_u64.into(),
            ballot_duration_blocks: TEST_REFERENDUM_DURATION_BLOCKS,
            citizenship_amount: 10_000_u64.into(),
            max_members: 256,
            conviction_step_blocks: 100,
            max_conviction: 6,
            min_turnout: 1,
            approval_threshold_numerator: 1,
            approval_threshold_denominator: 2,
            eligibility_rule:
                ValidationFeePlainElectorateEligibilityRuleV1::ProposalOperatorAtOrBeforeGateOthersAfterGate,
        };
    assert_eq!(plain_electorate_rules.invariant_error(), None);
    let payout_binding = policy.treasury_payout_binding.clone().unwrap();
    let payout_lifecycle_kind =
        ProposalKind::ValidationFeePayoutLifecycle(ValidationFeePayoutLifecycleProposal {
            payout_binding: payout_binding.clone(),
            plain_electorate_rules: plain_electorate_rules.clone(),
        });
    let payout_lifecycle_id = payout_lifecycle_kind.fingerprint();
    let policy_kind = ProposalKind::ValidationFeePolicy(ValidationFeePolicyProposal {
        policy: policy.clone(),
        payout_lifecycle_proposal_id: Some(payout_lifecycle_id),
        plain_electorate_rules: plain_electorate_rules.clone(),
    });
    let policy_proposal_id = policy_kind.fingerprint();
    let approval_gate_height = TEST_REFERENDUM_START_HEIGHT - 1;
    let electorate_for = |proposal_id| {
        let electorate = ValidationFeePlainElectorateSnapshotV1::from_canonical_members(
            proposal_id,
            authority.clone(),
            TEST_REFERENDUM_START_HEIGHT,
            approval_gate_height,
            vec![ValidationFeePlainElectorateMemberV1 {
                account_id: authority.clone(),
                bonded_height: approval_gate_height,
                bonded_amount: plain_electorate_rules.citizenship_amount.clone(),
            }],
        )
        .unwrap();
        assert_eq!(
            electorate.context_error(proposal_id, authority, &plain_electorate_rules),
            None
        );
        electorate
    };
    let payout_lifecycle_electorate = electorate_for(payout_lifecycle_id);
    let policy_electorate = electorate_for(policy_proposal_id);
    let authorization_for = |proposal_id, electorate: &ValidationFeePlainElectorateSnapshotV1| {
        ValidationFeeParliamentAuthorizationV1 {
            proposal_id,
            proposal_fingerprint: proposal_id,
            proposal_time_roster_root: roster_root,
            plain_electorate_snapshot_root: electorate.roster_root,
            plain_electorate_snapshot_member_count: electorate.member_count,
            plain_electorate_snapshot_captured_at_height: electorate.captured_at_height,
            plain_electorate_snapshot_approval_gate_height: electorate.approval_gate_height,
            referendum_window: ValidationFeeGovernanceWindowV1 {
                lower: TEST_REFERENDUM_START_HEIGHT,
                upper: TEST_REFERENDUM_END_HEIGHT,
            },
            finalization: ValidationFeeFinalizationEvidenceV1 {
                referendum_id: proposal_id,
                finalized_at_height: TEST_REFERENDUM_END_HEIGHT,
                mode: ValidationFeeGovernanceVotingModeV1::Plain,
                approve: 1,
                reject: 0,
                abstain: 0,
                min_turnout: plain_electorate_rules.min_turnout,
                approval_threshold_numerator: plain_electorate_rules.approval_threshold_numerator,
                approval_threshold_denominator: plain_electorate_rules
                    .approval_threshold_denominator,
                approved: true,
            },
            enacted_at_height: TEST_POLICY_ENACTMENT_HEIGHT,
        }
    };
    let payout_lifecycle_authorization =
        authorization_for(payout_lifecycle_id, &payout_lifecycle_electorate);
    let policy_authorization = authorization_for(policy_proposal_id, &policy_electorate);
    assert_eq!(payout_lifecycle_authorization.invariant_error(), None);
    assert_eq!(policy_authorization.invariant_error(), None);
    let entry = ValidationFeePolicyRegistryEntryV1::from_enactment(
        policy,
        plain_electorate_rules.clone(),
        policy_authorization,
        Some(ValidationFeePayoutLifecycleReferenceV1 {
            lifecycle_seal: payout_binding.lifecycle_seal().unwrap(),
            parliament_authorization: payout_lifecycle_authorization,
            plain_electorate_rules: plain_electorate_rules.clone(),
        }),
    )
    .unwrap();
    let registry = ValidationFeePolicyRegistryV1 {
        registered_policies: vec![entry],
    };
    registry.validate().unwrap();
    let custom_registry = registry.clone().into_custom_parameter();
    let decoded_registry =
        ValidationFeePolicyRegistryV1::from_custom_parameter(&custom_registry).unwrap();
    assert_eq!(decoded_registry, registry);
    decoded_registry.validate().unwrap();
    let mut block = state.block(block_header(
        TEST_POLICY_ENACTMENT_HEIGHT,
        1_700_000_001_000,
    ));
    let mut stx = block.transaction();
    let register_permission: iroha_data_model::permission::Permission =
        iroha_executor_data_model::permission::smart_contract::CanRegisterSmartContractCode.into();
    Grant::account_permission(register_permission, authority.clone())
        .execute(authority, &mut stx)
        .unwrap();
    let (contract_artifact, contract_manifest) = payout_contract_artifact();
    let registered_code_hash = iroha_core::smartcontracts::code::register_code_bytes(
        authority,
        contract_artifact,
        &mut stx,
    )
    .unwrap();
    iroha_core::smartcontracts::code::register_manifest(
        authority,
        contract_manifest.signed(authority_key_pair),
        &mut stx,
    )
    .unwrap();
    iroha_core::smartcontracts::code::activate_instance(
        authority,
        payout_binding.contract_address,
        registered_code_hash,
        &mut stx,
    )
    .unwrap();
    let (pool_artifact, pool_manifest) = pool_contract_artifact();
    let pool_code_hash =
        iroha_core::smartcontracts::code::register_code_bytes(authority, pool_artifact, &mut stx)
            .unwrap();
    iroha_core::smartcontracts::code::register_manifest(
        authority,
        pool_manifest.signed(authority_key_pair),
        &mut stx,
    )
    .unwrap();
    iroha_core::smartcontracts::code::activate_instance(
        authority,
        pool_contract_address(),
        pool_code_hash,
        &mut stx,
    )
    .unwrap();
    for (proposal_id, kind, authorization, electorate) in [
        (
            payout_lifecycle_id,
            payout_lifecycle_kind,
            payout_lifecycle_authorization,
            payout_lifecycle_electorate,
        ),
        (
            policy_proposal_id,
            policy_kind,
            policy_authorization,
            policy_electorate,
        ),
    ] {
        stx.world.governance_proposals_mut().insert(
            proposal_id,
            iroha_core::state::GovernanceProposalRecord {
                proposer: authority.clone(),
                kind,
                created_height: TEST_REFERENDUM_START_HEIGHT,
                status: iroha_core::state::GovernanceProposalStatus::Enacted,
                pipeline: iroha_core::state::GovernancePipeline::default(),
                parliament_snapshot: Some(iroha_core::state::GovernanceParliamentSnapshot {
                    selection_epoch: 1,
                    beacon: [0x55; 32],
                    roster_root,
                    bodies: bodies.clone(),
                }),
                finalization_evidence: Some(GovernanceFinalizationEvidence {
                    proposal_id,
                    referendum_id: authorization.finalization.referendum_id,
                    finalized_at_height: authorization.finalization.finalized_at_height,
                    mode: VotingMode::Plain,
                    approve: authorization.finalization.approve,
                    reject: authorization.finalization.reject,
                    abstain: authorization.finalization.abstain,
                    min_turnout: authorization.finalization.min_turnout,
                    approval_threshold_numerator: authorization
                        .finalization
                        .approval_threshold_numerator,
                    approval_threshold_denominator: authorization
                        .finalization
                        .approval_threshold_denominator,
                    approved: authorization.finalization.approved,
                }),
                enacted_at_height: Some(authorization.enacted_at_height),
            },
        );
        let referendum_id = hex::encode(proposal_id);
        stx.world.governance_referenda_mut().insert(
            referendum_id.clone(),
            iroha_core::state::GovernanceReferendumRecord {
                h_start: authorization.referendum_window.lower,
                h_end: authorization.referendum_window.upper,
                status: iroha_core::state::GovernanceReferendumStatus::Closed,
                mode: iroha_core::state::GovernanceReferendumMode::Plain,
            },
        );
        let mut approvals = iroha_core::state::GovernanceStageApprovals::default();
        for body in [
            ParliamentBody::RulesCommittee,
            ParliamentBody::AgendaCouncil,
            ParliamentBody::InterestPanel,
            ParliamentBody::ReviewPanel,
            ParliamentBody::PolicyJury,
            ParliamentBody::OversightCommittee,
            ParliamentBody::FmaCommittee,
        ] {
            approvals
                .ensure_stage(body, 1, 1, 10_000)
                .record(authority.clone());
        }
        approvals.approval_gate_height = Some(electorate.approval_gate_height);
        approvals.validation_fee_plain_electorate_snapshot = Some(electorate);
        stx.world
            .governance_stage_approvals_mut()
            .insert(referendum_id, approvals);
    }
    stx.world
        .parameters_mut_for_testing()
        .get_mut()
        .set_parameter(Parameter::Custom(custom_registry));
    stx.apply();
    block.commit().unwrap();
}
fn metadata_for_policy(policy: &ValidationFeePolicyV1, fee_instruction_index: usize) -> Metadata {
    let mut metadata = Metadata::default();
    metadata.insert(
        VALIDATION_FEE_POLICY_VERSION_METADATA_KEY.parse().unwrap(),
        Json::new(policy.policy_version),
    );
    metadata.insert(
        VALIDATION_FEE_POLICY_HASH_METADATA_KEY.parse().unwrap(),
        Json::new(hex::encode(policy.policy_hash().unwrap())),
    );
    metadata.insert(
        VALIDATION_FEE_INSTRUCTION_INDEX_METADATA_KEY
            .parse()
            .unwrap(),
        Json::new(u64::try_from(fee_instruction_index).unwrap()),
    );
    metadata
}
fn signed_transfer(
    state: &Arc<State>,
    user: &AccountId,
    user_key_pair: &KeyPair,
    recipient: &AccountId,
    fee_asset: &AssetDefinitionId,
    policy: &ValidationFeePolicyV1,
    include_fee: bool,
) -> SignedTransaction {
    let principal = Transfer::asset_quantity(
        AssetId::new(fee_asset.clone(), user.clone()),
        1_u32,
        recipient.clone(),
    );
    let mut instructions: Vec<InstructionBox> = vec![principal.into()];
    if include_fee {
        instructions.push(
            Transfer::asset_quantity(
                AssetId::new(fee_asset.clone(), user.clone()),
                policy.fee.clone(),
                validation_fee_policy_treasury(policy),
            )
            .into(),
        );
    }
    let metadata = if include_fee {
        metadata_for_policy(policy, 1)
    } else {
        Metadata::default()
    };
    TransactionBuilder::new(
        state.chain_id.clone(),
        user.clone(),
        iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
    )
    .with_instructions(instructions)
    .with_metadata(metadata)
    .sign(user_key_pair.private_key())
}
async fn submit_via_public_transaction_handler(
    app: crate::SharedAppState,
    transaction: SignedTransaction,
) -> axum::response::Response {
    use axum::{extract::State as AxumState, response::IntoResponse};
    crate::handler_post_transaction(
        AxumState(app),
        axum::http::HeaderMap::new(),
        None,
        crate::utils::extractors::JsonOrNoritoVersioned(transaction),
    )
    .await
    .into_response()
}
async fn submit_via_public_transaction_batch_handler(
    app: crate::SharedAppState,
    transactions: Vec<SignedTransaction>,
) -> axum::http::StatusCode {
    use axum::extract::State as AxumState;
    let payloads = transactions
        .iter()
        .map(iroha_version::codec::EncodeVersioned::encode_versioned)
        .collect::<Vec<_>>();
    let body = norito::to_bytes(&payloads).unwrap();
    crate::handler_post_transactions_batch(
        AxumState(app),
        axum::http::HeaderMap::new(),
        crate::utils::extractors::NoritoBytes(axum::body::Bytes::from(body)),
    )
    .await
    .unwrap()
    .status()
}
async fn submit_via_public_transaction_batch_http(
    app: crate::SharedAppState,
    transactions: Vec<SignedTransaction>,
) -> axum::http::StatusCode {
    use tower::ServiceExt as _;
    let payloads = transactions
        .iter()
        .map(iroha_version::codec::EncodeVersioned::encode_versioned)
        .collect::<Vec<_>>();
    let body = norito::to_bytes(&payloads).unwrap();
    let router = axum::Router::new()
        .route(
            iroha_torii_shared::uri::TRANSACTIONS_BATCH,
            axum::routing::post(crate::handler_post_transactions_batch),
        )
        .with_state(app);
    let request = axum::http::Request::builder()
        .method(axum::http::Method::POST)
        .uri(iroha_torii_shared::uri::TRANSACTIONS_BATCH)
        .header(
            axum::http::header::CONTENT_TYPE,
            crate::utils::NORITO_MIME_TYPE,
        )
        .body(axum::body::Body::from(body))
        .unwrap();
    router.oneshot(request).await.unwrap().status()
}
fn validate_single_queued_transaction_in_block(
    state: &Arc<State>,
    queue: &Arc<Queue>,
    height: u64,
) -> String {
    let max_txs_in_block = NonZeroUsize::new(1024).unwrap();
    let mut guards = Vec::new();
    queue.get_transactions_for_block(&state.view(), max_txs_in_block, &mut guards);
    assert_eq!(guards.len(), 1);
    let accepted = guards
        .iter()
        .map(TransactionGuard::clone_accepted)
        .next()
        .unwrap();
    let mut block = state.block(block_header(height, 1_700_000_002_000 + height));
    let mut ivm_cache = IvmCache::new();
    let (_, result) = block.validate_transaction(accepted, &mut ivm_cache);
    match result {
        Ok(_) => "ok".to_string(),
        Err(error) => format!("{error:?}"),
    }
}
#[tokio::test]
async fn torii_raw_fee_asset_transfer_reaches_validator_fee_admission() {
    let (state, user, user_key_pair, recipient, treasury, fee_asset) = test_state();
    let chain_id = Arc::new(state.chain_id.clone());
    let genesis_hash = commit_empty_genesis_like_block(&state);
    let policy = validation_fee_policy(&state, &user, fee_asset.clone(), treasury, genesis_hash);
    install_validation_fee_policy(&state, &user, &user_key_pair, policy.clone());
    let missing_fee_queue = queue();
    let missing_fee_tx = signed_transfer(
        &state,
        &user,
        &user_key_pair,
        &recipient,
        &fee_asset,
        &policy,
        false,
    );
    handle_transaction(
        Arc::clone(&chain_id),
        Arc::clone(&missing_fee_queue),
        Arc::clone(&state),
        missing_fee_tx,
    )
    .await
    .unwrap();
    let missing_fee_error = validate_single_queued_transaction_in_block(
        &state,
        &missing_fee_queue,
        TEST_ACTIVE_VALIDATION_HEIGHT,
    );
    let expected_missing_fee =
        format!("missing validation-fee transfer of {TEST_VALIDATION_FEE_MINOR_UNITS} minor units");
    assert!(missing_fee_error.contains(&expected_missing_fee));
    let exact_fee_queue = queue();
    let exact_fee_tx = signed_transfer(
        &state,
        &user,
        &user_key_pair,
        &recipient,
        &fee_asset,
        &policy,
        true,
    );
    handle_transaction(
        Arc::clone(&chain_id),
        Arc::clone(&exact_fee_queue),
        Arc::clone(&state),
        exact_fee_tx,
    )
    .await
    .unwrap();
    let exact_fee_result = validate_single_queued_transaction_in_block(
        &state,
        &exact_fee_queue,
        TEST_ACTIVE_VALIDATION_HEIGHT,
    );
    assert_eq!(exact_fee_result, "ok");
}
#[tokio::test]
async fn torii_native_multisig_signed_fee_coordinate_resolves_nested_context() {
    let (state, user, user_key_pair, recipient, treasury, fee_asset) = test_state();
    let chain_id = Arc::new(state.chain_id.clone());
    let genesis_hash = commit_empty_genesis_like_block(&state);
    let policy = validation_fee_policy(
        &state,
        &user,
        fee_asset.clone(),
        treasury.clone(),
        genesis_hash,
    );
    install_validation_fee_policy(&state, &user, &user_key_pair, policy.clone());
    let (multisig, _) = account(4, "derive validation-fee multisig account");
    let proposal = || {
        MultisigPropose::new(
            multisig.clone(),
            vec![
                Transfer::asset_quantity(
                    AssetId::new(fee_asset.clone(), multisig.clone()),
                    1_u32,
                    recipient.clone(),
                )
                .into(),
                Transfer::asset_quantity(
                    AssetId::new(fee_asset.clone(), multisig.clone()),
                    policy.fee.clone(),
                    treasury.clone(),
                )
                .into(),
                ValidationFeeMultisigMarkerV1::new(
                    policy.policy_version,
                    policy.policy_hash().unwrap(),
                    1,
                    None,
                )
                .into_instruction(),
            ],
            None,
        )
    };
    let signed = |instructions: Vec<InstructionBox>, coordinate| {
        TransactionBuilder::new(
            state.chain_id.clone(),
            user.clone(),
            iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
        )
        .with_instructions(instructions)
        .with_metadata(metadata_for_policy(&policy, coordinate))
        .sign(user_key_pair.private_key())
    };
    let exact_queue = queue();
    handle_transaction(
        Arc::clone(&chain_id),
        Arc::clone(&exact_queue),
        Arc::clone(&state),
        signed(vec![proposal().into()], 1),
    )
    .await
    .unwrap();
    let exact_result = validate_single_queued_transaction_in_block(
        &state,
        &exact_queue,
        TEST_ACTIVE_VALIDATION_HEIGHT,
    );
    assert!(!exact_result.contains("validation-fee admission rejected transaction"));
    let wrong_queue = queue();
    handle_transaction(
        Arc::clone(&chain_id),
        Arc::clone(&wrong_queue),
        Arc::clone(&state),
        signed(vec![proposal().into()], 0),
    )
    .await
    .unwrap();
    let wrong_result = validate_single_queued_transaction_in_block(
        &state,
        &wrong_queue,
        TEST_ACTIVE_VALIDATION_HEIGHT,
    );
    assert!(wrong_result.contains("metadata and signed multisig validation-fee marker disagree"));
    let ambiguous_queue = queue();
    let xor = AssetDefinitionId::new(
        DomainId::try_new("fees", "paynet").unwrap(),
        "xor".parse().unwrap(),
    );
    handle_transaction(
        chain_id,
        Arc::clone(&ambiguous_queue),
        Arc::clone(&state),
        signed(
            vec![
                proposal().into(),
                Transfer::asset_quantity(AssetId::new(xor, user.clone()), 1_u32, recipient.clone())
                    .into(),
            ],
            1,
        ),
    )
    .await
    .unwrap();
    let ambiguous_result = validate_single_queued_transaction_in_block(
        &state,
        &ambiguous_queue,
        TEST_ACTIVE_VALIDATION_HEIGHT,
    );
    assert!(ambiguous_result.contains("matches multiple transfer contexts"));
}
fn test_app_with_active_policy() -> (
    crate::SharedAppState,
    AccountId,
    KeyPair,
    AccountId,
    ValidationFeePolicyV1,
) {
    let (app, user, user_key_pair, recipient, treasury, fee_asset) = test_app_state();
    let genesis_hash = commit_empty_genesis_like_block(&app.state);
    let policy =
        validation_fee_policy(&app.state, &user, fee_asset.clone(), treasury, genesis_hash);
    install_validation_fee_policy(&app.state, &user, &user_key_pair, policy.clone());
    (app, user, user_key_pair, recipient, policy)
}
#[tokio::test]
async fn public_transaction_handler_requires_authoritative_queue_plan_transport() {
    let (app, user, user_key_pair, recipient, policy) = test_app_with_active_policy();
    let exact_fee_tx = signed_transfer(
        &app.state,
        &user,
        &user_key_pair,
        &recipient,
        &validation_fee_policy_asset(&policy),
        &policy,
        true,
    );
    let response = submit_via_public_transaction_handler(Arc::clone(&app), exact_fee_tx).await;
    assert_eq!(
        response.status(),
        axum::http::StatusCode::SERVICE_UNAVAILABLE
    );
    assert_eq!(app.queue.active_len(), 0);
    #[cfg(any(feature = "p2p_ws", feature = "connect"))]
    let expected_reject_code = "route_unavailable";
    #[cfg(not(any(feature = "p2p_ws", feature = "connect")))]
    let expected_reject_code = "queue_plan_synced_transport_unavailable";
    assert_eq!(
        response
            .headers()
            .get("x-iroha-reject-code")
            .and_then(|value| value.to_str().ok()),
        Some(expected_reject_code)
    );
}
#[derive(Clone, Copy)]
enum PublicBatchSurface {
    Handler,
    Http,
}
async fn submit_public_batch(
    surface: PublicBatchSurface,
    app: crate::SharedAppState,
    transaction: SignedTransaction,
) -> axum::http::StatusCode {
    match surface {
        PublicBatchSurface::Handler => {
            submit_via_public_transaction_batch_handler(app, vec![transaction]).await
        }
        PublicBatchSurface::Http => {
            submit_via_public_transaction_batch_http(app, vec![transaction]).await
        }
    }
}
async fn assert_public_batch_reaches_validation_fee_admission(surface: PublicBatchSurface) {
    let (missing_fee_app, user, user_key_pair, recipient, policy) = test_app_with_active_policy();
    let missing_fee_transaction = signed_transfer(
        &missing_fee_app.state,
        &user,
        &user_key_pair,
        &recipient,
        &validation_fee_policy_asset(&policy),
        &policy,
        false,
    );
    assert_eq!(
        submit_public_batch(
            surface,
            Arc::clone(&missing_fee_app),
            missing_fee_transaction,
        )
        .await,
        axum::http::StatusCode::ACCEPTED
    );
    let missing_fee_error = validate_single_queued_transaction_in_block(
        &missing_fee_app.state,
        &missing_fee_app.queue,
        TEST_ACTIVE_VALIDATION_HEIGHT,
    );
    let expected_missing_fee =
        format!("missing validation-fee transfer of {TEST_VALIDATION_FEE_MINOR_UNITS} minor units");
    assert!(missing_fee_error.contains(&expected_missing_fee));
    let (exact_fee_app, user, user_key_pair, recipient, policy) = test_app_with_active_policy();
    let exact_fee_transaction = signed_transfer(
        &exact_fee_app.state,
        &user,
        &user_key_pair,
        &recipient,
        &validation_fee_policy_asset(&policy),
        &policy,
        true,
    );
    assert_eq!(
        submit_public_batch(surface, Arc::clone(&exact_fee_app), exact_fee_transaction).await,
        axum::http::StatusCode::ACCEPTED
    );
    assert_eq!(
        validate_single_queued_transaction_in_block(
            &exact_fee_app.state,
            &exact_fee_app.queue,
            TEST_ACTIVE_VALIDATION_HEIGHT,
        ),
        "ok"
    );
}
#[tokio::test]
async fn public_batch_surfaces_reach_validation_fee_admission() {
    for surface in [PublicBatchSurface::Handler, PublicBatchSurface::Http] {
        assert_public_batch_reaches_validation_fee_admission(surface).await;
    }
}
