use std::sync::Arc;

use iroha_crypto::{
    Algorithm, Hash, KeyPair,
    blake2::{Blake2b512, digest::Digest as _},
};
use iroha_data_model::{
    ChainId, IntoKeyValue,
    account::{
        Account, AccountAddress, NewAccount, OpaqueAccountId,
        controller::{MultisigMember, MultisigPolicy},
        rekey::{AccountAlias, AccountRekeyRecord, AccountRekeyTransitionProvenance},
    },
    alias_setup::{
        AccountAliasName, AccountAliasRoleV1, AccountProvisionV1, AliasAccountIntentV1,
        AliasIntentV1, AliasLeaseAcquisitionV1, AliasQuoteGuardV1, ResolvedAccountAliasV1,
    },
    asset::definition::AssetConfidentialPolicy,
    asset::{
        Asset, AssetBalanceScope, AssetDefinition, AssetDefinitionAlias, AssetDefinitionId,
        AssetId, Mintable, NewAssetDefinition,
    },
    block::BlockHeader,
    events::data::space_directory::{
        SpaceDirectoryEvent, SpaceDirectoryManifestActivated, SpaceDirectoryManifestRevoked,
    },
    governance::types::{
        GovernanceFinalizationEvidence, ParliamentBodies, ParliamentBody, ParliamentRoster,
        ProposalKind, ValidationFeePayoutLifecycleProposal, ValidationFeePolicyProposal,
    },
    isi::{
        SetAssetHoldingLimit,
        alias_setup::{CompareAndSetPrimaryAccountAlias, EnsureAlias, RebindAccountAlias},
        error::{
            AssetTransferAdmissionError, InstructionExecutionError, InvalidParameterError,
            RepetitionError,
        },
        governance::{CouncilDerivationKind, VotingMode},
    },
    metadata::Metadata,
    name::Name,
    nexus::{
        AssetPermissionManifest, DataSpaceCatalog, DataSpaceId, DataSpaceMetadata, LaneCatalog,
        LaneConfig, LaneId, LaneVisibility, ManifestVersion, UniversalAccountId,
    },
    nft::{Nft, NftId},
    offline::OFFLINE_ASSET_ENABLED_METADATA_KEY,
    permission::Permission,
    prelude::Domain,
    privacy::{
        PrivacyNamespaceScopeV1, PrivacyNamespaceV1, PrivacyOrchardPoolBootstrapDigestV1,
        PrivacyPoolIdV1, PrivacyPoolNamespaceV1, PrivacyProtocolIdV1,
    },
    role::{Role, RoleId},
    smart_contract::ContractAddress,
    sns::{NameControllerV1, NameRecordV1},
    validation_fee::{
        VALIDATION_FEE_DS_SCALE, VALIDATION_FEE_PLAIN_MAX_MEMBERS_V1,
        VALIDATION_FEE_POLICY_ACTIVATION_DELAY_BLOCKS, VALIDATION_FEE_POLICY_SCHEMA_VERSION,
        ValidationFeeChargingMode, ValidationFeePlainElectorateEligibilityRuleV1,
        ValidationFeePlainElectorateMemberV1, ValidationFeePlainElectorateRulesV1,
        ValidationFeePlainElectorateSnapshotV1, ValidationFeePolicyV1,
        ValidationFeeTreasuryPayoutBindingV1, ValidationFeeTreasuryPayoutRecipientV1,
    },
};
use iroha_executor_data_model::permission::account::{
    AccountAliasPermissionScope, CanManageAccountAlias, CanRegisterAccount,
};
use iroha_primitives::{
    json::Json,
    numeric::{NumericSpec, Quantity},
};
use iroha_test_samples::{ALICE_ID, BOB_ID};
use nonzero_ext::nonzero;

use super::isi::upsert_account_rekey_record;
use super::*;
use crate::{
    kura::Kura,
    nexus::space_directory::{SpaceDirectoryManifestRecord, SpaceDirectoryManifestSet},
    prelude::World,
    query::store::LiveQueryStore,
    smartcontracts::{ValidQuery, ValidSingularQuery},
    state::{
        GovernanceLockCustody, GovernanceLockRecord, GovernanceLocksForReferendum,
        GovernanceParliamentSnapshot, GovernancePipeline, GovernanceProposalRecord,
        GovernanceProposalStatus, GovernanceReferendumMode, GovernanceReferendumRecord,
        GovernanceReferendumStatus, GovernanceStageApprovals, State, WorldReadOnly,
    },
};

fn test_state() -> State {
    let kura = Kura::blank_kura_for_testing();
    let query = LiveQueryStore::start_test();
    State::new_for_testing(World::default(), kura, query)
}

fn test_block(state: &State) -> crate::state::StateBlock<'_> {
    test_block_at(state, 0)
}

fn test_block_at(state: &State, creation_time_ms: u64) -> crate::state::StateBlock<'_> {
    state.block(BlockHeader::new(
        nonzero!(1_u64),
        None,
        None,
        None,
        creation_time_ms,
        0,
    ))
}

fn fixture_keypair(seed: u8, algorithm: Algorithm) -> KeyPair {
    KeyPair::try_from_seed(vec![seed; 32], algorithm)
        .expect("fixture seed must derive a valid keypair")
}

fn checked_keypair() -> KeyPair {
    KeyPair::try_random().expect("domain ISI fixture key generation should succeed")
}

fn fresh_account_id() -> AccountId {
    AccountId::new(checked_keypair().public_key().clone())
}

fn checked_keypair_with_algorithm(algorithm: Algorithm) -> KeyPair {
    KeyPair::try_random_with_algorithm(algorithm)
        .expect("domain ISI fixture key generation for requested algorithm should succeed")
}

fn allow_only_ed25519(state: &mut State) {
    let mut guard = state.crypto.write();
    let mut config = (**guard).clone();
    config.allowed_signing = vec![Algorithm::Ed25519];
    config.allowed_curve_ids =
        iroha_config::parameters::defaults::crypto::derive_curve_ids_from_algorithms(
            &config.allowed_signing,
        );
    *guard = Arc::new(config);
}

fn install_orchard_pool_dependency_guard(
    state_transaction: &mut crate::state::StateTransaction<'_, '_>,
    asset_definition_id: AssetDefinitionId,
    reserve_account: AccountId,
) -> crate::privacy_state::PrivacyCommitmentKeyV1 {
    let namespace = PrivacyNamespaceV1::new(
        PrivacyProtocolIdV1::OrchardHalo2ActionsV1,
        PrivacyNamespaceScopeV1::Pool(PrivacyPoolNamespaceV1 {
            pool_id: PrivacyPoolIdV1::new([0xD1; 32]),
        }),
    );
    let pool_state = crate::privacy_state::PrivacyOrchardPoolStateV1::bootstrap(
        PrivacyOrchardPoolBootstrapDigestV1::new([0xD2; 32]),
        asset_definition_id,
        reserve_account,
    )
    .expect("canonical Orchard dependency-guard state");
    let key = crate::privacy_state::PrivacyCommitmentKeyV1::orchard_pool_state(namespace)
        .expect("canonical Orchard dependency-guard key");
    let record = crate::privacy_state::PrivacyStateItemRecordV1::orchard_pool_state(pool_state)
        .expect("canonical Orchard dependency-guard record");
    assert!(
        state_transaction
            .world
            .privacy_commitments
            .insert(key, record)
            .is_none()
    );
    key
}

fn register_numeric_asset_definition(
    state_transaction: &mut crate::state::StateTransaction<'_, '_>,
    authority: &AccountId,
    asset_definition_id: &AssetDefinitionId,
) {
    Register::asset_definition(
        AssetDefinition::numeric(asset_definition_id.clone())
            .with_name(asset_definition_id.name().to_string()),
    )
    .execute(authority, state_transaction)
    .expect("register asset definition");
}

fn register_definition(
    state_transaction: &mut crate::state::StateTransaction<'_, '_>,
    authority: &AccountId,
    definition: NewAssetDefinition,
) {
    Register::asset_definition(definition)
        .execute(authority, state_transaction)
        .expect("register asset definition");
}

fn offline_metadata_key() -> Name {
    OFFLINE_ASSET_ENABLED_METADATA_KEY
        .parse()
        .expect("metadata key")
}

fn offline_enabled_metadata() -> Metadata {
    let mut metadata = Metadata::default();
    metadata.insert(offline_metadata_key(), Json::new(true));
    metadata
}

fn assert_offline_escrow_created(
    tx: &crate::state::StateTransaction<'_, '_>,
    definition_id: &AssetDefinitionId,
) {
    let escrow_account = tx
        .settlement
        .offline
        .escrow_accounts
        .get(definition_id)
        .expect("escrow mapping created");
    assert_eq!(
        escrow_account,
        &super::isi::offline_escrow_account_id(tx.chain_id(), definition_id)
    );
    assert!(
        tx.world.account(escrow_account).is_ok(),
        "escrow account should exist"
    );
}

fn install_orchard_dependency_fixture(
    state_transaction: &mut crate::state::StateTransaction<'_, '_>,
    authority: &AccountId,
    domain_id: DomainId,
) -> (
    AccountId,
    AssetDefinitionId,
    crate::privacy_state::PrivacyCommitmentKeyV1,
) {
    let reserve_account = fresh_account_id();
    let asset_definition_id =
        AssetDefinitionId::new(domain_id, "coin".parse().expect("asset name"));
    Register::account(NewAccount::new(reserve_account.clone()))
        .execute(authority, state_transaction)
        .expect("register Orchard reserve account");
    register_numeric_asset_definition(state_transaction, authority, &asset_definition_id);
    let state_key = install_orchard_pool_dependency_guard(
        state_transaction,
        asset_definition_id.clone(),
        reserve_account.clone(),
    );
    (reserve_account, asset_definition_id, state_key)
}

#[derive(Clone, Copy, Debug)]
enum ValidationFeeProposalFixtureKind {
    Policy,
    PayoutLifecycle,
}

#[derive(Clone, Debug)]
struct ValidationFeeUnregisterTargets {
    domain_id: DomainId,
    voting_asset_id: AssetDefinitionId,
    bond_escrow_account: AccountId,
    slash_receiver_account: AccountId,
}

fn governance_lock_fixture(
    owner: AccountId,
    asset_definition_id: AssetDefinitionId,
    custody_account: &AccountId,
) -> GovernanceLocksForReferendum {
    let mut locks = GovernanceLocksForReferendum::default();
    locks.locks.insert(
        owner.clone(),
        GovernanceLockRecord {
            owner,
            amount: Quantity::from(150_u32),
            slashed: Quantity::zero(),
            expiry_height: 10,
            direction: 0,
            duration_blocks: 3_600,
            custody: Some(GovernanceLockCustody {
                escrowed: true,
                asset_definition_id,
                bond_escrow_account: custody_account.clone(),
                slash_receiver_account: custody_account.clone(),
            }),
        },
    );
    locks
}

fn public_lane_reward_record(
    lane_id: LaneId,
    asset_definition_id: AssetDefinitionId,
    account: &AccountId,
) -> iroha_data_model::nexus::PublicLaneRewardRecord {
    iroha_data_model::nexus::PublicLaneRewardRecord {
        lane_id,
        epoch: 1,
        asset: AssetId::new(asset_definition_id, account.clone()),
        total_reward: Quantity::from(1_u32),
        shares: vec![iroha_data_model::nexus::PublicLaneRewardShare {
            account: account.clone(),
            role: iroha_data_model::nexus::PublicLaneRewardRole::Validator,
            amount: Quantity::from(1_u32),
        }],
        metadata: Metadata::default(),
    }
}

fn fixture_account(seed: u8) -> AccountId {
    AccountId::new(
        fixture_keypair(seed, Algorithm::Ed25519)
            .public_key()
            .clone(),
    )
}

