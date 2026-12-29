use std::str::FromStr as _;

use iroha_crypto::{Algorithm, Hash, KeyPair};
use iroha_data_model::{
    ChainId,
    asset::{AssetDefinitionId, AssetId},
    domain::DomainId,
    events::execute_trigger::ExecuteTriggerEventFilter,
    isi::{
        InstructionBox, Transfer, TransferAssetBatchEntry,
        offline::{RedeemKagemushaRecursiveV4, TopUpKagemushaRecursiveV4},
        repo::RepoMarginCallIsi,
        settlement::{SettlementLeg, SettlementPlan},
    },
    offline::{
        KAGEMUSHA_CONFIDENTIAL_PROOF_BACKEND, KAGEMUSHA_RECURSIVE_SPEND_OPERATION_LIMBS_V4,
        KAGEMUSHA_RECURSIVE_SPEND_PASTA_CYCLE_BACKEND_V4,
        KAGEMUSHA_RECURSIVE_SPEND_PASTA_CYCLE_PROOF_ENVELOPE_VERSION_V4,
        KAGEMUSHA_RECURSIVE_SPEND_PASTA_CYCLE_TRANSCRIPT_V4,
        KAGEMUSHA_RECURSIVE_SPEND_STATE_VECTOR_LAYOUT_VERSION_V2,
        KAGEMUSHA_RECURSIVE_SPEND_STATE_VECTOR_LIMBS_V2,
        KAGEMUSHA_RECURSIVE_SPEND_STEP_EP_CIRCUIT_ID_V4,
        KAGEMUSHA_RECURSIVE_SPEND_STEP_EQ_CIRCUIT_ID_V4, KAGEMUSHA_RECURSIVE_SPEND_WIRE_VERSION_V4,
        KagemushaAndroidKeyMintHardwareAssertionV1, KagemushaOnlineHardwareAssertionV1,
        KagemushaPastaCycleParityV1, KagemushaPastaCycleProofEnvelopeV4,
        KagemushaRecursiveSpendArtifactBindingV4, KagemushaRecursiveSpendBranchClaimV2,
        KagemushaRecursiveSpendBundleV4, KagemushaRecursiveSpendOperationVectorV4,
        KagemushaRecursiveSpendProofV4, KagemushaRecursiveSpendPublicStatementV4,
        KagemushaRecursiveSpendRedeemRequestV4, KagemushaRecursiveSpendRedeemUnsignedV4,
        KagemushaRecursiveSpendRedemptionIntentV4, KagemushaRecursiveSpendStateBoundaryV2,
        KagemushaRecursiveSpendTopUpAnchorRefV2, KagemushaRecursiveSpendTopUpRequestV4,
        KagemushaRecursiveSpendTopUpUnsignedV4, KagemushaRequestAuthorizationV2,
        KagemushaScaledAmountV2, KagemushaSpendableNoteDescriptorV2,
        KagemushaUnshieldPublicInputsBindingV2, kagemusha_confidential_amount_encoding_v2,
        kagemusha_recursive_spend_verifier_key_id_v4,
    },
    prelude::Register,
    proof::{ProofAttachment, ProofBox, VerifyingKeyId},
    repo::{RepoCashLeg, RepoCollateralLeg, RepoGovernance},
    transaction::{
        Executable, IvmBytecode, IvmProved, TransactionBuilder, executable::ContractInvocation,
    },
    trigger::{
        Trigger,
        action::{Action, Repeats},
    },
    validation_fee::{
        VALIDATION_FEE_INSTRUCTION_INDEX_METADATA_KEY, VALIDATION_FEE_POLICY_HASH_METADATA_KEY,
        VALIDATION_FEE_POLICY_SCHEMA_VERSION, VALIDATION_FEE_POLICY_VERSION_METADATA_KEY,
        VALIDATION_FEE_TRANSFER_ENTRY_INDEX_METADATA_KEY, ValidationFeeFinalizationEvidenceV1,
        ValidationFeeGovernanceVotingModeV1, ValidationFeeGovernanceWindowV1,
        ValidationFeeParliamentAuthorizationV1, ValidationFeePayoutLifecycleReferenceV1,
        ValidationFeePolicyRegistryEntryV1, ValidationFeePolicyRegistryV1,
        ValidationFeeTreasuryPayoutRecipientV1,
    },
};
use iroha_executor_data_model::isi::multisig::{MultisigApprove, MultisigPropose};
use iroha_primitives::json::Json;

use super::*;

const TEST_VALIDATION_FEE_ASSET_SCALE: u8 =
    iroha_data_model::validation_fee::VALIDATION_FEE_DS_SCALE;
const TEST_VALIDATION_FEE_MINOR_UNITS: u64 = 10;
const TEST_REFERENDUM_START_HEIGHT: u64 = 10;
const TEST_POLICY_EFFECTIVE_HEIGHT: u64 = TEST_REFERENDUM_START_HEIGHT
    + 3_600
    + iroha_data_model::validation_fee::VALIDATION_FEE_POLICY_ACTIVATION_DELAY_BLOCKS;

fn key_pair(seed: u8) -> KeyPair {
    KeyPair::try_from_seed(vec![seed; 32], Algorithm::Ed25519).expect("key pair")
}

fn account(seed: u8) -> AccountId {
    let key_pair = key_pair(seed);
    AccountId::new(key_pair.public_key().clone())
}

fn asset_definition(name: &str) -> AssetDefinitionId {
    AssetDefinitionId::new(
        DomainId::try_new("fees", "paynet").expect("domain id"),
        Name::from_str(name).expect("asset name"),
    )
}

fn fee_asset() -> AssetDefinitionId {
    asset_definition("fee_token")
}