fn register_validation_fee_unregister_targets(
    authority: &AccountId,
    state_transaction: &mut crate::state::StateTransaction<'_, '_>,
) -> ValidationFeeUnregisterTargets {
    let domain_id = DomainId::try_new("validation", "guard").expect("validation-fee guard domain");
    Register::domain(Domain::new(domain_id.clone()))
        .execute(authority, state_transaction)
        .expect("register validation-fee guard domain");
    if state_transaction.world.accounts.get(authority).is_none() {
        Register::account(NewAccount::new(authority.clone()))
            .execute(authority, state_transaction)
            .expect("register validation-fee proposal operator");
    }
    let active_domain_id =
        DomainId::try_new("active", "guard").expect("active governance guard domain");
    Register::domain(Domain::new(active_domain_id.clone()))
        .execute(authority, state_transaction)
        .expect("register active governance guard domain");
    let active_voting_asset_id = AssetDefinitionId::new(
        active_domain_id,
        "replacement".parse().expect("replacement asset name"),
    );
    Register::asset_definition(
        AssetDefinition::numeric(active_voting_asset_id.clone())
            .with_name(active_voting_asset_id.name().to_string()),
    )
    .execute(authority, state_transaction)
    .expect("register replacement governance voting asset");
    let voting_asset_id =
        AssetDefinitionId::new(domain_id.clone(), "xor".parse().expect("asset name"));
    Register::asset_definition(
        AssetDefinition::numeric(voting_asset_id.clone())
            .with_name(voting_asset_id.name().to_string()),
    )
    .execute(authority, state_transaction)
    .expect("register retained validation-fee voting asset");
    let bond_escrow_account = fixture_account(0x91);
    let slash_receiver_account = fixture_account(0x92);
    let active_bond_escrow_account = fixture_account(0xB1);
    let active_slash_receiver_account = fixture_account(0xB2);
    for account_id in [
        &bond_escrow_account,
        &slash_receiver_account,
        &active_bond_escrow_account,
        &active_slash_receiver_account,
    ] {
        Register::account(NewAccount::new(account_id.clone()))
            .execute(authority, state_transaction)
            .expect("register validation-fee custody account");
    }
    ValidationFeeUnregisterTargets {
        domain_id,
        voting_asset_id,
        bond_escrow_account,
        slash_receiver_account,
    }
}

fn validation_fee_unregister_rules(
    targets: &ValidationFeeUnregisterTargets,
) -> ValidationFeePlainElectorateRulesV1 {
    let rules = ValidationFeePlainElectorateRulesV1 {
        voting_asset_id: targets.voting_asset_id.clone(),
        bond_escrow_account: targets.bond_escrow_account.clone(),
        slash_receiver_account: targets.slash_receiver_account.clone(),
        ballot_amount: Quantity::from(150_u32),
        ballot_duration_blocks: 3_600,
        citizenship_amount: Quantity::from(10_000_u32),
        max_members: VALIDATION_FEE_PLAIN_MAX_MEMBERS_V1,
        conviction_step_blocks: 100,
        max_conviction: 6,
        min_turnout: 1,
        approval_threshold_numerator: 1,
        approval_threshold_denominator: 2,
        eligibility_rule: ValidationFeePlainElectorateEligibilityRuleV1::
            ProposalOperatorAtOrBeforeGateOthersAfterGate,
    };
    assert_eq!(
        rules.invariant_error(),
        None,
        "unregister guard rules must be structurally valid"
    );
    rules
}

fn validation_fee_guard_sbd_asset_id() -> AssetDefinitionId {
    AssetDefinitionId::new(
        DomainId::try_new("sbd", "guard").expect("SBD guard domain"),
        "sbd".parse().expect("SBD asset name"),
    )
}

fn validation_fee_guard_payout_binding(
    rules: &ValidationFeePlainElectorateRulesV1,
) -> ValidationFeeTreasuryPayoutBindingV1 {
    let controller = fixture_account(0xA0);
    let contract_address = ContractAddress::derive(
        iroha_config::parameters::defaults::common::chain_discriminant(),
        &controller,
        91,
        DataSpaceId::UNIVERSAL,
    )
    .expect("derive validation-fee payout contract address");
    let binding = ValidationFeeTreasuryPayoutBindingV1 {
        treasury_account_id: contract_address.subject_id(),
        contract_address,
        code_hash: [0xA5; 32],
        entrypoint: "autonomous_validation_fee_tick"
            .parse()
            .expect("payout entrypoint"),
        sbd_asset_id: validation_fee_guard_sbd_asset_id(),
        xor_asset_id: rules.voting_asset_id.clone(),
        pool_vault_account_id: fixture_account(0xA2),
        batch_sbd: iroha_data_model::validation_fee::validation_fee_payout_batch_sbd(),
        min_xor_out: iroha_data_model::validation_fee::validation_fee_payout_min_xor(),
        max_xor_out: iroha_data_model::validation_fee::validation_fee_payout_max_xor(),
        recipients: (0xA3..=0xA6)
            .map(|seed| ValidationFeeTreasuryPayoutRecipientV1 {
                account_id: fixture_account(seed),
                share: iroha_data_model::validation_fee::validation_fee_payout_recipient_share(),
            })
            .collect(),
    };
    assert_eq!(
        binding.invariant_error(),
        None,
        "unregister guard payout binding must be structurally valid"
    );
    binding
}

fn validation_fee_unregister_proposal_kind(
    fixture_kind: ValidationFeeProposalFixtureKind,
    rules: &ValidationFeePlainElectorateRulesV1,
) -> ProposalKind {
    match fixture_kind {
        ValidationFeeProposalFixtureKind::Policy => {
            let policy = ValidationFeePolicyV1 {
                schema_version: VALIDATION_FEE_POLICY_SCHEMA_VERSION,
                chain_id: ChainId::from("validation-fee-unregister-guard"),
                genesis_hash: [0x77; 32],
                policy_version: 1,
                previous_policy_hash: None,
                ds_asset_id: validation_fee_guard_sbd_asset_id(),
                ds_scale: VALIDATION_FEE_DS_SCALE,
                fee: Quantity::zero(),
                treasury_account_id: fixture_account(0xA7),
                charging_mode: ValidationFeeChargingMode::Disabled,
                effective_from_height: VALIDATION_FEE_POLICY_ACTIVATION_DELAY_BLOCKS + 3_601,
                expires_after_height: None,
                exemption_classes: Vec::new(),
                treasury_payout_binding: None,
            };
            assert_eq!(
                policy.policy_invariant_error(),
                None,
                "unregister guard policy must be structurally valid"
            );
            ProposalKind::ValidationFeePolicy(ValidationFeePolicyProposal {
                policy,
                payout_lifecycle_proposal_id: None,
                plain_electorate_rules: rules.clone(),
            })
        }
        ValidationFeeProposalFixtureKind::PayoutLifecycle => {
            ProposalKind::ValidationFeePayoutLifecycle(ValidationFeePayoutLifecycleProposal {
                payout_binding: validation_fee_guard_payout_binding(rules),
                plain_electorate_rules: rules.clone(),
            })
        }
    }
}

const VALIDATION_FEE_PARLIAMENT_BODIES: [ParliamentBody; 7] = [
    ParliamentBody::RulesCommittee,
    ParliamentBody::AgendaCouncil,
    ParliamentBody::InterestPanel,
    ParliamentBody::ReviewPanel,
    ParliamentBody::PolicyJury,
    ParliamentBody::OversightCommittee,
    ParliamentBody::FmaCommittee,
];

fn validation_fee_unregister_parliament_snapshot() -> GovernanceParliamentSnapshot {
    let rosters = VALIDATION_FEE_PARLIAMENT_BODIES
        .into_iter()
        .map(|body| {
            (
                body,
                ParliamentRoster {
                    body,
                    epoch: 1,
                    members: vec![(*ALICE_ID).clone()],
                    alternates: Vec::new(),
                    candidate_count: 1,
                    derived_by: CouncilDerivationKind::Manual,
                },
            )
        })
        .collect();
    let bodies = ParliamentBodies {
        selection_epoch: 1,
        rosters,
    };
    let encoded = norito::to_bytes(&bodies).expect("encode unregister guard Parliament bodies");
    let digest = Blake2b512::digest(encoded);
    let mut roster_root = [0_u8; 32];
    roster_root.copy_from_slice(&digest[..32]);
    GovernanceParliamentSnapshot {
        selection_epoch: 1,
        beacon: [0x55; 32],
        roster_root,
        bodies,
    }
}

fn insert_validation_fee_unregister_proposal(
    state_transaction: &mut crate::state::StateTransaction<'_, '_>,
    fixture_kind: ValidationFeeProposalFixtureKind,
    status: GovernanceProposalStatus,
    rules: &ValidationFeePlainElectorateRulesV1,
) -> [u8; 32] {
    let kind = validation_fee_unregister_proposal_kind(fixture_kind, rules);
    let proposal_id = kind.fingerprint();
    let referendum_status = match status {
        GovernanceProposalStatus::Proposed => GovernanceReferendumStatus::Proposed,
        GovernanceProposalStatus::Approved => GovernanceReferendumStatus::Closed,
        GovernanceProposalStatus::Rejected
        | GovernanceProposalStatus::Enacted
        | GovernanceProposalStatus::Superseded => {
            panic!("unregister guard fixture only supports retained proposal statuses")
        }
    };
    let finalization_evidence =
        (status == GovernanceProposalStatus::Approved).then_some(GovernanceFinalizationEvidence {
            proposal_id,
            referendum_id: proposal_id,
            finalized_at_height: 3_601,
            mode: VotingMode::Plain,
            approve: 1,
            reject: 0,
            abstain: 0,
            min_turnout: rules.min_turnout,
            approval_threshold_numerator: rules.approval_threshold_numerator,
            approval_threshold_denominator: rules.approval_threshold_denominator,
            approved: true,
        });
    state_transaction.world.governance_proposals.insert(
        proposal_id,
        GovernanceProposalRecord {
            proposer: (*ALICE_ID).clone(),
            kind,
            created_height: 1,
            status,
            pipeline: GovernancePipeline::default(),
            parliament_snapshot: Some(validation_fee_unregister_parliament_snapshot()),
            finalization_evidence,
            enacted_at_height: None,
        },
    );
    let referendum_id = hex::encode(proposal_id);
    state_transaction.world.governance_referenda.insert(
        referendum_id.clone(),
        GovernanceReferendumRecord {
            h_start: 2,
            h_end: 3_601,
            status: referendum_status,
            mode: GovernanceReferendumMode::Plain,
        },
    );
    if status == GovernanceProposalStatus::Approved {
        let electorate = ValidationFeePlainElectorateSnapshotV1::from_canonical_members(
            proposal_id,
            (*ALICE_ID).clone(),
            2,
            1,
            vec![ValidationFeePlainElectorateMemberV1 {
                account_id: (*ALICE_ID).clone(),
                bonded_height: 1,
                bonded_amount: rules.citizenship_amount.clone(),
            }],
        )
        .expect("build unregister guard frozen electorate");
        assert_eq!(
            electorate.context_error(proposal_id, &ALICE_ID, rules),
            None,
            "unregister guard electorate must be valid for its proposal"
        );
        let mut approvals = GovernanceStageApprovals::default();
        for body in VALIDATION_FEE_PARLIAMENT_BODIES {
            approvals
                .ensure_stage(body, 1, 1, 10_000)
                .record((*ALICE_ID).clone());
        }
        approvals.approval_gate_height = Some(1);
        approvals.validation_fee_plain_electorate_snapshot = Some(electorate);
        state_transaction
            .world
            .governance_stage_approvals
            .insert(referendum_id, approvals);
    }
    proposal_id
}

fn drift_validation_fee_governance_config(
    state_transaction: &mut crate::state::StateTransaction<'_, '_>,
) {
    state_transaction.gov.voting_asset_id = AssetDefinitionId::new(
        DomainId::try_new("active", "guard").expect("active guard domain"),
        "replacement".parse().expect("replacement asset name"),
    );
    state_transaction.gov.bond_escrow_account = fixture_account(0xB1);
    state_transaction.gov.slash_receiver_account = fixture_account(0xB2);
}

fn assert_validation_fee_governance_config_drift(
    state_transaction: &crate::state::StateTransaction<'_, '_>,
    rules: &ValidationFeePlainElectorateRulesV1,
) {
    assert_ne!(state_transaction.gov.voting_asset_id, rules.voting_asset_id);
    assert_ne!(
        state_transaction.gov.bond_escrow_account,
        rules.bond_escrow_account
    );
    assert_ne!(
        state_transaction.gov.slash_receiver_account,
        rules.slash_receiver_account
    );
}

fn instruction_error_contains(error: &InstructionExecutionError, expected: &str) -> bool {
    match error {
        InstructionExecutionError::InvalidParameter(InvalidParameterError::SmartContract(
            message,
        )) => message.contains(expected),
        InstructionExecutionError::InvariantViolation(message) => message.contains(expected),
        _ => false,
    }
}

#[test]
fn checked_keypair_helpers_preserve_requested_algorithms() {
    assert_eq!(checked_keypair().algorithm(), Algorithm::default());
    for algorithm in [Algorithm::Secp256k1, Algorithm::BlsNormal] {
        assert_eq!(
            checked_keypair_with_algorithm(algorithm).algorithm(),
            algorithm
        );
    }
}

fn seed_domain(state: &mut State, domain_id: &DomainId, owner: &AccountId) {
    let domain = Domain {
        id: domain_id.clone(),
        logo: None,
        metadata: Metadata::default(),
        owned_by: owner.clone(),
    };
    state.world.domains.insert(domain_id.clone(), domain);
    let mut domains = state
        .world
        .domains_by_owner
        .view()
        .get(owner)
        .cloned()
        .unwrap_or_default();
    domains.insert(domain_id.clone());
    state.world.domains_by_owner.insert(owner.clone(), domains);
}

fn seeded_domain_state(name: &str, namespace: &str) -> (State, DomainId, AccountId) {
    let mut state = test_state();
    let domain_id = DomainId::try_new(name, namespace).expect("domain id");
    let authority = (*ALICE_ID).clone();
    seed_domain(&mut state, &domain_id, &authority);
    (state, domain_id, authority)
}

fn seed_account(state: &mut State, account_id: &AccountId, domain_id: &DomainId) {
    let account = Account {
        id: account_id.clone(),
        metadata: Metadata::default(),
        label: None,
        uaid: None,
        opaque_ids: Vec::new(),
    };
    let _ = domain_id;
    let (account_id, account_value) = account.into_key_value();
    state.world.accounts.insert(account_id, account_value);
}

fn test_state_with_authority(authority: &AccountId) -> State {
    let mut state = test_state();
    let domain_id = DomainId::try_new("authority", "universal").expect("domain id");
    seed_domain(&mut state, &domain_id, authority);
    seed_account(&mut state, authority, &domain_id);
    state
}

fn alias_domain_state() -> (State, DomainId, AccountId) {
    seeded_domain_state("label", "universal")
}

fn alias_test_state() -> (State, DomainId, AccountId) {
    let (mut state, domain_id, authority) = alias_domain_state();
    seed_account(&mut state, &authority, &domain_id);
    (state, domain_id, authority)
}

#[test]
fn unregister_account_rejects_governed_orchard_reserve_dependency_atomically() {
    let authority = (*ALICE_ID).clone();
    let mut state = test_state_with_authority(&authority);
    let domain_id = DomainId::try_new("orchard_account", "guard").expect("Orchard guard domain");
    seed_domain(&mut state, &domain_id, &authority);
    let mut block = test_block(&state);
    let mut transaction = block.transaction();
    let (reserve_account, _, state_key) =
        install_orchard_dependency_fixture(&mut transaction, &authority, domain_id);

    let error = Unregister::account(reserve_account.clone())
        .execute(&authority, &mut transaction)
        .expect_err("governed Orchard reserve account must remain registered");
    assert!(
        error
            .to_string()
            .contains("reserve account for governed Orchard pool"),
        "{error}"
    );
    assert!(transaction.world.accounts.get(&reserve_account).is_some());
    assert!(
        transaction
            .world
            .privacy_commitments
            .get(&state_key)
            .is_some()
    );
}

#[test]
fn unregister_asset_definition_rejects_governed_orchard_dependency_atomically() {
    let authority = (*ALICE_ID).clone();
    let mut state = test_state_with_authority(&authority);
    let domain_id = DomainId::try_new("orchard_asset", "guard").expect("Orchard guard domain");
    seed_domain(&mut state, &domain_id, &authority);
    let mut block = test_block(&state);
    let mut transaction = block.transaction();
    let (_, asset_definition_id, state_key) =
        install_orchard_dependency_fixture(&mut transaction, &authority, domain_id);

    let error = Unregister::asset_definition(asset_definition_id.clone())
        .execute(&authority, &mut transaction)
        .expect_err("governed Orchard backing definition must remain registered");
    assert!(
        error.to_string().contains("backs governed Orchard pool"),
        "{error}"
    );
    assert!(
        transaction
            .world
            .asset_definitions
            .get(&asset_definition_id)
            .is_some()
    );
    assert!(
        transaction
            .world
            .privacy_commitments
            .get(&state_key)
            .is_some()
    );
}

#[test]
fn unregister_domain_rejects_governed_orchard_asset_cascade_before_mutation() {
    let authority = (*ALICE_ID).clone();
    let mut state = test_state_with_authority(&authority);
    let domain_id = DomainId::try_new("orchard_domain", "guard").expect("Orchard guard domain");
    seed_domain(&mut state, &domain_id, &authority);
    let mut block = test_block(&state);
    let mut transaction = block.transaction();
    let (reserve_account, asset_definition_id, state_key) =
        install_orchard_dependency_fixture(&mut transaction, &authority, domain_id.clone());

    let error = Unregister::domain(domain_id.clone())
        .execute(&authority, &mut transaction)
        .expect_err("domain cascade must retain governed Orchard backing definition");
    assert!(
        error.to_string().contains("backs governed Orchard pool"),
        "{error}"
    );
    assert!(transaction.world.domains.get(&domain_id).is_some());
    assert!(
        transaction
            .world
            .asset_definitions
            .get(&asset_definition_id)
            .is_some()
    );
    assert!(transaction.world.accounts.get(&reserve_account).is_some());
    assert!(
        transaction
            .world
            .privacy_commitments
            .get(&state_key)
            .is_some()
    );
}

#[test]
fn domain_controller_capabilities_check_multisig_members_with_checked_algorithm_access() {
    let allowed = [Algorithm::Ed25519];
    let allowed_curve_ids =
        iroha_config::parameters::defaults::crypto::derive_curve_ids_from_algorithms(&allowed);
    let ed25519 = fixture_keypair(0x51, Algorithm::Ed25519);
    let secp256k1 = fixture_keypair(0x52, Algorithm::Secp256k1);

    let allowed_policy = MultisigPolicy::new(
        1,
        vec![MultisigMember::new(ed25519.public_key().clone(), 1).expect("member")],
    )
    .expect("policy");
    super::isi::ensure_controller_capabilities(
        &AccountController::Multisig(allowed_policy),
        &allowed,
        &allowed_curve_ids,
    )
    .expect("Ed25519 multisig member should be accepted");

    let disallowed_policy = MultisigPolicy::new(
        1,
        vec![MultisigMember::new(secp256k1.public_key().clone(), 1).expect("member")],
    )
    .expect("policy");
    let err = super::isi::ensure_controller_capabilities(
        &AccountController::Multisig(disallowed_policy),
        &allowed,
        &allowed_curve_ids,
    )
    .expect_err("Secp256k1 multisig member should be rejected");

    assert!(matches!(
        err,
        InstructionExecutionError::InvariantViolation(_)
    ));
}

#[test]
fn fixture_keypair_uses_checked_seed_derivation() {
    assert_eq!(
        fixture_keypair(0x53, Algorithm::Ed25519).algorithm(),
        Algorithm::Ed25519
    );
    assert!(
        KeyPair::try_from_seed(vec![0; 32], Algorithm::Ed25519).is_err(),
        "checked Ed25519 seed derivation must reject weak all-zero fixture seeds"
    );
}

#[test]
fn find_domain_by_id_returns_registered_domain() {
    let mut state = test_state();
    let domain_id = DomainId::try_new("banka", "universal").expect("domain id");
    seed_domain(&mut state, &domain_id, &ALICE_ID);

    let view = state.view();
    let domain = FindDomainById::new(domain_id.clone())
        .execute(&view)
        .unwrap();
    assert_eq!(domain.id(), &domain_id);
    assert_eq!(domain.owned_by(), &*ALICE_ID);
}

#[test]
fn find_domains_by_account_id_returns_owned_domains_only() {
    use std::collections::BTreeSet;

    let mut state = test_state();
    let owner_domain = DomainId::try_new("owner", "universal").expect("domain id");
    let alice_owned = DomainId::try_new("banka", "universal").expect("domain id");
    let bob_owned = DomainId::try_new("bankb", "universal").expect("domain id");
    let bob_id = fresh_account_id();

    seed_domain(&mut state, &owner_domain, &ALICE_ID);
    seed_account(&mut state, &ALICE_ID, &owner_domain);
    seed_account(&mut state, &bob_id, &owner_domain);
    seed_domain(&mut state, &alice_owned, &ALICE_ID);
    seed_domain(&mut state, &bob_owned, &bob_id);

    let view = state.view();
    let domains: Vec<_> = FindDomainsByAccountId::new(ALICE_ID.clone())
        .execute(CompoundPredicate::PASS, &view)
        .unwrap()
        .map(|domain| domain.id().clone())
        .collect();

    assert_eq!(
        domains.into_iter().collect::<BTreeSet<_>>(),
        BTreeSet::from([owner_domain, alice_owned])
    );
}

#[test]
fn find_domains_filters_owner_with_owner_index() {
    use std::collections::BTreeSet;

    let mut state = test_state();
    let alice_owned = DomainId::try_new("banka", "universal").expect("domain id");
    let alice_owned_two = DomainId::try_new("cards", "universal").expect("domain id");
    let bob_owned = DomainId::try_new("bankb", "universal").expect("domain id");
    let bob_id = fresh_account_id();

    seed_domain(&mut state, &alice_owned, &ALICE_ID);
    seed_domain(&mut state, &alice_owned_two, &ALICE_ID);
    seed_domain(&mut state, &bob_owned, &bob_id);

    let view = state.view();
    assert_eq!(
        view.world()
            .domains_owned_by_iter(&ALICE_ID)
            .map(|domain| domain.id().clone())
            .collect::<BTreeSet<_>>(),
        BTreeSet::from([alice_owned.clone(), alice_owned_two.clone()]),
        "fixture should populate the owner index used by the query planner",
    );

    let predicate =
        CompoundPredicate::<Domain>::build(|p| p.equals("owned_by", ALICE_ID.to_string()));
    let domains: Vec<_> = FindDomains
        .execute(predicate, &view)
        .unwrap()
        .map(|domain| domain.id().clone())
        .collect();

    assert_eq!(
        domains.into_iter().collect::<BTreeSet<_>>(),
        BTreeSet::from([alice_owned, alice_owned_two])
    );
}

#[test]
fn domain_owner_index_tracks_insert_transfer_and_remove() {
    let state = test_state();
    let owner = (*ALICE_ID).clone();
    let new_owner = fresh_account_id();
    let domain_id = DomainId::try_new("indexed", "universal").expect("domain id");
    let domain = Domain {
        id: domain_id.clone(),
        logo: None,
        metadata: Metadata::default(),
        owned_by: owner.clone(),
    };

    let mut block = test_block(&state);
    let mut tx = block.transaction();

    tx.world.insert_domain_entry(domain_id.clone(), domain);
    let owned = tx
        .world
        .domains_owned_by_iter(&owner)
        .map(|domain| domain.id().clone())
        .collect::<Vec<_>>();
    assert_eq!(owned, vec![domain_id.clone()]);

    {
        let domain = tx.world.domain_mut(&domain_id).expect("domain exists");
        domain.set_owned_by(new_owner.clone());
    }
    tx.world
        .replace_domain_owner_index(&domain_id, &owner, &new_owner);
    assert!(
        tx.world.domains_owned_by_iter(&owner).next().is_none(),
        "owner index should remove transferred domain from previous owner",
    );
    let owned_by_new_owner = tx
        .world
        .domains_owned_by_iter(&new_owner)
        .map(|domain| domain.id().clone())
        .collect::<Vec<_>>();
    assert_eq!(owned_by_new_owner, vec![domain_id.clone()]);

    tx.world.remove_domain_entry(&domain_id);
    assert!(
        tx.world.domains_owned_by_iter(&new_owner).next().is_none(),
        "owner index should remove unregistered domain",
    );
}