fn policy(treasury: &AccountId) -> ValidationFeePolicyV1 {
    ValidationFeePolicyV1 {
        schema_version: VALIDATION_FEE_POLICY_SCHEMA_VERSION,
        chain_id: "generic-testnet".into(),
        genesis_hash: [7; 32],
        policy_version: 1,
        previous_policy_hash: None,
        ds_asset_id: fee_asset(),
        ds_scale: TEST_VALIDATION_FEE_ASSET_SCALE,
        fee: iroha_data_model::validation_fee::initial_validation_fee_amount(),
        treasury_account_id: treasury.clone(),
        charging_mode: ValidationFeeChargingMode::PerQualifyingTransferInstruction,
        effective_from_height: TEST_POLICY_EFFECTIVE_HEIGHT,
        expires_after_height: TEST_POLICY_EFFECTIVE_HEIGHT.checked_add(100),
        exemption_classes: Vec::new(),
        treasury_payout_binding: None,
    }
}

fn xor_asset() -> AssetDefinitionId {
    asset_definition("xor")
}

fn test_contract_address() -> iroha_data_model::smart_contract::ContractAddress {
    iroha_data_model::smart_contract::ContractAddress::derive(
        iroha_config::parameters::defaults::common::chain_discriminant(),
        &account(9),
        42,
        iroha_data_model::nexus::DataSpaceId::UNIVERSAL,
    )
    .expect("test contract address")
}

fn treasury_payout_binding(
    contract_address: iroha_data_model::smart_contract::ContractAddress,
    code: &[u8],
) -> ValidationFeeTreasuryPayoutBindingV1 {
    let treasury = contract_address.subject_id();
    ValidationFeeTreasuryPayoutBindingV1 {
        contract_address,
        code_hash: <[u8; 32]>::from(Sha256::digest(code)),
        entrypoint: "autonomous_validation_fee_tick"
            .parse()
            .expect("payout entrypoint"),
        treasury_account_id: treasury,
        sbd_asset_id: fee_asset(),
        xor_asset_id: xor_asset(),
        pool_vault_account_id: account(2),
        batch_sbd: iroha_data_model::validation_fee::validation_fee_payout_batch_sbd(),
        min_xor_out: Quantity::from(4_u64),
        max_xor_out: Quantity::from(100_u64),
        recipients: (3..=6)
            .map(|seed| ValidationFeeTreasuryPayoutRecipientV1 {
                account_id: account(seed),
                share: "0.25".parse().expect("validator share"),
            })
            .collect(),
    }
}

fn policy_with_treasury_payout_lifecycle(
    binding: ValidationFeeTreasuryPayoutBindingV1,
) -> ValidationFeePolicyV1 {
    let mut policy = policy(&binding.treasury_account_id);
    policy
        .exemption_classes
        .push(VALIDATION_FEE_TREASURY_PAYOUT_EXEMPTION_CLASS.to_string());
    policy.treasury_payout_binding = Some(binding);
    policy
}

fn policy_fee_asset(policy: &ValidationFeePolicyV1) -> AssetDefinitionId {
    policy.ds_asset_id.clone()
}

fn assert_malformed_credit_balance(
    result: Result<Quantity, ValidationFeeAdmissionError>,
    label: &str,
) {
    assert!(
        matches!(
            result,
            Err(ValidationFeeAdmissionError::MalformedCreditBalance { .. })
        ),
        "{label}"
    );
}

fn assert_not_permitted_contains<T: core::fmt::Debug>(
    result: Result<T, TransactionRejectionReason>,
    expected: &str,
    label: &str,
) {
    let error = result.expect_err(label);
    assert!(
        matches!(error, TransactionRejectionReason::Validation(
            ValidationFail::NotPermitted(ref message)
        ) if message.contains(expected)),
        "{label}: {error:?}"
    );
}

fn successor_policy(previous: &ValidationFeePolicyV1) -> ValidationFeePolicyV1 {
    let mut policy = previous.clone();
    policy.policy_version += 1;
    policy.previous_policy_hash = Some(previous.policy_hash().expect("previous policy hash"));
    policy.effective_from_height += 100;
    policy.expires_after_height = Some(policy.effective_from_height + 100);
    policy
}

fn test_parliament_bodies() -> iroha_data_model::governance::types::ParliamentBodies {
    use iroha_data_model::governance::types::{ParliamentBodies, ParliamentBody, ParliamentRoster};

    let member = account(250);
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
    ParliamentBodies {
        selection_epoch: 1,
        rosters,
    }
}

fn test_roster_root() -> [u8; 32] {
    let encoded = norito::to_bytes(&test_parliament_bodies()).expect("encode Parliament bodies");
    let digest = Blake2b512::digest(encoded);
    let mut root = [0; 32];
    root.copy_from_slice(&digest[..32]);
    root
}

fn test_plain_electorate_snapshot(
    proposal_id: [u8; 32],
    captured_at_height: u64,
    approval_gate_height: u64,
    rules: &ValidationFeePlainElectorateRulesV1,
) -> ValidationFeePlainElectorateSnapshotV1 {
    ValidationFeePlainElectorateSnapshotV1::from_canonical_members(
        proposal_id,
        account(250),
        captured_at_height,
        approval_gate_height,
        vec![ValidationFeePlainElectorateMemberV1 {
            account_id: account(250),
            bonded_height: approval_gate_height,
            bonded_amount: rules.citizenship_amount.clone(),
        }],
    )
    .expect("canonical test PLAIN electorate snapshot")
}