fn alias_domain(domain: &DomainId) -> AccountAliasDomain {
    AccountAliasDomain::new(domain.name().clone())
}

fn alias_in_domain(domain: &DomainId, label: Name) -> AccountAlias {
    AccountAlias::new(label, Some(alias_domain(domain)), DataSpaceId::UNIVERSAL)
}

fn alias_in_dataspace_domain(
    domain: &DomainId,
    dataspace: DataSpaceId,
    label: Name,
) -> AccountAlias {
    AccountAlias::new_in_dataspace(label, Some(alias_domain(domain)), dataspace)
}

fn resolved_account_alias(
    tx: &StateTransaction<'_, '_>,
    alias: &AccountAlias,
) -> ResolvedAccountAliasV1 {
    let literal = alias
        .to_literal(&tx.nexus.dataspace_catalog)
        .expect("test alias must resolve through the live catalog");
    ResolvedAccountAliasV1::new(
        literal
            .parse::<AccountAliasName>()
            .expect("test alias literal must be canonical"),
        alias.dataspace,
    )
}

fn repair_only_quote_guard() -> AliasQuoteGuardV1 {
    AliasQuoteGuardV1 {
        expected_policy_version: 0,
        expected_payment_asset: AssetDefinitionId::new(
            DomainId::try_new("assets", "universal").expect("fixture asset domain"),
            "xor".parse().expect("fixture asset name"),
        ),
        max_amount: Quantity::zero(),
        valid_until_ms: 0,
    }
}

/// Test adapter for exercising declarative setup repair against pre-seeded leases.
struct EnsureTestAccountAliasBinding {
    account: AccountId,
    alias: Option<AccountAlias>,
    lease_expiry_ms: Option<u64>,
}

impl EnsureTestAccountAliasBinding {
    fn bind(account: AccountId, alias: AccountAlias, lease_expiry_ms: Option<u64>) -> Self {
        Self {
            account,
            alias: Some(alias),
            lease_expiry_ms,
        }
    }

    fn clear(account: AccountId) -> Self {
        Self {
            account,
            alias: None,
            lease_expiry_ms: None,
        }
    }
}

impl Execute for EnsureTestAccountAliasBinding {
    fn execute(
        self,
        authority: &AccountId,
        tx: &mut StateTransaction<'_, '_>,
    ) -> Result<(), Error> {
        if self.lease_expiry_ms.is_some() {
            return Err(InstructionExecutionError::InvalidParameter(
                InvalidParameterError::SmartContract(
                    "alias setup never accepts lease expiry; use RenewAliasLease".into(),
                ),
            )
            .into());
        }
        let alias = self.alias.ok_or_else(|| {
            InstructionExecutionError::InvalidParameter(InvalidParameterError::SmartContract(
                "broad alias clearing was removed; use explicit lifecycle CAS operations".into(),
            ))
        })?;
        let resolved = resolved_account_alias(tx, &alias);
        EnsureAlias::new(
            AliasIntentV1::AccountAlias(AliasAccountIntentV1 {
                alias: resolved,
                target_account: self.account,
                provision: AccountProvisionV1::Existing,
                role: AccountAliasRoleV1::Additional,
            }),
            AliasLeaseAcquisitionV1::new(1, None),
            repair_only_quote_guard(),
        )
        .execute(authority, tx)
    }
}

/// Test adapter for exercising explicit primary-alias compare-and-set semantics.
struct CasTestPrimaryAccountAlias {
    account: AccountId,
    alias: Option<AccountAlias>,
    lease_expiry_ms: Option<u64>,
}

impl CasTestPrimaryAccountAlias {
    fn bind(account: AccountId, alias: AccountAlias, lease_expiry_ms: Option<u64>) -> Self {
        Self {
            account,
            alias: Some(alias),
            lease_expiry_ms,
        }
    }

    fn clear(account: AccountId) -> Self {
        Self {
            account,
            alias: None,
            lease_expiry_ms: None,
        }
    }
}

impl Execute for CasTestPrimaryAccountAlias {
    fn execute(
        self,
        authority: &AccountId,
        tx: &mut StateTransaction<'_, '_>,
    ) -> Result<(), Error> {
        if self.lease_expiry_ms.is_some() {
            return Err(InstructionExecutionError::InvalidParameter(
                InvalidParameterError::SmartContract(
                    "primary-alias CAS never accepts lease expiry; use RenewAliasLease".into(),
                ),
            )
            .into());
        }
        let current = tx.world.account(&self.account)?.label().cloned();
        if let Some(alias) = current.as_ref() {
            seed_account_alias_lease_record(tx, &self.account, alias);
        }
        let expected = current
            .as_ref()
            .map(|alias| resolved_account_alias(tx, alias));
        let new_alias = self
            .alias
            .as_ref()
            .map(|alias| resolved_account_alias(tx, alias));

        if let Some(alias) = self.alias
            && current.as_ref() != Some(&alias)
        {
            EnsureTestAccountAliasBinding::bind(self.account.clone(), alias, None)
                .execute(authority, tx)?;
        }

        CompareAndSetPrimaryAccountAlias::new(self.account, expected, new_alias)
            .execute(authority, tx)
    }
}

fn install_retail_dataspace_catalog(
    tx: &mut StateTransaction<'_, '_>,
) -> (DataSpaceId, DataSpaceId) {
    let paynet = DataSpaceId::new(12);
    let cbuae = DataSpaceId::new(13);
    let catalog = DataSpaceCatalog::new(vec![
        DataSpaceMetadata::default(),
        DataSpaceMetadata {
            id: paynet,
            alias: "paynet".to_owned(),
            description: None,
            fault_tolerance: 1,
        },
        DataSpaceMetadata {
            id: cbuae,
            alias: "cbuae".to_owned(),
            description: None,
            fault_tolerance: 1,
        },
    ])
    .expect("retail dataspace catalog");
    tx.nexus.dataspace_catalog = catalog.clone();
    tx.world.dataspace_catalog = catalog;
    (paynet, cbuae)
}

fn install_dataspace_catalog_with_lane(
    tx: &mut StateTransaction<'_, '_>,
    dataspace: DataSpaceId,
    alias: &str,
    visibility: LaneVisibility,
) {
    let catalog = DataSpaceCatalog::new(vec![
        DataSpaceMetadata::default(),
        DataSpaceMetadata {
            id: dataspace,
            alias: alias.to_owned(),
            description: None,
            fault_tolerance: 1,
        },
    ])
    .expect("dataspace catalog");
    tx.nexus.dataspace_catalog = catalog.clone();
    tx.world.dataspace_catalog = catalog;
    tx.nexus.lane_catalog = LaneCatalog::new(
        nonzero!(2_u32),
        vec![
            LaneConfig::default(),
            LaneConfig {
                id: LaneId::new(1),
                dataspace_id: dataspace,
                alias: alias.to_owned(),
                visibility,
                ..LaneConfig::default()
            },
        ],
    )
    .expect("lane catalog");
}

fn seed_account_alias_manage_permissions(
    tx: &mut StateTransaction<'_, '_>,
    authority: &AccountId,
    alias: &AccountAlias,
) {
    if tx.world.account(authority).is_err() {
        let account = Account {
            id: authority.clone(),
            metadata: Metadata::default(),
            label: None,
            uaid: None,
            opaque_ids: Vec::new(),
        };
        let (account_id, account_value) = account.into_key_value();
        tx.world.accounts.insert(account_id, account_value);
    }
    tx.world.add_account_permission(
        authority,
        Permission::from(CanManageAccountAlias {
            scope: AccountAliasPermissionScope::Dataspace(alias.dataspace),
        }),
    );
    if let Some(domain_id) = alias
        .domain_id(&tx.nexus.dataspace_catalog)
        .expect("alias domain id")
    {
        tx.world.add_account_permission(
            authority,
            Permission::from(CanManageAccountAlias {
                scope: AccountAliasPermissionScope::Domain(domain_id),
            }),
        );
    }
}

fn seed_contract_alias_manage_permissions(
    tx: &mut StateTransaction<'_, '_>,
    authority: &AccountId,
    alias: &ContractAlias,
) {
    let (label, domain, dataspace) = super::isi::resolve_contract_alias_components(tx, alias)
        .expect("contract alias components");
    seed_contract_alias_manage_permissions_in_dataspace(tx, authority, label, domain, dataspace);
}

fn seed_contract_alias_manage_permissions_in_dataspace(
    tx: &mut StateTransaction<'_, '_>,
    authority: &AccountId,
    label: Name,
    domain: Option<AccountAliasDomain>,
    dataspace: DataSpaceId,
) {
    seed_account_alias_manage_permissions(
        tx,
        authority,
        &AccountAlias::new_in_dataspace(label, domain, dataspace),
    );
}

fn retail_account_aliases(paynet: DataSpaceId, cbuae: DataSpaceId) -> Vec<AccountAlias> {
    let hbl = DomainId::try_new("hbl", "paynet").expect("hbl domain");
    let ubl = DomainId::try_new("ubl", "paynet").expect("ubl domain");
    vec![
        AccountAlias::domainless("retailpaynet".parse::<Name>().expect("label"), paynet),
        alias_in_dataspace_domain(&hbl, paynet, "retailhbl".parse::<Name>().expect("label")),
        alias_in_dataspace_domain(&ubl, paynet, "retailubl".parse::<Name>().expect("label")),
        AccountAlias::domainless("retailcbuae".parse::<Name>().expect("label"), cbuae),
    ]
}

fn seed_account_alias_lease(
    tx: &mut StateTransaction<'_, '_>,
    owner: &AccountId,
    alias: &AccountAlias,
) {
    seed_account_alias_lease_record(tx, owner, alias);
    if tx.world.account(owner).is_err() {
        let account = Account {
            id: owner.clone(),
            metadata: Metadata::default(),
            label: None,
            uaid: None,
            opaque_ids: Vec::new(),
        };
        let (account_id, account_value) = account.into_key_value();
        tx.world.accounts.insert(account_id, account_value);
    }
    tx.world.add_account_permission(
        owner,
        Permission::from(CanManageAccountAlias {
            scope: AccountAliasPermissionScope::Dataspace(alias.dataspace),
        }),
    );
    if let Some(domain_id) = alias
        .domain_id(&tx.nexus.dataspace_catalog)
        .expect("domain id")
    {
        tx.world.add_account_permission(
            owner,
            Permission::from(CanManageAccountAlias {
                scope: AccountAliasPermissionScope::Domain(domain_id),
            }),
        );
    }
}

fn insert_sns_name_record(
    tx: &mut StateTransaction<'_, '_>,
    owner: &AccountId,
    selector: iroha_data_model::sns::NameSelectorV1,
    validity: [u64; 3],
    metadata: Metadata,
) {
    let address = AccountAddress::from_account_id(owner).expect("account address");
    let storage_key = crate::sns::record_storage_key(&selector);
    let record = NameRecordV1::new(
        selector,
        owner.clone(),
        vec![NameControllerV1::account(&address)],
        0,
        0,
        validity[0],
        validity[1],
        validity[2],
        metadata,
    );
    tx.world
        .smart_contract_state
        .insert(storage_key, norito::codec::Encode::encode(&record));
}

fn seed_account_alias_lease_record(
    tx: &mut StateTransaction<'_, '_>,
    owner: &AccountId,
    alias: &AccountAlias,
) {
    let dataspace_name = tx
        .nexus
        .dataspace_catalog
        .by_id(alias.dataspace)
        .expect("fixture alias dataspace must be catalogued")
        .alias
        .clone();
    let dataspace_selector =
        crate::sns::selector_for_dataspace_alias(&dataspace_name).expect("dataspace selector");
    let dataspace_key = crate::sns::record_storage_key(&dataspace_selector);
    if tx.world.smart_contract_state.get(&dataspace_key).is_none() {
        let mut metadata = Metadata::default();
        metadata.insert(
            crate::sns::SNS_DATASPACE_ID_METADATA_KEY
                .parse()
                .expect("static dataspace metadata key"),
            Json::new(alias.dataspace.as_u64()),
        );
        insert_sns_name_record(tx, owner, dataspace_selector, [u64::MAX; 3], metadata);
    }

    if let Some(domain_id) = alias
        .domain_id(&tx.nexus.dataspace_catalog)
        .expect("fixture alias domain")
    {
        let domain_owner = tx
            .world
            .domains
            .get(&domain_id)
            .map(|domain| domain.owned_by().clone())
            .unwrap_or_else(|| owner.clone());
        if tx.world.domains.get(&domain_id).is_none() {
            let domain = Domain::new(domain_id.clone()).build(&domain_owner);
            tx.world.insert_domain_entry(domain_id.clone(), domain);
            tx.world.track_domain_owner(&domain_id, &domain_owner);
        }
        let domain_selector =
            iroha_data_model::account::AccountDomainSelector::from_domain(&domain_id)
                .expect("fixture domain selector");
        tx.world
            .domain_selectors
            .insert(domain_selector, domain_id.clone());

        let selector = crate::sns::selector_for_domain(&domain_id).expect("SNS domain selector");
        let storage_key = crate::sns::record_storage_key(&selector);
        if tx.world.smart_contract_state.get(&storage_key).is_none() {
            insert_sns_name_record(
                tx,
                &domain_owner,
                selector,
                [u64::MAX; 3],
                Metadata::default(),
            );
        }
    }

    let selector = crate::sns::selector_for_account_alias(alias, &tx.nexus.dataspace_catalog)
        .expect("selector");
    insert_sns_name_record(tx, owner, selector, [u64::MAX; 3], Metadata::default());
}

fn seed_expired_account_alias_lease_record(
    tx: &mut StateTransaction<'_, '_>,
    owner: &AccountId,
    alias: &AccountAlias,
) {
    // Seed the active parent dataspace/domain records first, then replace only
    // the account-alias leaf with an expired lifecycle fixture.
    seed_account_alias_lease_record(tx, owner, alias);
    let selector = crate::sns::selector_for_account_alias(alias, &tx.nexus.dataspace_catalog)
        .expect("selector");
    insert_sns_name_record(tx, owner, selector, [1, 2, 3], Metadata::default());
}

fn seed_dataspace_alias_lease(tx: &mut StateTransaction<'_, '_>, owner: &AccountId, alias: &str) {
    let selector = crate::sns::selector_for_dataspace_alias(alias).expect("selector");
    insert_sns_name_record(tx, owner, selector, [u64::MAX; 3], Metadata::default());
}

fn seed_stale_alias_fixture(
    tx: &mut StateTransaction<'_, '_>,
    authority: &AccountId,
    domain_id: &DomainId,
    alias_name: &str,
) -> (AccountAlias, AccountId, AccountId) {
    let alias = alias_in_domain(domain_id, alias_name.parse::<Name>().expect("alias name"));
    let stale_owner = fresh_account_id();
    let account_id = fresh_account_id();
    tx.world
        .account_aliases
        .insert(alias.clone(), stale_owner.clone());
    tx.world.account_rekey_records.insert(
        alias.clone(),
        AccountRekeyRecord::new(alias.clone(), stale_owner.clone()),
    );
    Register::account(Account::new(account_id.clone()))
        .execute(authority, tx)
        .expect("register account");
    seed_domainful_alias_manage_permissions(tx, authority, domain_id);
    seed_account_alias_lease_record(tx, &account_id, &alias);
    (alias, stale_owner, account_id)
}

fn assert_stale_alias_preserved(
    tx: &StateTransaction<'_, '_>,
    alias: &AccountAlias,
    stale_owner: &AccountId,
) {
    assert_eq!(tx.world.account_aliases.get(alias), Some(stale_owner));
    assert_eq!(
        &tx.world
            .account_rekey_records
            .get(alias)
            .expect("rekey record should exist")
            .active_account_id,
        stale_owner,
        "conflicting setup must preserve continuity state"
    );
}

fn seed_domainful_alias_manage_permissions(
    tx: &mut StateTransaction<'_, '_>,
    authority: &AccountId,
    domain: &DomainId,
) {
    tx.world.add_account_permission(
        authority,
        Permission::from(CanManageAccountAlias {
            scope: AccountAliasPermissionScope::Domain(domain.clone()),
        }),
    );
    tx.world.add_account_permission(
        authority,
        Permission::from(CanManageAccountAlias {
            scope: AccountAliasPermissionScope::Dataspace(DataSpaceId::UNIVERSAL),
        }),
    );
}

fn seed_manifest_record<F>(
    world: &mut World,
    uaid: UniversalAccountId,
    dataspace: DataSpaceId,
    configure: F,
) -> Hash
where
    F: FnOnce(&mut SpaceDirectoryManifestRecord),
{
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
    configure(&mut record);
    let manifest_hash = record.manifest_hash;
    let mut set = SpaceDirectoryManifestSet::default();
    set.upsert(record);
    world.space_directory_manifests.insert(uaid, set);
    manifest_hash
}

#[test]
fn account_label_registration_and_cleanup() {
    let (state, domain_id, authority) = alias_test_state();

    let account_label = alias_in_domain(&domain_id, "primary".parse::<Name>().unwrap());
    let account_id = fresh_account_id();
    let new_account = Account::new(account_id.clone()).with_label(Some(account_label.clone()));

    // Execute register with label.
    let mut block = test_block(&state);
    let mut tx = block.transaction();
    seed_domainful_alias_manage_permissions(&mut tx, &authority, &domain_id);
    seed_account_alias_lease_record(&mut tx, &account_id, &account_label);
    Register::account(new_account)
        .execute(&authority, &mut tx)
        .expect("register account with label");
    assert!(
        tx.world.account_rekey_records.get(&account_label).is_some(),
        "rekey record should be inserted"
    );
    assert_eq!(
        tx.world.account_aliases.get(&account_label),
        Some(&account_id),
        "alias index should be inserted"
    );

    // Duplicate label should be rejected.
    let second_id = fresh_account_id();
    let dup_account = Account::new(second_id.clone()).with_label(Some(account_label.clone()));
    let err = Register::account(dup_account).execute(&authority, &mut tx);
    assert!(err.is_err(), "duplicate label must raise error");

    // Unregister removes label mapping.
    Unregister::account(account_id.clone())
        .execute(&authority, &mut tx)
        .expect("unregister account");
    assert!(
        tx.world.accounts.get(&account_id).is_none(),
        "account should be removed from world"
    );
    assert!(
        tx.world.account_rekey_records.get(&account_label).is_none(),
        "label record must be removed on unregister"
    );
    assert!(
        tx.world.account_aliases.get(&account_label).is_none(),
        "alias index must be removed on unregister"
    );
}

#[test]
fn register_domainless_account_indexes_alias() {
    let state = test_state();
    let authority = (*ALICE_ID).clone();
    let account_id = fresh_account_id();
    let account_label = AccountAlias::domainless(
        "primary".parse::<Name>().expect("label"),
        DataSpaceId::UNIVERSAL,
    );

    let mut block = test_block(&state);
    let mut tx = block.transaction();
    seed_account_alias_manage_permissions(&mut tx, &authority, &account_label);
    seed_account_alias_lease_record(&mut tx, &account_id, &account_label);
    Register::account(Account::new(account_id.clone()).with_label(Some(account_label.clone())))
        .execute(&authority, &mut tx)
        .expect("register domainless account");

    let account = tx.world.account(&account_id).expect("account should exist");
    assert_eq!(account.label(), Some(&account_label));
    assert_eq!(
        tx.world.account_aliases.get(&account_label),
        Some(&account_id)
    );
}

fn created_account_domain(tx: &StateTransaction<'_, '_>, account_id: &AccountId) -> DomainId {
    tx.world
        .internal_event_buf
        .iter()
        .find_map(|event| match event.as_ref() {
            DataEvent::Domain(DomainEvent::Account(AccountEvent::Created(created)))
                if created.account.id() == account_id =>
            {
                Some(created.domain.clone())
            }
            _ => None,
        })
        .expect("account created event")
}

#[test]
fn register_domainless_account_emits_created_event_with_universal_domain() {
    let state = test_state();
    let authority = (*ALICE_ID).clone();
    let account_id = fresh_account_id();

    let mut block = test_block(&state);
    let mut tx = block.transaction();
    Register::account(Account::new(account_id.clone()))
        .execute(&authority, &mut tx)
        .expect("register domainless account");

    let expected_domain = DomainId::try_new(
        crate::sns::RESERVED_UNIVERSAL_DATASPACE_ALIAS,
        crate::sns::RESERVED_UNIVERSAL_DATASPACE_ALIAS,
    )
    .expect("reserved universal dataspace alias should form a domain id");
    assert_eq!(created_account_domain(&tx, &account_id), expected_domain);
}

#[test]
fn register_existing_plain_account_returns_repetition_error() {
    let state = test_state();
    let authority = (*ALICE_ID).clone();
    let account_id = fresh_account_id();

    let mut block = test_block(&state);
    let mut tx = block.transaction();
    Register::account(Account::new(account_id.clone()))
        .execute(&authority, &mut tx)
        .expect("register account");

    let error = Register::account(Account::new(account_id.clone()))
        .execute(&authority, &mut tx)
        .expect_err("explicit duplicate registration must fail");

    assert_eq!(
        error,
        InstructionExecutionError::Repetition(RepetitionError {
            instruction: InstructionType::Register,
            id: IdBox::AccountId(account_id),
        })
    );
}

#[test]
fn register_account_with_label_emits_created_event_with_alias_domain() {
    let (state, domain_id, authority) = alias_test_state();

    let account_label = alias_in_domain(&domain_id, "primary".parse::<Name>().unwrap());
    let account_id = fresh_account_id();

    let mut block = test_block(&state);
    let mut tx = block.transaction();
    seed_domainful_alias_manage_permissions(&mut tx, &authority, &domain_id);
    seed_account_alias_lease_record(&mut tx, &account_id, &account_label);
    Register::account(Account::new(account_id.clone()).with_label(Some(account_label)))
        .execute(&authority, &mut tx)
        .expect("register account with label");

    assert_eq!(created_account_domain(&tx, &account_id), domain_id);
}

#[test]
fn register_account_with_label_requires_active_sns_lease() {
    let (state, domain_id, authority) = alias_test_state();

    let label = alias_in_domain(&domain_id, "primary".parse::<Name>().unwrap());
    let account_id = fresh_account_id();

    let mut block = test_block(&state);
    let mut tx = block.transaction();
    seed_domainful_alias_manage_permissions(&mut tx, &authority, &domain_id);
    let err = Register::account(Account::new(account_id.clone()).with_label(Some(label)))
        .execute(&authority, &mut tx)
        .expect_err("alias lease should be required");

    assert!(
        instruction_error_contains(&err, "active SNS lease"),
        "unexpected error: {err}"
    );
}

#[test]
fn register_account_with_label_rejects_lease_owned_by_another_account() {
    let mut state = test_state();
    let domain_id: DomainId = DomainId::try_new("label", "universal").expect("domain id");
    let authority = (*ALICE_ID).clone();
    let lease_owner = (*BOB_ID).clone();
    seed_domain(&mut state, &domain_id, &authority);
    seed_account(&mut state, &authority, &domain_id);

    let label = alias_in_domain(&domain_id, "primary".parse::<Name>().unwrap());
    let account_id = fresh_account_id();
    let mut block = test_block(&state);
    let mut tx = block.transaction();
    seed_domainful_alias_manage_permissions(&mut tx, &authority, &domain_id);
    seed_account_alias_lease(&mut tx, &lease_owner, &label);

    let err = Register::account(Account::new(account_id.clone()).with_label(Some(label.clone())))
        .execute(&authority, &mut tx)
        .expect_err("another account's lease must not authorize registration");

    assert!(
        instruction_error_contains(&err, "owned by another account"),
        "unexpected error: {err}"
    );
    assert!(tx.world.account(&account_id).is_err());
    assert!(tx.world.account_aliases.get(&label).is_none());
}