fn test_authorization(
    proposal_id: [u8; 32],
    policy_effective_height: u64,
) -> ValidationFeeParliamentAuthorizationV1 {
    let rules = test_plain_electorate_rules();
    let enacted_at_height = policy_effective_height
        .checked_sub(
            iroha_data_model::validation_fee::VALIDATION_FEE_POLICY_ACTIVATION_DELAY_BLOCKS,
        )
        .expect("test policy leaves the full activation delay");
    let lower = enacted_at_height
        .checked_sub(rules.ballot_duration_blocks)
        .expect("test policy leaves the full referendum window");
    let upper = enacted_at_height
        .checked_sub(1)
        .expect("test referendum end");
    let approval_gate_height = lower.checked_sub(1).expect("test approval gate");
    let electorate =
        test_plain_electorate_snapshot(proposal_id, lower, approval_gate_height, &rules);
    ValidationFeeParliamentAuthorizationV1 {
        proposal_id,
        proposal_fingerprint: proposal_id,
        proposal_time_roster_root: test_roster_root(),
        plain_electorate_snapshot_root: electorate.roster_root,
        plain_electorate_snapshot_member_count: electorate.member_count,
        plain_electorate_snapshot_captured_at_height: electorate.captured_at_height,
        plain_electorate_snapshot_approval_gate_height: electorate.approval_gate_height,
        referendum_window: ValidationFeeGovernanceWindowV1 { lower, upper },
        finalization: ValidationFeeFinalizationEvidenceV1 {
            referendum_id: proposal_id,
            finalized_at_height: upper,
            mode: ValidationFeeGovernanceVotingModeV1::Plain,
            approve: 1,
            reject: 0,
            abstain: 0,
            min_turnout: 1,
            approval_threshold_numerator: 1,
            approval_threshold_denominator: 2,
            approved: true,
        },
        enacted_at_height,
    }
}

fn test_plain_electorate_rules() -> ValidationFeePlainElectorateRulesV1 {
    ValidationFeePlainElectorateRulesV1 {
        voting_asset_id: "5dHF5UNffENuEg9mhjYwY1jcZ1K5"
            .parse()
            .expect("voting asset id"),
        bond_escrow_account: account(251),
        slash_receiver_account: account(252),
        ballot_amount: 150_u64.into(),
        ballot_duration_blocks: 3_600,
        citizenship_amount: 10_000_u64.into(),
        max_members: VALIDATION_FEE_PLAIN_MAX_MEMBERS_V1,
        conviction_step_blocks: 100,
        max_conviction: 6,
        min_turnout: 1,
        approval_threshold_numerator: 1,
        approval_threshold_denominator: 2,
        eligibility_rule:
            ValidationFeePlainElectorateEligibilityRuleV1::ProposalOperatorAtOrBeforeGateOthersAfterGate,
    }
}

fn policy_registry(policies: &[ValidationFeePolicyV1]) -> ValidationFeePolicyRegistryV1 {
    let registered_policies = policies
        .iter()
        .map(|policy| {
            use iroha_data_model::governance::types::{
                ProposalKind, ValidationFeePayoutLifecycleProposal, ValidationFeePolicyProposal,
            };

            let plain_electorate_rules = test_plain_electorate_rules();
            let payout_lifecycle = policy.treasury_payout_binding.as_ref().map(|binding| {
                let lifecycle_seal = binding
                    .lifecycle_seal()
                    .expect("derive payout lifecycle seal");
                let lifecycle_kind = ProposalKind::ValidationFeePayoutLifecycle(
                    ValidationFeePayoutLifecycleProposal {
                        payout_binding: binding.clone(),
                        plain_electorate_rules: plain_electorate_rules.clone(),
                    },
                );
                let lifecycle_id = lifecycle_kind.fingerprint();
                ValidationFeePayoutLifecycleReferenceV1 {
                    lifecycle_seal,
                    parliament_authorization: test_authorization(
                        lifecycle_id,
                        policy.effective_from_height,
                    ),
                    plain_electorate_rules: plain_electorate_rules.clone(),
                }
            });
            let lifecycle_id = payout_lifecycle
                .as_ref()
                .map(|reference| reference.parliament_authorization.proposal_id);
            let kind = ProposalKind::ValidationFeePolicy(ValidationFeePolicyProposal {
                policy: policy.clone(),
                payout_lifecycle_proposal_id: lifecycle_id,
                plain_electorate_rules: plain_electorate_rules.clone(),
            });
            let proposal_id = kind.fingerprint();
            ValidationFeePolicyRegistryEntryV1::from_enactment(
                policy.clone(),
                plain_electorate_rules,
                test_authorization(proposal_id, policy.effective_from_height),
                payout_lifecycle,
            )
            .expect("registry entry")
        })
        .collect::<Vec<_>>();
    ValidationFeePolicyRegistryV1 {
        registered_policies,
    }
}