#[test]
fn register_account_with_retail_aliases_requires_active_sns_lease() {
    let authority = (*ALICE_ID).clone();
    let state = test_state_with_authority(&authority);
    let mut block = test_block(&state);
    let mut tx = block.transaction();
    let (paynet, cbuae) = install_retail_dataspace_catalog(&mut tx);

    for alias in retail_account_aliases(paynet, cbuae) {
        let account_id = fresh_account_id();
        seed_account_alias_manage_permissions(&mut tx, &authority, &alias);

        let err =
            Register::account(Account::new(account_id.clone()).with_label(Some(alias.clone())))
                .execute(&authority, &mut tx)
                .expect_err("retail aliases must require an SNS lease");
        assert!(
            instruction_error_contains(&err, "active SNS lease"),
            "unexpected error for {alias:?}: {err}"
        );
        assert!(tx.world.account_aliases.get(&alias).is_none());
    }
}

#[test]
fn set_account_label_relabels_existing_single_key_account() {
    let (state, domain_id, authority) = alias_domain_state();

    let old_label = alias_in_domain(&domain_id, "primary".parse::<Name>().unwrap());
    let new_label = alias_in_domain(&domain_id, "treasury".parse::<Name>().unwrap());
    let account_id = fresh_account_id();
    let new_account = Account::new(account_id.clone()).with_label(Some(old_label.clone()));

    let mut block = test_block(&state);
    let mut tx = block.transaction();
    seed_account_alias_manage_permissions(&mut tx, &authority, &old_label);
    seed_account_alias_lease_record(&mut tx, &account_id, &old_label);
    seed_account_alias_lease_record(&mut tx, &account_id, &new_label);
    Register::account(new_account)
        .execute(&authority, &mut tx)
        .expect("register account with initial label");

    CasTestPrimaryAccountAlias {
        account: account_id.clone(),
        alias: Some(new_label.clone()),
        lease_expiry_ms: None,
    }
    .execute(&authority, &mut tx)
    .expect("relabel existing account");

    assert_eq!(
        tx.world.account_aliases.get(&old_label),
        Some(&account_id),
        "primary CAS must retain the former alias as an additional binding"
    );
    assert!(
        tx.world.account_rekey_records.get(&old_label).is_some(),
        "primary CAS must retain former alias continuity"
    );
    assert_eq!(
        tx.world.account_aliases.get(&new_label),
        Some(&account_id),
        "new alias index should be inserted"
    );
    assert!(
        tx.world.account_rekey_records.get(&new_label).is_some(),
        "new rekey record should be inserted"
    );
    assert_eq!(
        tx.world
            .account(&account_id)
            .expect("account should exist")
            .label(),
        Some(&new_label),
        "account should expose the updated label"
    );
}

#[test]
fn primary_alias_cas_allows_domainful_alias_without_domain_link() {
    let (state, domain_id, authority) = alias_test_state();

    let account_id = fresh_account_id();
    let label = alias_in_domain(&domain_id, "treasury".parse::<Name>().unwrap());

    let mut block = test_block(&state);
    let mut tx = block.transaction();
    Register::account(Account::new(account_id.clone()))
        .execute(&authority, &mut tx)
        .expect("register domainless account");
    seed_domainful_alias_manage_permissions(&mut tx, &authority, &domain_id);
    seed_account_alias_lease_record(&mut tx, &account_id, &label);

    CasTestPrimaryAccountAlias {
        account: account_id.clone(),
        alias: Some(label.clone()),
        lease_expiry_ms: None,
    }
    .execute(&authority, &mut tx)
    .expect("domainful alias should no longer require a domain link");
    assert_eq!(tx.world.account_aliases.get(&label), Some(&account_id));
    assert_eq!(
        tx.world
            .account(&account_id)
            .expect("account should exist")
            .label(),
        Some(&label)
    );
}

#[test]
fn primary_alias_setup_rejects_stale_non_empty_binding() {
    let (state, domain_id, authority) = alias_domain_state();

    let mut block = test_block(&state);
    let mut tx = block.transaction();
    let (label, stale_owner, account_id) =
        seed_stale_alias_fixture(&mut tx, &authority, &domain_id, "primary");

    let error = CasTestPrimaryAccountAlias {
        account: account_id.clone(),
        alias: Some(label.clone()),
        lease_expiry_ms: None,
    }
    .execute(&authority, &mut tx)
    .expect_err("declarative setup must not reclaim a non-empty binding");
    assert!(instruction_error_contains(&error, "alias.binding.conflict"));

    assert_stale_alias_preserved(&tx, &label, &stale_owner);
}

#[test]
fn bind_account_alias_requires_active_sns_lease() {
    let (state, domain_id, authority) = alias_test_state();

    let alias = alias_in_domain(&domain_id, "banking".parse::<Name>().unwrap());
    let account_id = fresh_account_id();

    let mut block = test_block(&state);
    let mut tx = block.transaction();
    seed_domainful_alias_manage_permissions(&mut tx, &authority, &domain_id);
    Register::account(Account::new(account_id.clone()))
        .execute(&authority, &mut tx)
        .expect("register account");

    let err = RebindAccountAlias::new(
        resolved_account_alias(&tx, &alias),
        account_id.clone(),
        account_id,
    )
    .execute(&authority, &mut tx)
    .expect_err("alias lease should be required");

    assert!(
        instruction_error_contains(&err, "not found"),
        "unexpected error: {err}"
    );
}

#[test]
fn alias_binding_and_primary_alias_reject_lease_owned_by_another_account() {
    let mut state = test_state();
    let domain_id: DomainId = DomainId::try_new("label", "universal").expect("domain id");
    let authority = (*ALICE_ID).clone();
    let lease_owner = (*BOB_ID).clone();
    seed_domain(&mut state, &domain_id, &authority);
    seed_account(&mut state, &authority, &domain_id);

    let alias = alias_in_domain(&domain_id, "banking".parse::<Name>().unwrap());
    let account_id = fresh_account_id();
    let mut block = test_block(&state);
    let mut tx = block.transaction();
    seed_domainful_alias_manage_permissions(&mut tx, &authority, &domain_id);
    Register::account(Account::new(account_id.clone()))
        .execute(&authority, &mut tx)
        .expect("register account");
    seed_account_alias_lease(&mut tx, &lease_owner, &alias);

    for err in [
        EnsureTestAccountAliasBinding {
            account: account_id.clone(),
            alias: Some(alias.clone()),
            lease_expiry_ms: None,
        }
        .execute(&authority, &mut tx)
        .expect_err("another account's lease must not authorize an alias binding"),
        CasTestPrimaryAccountAlias {
            account: account_id.clone(),
            alias: Some(alias.clone()),
            lease_expiry_ms: None,
        }
        .execute(&authority, &mut tx)
        .expect_err("another account's lease must not authorize a primary alias"),
    ] {
        assert!(
            instruction_error_contains(&err, "alias.owner.conflict"),
            "unexpected error: {err}"
        );
    }
    assert!(tx.world.account_aliases.get(&alias).is_none());
    assert!(
        tx.world
            .account(&account_id)
            .expect("account")
            .label()
            .is_none()
    );
}

#[test]
fn account_alias_mutations_reject_expired_leases_even_during_replay() {
    let (state, domain_id, authority) = alias_test_state();

    let existing_id = fresh_account_id();
    let registration_id = fresh_account_id();
    let registration_alias =
        alias_in_domain(&domain_id, "register_expired".parse::<Name>().unwrap());
    let binding_alias = alias_in_domain(&domain_id, "binding_expired".parse::<Name>().unwrap());
    let primary_alias = alias_in_domain(&domain_id, "primary_expired".parse::<Name>().unwrap());

    let mut block = test_block_at(&state, 10);
    let mut tx = block.transaction();
    tx.replay_compatibility = true;
    seed_domainful_alias_manage_permissions(&mut tx, &authority, &domain_id);
    Register::account(Account::new(existing_id.clone()))
        .execute(&authority, &mut tx)
        .expect("register existing account");
    seed_expired_account_alias_lease_record(&mut tx, &registration_id, &registration_alias);
    seed_expired_account_alias_lease_record(&mut tx, &existing_id, &binding_alias);
    seed_expired_account_alias_lease_record(&mut tx, &existing_id, &primary_alias);

    let registration_err = Register::account(
        Account::new(registration_id.clone()).with_label(Some(registration_alias.clone())),
    )
    .execute(&authority, &mut tx)
    .expect_err("replay must not bypass an expired registration lease");
    assert!(
        instruction_error_contains(&registration_err, "active SNS lease"),
        "unexpected registration error: {registration_err}"
    );

    let binding_err =
        EnsureTestAccountAliasBinding::bind(existing_id.clone(), binding_alias.clone(), None)
            .execute(&authority, &mut tx)
            .expect_err("replay must not bypass an expired binding lease");
    let InstructionExecutionError::InvalidParameter(InvalidParameterError::SmartContract(
        binding_message,
    )) = &binding_err
    else {
        panic!("unexpected expired-binding error: {binding_err:?}");
    };
    assert!(
        binding_message.contains("alias.lifecycle.conflict"),
        "unexpected expired-binding payload: {binding_message}"
    );

    let primary_err =
        CasTestPrimaryAccountAlias::bind(existing_id.clone(), primary_alias.clone(), None)
            .execute(&authority, &mut tx)
            .expect_err("replay must not bypass an expired primary-alias lease");
    let InstructionExecutionError::InvalidParameter(InvalidParameterError::SmartContract(
        primary_message,
    )) = &primary_err
    else {
        panic!("unexpected expired-primary error: {primary_err:?}");
    };
    assert!(
        primary_message.contains("alias.lifecycle.conflict"),
        "unexpected expired-primary payload: {primary_message}"
    );
    assert!(tx.world.account(&registration_id).is_err());
    assert!(tx.world.account_aliases.get(&registration_alias).is_none());
    assert!(tx.world.account_aliases.get(&binding_alias).is_none());
    assert!(tx.world.account_aliases.get(&primary_alias).is_none());
    assert!(
        tx.world
            .account(&existing_id)
            .expect("existing account")
            .label()
            .is_none()
    );
}

#[test]
fn account_alias_binding_instructions_cannot_bypass_paid_sns_renewal() {
    let (state, domain_id, authority) = alias_test_state();
    let account_id = fresh_account_id();
    let alias = alias_in_domain(&domain_id, "renewal".parse::<Name>().unwrap());

    let mut block = test_block_at(&state, 10);
    let mut tx = block.transaction();
    seed_domainful_alias_manage_permissions(&mut tx, &authority, &domain_id);
    Register::account(Account::new(account_id.clone()))
        .execute(&authority, &mut tx)
        .expect("register account");
    seed_account_alias_lease_record(&mut tx, &account_id, &alias);

    for err in [
        EnsureTestAccountAliasBinding::bind(account_id.clone(), alias.clone(), Some(20))
            .execute(&authority, &mut tx)
            .expect_err("binding must not renew an SNS lease"),
        CasTestPrimaryAccountAlias::bind(account_id.clone(), alias.clone(), Some(20))
            .execute(&authority, &mut tx)
            .expect_err("primary binding must not renew an SNS lease"),
        EnsureTestAccountAliasBinding {
            account: account_id.clone(),
            alias: None,
            lease_expiry_ms: Some(20),
        }
        .execute(&authority, &mut tx)
        .expect_err("clear plus lease expiry must be rejected"),
        CasTestPrimaryAccountAlias {
            account: account_id.clone(),
            alias: None,
            lease_expiry_ms: Some(20),
        }
        .execute(&authority, &mut tx)
        .expect_err("primary clear plus lease expiry must be rejected"),
    ] {
        let InstructionExecutionError::InvalidParameter(InvalidParameterError::SmartContract(
            message,
        )) = err
        else {
            panic!("unexpected error: {err:?}");
        };
        assert!(
            message.contains("RenewAliasLease") || message.contains("requires alias binding"),
            "unexpected error: {message}"
        );
    }
    assert!(tx.world.account_aliases.get(&alias).is_none());
    assert!(
        tx.world
            .account(&account_id)
            .expect("account")
            .label()
            .is_none()
    );
    let selector = crate::sns::selector_for_account_alias(&alias, &tx.nexus.dataspace_catalog)
        .expect("selector");
    let bytes = tx
        .world
        .smart_contract_state
        .get(&crate::sns::record_storage_key(&selector))
        .expect("lease record");
    let mut slice = bytes.as_slice();
    let record = NameRecordV1::decode(&mut slice).expect("decode lease record");
    assert_eq!(record.expires_at_ms, u64::MAX);
}

#[test]
fn bind_account_alias_in_retail_namespace_requires_active_sns_lease() {
    let authority = (*ALICE_ID).clone();
    let state = test_state_with_authority(&authority);
    let mut block = test_block(&state);
    let mut tx = block.transaction();
    let (paynet, _) = install_retail_dataspace_catalog(&mut tx);

    let account_id = fresh_account_id();
    let alias = AccountAlias::domainless("bindretail".parse::<Name>().expect("label"), paynet);
    Register::account(Account::new(account_id.clone()))
        .execute(&authority, &mut tx)
        .expect("register account");
    seed_account_alias_manage_permissions(&mut tx, &authority, &alias);

    let err = RebindAccountAlias::new(
        resolved_account_alias(&tx, &alias),
        account_id.clone(),
        account_id.clone(),
    )
    .execute(&authority, &mut tx)
    .expect_err("retail alias binding must require an SNS lease");
    assert!(
        instruction_error_contains(&err, "not found"),
        "unexpected error: {err}"
    );
    assert!(tx.world.account_aliases.get(&alias).is_none());
}

#[test]
fn retail_alias_owner_requires_exact_domain_manage_permission() {
    let state = test_state();
    let mut block = test_block(&state);
    let mut tx = block.transaction();
    let (paynet, _) = install_retail_dataspace_catalog(&mut tx);
    let hbl = DomainId::try_new("hbl", "paynet").expect("hbl domain");
    let alias = alias_in_dataspace_domain(&hbl, paynet, "cbdc".parse::<Name>().expect("label"));
    let current_account_id = fresh_account_id();
    let replacement_account_id = fresh_account_id();

    for account_id in [&current_account_id, &replacement_account_id] {
        let account = Account {
            id: account_id.clone(),
            metadata: Metadata::default(),
            label: None,
            uaid: None,
            opaque_ids: Vec::new(),
        };
        let (account_id, account_value) = account.into_key_value();
        tx.world.accounts.insert(account_id, account_value);
    }
    tx.world
        .insert_account_alias_binding(alias.clone(), current_account_id.clone());
    tx.world.account_rekey_records.insert(
        alias.clone(),
        AccountRekeyRecord::new(alias.clone(), current_account_id.clone()),
    );
    seed_account_alias_lease_record(&mut tx, &replacement_account_id, &alias);

    let err = RebindAccountAlias::new(
        resolved_account_alias(&tx, &alias),
        current_account_id.clone(),
        replacement_account_id.clone(),
    )
    .execute(&current_account_id, &mut tx)
    .expect_err("alias ownership must not bypass exact domain permission");
    assert!(
        instruction_error_contains(&err, "exact management permission"),
        "unexpected error: {err}"
    );
    assert_eq!(
        tx.world.account_aliases.get(&alias),
        Some(&current_account_id),
        "rejected mutation must preserve the original alias binding"
    );

    tx.world.add_account_permission(
        &current_account_id,
        Permission::from(CanManageAccountAlias {
            scope: AccountAliasPermissionScope::Domain(hbl),
        }),
    );
    RebindAccountAlias::new(
        resolved_account_alias(&tx, &alias),
        current_account_id.clone(),
        replacement_account_id.clone(),
    )
    .execute(&current_account_id, &mut tx)
    .expect("exact domain permission should authorize the alias mutation");

    assert_eq!(
        tx.world.account_aliases.get(&alias),
        Some(&replacement_account_id)
    );
    assert_eq!(
        tx.world
            .account_rekey_records
            .get(&alias)
            .expect("rekey record should follow alias")
            .active_account_id,
        replacement_account_id
    );
}

#[test]
fn cbdc_fi_account_alias_management_isolated_by_exact_domain() {
    let authority = (*ALICE_ID).clone();
    let state = test_state_with_authority(&authority);
    let mut block = test_block(&state);
    let mut tx = block.transaction();

    let retail = DataSpaceId::new(10);
    install_dataspace_catalog_with_lane(&mut tx, retail, "sbp", LaneVisibility::Public);
    let hbl = DomainId::try_new("hbl", "sbp").expect("HBL alias domain");
    let ubl = DomainId::try_new("ubl", "sbp").expect("UBL alias domain");
    let hbl_alias = alias_in_dataspace_domain(
        &hbl,
        retail,
        "customerhbl".parse::<Name>().expect("HBL alias label"),
    );
    let ubl_alias = alias_in_dataspace_domain(
        &ubl,
        retail,
        "customerubl".parse::<Name>().expect("UBL alias label"),
    );
    let hbl_secondary_alias = alias_in_dataspace_domain(
        &hbl,
        retail,
        "secondaryhbl"
            .parse::<Name>()
            .expect("secondary HBL alias label"),
    );
    let domainless_alias =
        AccountAlias::domainless("retailroot".parse::<Name>().expect("root alias"), retail);
    let target = fresh_account_id();
    let replacement = fresh_account_id();
    for account in [&target, &replacement] {
        Register::account(Account::new(account.clone()))
            .execute(&authority, &mut tx)
            .expect("register alias target");
    }
    for alias in [
        &hbl_alias,
        &ubl_alias,
        &hbl_secondary_alias,
        &domainless_alias,
    ] {
        seed_account_alias_lease_record(&mut tx, &target, alias);
    }

    let hbl_permission: Permission = CanManageAccountAlias {
        scope: AccountAliasPermissionScope::Domain(hbl.clone()),
    }
    .into();
    tx.world
        .add_account_permission(&authority, hbl_permission.clone());

    EnsureTestAccountAliasBinding {
        account: target.clone(),
        alias: Some(hbl_alias.clone()),
        lease_expiry_ms: None,
    }
    .execute(&authority, &mut tx)
    .expect("exact HBL domain permission must authorize an HBL alias");

    for forbidden_alias in [&ubl_alias, &domainless_alias] {
        let err = EnsureTestAccountAliasBinding {
            account: target.clone(),
            alias: Some(forbidden_alias.clone()),
            lease_expiry_ms: None,
        }
        .execute(&authority, &mut tx)
        .expect_err("HBL domain permission must not authorize another alias scope");
        assert!(
            instruction_error_contains(&err, "alias.setup.authority_forbidden"),
            "unexpected cross-scope error: {err}"
        );
        assert!(
            tx.world.account_aliases.get(forbidden_alias).is_none(),
            "rejected cross-scope alias must remain unbound"
        );
    }

    tx.world
        .insert_account_alias_binding(ubl_alias.clone(), target.clone());
    tx.world.account_rekey_records.insert(
        ubl_alias.clone(),
        AccountRekeyRecord::new(ubl_alias.clone(), target.clone()),
    );
    let err = RebindAccountAlias::new(
        resolved_account_alias(&tx, &ubl_alias),
        target.clone(),
        replacement,
    )
    .execute(&authority, &mut tx)
    .expect_err("HBL authority must not rebind a UBL secondary alias");
    assert!(
        instruction_error_contains(&err, "exact management permission"),
        "unexpected secondary-rebind error: {err}"
    );
    assert_eq!(
        tx.world.account_aliases.get(&hbl_alias),
        Some(&target),
        "secondary rebind must preflight every alias before mutating"
    );
    assert_eq!(tx.world.account_aliases.get(&ubl_alias), Some(&target));
    tx.world.remove_account_alias_binding(&ubl_alias);
    tx.world.account_rekey_records.remove(ubl_alias.clone());

    assert!(
        tx.world
            .remove_account_permission(&authority, &hbl_permission),
        "HBL permission fixture should be removable"
    );
    tx.world.add_account_permission(
        &authority,
        Permission::from(CanManageAccountAlias {
            scope: AccountAliasPermissionScope::Dataspace(retail),
        }),
    );

    for forbidden_alias in [&hbl_secondary_alias, &ubl_alias] {
        let err = EnsureTestAccountAliasBinding {
            account: target.clone(),
            alias: Some(forbidden_alias.clone()),
            lease_expiry_ms: None,
        }
        .execute(&authority, &mut tx)
        .expect_err("dataspace permission must not authorize a domainful FI alias");
        assert!(
            instruction_error_contains(&err, "alias.setup.authority_forbidden"),
            "unexpected domainful-alias error: {err}"
        );
    }

    EnsureTestAccountAliasBinding {
        account: target.clone(),
        alias: Some(domainless_alias.clone()),
        lease_expiry_ms: None,
    }
    .execute(&authority, &mut tx)
    .expect("dataspace permission must authorize a domainless alias");
    assert_eq!(
        tx.world.account_aliases.get(&domainless_alias),
        Some(&target)
    );
    assert_eq!(tx.world.account_aliases.get(&hbl_alias), Some(&target));
    assert!(tx.world.account_aliases.get(&hbl_secondary_alias).is_none());
    assert!(tx.world.account_aliases.get(&ubl_alias).is_none());
}

#[test]
fn cbdc_retail_account_rejects_cross_fi_secondary_alias_and_repoint() {
    let authority = (*ALICE_ID).clone();
    let state = test_state_with_authority(&authority);
    let mut block = test_block(&state);
    let mut tx = block.transaction();

    let retail = DataSpaceId::new(10);
    install_dataspace_catalog_with_lane(&mut tx, retail, "sbp", LaneVisibility::Public);
    let hbl = DomainId::try_new("hbl", "sbp").expect("HBL alias domain");
    let ubl = DomainId::try_new("ubl", "sbp").expect("UBL alias domain");
    let hbl_home_alias = alias_in_dataspace_domain(
        &hbl,
        retail,
        "homehbl".parse::<Name>().expect("HBL home alias label"),
    );
    let hbl_secondary_alias = alias_in_dataspace_domain(
        &hbl,
        retail,
        "secondaryhbl"
            .parse::<Name>()
            .expect("HBL secondary alias label"),
    );
    let hbl_foreign_target_alias = alias_in_dataspace_domain(
        &hbl,
        retail,
        "foreignhbl"
            .parse::<Name>()
            .expect("HBL foreign-target alias label"),
    );
    let ubl_home_alias = alias_in_dataspace_domain(
        &ubl,
        retail,
        "homeubl".parse::<Name>().expect("UBL home alias label"),
    );
    let hbl_account = fresh_account_id();
    let ubl_account = fresh_account_id();
    let unhomed_account = fresh_account_id();
    for account in [&hbl_account, &ubl_account, &unhomed_account] {
        Register::account(Account::new(account.clone()))
            .execute(&authority, &mut tx)
            .expect("register retail account");
    }
    for alias in [&hbl_home_alias, &hbl_secondary_alias] {
        seed_account_alias_lease_record(&mut tx, &hbl_account, alias);
    }
    seed_account_alias_lease_record(&mut tx, &ubl_account, &hbl_foreign_target_alias);
    tx.world.add_account_permission(
        &authority,
        Permission::from(CanManageAccountAlias {
            scope: AccountAliasPermissionScope::Domain(hbl),
        }),
    );

    EnsureTestAccountAliasBinding {
        account: hbl_account.clone(),
        alias: Some(hbl_home_alias.clone()),
        lease_expiry_ms: None,
    }
    .execute(&authority, &mut tx)
    .expect("bind HBL home alias");
    EnsureTestAccountAliasBinding {
        account: hbl_account.clone(),
        alias: Some(hbl_secondary_alias.clone()),
        lease_expiry_ms: None,
    }
    .execute(&authority, &mut tx)
    .expect("same-FI secondary aliases remain supported");

    tx.world
        .insert_account_alias_binding(ubl_home_alias.clone(), ubl_account.clone());
    tx.world.account_rekey_records.insert(
        ubl_home_alias.clone(),
        AccountRekeyRecord::new(ubl_home_alias.clone(), ubl_account.clone()),
    );
    seed_account_alias_lease_record(&mut tx, &ubl_account, &ubl_home_alias);

    let err = EnsureTestAccountAliasBinding {
        account: ubl_account.clone(),
        alias: Some(hbl_foreign_target_alias.clone()),
        lease_expiry_ms: None,
    }
    .execute(&authority, &mut tx)
    .expect_err("HBL must not add a secondary alias to a UBL-home account");
    assert!(
        instruction_error_contains(&err, "jointly-authorized migration"),
        "unexpected cross-FI secondary-binding error: {err}"
    );
    assert!(
        tx.world
            .account_aliases
            .get(&hbl_foreign_target_alias)
            .is_none(),
        "rejected foreign-home secondary alias must remain unbound"
    );

    let err = EnsureTestAccountAliasBinding {
        account: ubl_account.clone(),
        alias: Some(hbl_home_alias.clone()),
        lease_expiry_ms: None,
    }
    .execute(&authority, &mut tx)
    .expect_err("HBL must not repoint an existing alias to a UBL-home account");
    assert!(
        instruction_error_contains(&err, "alias.owner.conflict"),
        "unexpected cross-FI repoint error: {err}"
    );
    assert_eq!(
        tx.world.account_aliases.get(&hbl_home_alias),
        Some(&hbl_account),
        "rejected cross-FI repoint must preserve the HBL binding"
    );
    assert_eq!(
        tx.world.account_aliases.get(&ubl_home_alias),
        Some(&ubl_account),
        "rejected cross-FI repoint must preserve the UBL home"
    );

    tx.world.remove_account_alias_binding(&hbl_secondary_alias);
    tx.world
        .account_rekey_records
        .remove(hbl_secondary_alias.clone());
    let err = EnsureTestAccountAliasBinding {
        account: unhomed_account,
        alias: Some(hbl_home_alias.clone()),
        lease_expiry_ms: None,
    }
    .execute(&authority, &mut tx)
    .expect_err("repointing must not strand the previous account without an FI home");
    assert!(
        instruction_error_contains(&err, "alias.owner.conflict"),
        "unexpected last-home repoint error: {err}"
    );
    assert_eq!(
        tx.world.account_aliases.get(&hbl_home_alias),
        Some(&hbl_account),
        "rejected last-home repoint must preserve its source binding"
    );
}