fn seed_authorized_proposal(
    kind: iroha_data_model::governance::types::ProposalKind,
    authorization: ValidationFeeParliamentAuthorizationV1,
    state_tx: &mut StateTransaction<'_, '_>,
) {
    use iroha_data_model::{
        governance::types::{GovernanceFinalizationEvidence, ParliamentBody},
        isi::governance::VotingMode,
    };

    let proposal_id = authorization.proposal_id;
    let referendum_id = hex::encode(proposal_id);
    let bodies = test_parliament_bodies();
    let plain_electorate_rules = match &kind {
        iroha_data_model::governance::types::ProposalKind::ValidationFeePolicy(payload) => {
            &payload.plain_electorate_rules
        }
        iroha_data_model::governance::types::ProposalKind::ValidationFeePayoutLifecycle(
            payload,
        ) => &payload.plain_electorate_rules,
        _ => panic!("test authorization requires a validation-fee proposal"),
    };
    let electorate = test_plain_electorate_snapshot(
        proposal_id,
        authorization.plain_electorate_snapshot_captured_at_height,
        authorization.plain_electorate_snapshot_approval_gate_height,
        plain_electorate_rules,
    );
    assert_eq!(
        authorization.plain_electorate_snapshot_anchor_error(&electorate),
        None,
        "test authorization must exactly anchor its retained electorate"
    );
    state_tx.world.governance_proposals.insert(
        proposal_id,
        crate::state::GovernanceProposalRecord {
            proposer: account(250),
            kind,
            created_height: 1,
            status: crate::state::GovernanceProposalStatus::Enacted,
            pipeline: crate::state::GovernancePipeline::default(),
            parliament_snapshot: Some(crate::state::GovernanceParliamentSnapshot {
                selection_epoch: 1,
                beacon: [0x44; 32],
                roster_root: authorization.proposal_time_roster_root,
                bodies,
            }),
            finalization_evidence: Some(GovernanceFinalizationEvidence {
                proposal_id,
                referendum_id: proposal_id,
                finalized_at_height: authorization.finalization.finalized_at_height,
                mode: match authorization.finalization.mode {
                    ValidationFeeGovernanceVotingModeV1::Zk => VotingMode::Zk,
                    ValidationFeeGovernanceVotingModeV1::Plain => VotingMode::Plain,
                },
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
    state_tx.world.governance_referenda.insert(
        referendum_id.clone(),
        crate::state::GovernanceReferendumRecord {
            h_start: authorization.referendum_window.lower,
            h_end: authorization.referendum_window.upper,
            status: crate::state::GovernanceReferendumStatus::Closed,
            mode: match authorization.finalization.mode {
                ValidationFeeGovernanceVotingModeV1::Zk => {
                    crate::state::GovernanceReferendumMode::Zk
                }
                ValidationFeeGovernanceVotingModeV1::Plain => {
                    crate::state::GovernanceReferendumMode::Plain
                }
            },
        },
    );
    let mut approvals = crate::state::GovernanceStageApprovals::default();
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
            .record(account(250));
    }
    approvals.approval_gate_height =
        Some(authorization.plain_electorate_snapshot_approval_gate_height);
    approvals.validation_fee_plain_electorate_snapshot = Some(electorate);
    state_tx
        .world
        .governance_stage_approvals
        .insert(referendum_id, approvals);
}

fn install_policy_registry_fixture(
    registry: &ValidationFeePolicyRegistryV1,
    state_tx: &mut StateTransaction<'_, '_>,
) {
    use iroha_data_model::governance::types::{
        ProposalKind, ValidationFeePayoutLifecycleProposal, ValidationFeePolicyProposal,
    };

    for entry in &registry.registered_policies {
        if let (Some(binding), Some(reference)) = (
            entry.policy.treasury_payout_binding.as_ref(),
            entry.payout_lifecycle.as_ref(),
        ) {
            seed_authorized_proposal(
                ProposalKind::ValidationFeePayoutLifecycle(ValidationFeePayoutLifecycleProposal {
                    payout_binding: binding.clone(),
                    plain_electorate_rules: reference.plain_electorate_rules.clone(),
                }),
                reference.parliament_authorization,
                state_tx,
            );
        }
        seed_authorized_proposal(
            ProposalKind::ValidationFeePolicy(ValidationFeePolicyProposal {
                policy: entry.policy.clone(),
                payout_lifecycle_proposal_id: entry
                    .payout_lifecycle
                    .as_ref()
                    .map(|reference| reference.parliament_authorization.proposal_id),
                plain_electorate_rules: entry.plain_electorate_rules.clone(),
            }),
            entry.parliament_authorization,
            state_tx,
        );
    }
    state_tx
        .world
        .parameters
        .get_mut()
        .set_parameter(Parameter::Custom(registry.clone().into_custom_parameter()));
}

fn block_hash(bytes: [u8; 32]) -> HashOf<BlockHeader> {
    HashOf::from_untyped_unchecked(Hash::prehashed(bytes))
}

fn minimal_bound_contract_artifact() -> (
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
        name: "autonomous_validation_fee_tick".to_owned(),
        kind: iroha_data_model::smart_contract::manifest::EntryPointKind::Kotoage,
        params: Vec::new(),
        argument_schema: None,
        return_type: None,
        return_schema: None,
        permission: Some("CanInvokeValidationFeePayout".to_owned()),
        read_keys: Vec::new(),
        write_keys: Vec::new(),
        access_hints_complete: None,
        access_hints_skipped: Vec::new(),
        triggers: Vec::new(),
    };
    let interface = ivm::EmbeddedContractInterfaceV1 {
        seiyaku_name: "ValidationFeePayout".to_owned(),
        compiler_fingerprint: "validation-fee-bound-contract-test".to_owned(),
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
    let mut instructions = Vec::new();
    instructions.extend_from_slice(&ivm::encoding::wide::encode_halt().to_le_bytes());
    let mut artifact = metadata.encode();
    artifact.extend_from_slice(&interface.encode_section());
    artifact.extend_from_slice(&instructions);
    let verified = ivm::verify_contract_artifact(&artifact).expect("valid bound contract artifact");
    (artifact, verified.manifest)
}

fn validation_fee_payout_world(deployer: &AccountId) -> crate::state::World {
    use iroha_data_model::prelude::{Account, AssetDefinition, Domain};

    let contract_domain =
        Domain::new(DomainId::try_new("contracts", "universal").expect("contract domain id"))
            .build(deployer);
    let fee_domain = Domain::new(DomainId::try_new("fees", "paynet").expect("fee-asset domain id"))
        .build(deployer);
    let mut accounts = vec![Account::new(deployer.clone()).build(deployer)];
    accounts.extend((2..=7).map(|seed| Account::new(account(seed)).build(deployer)));
    let fee_definition = AssetDefinition::new(
        fee_asset(),
        NumericSpec::fractional(u32::from(TEST_VALIDATION_FEE_ASSET_SCALE)),
    )
    .build(deployer);
    let xor_definition = AssetDefinition::new(
        xor_asset(),
        NumericSpec::fractional(u32::from(TEST_VALIDATION_FEE_ASSET_SCALE)),
    )
    .build(deployer);
    crate::state::World::with(
        [contract_domain, fee_domain],
        accounts,
        [fee_definition, xor_definition],
    )
}

fn install_active_bound_validation_fee_policy(
    state_tx: &mut StateTransaction<'_, '_>,
    deployer: &AccountId,
    deployer_key: &KeyPair,
) -> ValidationFeePolicyV1 {
    use iroha_data_model::{nexus::DataSpaceId, prelude::Account, smart_contract::ContractAddress};

    let deployment_permission: iroha_data_model::permission::Permission =
        iroha_executor_data_model::permission::smart_contract::CanRegisterSmartContractCode.into();
    crate::smartcontracts::Execute::execute(
        iroha_data_model::isi::Grant::account_permission(deployment_permission, deployer.clone()),
        deployer,
        state_tx,
    )
    .expect("grant contract lifecycle authority");
    let (code, manifest) = minimal_bound_contract_artifact();
    let code_hash =
        crate::smartcontracts::code::register_code_bytes(deployer, code.clone(), state_tx)
            .expect("register contract bytes");
    crate::smartcontracts::code::register_manifest(
        deployer,
        manifest.signed(deployer_key),
        state_tx,
    )
    .expect("register signed contract manifest");
    let contract_address = ContractAddress::derive(
        iroha_config::parameters::defaults::common::chain_discriminant(),
        deployer,
        0,
        DataSpaceId::UNIVERSAL,
    )
    .expect("contract address");
    crate::smartcontracts::code::activate_instance(
        deployer,
        contract_address.clone(),
        code_hash,
        state_tx,
    )
    .expect("activate contract instance");

    let binding = treasury_payout_binding(contract_address, &code);
    crate::smartcontracts::Execute::execute(
        Register::account(Account::new(binding.treasury_account_id.clone())),
        deployer,
        state_tx,
    )
    .expect("register immutable contract subject account");
    let policy = policy_with_treasury_payout_lifecycle(binding);
    install_policy_registry_fixture(&policy_registry(std::slice::from_ref(&policy)), state_tx);
    policy
}

fn minor_units(value: u64) -> Quantity {
    quantity_from_policy_minor_units(value, TEST_VALIDATION_FEE_ASSET_SCALE)
        .expect("validation-fee fixture minor units fit Quantity")
}

fn transfer(
    from: &AccountId,
    asset_definition: &AssetDefinitionId,
    amount: Quantity,
    to: &AccountId,
) -> InstructionBox {
    Transfer::asset_quantity(
        AssetId::new(asset_definition.clone(), from.clone()),
        amount,
        to.clone(),
    )
    .into()
}

fn canonical_treasury_payout_plan(
    binding: &ValidationFeeTreasuryPayoutBindingV1,
    xor_out: Quantity,
) -> Vec<InstructionBox> {
    let payout0 = xor_out
        .try_mul_decimal(&binding.recipients[0].share)
        .expect("first exact validator share");
    let payout1 = xor_out
        .try_mul_decimal(&binding.recipients[1].share)
        .expect("second exact validator share");
    let payout2 = xor_out
        .try_mul_decimal(&binding.recipients[2].share)
        .expect("third exact validator share");
    let payout3 = xor_out
        .checked_sub(&payout0)
        .and_then(|remaining| remaining.checked_sub(&payout1))
        .and_then(|remaining| remaining.checked_sub(&payout2))
        .expect("deterministic final-validator remainder");
    let payouts = [payout0, payout1, payout2, payout3];
    let mut instructions = vec![
        transfer(
            &binding.treasury_account_id,
            &binding.sbd_asset_id,
            binding.batch_sbd.clone(),
            &binding.pool_vault_account_id,
        ),
        transfer(
            &binding.pool_vault_account_id,
            &binding.xor_asset_id,
            xor_out.clone(),
            &binding.treasury_account_id,
        ),
    ];
    instructions.extend(
        binding
            .recipients
            .iter()
            .zip(payouts)
            .map(|(recipient, amount)| {
                transfer(
                    &binding.treasury_account_id,
                    &binding.xor_asset_id,
                    amount,
                    &recipient.account_id,
                )
            }),
    );
    instructions
}

fn ordered_treasury_payout_plan(
    binding: &ValidationFeeTreasuryPayoutBindingV1,
    instructions: &[InstructionBox],
) -> Vec<(AccountId, InstructionBox)> {
    instructions
        .iter()
        .cloned()
        .map(|instruction| (binding.treasury_account_id.clone(), instruction))
        .collect()
}

fn assert_treasury_payout_plan_mismatch(
    binding: &ValidationFeeTreasuryPayoutBindingV1,
    groups: &std::collections::BTreeMap<AccountId, Vec<InstructionBox>>,
    ordered: &[(AccountId, InstructionBox)],
) {
    assert!(matches!(
        validate_treasury_payout_effect_plan(groups, ordered, binding),
        Err(ValidationFeeAdmissionError::TreasuryPayoutEffectPlanMismatch { .. })
            | Err(ValidationFeeAdmissionError::TreasuryPayoutArithmeticFailure)
    ));
}

fn assert_treasury_payout_plan_rejected_for_plan(
    binding: &ValidationFeeTreasuryPayoutBindingV1,
    authority: &AccountId,
    instructions: Vec<InstructionBox>,
) {
    let groups = std::collections::BTreeMap::from([(authority.clone(), instructions.clone())]);
    assert_treasury_payout_plan_mismatch(
        binding,
        &groups,
        &ordered_treasury_payout_plan(binding, &instructions),
    );
}

fn kagemusha_artifact_binding() -> KagemushaRecursiveSpendArtifactBindingV4 {
    KagemushaRecursiveSpendArtifactBindingV4 {
        version: KAGEMUSHA_RECURSIVE_SPEND_WIRE_VERSION_V4,
        generation: "validation-fee-kagemusha-v4".to_owned(),
        manifest_sha256: [0xA1; 32],
    }
}

fn kagemusha_authorization(
    authority: AccountId,
    asset_definition_id: AssetDefinitionId,
    operation_id: [u8; 32],
    payload_digest: [u8; 32],
) -> KagemushaRequestAuthorizationV2 {
    KagemushaRequestAuthorizationV2 {
        authority,
        device_id: "validation-fee-kagemusha-device".to_owned(),
        asset_definition_id,
        operation_id,
        issued_at_ms: 1,
        expires_at_ms: 2,
        nonce: [0xA2; 32],
        payload_digest,
        registration_hash: [0xA3; 32],
        hardware_assertion: KagemushaOnlineHardwareAssertionV1::AndroidKeyMint(
            KagemushaAndroidKeyMintHardwareAssertionV1 {
                signature: iroha_data_model::offline::KagemushaDeviceSignatureV2::from_raw_bytes(
                    &[1; 64],
                )
                .expect("canonical low-S fixture signature"),
            },
        ),
    }
}

fn kagemusha_top_up_request(
    asset_definition_id: &AssetDefinitionId,
) -> KagemushaRecursiveSpendTopUpRequestV4 {
    let payer = account(1);
    let chain_id = ChainId::from("generic-testnet");
    let amount = KagemushaScaledAmountV2::new(500, u32::from(TEST_VALIDATION_FEE_ASSET_SCALE))
        .expect("positive top-up amount");
    let operation_id = [0xA4; 32];
    let mut shield_proof = ProofAttachment::new_ref(
        KAGEMUSHA_CONFIDENTIAL_PROOF_BACKEND.into(),
        ProofBox::new(KAGEMUSHA_CONFIDENTIAL_PROOF_BACKEND.to_owned(), vec![0xA5]),
        VerifyingKeyId::new(
            KAGEMUSHA_CONFIDENTIAL_PROOF_BACKEND,
            "validation-fee-topup-shield",
        ),
    );
    shield_proof.vk_commitment = Some([0xA6; 32]);
    let unsigned = KagemushaRecursiveSpendTopUpUnsignedV4 {
        version: KAGEMUSHA_RECURSIVE_SPEND_WIRE_VERSION_V4,
        asset: AssetId::new(asset_definition_id.clone(), payer.clone()),
        amount,
        current_note: KagemushaSpendableNoteDescriptorV2 {
            chain_id,
            asset: asset_definition_id.clone(),
            note_commitment: [0xA7; 32],
            spend_nullifier: [0xA8; 32],
            amount,
        },
        shield_evidence: iroha_data_model::offline::KagemushaTopUpShieldEvidenceV2 {
            initial_root: [0xA9; 32],
            finalized_root: [0xAA; 32],
            leaf_index: 0,
            proof: shield_proof,
        },
        artifact_binding: kagemusha_artifact_binding(),
        operation_id,
    };
    let payload_digest = unsigned.digest().expect("valid top-up payload");
    unsigned
        .into_request(kagemusha_authorization(
            payer,
            asset_definition_id.clone(),
            operation_id,
            payload_digest,
        ))
        .expect("valid top-up request")
}

fn kagemusha_redeem_request(
    asset_definition_id: &AssetDefinitionId,
) -> KagemushaRecursiveSpendRedeemRequestV4 {
    let recipient = account(1);
    let chain_id = ChainId::from("generic-testnet");
    let amount = KagemushaScaledAmountV2::new(500, u32::from(TEST_VALIDATION_FEE_ASSET_SCALE))
        .expect("positive redemption amount");
    let operation_id = [0xB1; 32];
    let topup_anchor_ref = KagemushaRecursiveSpendTopUpAnchorRefV2 {
        topup_operation_id: [0xB2; 32],
        anchor_digest: [0xB3; 32],
    };
    let branch_claim = KagemushaRecursiveSpendBranchClaimV2::root(topup_anchor_ref.anchor_digest)
        .expect("canonical root branch claim");
    let note = KagemushaSpendableNoteDescriptorV2 {
        chain_id: chain_id.clone(),
        asset: asset_definition_id.clone(),
        note_commitment: [0xB4; 32],
        spend_nullifier: [0xB5; 32],
        amount,
    };
    let binding = kagemusha_artifact_binding();
    let verifier_key_id = kagemusha_recursive_spend_verifier_key_id_v4(
        KagemushaPastaCycleParityV1::StepEq,
        binding.manifest_sha256,
    );
    let statement = KagemushaRecursiveSpendPublicStatementV4 {
        chain_id: chain_id.clone(),
        asset: asset_definition_id.clone(),
        asset_scale: u32::from(TEST_VALIDATION_FEE_ASSET_SCALE),
        final_root: [0xB6; 32],
        next_zero_leaf_index: 1,
        topup_anchor_refs: vec![topup_anchor_ref.clone()],
        proof_step_count: 1,
        peer_hop_count: 0,
        current_note: note.clone(),
        branch_claims: vec![branch_claim.clone()],
        transition: None,
        artifact_binding: binding.clone(),
        verifier_key_id: verifier_key_id.clone(),
    };
    let public_statement_digest = statement.digest().expect("valid public statement");
    let mut state_limbs = vec![0; KAGEMUSHA_RECURSIVE_SPEND_STATE_VECTOR_LIMBS_V2];
    state_limbs[0] = KAGEMUSHA_RECURSIVE_SPEND_STATE_VECTOR_LAYOUT_VERSION_V2;
    let mut operation_limbs = [0; KAGEMUSHA_RECURSIVE_SPEND_OPERATION_LIMBS_V4];
    operation_limbs[0] = 1;
    let bundle = KagemushaRecursiveSpendBundleV4 {
        statement,
        operation: KagemushaRecursiveSpendOperationVectorV4 {
            limbs: operation_limbs,
        },
        recursive_proof: KagemushaRecursiveSpendProofV4 {
            verifier_key_id,
            public_statement_digest,
            proof_envelope: KagemushaPastaCycleProofEnvelopeV4 {
                version: KAGEMUSHA_RECURSIVE_SPEND_PASTA_CYCLE_PROOF_ENVELOPE_VERSION_V4,
                proof_backend: KAGEMUSHA_RECURSIVE_SPEND_PASTA_CYCLE_BACKEND_V4.to_owned(),
                transcript_profile: KAGEMUSHA_RECURSIVE_SPEND_PASTA_CYCLE_TRANSCRIPT_V4.to_owned(),
                step_eq_circuit_id: KAGEMUSHA_RECURSIVE_SPEND_STEP_EQ_CIRCUIT_ID_V4.to_owned(),
                step_ep_circuit_id: KAGEMUSHA_RECURSIVE_SPEND_STEP_EP_CIRCUIT_ID_V4.to_owned(),
                artifact_generation: binding.generation.clone(),
                manifest_sha256: binding.manifest_sha256,
                step_eq_parameter_generation: "validation-fee-eq-params".to_owned(),
                step_ep_parameter_generation: "validation-fee-ep-params".to_owned(),
                step_eq_circuit_params_sha256: [0xB7; 32],
                step_ep_circuit_params_sha256: [0xB8; 32],
                step_eq_verifier_key_sha256: [0xB9; 32],
                step_ep_verifier_key_sha256: [0xBA; 32],
                state_boundary: KagemushaRecursiveSpendStateBoundaryV2::new(state_limbs)
                    .expect("valid state boundary"),
                proof: ProofBox::new(
                    KAGEMUSHA_RECURSIVE_SPEND_PASTA_CYCLE_BACKEND_V4.to_owned(),
                    vec![0xBB],
                ),
            },
        },
    };
    let bundle_digest = bundle.digest().expect("valid recursive bundle");
    let unshield_public_inputs = KagemushaUnshieldPublicInputsBindingV2 {
        input_commitment_0: note.note_commitment,
        input_commitment_1: [0; 32],
        nullifier_0: note.spend_nullifier,
        nullifier_1: [0; 32],
        change_output_commitment: [0; 32],
        root: [0xB6; 32],
        public_amount: kagemusha_confidential_amount_encoding_v2(amount.atomic_units),
        asset_tag: [0xBC; 32],
        chain_tag: [0xBD; 32],
    };
    let redemption = KagemushaRecursiveSpendRedemptionIntentV4 {
        chain_id,
        asset: asset_definition_id.clone(),
        input_note: note,
        parent_branch_claims: vec![branch_claim],
        parent_topup_anchor_refs: vec![topup_anchor_ref],
        parent_proof_step_count: 1,
        parent_peer_hop_count: 0,
        parent_bundle_digest: bundle_digest,
        input_root: [0xB6; 32],
        recipient: recipient.clone(),
        public_amount: amount,
        change_output: None,
        change_artifact_binding: None,
        unshield_public_inputs_digest: unshield_public_inputs
            .digest()
            .expect("valid unshield public inputs"),
        unshield_public_inputs,
        operation_id,
    };
    let mut redeem_proof = ProofAttachment::new_ref(
        KAGEMUSHA_CONFIDENTIAL_PROOF_BACKEND.into(),
        ProofBox::new(KAGEMUSHA_CONFIDENTIAL_PROOF_BACKEND.to_owned(), vec![0xBE]),
        VerifyingKeyId::new(
            KAGEMUSHA_CONFIDENTIAL_PROOF_BACKEND,
            "validation-fee-unshield",
        ),
    );
    redeem_proof.vk_commitment = Some([0xBF; 32]);
    let unsigned = KagemushaRecursiveSpendRedeemUnsignedV4 {
        version: KAGEMUSHA_RECURSIVE_SPEND_WIRE_VERSION_V4,
        bundle,
        recipient: recipient.clone(),
        amount,
        redeem_proof,
        redemption,
        offline_change: None,
        block_height: 10,
        operation_id,
    };
    let payload_digest = unsigned.digest().expect("valid redemption payload");
    unsigned
        .into_request(kagemusha_authorization(
            recipient,
            asset_definition_id.clone(),
            operation_id,
            payload_digest,
        ))
        .expect("valid redemption request")
}

fn repo_initiate(
    agreement: &str,
    initiator: &AccountId,
    counterparty: &AccountId,
    cash_asset: &AssetDefinitionId,
    collateral_asset: &AssetDefinitionId,
) -> RepoIsi {
    RepoIsi::new(
        agreement.parse().expect("repo agreement id"),
        initiator.clone(),
        counterparty.clone(),
        None,
        RepoCashLeg {
            asset_definition_id: cash_asset.clone(),
            quantity: Quantity::from(1_u64),
        },
        RepoCollateralLeg::new(collateral_asset.clone(), Quantity::from(1_u64)),
        0,
        1_000,
        RepoGovernance::with_defaults(0, 0),
    )
}

fn repo_reverse(agreement: &str) -> ReverseRepoIsi {
    ReverseRepoIsi::new(agreement.parse().expect("repo agreement id"))
}

fn settlement_leg(
    asset_definition_id: &AssetDefinitionId,
    from: &AccountId,
    to: &AccountId,
) -> SettlementLeg {
    SettlementLeg::new(asset_definition_id.clone(), 1_u64, from.clone(), to.clone())
}

fn tx(
    authority_seed: u8,
    instructions: Vec<InstructionBox>,
    metadata: Metadata,
) -> SignedTransaction {
    let key_pair = key_pair(authority_seed);
    let chain: ChainId = "generic-testnet".parse().expect("chain id");
    TransactionBuilder::new(
        chain,
        AccountId::new(key_pair.public_key().clone()),
        iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
    )
    .with_instructions(instructions)
    .with_metadata(metadata)
    .sign(key_pair.private_key())
}

fn contract_call_tx(authority_seed: u8, metadata: Metadata) -> SignedTransaction {
    let key_pair = key_pair(authority_seed);
    let chain: ChainId = "generic-testnet".parse().expect("chain id");
    TransactionBuilder::new(
        chain,
        AccountId::new(key_pair.public_key().clone()),
        iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
    )
    .with_executable(Executable::ContractCall(ContractInvocation {
        contract_address: "tairac1qyqqqqqqqqqqqqputuv64zhf0a0a4hhlqdj2lhnwuzq4xjqddcyq8"
            .parse()
            .expect("contract address"),
        expected_code_hash: iroha_crypto::Hash::new(b"validation-fee-contract-code"),
        entrypoint: "send_transfer".to_owned(),
        arguments: None,
    }))
    .with_metadata(metadata)
    .sign(key_pair.private_key())
}

fn ivm_tx(authority_seed: u8, metadata: Metadata) -> SignedTransaction {
    let key_pair = key_pair(authority_seed);
    let chain: ChainId = "generic-testnet".parse().expect("chain id");
    TransactionBuilder::new(
        chain,
        AccountId::new(key_pair.public_key().clone()),
        iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
    )
    .with_executable(Executable::Ivm(IvmBytecode::from_compiled(vec![0x00])))
    .with_metadata(metadata)
    .sign(key_pair.private_key())
}

fn ivm_proved_tx(
    authority_seed: u8,
    overlay: Vec<InstructionBox>,
    metadata: Metadata,
) -> SignedTransaction {
    let key_pair = key_pair(authority_seed);
    let chain: ChainId = "generic-testnet".parse().expect("chain id");
    TransactionBuilder::new(
        chain,
        AccountId::new(key_pair.public_key().clone()),
        iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
    )
    .with_executable(Executable::IvmProved(IvmProved {
        bytecode: IvmBytecode::from_compiled(vec![0x00]),
        overlay: overlay.into(),
        events_commitment: Hash::new(b"events"),
        gas_policy_commitment: Hash::new(b"gas-policy"),
    }))
    .with_metadata(metadata)
    .sign(key_pair.private_key())
}

fn metadata_for(policy: &ValidationFeePolicyV1) -> Metadata {
    let mut metadata = Metadata::default();
    metadata.insert(
        Name::from_str(VALIDATION_FEE_POLICY_VERSION_METADATA_KEY).expect("metadata key"),
        Json::new(policy.policy_version),
    );
    metadata.insert(
        Name::from_str(VALIDATION_FEE_POLICY_HASH_METADATA_KEY).expect("metadata key"),
        Json::new(hex::encode(policy.policy_hash().expect("policy hash"))),
    );
    metadata
}

fn metadata_for_fee_instruction(
    policy: &ValidationFeePolicyV1,
    instruction_index: usize,
) -> Metadata {
    let mut metadata = metadata_for(policy);
    metadata.insert(
        Name::from_str(VALIDATION_FEE_INSTRUCTION_INDEX_METADATA_KEY).expect("metadata key"),
        Json::new(u64::try_from(instruction_index).expect("instruction index fits u64")),
    );
    metadata
}

fn metadata_for_fee_instruction_coordinate(instruction_index: usize) -> Metadata {
    let mut metadata = Metadata::default();
    metadata.insert(
        Name::from_str(VALIDATION_FEE_INSTRUCTION_INDEX_METADATA_KEY).expect("metadata key"),
        Json::new(u64::try_from(instruction_index).expect("instruction index fits u64")),
    );
    metadata
}

fn metadata_for_fee_batch_entry(
    policy: &ValidationFeePolicyV1,
    instruction_index: usize,
    entry_index: usize,
) -> Metadata {
    let mut metadata = metadata_for_fee_instruction(policy, instruction_index);
    metadata.insert(
        Name::from_str(VALIDATION_FEE_TRANSFER_ENTRY_INDEX_METADATA_KEY).expect("metadata key"),
        Json::new(u64::try_from(entry_index).expect("entry index fits u64")),
    );
    metadata
}

fn with_multisig_fee_marker(
    policy: &ValidationFeePolicyV1,
    mut instructions: Vec<InstructionBox>,
    fee_instruction_index: usize,
    fee_entry_index: Option<usize>,
) -> Vec<InstructionBox> {
    instructions.push(
        ValidationFeeMultisigMarkerV1::new(
            policy.policy_version,
            policy.policy_hash().expect("policy hash"),
            u64::try_from(fee_instruction_index).expect("instruction index fits u64"),
            fee_entry_index.map(|index| u64::try_from(index).expect("entry index fits u64")),
        )
        .into_instruction(),
    );
    instructions
}