#[test]
fn clearing_primary_status_keeps_retail_home_binding_and_blocks_cross_fi_setup() {
    let state = test_state();
    let mut block = test_block(&state);
    let mut tx = block.transaction();

    let retail = DataSpaceId::new(10);
    install_dataspace_catalog_with_lane(&mut tx, retail, "sbp", LaneVisibility::Public);
    let hbl = DomainId::try_new("hbl", "sbp").expect("HBL alias domain");
    let ubl = DomainId::try_new("ubl", "sbp").expect("UBL alias domain");
    let hbl_manager = fresh_account_id();
    let ubl_manager = fresh_account_id();
    let customer = fresh_account_id();
    for account in [&hbl_manager, &ubl_manager, &customer] {
        Register::account(Account::new(account.clone()))
            .execute(&hbl_manager, &mut tx)
            .expect("register CBDC alias fixture account");
    }
    let hbl_alias = alias_in_dataspace_domain(
        &hbl,
        retail,
        "switchhbl".parse::<Name>().expect("HBL alias label"),
    );
    let ubl_alias = alias_in_dataspace_domain(
        &ubl,
        retail,
        "homeubl".parse::<Name>().expect("UBL alias label"),
    );
    tx.world
        .account_mut(&customer)
        .expect("customer account")
        .set_label(Some(ubl_alias.clone()));
    tx.world
        .insert_account_alias_binding(ubl_alias.clone(), customer.clone());
    tx.world.account_rekey_records.insert(
        ubl_alias.clone(),
        AccountRekeyRecord::new(ubl_alias.clone(), customer.clone()),
    );
    tx.world.add_account_permission(
        &ubl_manager,
        Permission::from(CanManageAccountAlias {
            scope: AccountAliasPermissionScope::Domain(ubl),
        }),
    );
    tx.world.add_account_permission(
        &hbl_manager,
        Permission::from(CanManageAccountAlias {
            scope: AccountAliasPermissionScope::Domain(hbl),
        }),
    );
    seed_account_alias_lease_record(&mut tx, &customer, &hbl_alias);

    CasTestPrimaryAccountAlias::clear(customer.clone())
        .execute(&ubl_manager, &mut tx)
        .expect("explicit primary CAS may clear status without unbinding the FI home");
    assert_eq!(tx.world.account(&customer).expect("customer").label(), None);
    assert_eq!(tx.world.account_aliases.get(&ubl_alias), Some(&customer));

    let bind_err = EnsureTestAccountAliasBinding {
        account: customer.clone(),
        alias: Some(hbl_alias.clone()),
        lease_expiry_ms: None,
    }
    .execute(&hbl_manager, &mut tx)
    .expect_err("HBL manager must not bind while the UBL home remains bound");
    assert!(
        bind_err
            .to_string()
            .contains("jointly-authorized migration"),
        "unexpected cross-FI bind error: {bind_err}"
    );
    assert!(tx.world.account_aliases.get(&hbl_alias).is_none());
    assert_eq!(tx.world.account_aliases.get(&ubl_alias), Some(&customer));
}

#[test]
fn cbdc_retail_same_fi_primary_rotation_remains_supported() {
    let authority = (*ALICE_ID).clone();
    let state = test_state_with_authority(&authority);
    let mut block = test_block(&state);
    let mut tx = block.transaction();

    let retail = DataSpaceId::new(10);
    install_dataspace_catalog_with_lane(&mut tx, retail, "sbp", LaneVisibility::Public);
    let ubl = DomainId::try_new("ubl", "sbp").expect("UBL alias domain");
    let old_alias = alias_in_dataspace_domain(
        &ubl,
        retail,
        "oldubl".parse::<Name>().expect("old UBL alias label"),
    );
    let new_alias = alias_in_dataspace_domain(
        &ubl,
        retail,
        "newubl".parse::<Name>().expect("new UBL alias label"),
    );
    let customer = fresh_account_id();
    Register::account(Account::new(customer.clone()))
        .execute(&authority, &mut tx)
        .expect("register UBL customer");
    tx.world
        .account_mut(&customer)
        .expect("customer account")
        .set_label(Some(old_alias.clone()));
    tx.world
        .insert_account_alias_binding(old_alias.clone(), customer.clone());
    tx.world.account_rekey_records.insert(
        old_alias.clone(),
        AccountRekeyRecord::new(old_alias.clone(), customer.clone()),
    );
    seed_account_alias_lease_record(&mut tx, &customer, &new_alias);
    tx.world.add_account_permission(
        &authority,
        Permission::from(CanManageAccountAlias {
            scope: AccountAliasPermissionScope::Domain(ubl),
        }),
    );

    EnsureTestAccountAliasBinding {
        account: customer.clone(),
        alias: Some(new_alias.clone()),
        lease_expiry_ms: None,
    }
    .execute(&authority, &mut tx)
    .expect("add a same-FI secondary alias before rotation");
    CasTestPrimaryAccountAlias {
        account: customer.clone(),
        alias: Some(new_alias.clone()),
        lease_expiry_ms: None,
    }
    .execute(&authority, &mut tx)
    .expect("atomically rotate the primary alias within UBL");

    assert_eq!(
        tx.world.account(&customer).expect("customer").label(),
        Some(&new_alias)
    );
    assert_eq!(tx.world.account_aliases.get(&old_alias), Some(&customer));
    assert_eq!(tx.world.account_aliases.get(&new_alias), Some(&customer));
}

#[test]
fn cleared_primary_status_does_not_enable_cross_fi_replacement() {
    let authority = (*ALICE_ID).clone();
    let state = test_state_with_authority(&authority);
    let mut block = test_block(&state);
    let mut tx = block.transaction();

    let retail = DataSpaceId::new(10);
    install_dataspace_catalog_with_lane(&mut tx, retail, "sbp", LaneVisibility::Public);
    let hbl = DomainId::try_new("hbl", "sbp").expect("HBL alias domain");
    let ubl = DomainId::try_new("ubl", "sbp").expect("UBL alias domain");
    let hbl_alias = alias_in_dataspace_domain(
        &hbl,
        retail,
        "replacementhbl".parse::<Name>().expect("HBL alias label"),
    );
    let ubl_alias = alias_in_dataspace_domain(
        &ubl,
        retail,
        "primaryubl".parse::<Name>().expect("UBL alias label"),
    );
    let target = fresh_account_id();
    Register::account(Account::new(target.clone()))
        .execute(&authority, &mut tx)
        .expect("register alias target");
    tx.world
        .account_mut(&target)
        .expect("alias target")
        .set_label(Some(ubl_alias.clone()));
    tx.world
        .insert_account_alias_binding(ubl_alias.clone(), target.clone());
    tx.world.account_rekey_records.insert(
        ubl_alias.clone(),
        AccountRekeyRecord::new(ubl_alias.clone(), target.clone()),
    );
    seed_account_alias_lease_record(&mut tx, &target, &hbl_alias);
    tx.world.add_account_permission(
        &authority,
        Permission::from(CanManageAccountAlias {
            scope: AccountAliasPermissionScope::Domain(hbl),
        }),
    );

    let err = CasTestPrimaryAccountAlias {
        account: target.clone(),
        alias: Some(hbl_alias.clone()),
        lease_expiry_ms: None,
    }
    .execute(&authority, &mut tx)
    .expect_err("HBL permission must not remove an existing UBL primary alias");
    assert!(
        instruction_error_contains(&err, "jointly-authorized migration"),
        "unexpected primary-replacement error: {err}"
    );
    assert_eq!(
        tx.world.account(&target).expect("alias target").label(),
        Some(&ubl_alias)
    );
    assert_eq!(tx.world.account_aliases.get(&ubl_alias), Some(&target));
    assert!(tx.world.account_aliases.get(&hbl_alias).is_none());

    let err = CasTestPrimaryAccountAlias {
        account: target.clone(),
        alias: None,
        lease_expiry_ms: None,
    }
    .execute(&authority, &mut tx)
    .expect_err("HBL permission must not clear an existing UBL primary alias");
    assert!(
        instruction_error_contains(&err, "exact management permission"),
        "unexpected primary-clear error: {err}"
    );
    assert_eq!(tx.world.account_aliases.get(&ubl_alias), Some(&target));

    tx.world.add_account_permission(
        &authority,
        Permission::from(CanManageAccountAlias {
            scope: AccountAliasPermissionScope::Domain(ubl),
        }),
    );
    CasTestPrimaryAccountAlias::clear(target.clone())
        .execute(&authority, &mut tx)
        .expect("primary status may clear while the UBL home binding remains");
    let err = CasTestPrimaryAccountAlias {
        account: target.clone(),
        alias: Some(hbl_alias.clone()),
        lease_expiry_ms: None,
    }
    .execute(&authority, &mut tx)
    .expect_err("cross-FI primary migration requires an explicit joint instruction");
    assert!(
        instruction_error_contains(&err, "jointly-authorized migration"),
        "unexpected cross-FI primary migration error: {err}"
    );
    assert_eq!(
        tx.world.account(&target).expect("alias target").label(),
        None
    );
    assert!(tx.world.account_aliases.get(&hbl_alias).is_none());
    assert_eq!(tx.world.account_aliases.get(&ubl_alias), Some(&target));
}

#[test]
fn primary_alias_cas_in_retail_namespace_requires_active_sns_lease() {
    let authority = (*ALICE_ID).clone();
    let state = test_state_with_authority(&authority);
    let mut block = test_block(&state);
    let mut tx = block.transaction();
    let (_, cbuae) = install_retail_dataspace_catalog(&mut tx);

    let account_id = fresh_account_id();
    let alias = AccountAlias::domainless("primaryretail".parse::<Name>().expect("label"), cbuae);
    Register::account(Account::new(account_id.clone()))
        .execute(&authority, &mut tx)
        .expect("register account");
    seed_account_alias_manage_permissions(&mut tx, &authority, &alias);

    let err = CompareAndSetPrimaryAccountAlias::new(
        account_id.clone(),
        None,
        Some(resolved_account_alias(&tx, &alias)),
    )
    .execute(&authority, &mut tx)
    .expect_err("retail primary alias must require an SNS lease");
    assert!(
        instruction_error_contains(&err, "not found"),
        "unexpected error: {err}"
    );
    assert!(tx.world.account_aliases.get(&alias).is_none());
}
