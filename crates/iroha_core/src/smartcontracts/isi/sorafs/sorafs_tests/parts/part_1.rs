use super::*;
use crate::{
    kura::Kura,
    query::store::LiveQueryStore,
    state::{State, World},
};
use blake3::hash as blake3_hash;
use core::str::FromStr;
use hex;
use iroha_crypto::{Algorithm, Hash, KeyPair, PrivateKey, Signature};
use iroha_data_model::{
    IntoKeyValue, Registrable,
    isi::{
        error::{InstructionExecutionError, InvalidParameterError},
        sorafs::{
            ApplySorafsRepairTaskAction, ApprovePinManifest, BindManifestAlias,
            CompleteReplicationOrder, ExpireReplicationOrder, IssueReplicationOrder,
            RecordCapacityTelemetry, RegisterCapacityDeclaration, RegisterCapacityDispute,
            RegisterPinManifest, RegisterProviderOwner, RetirePinManifest,
            ReviseReplicationOrderAssignments, SetPricingSchedule,
            SetProviderIngestCompletionAuthority, SetSorafsReputationJournalAuthorityPolicy,
            SorafsRepairClaimV1, SorafsRepairCompleteV1, SorafsRepairEscalateV1,
            SorafsRepairFailV1, SorafsRepairRenewV1, SorafsRepairTaskActionV1,
            SubmitSorafsRepairAppeal, SubmitSorafsRepairTask, UnregisterProviderOwner,
            UpsertProviderCredit,
        },
    },
    metadata::Metadata,
    name::Name,
    permission::{Permission as AccountPermission, Permissions},
    prelude::{Account, AccountId, Asset, AssetDefinition, AssetId, Domain},
    query::error::FindError,
    sorafs::{
        capacity::{
            CapacityDisputeEvidence, CapacityDisputeId, CapacityDisputeRecord,
            CapacityDisputeStatus, CapacityFeeLedgerEntry, ProviderId,
        },
        pin_registry::{
            ChunkerProfileHandle, ManifestAliasBinding, ManifestAliasId, ManifestDigest,
            PinManifestRecord, PinPolicy, PinStatus, ProviderIngestCompletionAuthorityV1,
            ProviderIngestCompletionSignerPolicyV1, ProviderIngestFinalizedAnchorV1,
            ReplicationOrderId, ReplicationOrderStatus, StorageClass,
        },
        pricing::{
            CollateralPolicy, CreditPolicy, PricingScheduleRecord, ProviderCreditRecord,
            SECONDS_PER_BILLING_MONTH, TierRate,
        },
        reputation::{
            REPUTATION_JOURNAL_AUTHORITY_POLICY_VERSION_V1, ReputationJournalAuthorityPolicyV1,
        },
    },
};
use iroha_executor_data_model::permission::sorafs::CanOperateSorafsRepair;
use iroha_primitives::{bigint::BigInt, json::Json};
use nonzero_ext::nonzero;
use norito::{json, to_bytes};
use sorafs_manifest::orderbook::BYTES_PER_GIB;
use sorafs_manifest::{
    DagCodecId, GovernanceProofs, ManifestBuilder, ManifestV1,
    capacity::{
        CAPACITY_DECLARATION_VERSION_V1, CAPACITY_DISPUTE_VERSION_V1, CapacityDeclarationV1,
        CapacityDisputeKind, CapacityDisputeV1, CapacityMetadataEntry, ChunkerCommitmentV1,
        REPLICATION_ORDER_VERSION_V1, ReplicationAssignmentV1, ReplicationOrderSlaV1,
        ReplicationOrderV1,
    },
    pin_registry::{
        AliasBindingV1, AliasProofBundleV1, alias_merkle_root, alias_proof_signature_digest,
    },
    provider_advert::{CapabilityType, StakePointer},
    repair::{
        REPAIR_EVIDENCE_VERSION_V1, REPAIR_REPORT_VERSION_V1, REPAIR_SLASH_PROPOSAL_VERSION_V1,
        RepairCauseV1, RepairEvidenceV1, RepairManualCauseV1,
    },
};
use std::{collections::BTreeSet, convert::TryInto};
fn canonical_profile(handle: &ChunkerProfileHandle) -> String {
    format!("{}.{}@{}", handle.namespace, handle.name, handle.semver)
}
fn build_envelope(record: &PinManifestRecord, keypair: &KeyPair) -> (Vec<u8>, String) {
    let manifest_hex = hex::encode(record.digest.as_bytes());
    let chunk_hex = hex::encode(record.chunk_digest_sha3_256);
    let profile = canonical_profile(&record.chunker);
    let signature = Signature::try_new(keypair.private_key(), record.digest.as_bytes())
        .expect("council envelope fixture should sign");
    let signature_hex = hex::encode(signature.payload());
    let public_key = keypair.public_key();
    let (_, signer_bytes) = public_key
        .try_to_bytes()
        .expect("fixture public key must be valid");
    let signer_hex = hex::encode(signer_bytes);
    let signer_multihash = public_key.to_string();
    let mut signature_entry = json::Map::new();
    signature_entry.insert("algorithm".into(), json::Value::from("ed25519"));
    signature_entry.insert("signer".into(), json::Value::from(signer_hex));
    signature_entry.insert("signature".into(), json::Value::from(signature_hex.clone()));
    signature_entry.insert(
        "signer_multihash".into(),
        json::Value::from(signer_multihash.clone()),
    );
    let signatures = json::Value::Array(vec![json::Value::Object(signature_entry)]);

    let mut envelope_map = json::Map::new();
    envelope_map.insert("chunk_digest_sha3_256".into(), json::Value::from(chunk_hex));
    envelope_map.insert("manifest_blake3".into(), json::Value::from(manifest_hex));
    envelope_map.insert("profile".into(), json::Value::from(profile));
    envelope_map.insert("signatures".into(), signatures);
    let envelope = json::Value::Object(envelope_map);
    let mut serialized = json::to_vec_pretty(&envelope).expect("serialize council envelope");
    serialized.push(b'\n');
    (serialized, signature_hex)
}

fn council_approval_signer(
    signer_id: &str,
    keypair: &KeyPair,
    valid_from_block_height: u64,
    revoked_at_block_height: Option<u64>,
) -> iroha_config::parameters::actual::SorafsPinApprovalSigner {
    iroha_config::parameters::actual::SorafsPinApprovalSigner {
        signer_id: signer_id.to_owned(),
        public_key: keypair.public_key().clone(),
        valid_from_block_height,
        revoked_at_block_height,
    }
}

fn council_approval_policy(
    quorum: u16,
    mut signers: Vec<iroha_config::parameters::actual::SorafsPinApprovalSigner>,
) -> iroha_config::parameters::actual::SorafsPinPolicyConstraints {
    signers.sort_by(|left, right| left.signer_id.cmp(&right.signer_id));
    iroha_config::parameters::actual::SorafsPinPolicyConstraints {
        require_council_signatures: true,
        approval_quorum: quorum,
        approval_signers: signers,
        ..Default::default()
    }
}

fn set_council_approval_policy(
    state_transaction: &mut StateTransaction<'_, '_>,
    quorum: u16,
    signers: Vec<iroha_config::parameters::actual::SorafsPinApprovalSigner>,
) {
    let policy = council_approval_policy(quorum, signers);
    state_transaction
        .gov
        .sorafs_pin_policy
        .require_council_signatures = true;
    state_transaction.gov.sorafs_pin_policy.approval_quorum = policy.approval_quorum;
    state_transaction.gov.sorafs_pin_policy.approval_signers = policy.approval_signers;
}

fn build_trusted_envelope(
    state_transaction: &mut StateTransaction<'_, '_>,
    record: &PinManifestRecord,
    keypair: &KeyPair,
) -> (Vec<u8>, String) {
    set_council_approval_policy(
        state_transaction,
        1,
        vec![council_approval_signer("council-a", keypair, 0, None)],
    );
    build_envelope(record, keypair)
}

fn council_envelope_error(
    record: &PinManifestRecord,
    envelope: &[u8],
    policy: &iroha_config::parameters::actual::SorafsPinPolicyConstraints,
    executing_block_height: u64,
) -> String {
    match verify_council_envelope(record, envelope, policy, executing_block_height)
        .expect_err("adversarial council envelope must fail")
    {
        InstructionExecutionError::InvalidParameter(InvalidParameterError::SmartContract(
            message,
        )) => message,
        other => panic!("unexpected council envelope error: {other:?}"),
    }
}

const SMALL_ORDER_ED25519_R: [u8; 32] = [
    1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
];

const NONCANONICAL_ED25519_R: [u8; 32] = [
    0xee, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff,
    0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0x7f,
];

fn checked_keypair() -> KeyPair {
    KeyPair::try_random().expect("SoraFS fixture key generation should succeed")
}

fn checked_ed25519_keypair() -> KeyPair {
    KeyPair::try_random_with_algorithm(Algorithm::Ed25519)
        .expect("SoraFS Ed25519 fixture key generation should succeed")
}

fn checked_account_id() -> AccountId {
    AccountId::new(checked_keypair().public_key().clone())
}

fn xor_quantity_nanos(value: u128) -> Quantity {
    let nanos_per_xor = Quantity::from(1_000_000_000_u64);
    Quantity::from(value)
        .try_div_decimal_exact(nanos_per_xor.as_numeric())
        .expect("u128 nano-XOR test fixture fits Quantity")
}

fn exact_xor_nanos(value: &Quantity) -> u128 {
    let nanos = value
        .try_mul_decimal(&Numeric::from(1_000_000_000_u64))
        .expect("SoraFS XOR quantity scales exactly to nanounits");
    assert_eq!(nanos.scale(), 0, "SoraFS XOR quantity is nano-exact");
    nanos
        .as_numeric()
        .try_mantissa_u128()
        .expect("bounded non-negative XOR nanounits fit u128")
}

fn max_positive_quantity() -> Quantity {
    let mut bytes = [0xff; 64];
    bytes[63] = 0x7f;
    Quantity::from_canonical_numeric(Numeric::new(
        BigInt::from_twos_bytes(&bytes).expect("512-bit positive mantissa fits"),
        0,
    ))
    .expect("maximum positive Numeric is a Quantity")
}

fn provider_credit_nanos(
    provider_id: ProviderId,
    available_credit_nanos: u128,
    bonded_nanos: u128,
) -> ProviderCreditRecord {
    ProviderCreditRecord::new(
        provider_id,
        xor_quantity_nanos(available_credit_nanos),
        xor_quantity_nanos(bonded_nanos),
        Quantity::zero(),
        Quantity::zero(),
        0,
        0,
        Metadata::default(),
    )
}

fn replace_test_tier(schedule: &mut PricingScheduleRecord, replacement: TierRate) {
    let storage_class = replacement.storage_class;
    let tier = schedule
        .tiers
        .iter_mut()
        .find(|tier| tier.storage_class == storage_class)
        .expect("launch schedule contains every storage class");
    *tier = replacement;
}

#[test]
fn xor_quantity_ratio_is_exact_checked_and_rounds_at_nano_boundaries() {
    let zero = Quantity::zero();
    let one_nano = xor_quantity_nanos(1);
    let two_nanos = xor_quantity_nanos(2);

    assert_eq!(
        round_xor_quantity_ratio(&xor_quantity_nanos(8), 5_000, 10_000)
            .expect("bounded exact ratio"),
        xor_quantity_nanos(4)
    );
    assert_eq!(
        round_xor_quantity_ratio(&one_nano, 1, 2).expect("half nano rounds away from zero"),
        one_nano
    );
    assert_eq!(
        round_xor_quantity_ratio(&two_nanos, 1, 3)
            .expect("sub-nano result rounds to the XOR scale"),
        xor_quantity_nanos(1)
    );
    assert_eq!(
        round_xor_quantity_ratio(&xor_quantity_nanos(1), 1, 3)
            .expect("sub-half-nano result rounds to zero"),
        zero
    );
    assert_eq!(
        round_xor_quantity_ratio(&Quantity::zero(), u128::MAX, 1)
            .expect("zero remains zero for any bounded multiplier"),
        Quantity::zero()
    );

    let fractional: Quantity = "1.234567891"
        .parse()
        .expect("canonical fractional Quantity");
    assert_eq!(
        round_xor_quantity_ratio(&fractional, 1, 2).expect("bounded fractional ratio"),
        "0.617283946"
            .parse::<Quantity>()
            .expect("canonical rounded Quantity")
    );
    assert_eq!(
        round_xor_quantity_ratio(&xor_quantity_nanos(1), 1, 0),
        Err(NumericOperationError::DivisionByZero)
    );
    assert_eq!(
        xor_quantity_nanos(1).checked_sub(&xor_quantity_nanos(2)),
        Err(NumericOperationError::QuantityUnderflow)
    );
    assert_eq!(
        round_xor_quantity_ratio(&max_positive_quantity(), 2, 1),
        Err(NumericOperationError::MantissaOverflow)
    );
}

#[test]
fn integer_ratio_helper_rejects_invalid_or_overflowing_economic_inputs() {
    assert_eq!(checked_mul_div_round_u128(5, 1, 2), Ok(3));
    assert_eq!(
        checked_mul_div_round_u128(1, 1, 0),
        Err(PricingComputationError::DivisionByZero(
            "u128 multiply/divide"
        ))
    );
    assert_eq!(
        checked_mul_div_round_u128(u128::MAX, 2, 1),
        Err(PricingComputationError::ArithmeticOverflow(
            "u128 multiply/divide"
        ))
    );
}

#[test]
fn checked_keypair_helpers_preserve_requested_algorithm() {
    assert_eq!(checked_keypair().algorithm(), Algorithm::default());
    assert_eq!(checked_ed25519_keypair().algorithm(), Algorithm::Ed25519);
}

pub(super) fn block_header() -> iroha_data_model::block::BlockHeader {
    iroha_data_model::block::BlockHeader::new(nonzero!(1_u64), None, None, None, 0, 0)
}

fn capacity_dispute_block_header() -> iroha_data_model::block::BlockHeader {
    iroha_data_model::block::BlockHeader::new(
        nonzero!(1_u64),
        None,
        None,
        None,
        1_700_000_128_000,
        0,
    )
}

fn activate_reputation_policy(
    stx: &mut StateTransaction<'_, '_>,
    authority: &AccountId,
) -> [u8; 32] {
    let policy = ReputationJournalAuthorityPolicyV1 {
        version: REPUTATION_JOURNAL_AUTHORITY_POLICY_VERSION_V1,
        revision: 1,
        predecessor_policy_digest: None,
        por_recorder_authority: authority.clone(),
        dispute_recorder_authority: authority.clone(),
        token_recorder_authority: authority.clone(),
        max_source_age_ms: 24 * 60 * 60 * 1_000,
    };
    let digest = policy.canonical_digest().expect("reputation policy digest");
    SetSorafsReputationJournalAuthorityPolicy::new(policy)
        .execute(authority, stx)
        .expect("activate reputation recorder policy");
    digest
}

fn repair_block_header(height: u64, creation_time_ms: u64) -> iroha_data_model::block::BlockHeader {
    iroha_data_model::block::BlockHeader::new(
        std::num::NonZeroU64::new(height).expect("non-zero test block height"),
        None,
        None,
        None,
        creation_time_ms,
        0,
    )
}

fn transact_repair(
    state: &mut State,
    height: u64,
    creation_time_ms: u64,
    operation: impl FnOnce(
        &mut crate::state::StateTransaction<'_, '_>,
    ) -> Result<(), InstructionExecutionError>,
) -> Result<(), InstructionExecutionError> {
    let header = repair_block_header(height, creation_time_ms);
    let block_hash = iroha_crypto::HashOf::new(&header);
    let mut block = state.block(header);
    let mut transaction = block.transaction();
    operation(&mut transaction)?;
    transaction.apply();
    block.commit().expect("commit repair test block");
    state.push_block_hash_for_testing(block_hash);
    Ok(())
}

fn committed_repair_fixture(
    ticket_id: &str,
    source_identity: [u8; 32],
    mutate: impl FnOnce(
        &RepairReportV1,
        &mut crate::state::StateTransaction<'_, '_>,
    ) -> Result<(), InstructionExecutionError>,
) -> State {
    let mut state = make_state();
    let provider = ProviderId::new([0xF1; 32]);
    grant_repair_operator(&mut state, &alice(), provider);
    let report = repair_report(ticket_id, provider, [0xF2; 32], &alice(), 4_000);
    transact_repair(&mut state, 1, 4_000_000, |transaction| {
        SubmitSorafsRepairTask::new(
            source_identity,
            to_bytes(&report).expect("encode repair fixture report"),
        )
        .execute(&alice(), transaction)?;
        mutate(&report, transaction)
    })
    .expect("commit repair fixture");
    state
}

#[test]
fn repair_committed_event_query_returns_anchored_empty_page_for_proven_empty_state() {
    let mut state = make_state();
    let header = repair_block_header(1, 4_000_000);
    let block_hash = iroha_crypto::HashOf::new(&header);
    state.push_block_hash_for_testing(block_hash);

    let page = FindSorafsRepairEvents::new(None, None, 10)
        .execute(&state.view())
        .expect("proven-empty repair state has an anchored empty event page");

    assert_eq!(page.finalized_cursor.height, 1);
    assert_eq!(page.finalized_cursor.block_hash, *block_hash.as_ref());
    assert!(page.events.is_empty());
    assert!(!page.has_more);
    assert!(page.next_after.is_none());
}

fn repair_report(
    ticket_id: &str,
    provider_id: ProviderId,
    manifest_digest: [u8; 32],
    auditor: &AccountId,
    submitted_at_unix: u64,
) -> RepairReportV1 {
    RepairReportV1 {
        version: REPAIR_REPORT_VERSION_V1,
        ticket_id: RepairTicketId(ticket_id.to_owned()),
        auditor_account: auditor.to_string(),
        submitted_at_unix,
        evidence: RepairEvidenceV1 {
            version: REPAIR_EVIDENCE_VERSION_V1,
            manifest_digest,
            provider_id: *provider_id.as_bytes(),
            por_history_id: None,
            cause: RepairCauseV1::Manual(RepairManualCauseV1 {
                reason: "chain-authoritative test".to_owned(),
            }),
            evidence_json: None,
            notes: None,
        },
        notes: None,
    }
}

fn repair_report_payloads_at_ledger_boundary(report: &RepairReportV1) -> (Vec<u8>, Vec<u8>) {
    let encode_with_padding = |padding: usize| {
        let mut candidate = report.clone();
        candidate.evidence.evidence_json = Some(format!("\"{}\"", "x".repeat(padding)));
        candidate
            .validate()
            .expect("boundary repair report remains semantically valid");
        to_bytes(&candidate).expect("encode boundary repair report")
    };

    let mut largest_accepted_padding = 0_usize;
    let mut first_rejected_padding = REPAIR_LEDGER_MAX_CANONICAL_PAYLOAD_BYTES_V1;
    while encode_with_padding(first_rejected_padding).len()
        <= REPAIR_LEDGER_MAX_CANONICAL_PAYLOAD_BYTES_V1
    {
        first_rejected_padding = first_rejected_padding
            .checked_mul(2)
            .expect("repair report boundary search remains bounded");
    }
    while largest_accepted_padding + 1 < first_rejected_padding {
        let candidate_padding =
            largest_accepted_padding + (first_rejected_padding - largest_accepted_padding) / 2;
        if encode_with_padding(candidate_padding).len()
            <= REPAIR_LEDGER_MAX_CANONICAL_PAYLOAD_BYTES_V1
        {
            largest_accepted_padding = candidate_padding;
        } else {
            first_rejected_padding = candidate_padding;
        }
    }

    let largest_accepted = encode_with_padding(largest_accepted_padding);
    let first_rejected = encode_with_padding(first_rejected_padding);
    assert_eq!(
        first_rejected_padding,
        largest_accepted_padding + 1,
        "boundary search finds adjacent valid report payloads"
    );
    assert!(largest_accepted.len() <= REPAIR_LEDGER_MAX_CANONICAL_PAYLOAD_BYTES_V1);
    assert!(first_rejected.len() > REPAIR_LEDGER_MAX_CANONICAL_PAYLOAD_BYTES_V1);
    (largest_accepted, first_rejected)
}

fn grant_repair_operator(state: &mut State, account: &AccountId, provider_id: ProviderId) {
    let permission = AccountPermission::from(CanOperateSorafsRepair { provider_id });
    let mut permissions = {
        let view = state.world.account_permissions.view();
        view.get(account)
            .cloned()
            .unwrap_or_else(Permissions::default)
    };
    permissions.insert(permission);
    state
        .world
        .account_permissions
        .insert(account.clone(), permissions);
}

fn revoke_repair_operator(state: &mut State, account: &AccountId, provider_id: ProviderId) {
    let permission = AccountPermission::from(CanOperateSorafsRepair { provider_id });
    let mut permissions = {
        let view = state.world.account_permissions.view();
        view.get(account)
            .cloned()
            .unwrap_or_else(Permissions::default)
    };
    assert!(
        permissions.remove(&permission),
        "repair operator fixture permission must exist before revocation"
    );
    state
        .world
        .account_permissions
        .insert(account.clone(), permissions);
}

fn seed_test_call_hash(stx: &mut crate::state::StateTransaction<'_, '_>) {
    stx.tx_call_hash = Some(Hash::prehashed([0x51; Hash::LENGTH]));
}

impl<'state> crate::state::StateBlock<'state> {
    fn sorafs_test_transaction<'block>(
        &'block mut self,
    ) -> crate::state::StateTransaction<'block, 'state> {
        let mut stx = self.transaction();
        seed_test_call_hash(&mut stx);
        stx
    }
}

impl crate::state::StateTransaction<'_, '_> {
    fn default_pin_manifest(&self) -> Option<&PinManifestRecord> {
        self.world.pin_manifests.get(&default_digest())
    }

    fn proof_health_alert(&self) -> Option<SorafsProofHealthAlert> {
        self.world
            .internal_event_buf
            .iter()
            .find_map(|entry| match entry.as_ref() {
                DataEvent::Sorafs(SorafsGatewayEvent::ProofHealth(alert)) => Some(alert.clone()),
                _ => None,
            })
    }
}

pub(super) fn make_state() -> State {
    let kura = Kura::blank_kura_for_testing();
    let handle = LiveQueryStore::start_test();
    let mut state = State::new_for_testing(World::new(), kura, handle);
    seed_public_pin_fee_accounts(&mut state);
    seed_sorafs_permissions(&mut state, &alice());
    state.gov.sorafs_telemetry.require_submitter = true;
    state.gov.sorafs_telemetry.submitters = vec![alice()];
    state
}

fn completion_anchor_hash() -> iroha_crypto::HashOf<iroha_data_model::block::BlockHeader> {
    let header =
        iroha_data_model::block::BlockHeader::new(nonzero!(1_u64), None, None, None, 42, 0);
    iroha_crypto::HashOf::new(&header)
}

fn completion_anchor() -> ProviderIngestFinalizedAnchorV1 {
    ProviderIngestFinalizedAnchorV1 {
        height: 1,
        block_hash: *completion_anchor_hash().as_ref(),
    }
}

fn make_state_with_completion_anchor() -> State {
    let mut state = make_state();
    state.push_block_hash_for_testing(completion_anchor_hash());
    state
}

fn completion_signer_policy(revision: u64) -> ProviderIngestCompletionSignerPolicyV1 {
    let digest_byte = u8::try_from(revision).unwrap_or(0xFE);
    ProviderIngestCompletionSignerPolicyV1 {
        policy_id: [0xA1; 32],
        revision,
        predecessor_digest: (revision > 1).then(|| [digest_byte.saturating_sub(1); 32]),
        policy_digest: [digest_byte; 32],
    }
}

fn completion_authority(owner: &AccountId, revision: u64) -> ProviderIngestCompletionAuthorityV1 {
    ProviderIngestCompletionAuthorityV1::new(owner.clone(), completion_signer_policy(revision))
}

fn completion_instruction(
    order_id: ReplicationOrderId,
    provider_id: ProviderId,
    completion_epoch: u64,
    owner: &AccountId,
) -> CompleteReplicationOrder {
    CompleteReplicationOrder {
        order_id,
        provider_id,
        completion_epoch,
        expected_authority: completion_authority(owner, 1),
        expected_assignment_revision: 1,
        finalized_anchor: completion_anchor(),
    }
}

fn seed_public_pin_fee_accounts(state: &mut State) {
    let fee_asset_id = state.gov.sorafs_pin_fee_asset_id.clone();
    if let Some(domain_id) = fee_asset_id.try_domain().cloned() {
        state
            .world
            .domains
            .insert(domain_id.clone(), Domain::new(domain_id).build(&alice()));
    }
    let (account_id, account_value) = Account::new(alice()).build(&alice()).into_key_value();
    state.world.accounts.insert(account_id, account_value);
    let (account_id, account_value) = Account::new(bob()).build(&alice()).into_key_value();
    state.world.accounts.insert(account_id, account_value);
    let treasury = state.gov.sorafs_pin_fee_treasury_account.clone();
    let (account_id, account_value) = Account::new(treasury).build(&alice()).into_key_value();
    state.world.accounts.insert(account_id, account_value);

    let definition = AssetDefinition::numeric(fee_asset_id.clone())
        .with_name(
            fee_asset_id
                .try_name()
                .map(ToString::to_string)
                .unwrap_or_else(|| "xor".to_owned()),
        )
        .build(&alice());
    if let Some(domain_id) = fee_asset_id.try_domain().cloned() {
        state
            .world
            .domain_asset_definitions
            .insert(domain_id, BTreeSet::from([fee_asset_id.clone()]));
    }
    let owner = definition.owned_by().clone();
    state
        .world
        .asset_definitions_by_owner
        .insert(owner, BTreeSet::from([fee_asset_id.clone()]));
    state
        .world
        .asset_definitions
        .insert(fee_asset_id.clone(), definition);
    seed_pin_fee_balance(state, &alice(), 10_000_000_000_000);
    seed_pin_fee_balance(state, &bob(), 10_000_000_000_000);
    let alice_asset = AssetId::new(fee_asset_id.clone(), alice());
    let bob_asset = AssetId::new(fee_asset_id.clone(), bob());
    state.world.asset_definition_holders.insert(
        fee_asset_id.clone(),
        BTreeSet::from([alice_asset.account().clone(), bob_asset.account().clone()]),
    );
    state.world.asset_definition_assets.insert(
        fee_asset_id.clone(),
        BTreeSet::from([alice_asset, bob_asset]),
    );
    state
        .world
        .asset_definition_nonzero_holders
        .insert(fee_asset_id, BTreeSet::from([alice(), bob()]));
}

fn seed_pin_fee_balance(state: &mut State, account: &AccountId, amount: u128) {
    let fee_asset_id = state.gov.sorafs_pin_fee_asset_id.clone();
    let asset_id = AssetId::new(fee_asset_id, account.clone());
    let (asset_id, asset_value) = Asset::new(asset_id, Quantity::from(amount)).into_key_value();
    state.world.assets.insert(asset_id, asset_value);
}

fn pin_fee_balance(stx: &crate::state::StateTransaction<'_, '_>, account: &AccountId) -> Quantity {
    let asset_id = AssetId::new(stx.gov.sorafs_pin_fee_asset_id.clone(), account.clone());
    stx.world
        .assets
        .get(&asset_id)
        .map(|value| value.as_ref().clone())
        .unwrap_or_else(Quantity::zero)
}

fn assert_pin_fee_balances_unchanged(
    stx: &crate::state::StateTransaction<'_, '_>,
    account: &AccountId,
    account_balance_before: Quantity,
    treasury: &AccountId,
    treasury_balance_before: Quantity,
) {
    assert_eq!(
        pin_fee_balance(stx, account),
        account_balance_before,
        "rejected pin registration must not charge the submitter"
    );
    assert_eq!(
        pin_fee_balance(stx, treasury),
        treasury_balance_before,
        "rejected pin registration must not credit treasury"
    );
}

struct PinFeeSnapshot {
    payer: AccountId,
    payer_balance: Quantity,
    treasury: AccountId,
    treasury_balance: Quantity,
}

impl PinFeeSnapshot {
    fn capture(stx: &StateTransaction<'_, '_>, payer: AccountId) -> Self {
        let treasury = stx.gov.sorafs_pin_fee_treasury_account.clone();
        Self {
            payer_balance: pin_fee_balance(stx, &payer),
            treasury_balance: pin_fee_balance(stx, &treasury),
            payer,
            treasury,
        }
    }

    fn assert_unchanged(&self, stx: &StateTransaction<'_, '_>) {
        assert_pin_fee_balances_unchanged(
            stx,
            &self.payer,
            self.payer_balance.clone(),
            &self.treasury,
            self.treasury_balance.clone(),
        );
    }
}

fn seed_provider_owners(
    stx: &mut crate::state::StateTransaction<'_, '_>,
    providers: &[ProviderId],
    owner: &AccountId,
) {
    for provider in providers {
        stx.world.provider_owners.insert(*provider, owner.clone());
        stx.world
            .provider_ingest_completion_authorities
            .insert(*provider, completion_authority(owner, 1));
    }
}

fn seed_sorafs_permissions(state: &mut State, authority: &AccountId) {
    let mut perms = Permissions::default();
    for name in [
        "CanRegisterSorafsPin",
        "CanApproveSorafsPin",
        "CanRetireSorafsPin",
        "CanBindSorafsAlias",
        "CanDeclareSorafsCapacity",
        "CanSubmitSorafsTelemetry",
        "CanFileSorafsCapacityDispute",
        "CanManageSorafsReputationJournalPolicy",
        "CanRecordSorafsReputationJournal",
        "CanResolveSorafsCapacityDispute",
        "CanIssueSorafsReplicationOrder",
        "CanCompleteSorafsReplicationOrder",
        "CanSetSorafsPricing",
        "CanUpsertSorafsProviderCredit",
        "CanRegisterSorafsProviderOwner",
        "CanUnregisterSorafsProviderOwner",
    ] {
        perms.insert(AccountPermission::new(name.to_string(), Json::new(())));
    }
    state
        .world
        .account_permissions
        .insert(authority.clone(), perms);
}

fn ensure_registered_account(
    stx: &mut crate::state::StateTransaction<'_, '_>,
    account_id: &AccountId,
    domain_id: &DomainId,
) {
    if stx.world.domains.get(domain_id).is_none() {
        Register::domain(iroha_data_model::domain::Domain::new(domain_id.clone()))
            .execute(&alice(), stx)
            .expect("register domain for account");
    }
    if stx.world.accounts.get(account_id).is_none() {
        Register::account(iroha_data_model::account::Account::new(account_id.clone()))
            .execute(&alice(), stx)
            .expect("register account");
    }
}

fn remove_permission(stx: &mut crate::state::StateTransaction<'_, '_>, name: &str) {
    if let Some(perms) = stx.world.account_permissions.get_mut(&alice()) {
        perms.retain(|perm| perm.name() != name);
    }
}

fn grant_permission(stx: &mut crate::state::StateTransaction<'_, '_>, name: &str) {
    stx.world
        .account_permissions
        .get_mut(&alice())
        .expect("Alice permission set")
        .insert(AccountPermission::new(name.to_owned(), Json::new(())));
}

fn smart_contract_error_message(error: &InstructionExecutionError) -> &str {
    match error {
        InstructionExecutionError::InvalidParameter(InvalidParameterError::SmartContract(
            message,
        )) => message,
        other => panic!("expected smart-contract parameter error, got {other:?}"),
    }
}

fn default_chunker() -> ChunkerProfileHandle {
    ChunkerProfileHandle {
        profile_id: 1,
        namespace: "sorafs".into(),
        name: "sf1".into(),
        semver: "1.0.0".into(),
        multihash_code: 0x1f,
    }
}

pub(super) fn default_digest() -> ManifestDigest {
    manifest_digest_for_seed(0xAA)
}

fn manifest_fixture_with_chunk_digest(seed: u8, chunk_digest_sha3_256: [u8; 32]) -> ManifestV1 {
    let commitment = seed.max(1);
    ManifestBuilder::new()
        .root_cid(sorafs_manifest::canonical_manifest_root_cid(
            [commitment; 32],
        ))
        .dag_codec(DagCodecId(
            sorafs_manifest::chunker_registry::MANIFEST_DAG_CODEC,
        ))
        .chunking_from_registry(sorafs_manifest::chunker_registry::default_descriptor().id)
        .chunk_digest_sha3_256(chunk_digest_sha3_256)
        .por_root([commitment.wrapping_add(2).max(1); 32])
        .content_length(default_content_length())
        .car_digest([commitment.wrapping_add(1).max(1); 32])
        .car_size(
            default_content_length()
                .checked_add(4096)
                .expect("fixture CAR size"),
        )
        .pin_policy(sorafs_manifest::PinPolicy {
            min_replicas: default_policy().min_replicas,
            storage_class: sorafs_manifest::StorageClass::Hot,
            retention_epoch: default_policy().retention_epoch,
        })
        .governance(GovernanceProofs::default())
        .build()
        .expect("fixture manifest")
}

fn chunk_digest_for_seed(seed: u8) -> [u8; 32] {
    [seed.wrapping_add(0x23).max(1); 32]
}

fn manifest_fixture(seed: u8) -> ManifestV1 {
    manifest_fixture_with_chunk_digest(seed, chunk_digest_for_seed(seed))
}

fn manifest_payload_for_seed(seed: u8) -> Vec<u8> {
    manifest_fixture(seed)
        .encode()
        .expect("encode fixture manifest")
}

fn manifest_digest_for_seed(seed: u8) -> ManifestDigest {
    ManifestDigest::from_manifest(&manifest_fixture(seed)).expect("digest fixture manifest")
}

fn fixture_seed_for_digest(digest: ManifestDigest) -> u8 {
    (1..=u8::MAX)
        .find(|seed| manifest_digest_for_seed(*seed) == digest)
        .expect("manifest digest must belong to a test fixture seed")
}

pub(super) fn root_cid_for_manifest(digest: ManifestDigest) -> ManifestRootCid {
    let manifest = manifest_fixture(fixture_seed_for_digest(digest));
    ManifestRootCid::try_from_slice(&manifest.root_cid).expect("canonical root CID")
}

fn por_root_for_manifest(digest: ManifestDigest) -> [u8; 32] {
    manifest_fixture(fixture_seed_for_digest(digest)).por_root
}

pub(super) fn default_root_cid() -> ManifestRootCid {
    root_cid_for_manifest(default_digest())
}

fn default_manifest_payload() -> Vec<u8> {
    manifest_payload_for_seed(0xAA)
}

pub(super) fn default_chunk_digest() -> [u8; 32] {
    chunk_digest_for_seed(0xAA)
}

pub(super) fn default_content_length() -> u64 {
    BYTES_PER_GIB
        .try_into()
        .expect("default GiB byte count fits u64")
}

pub(super) fn default_policy() -> PinPolicy {
    PinPolicy {
        min_replicas: 3,
        storage_class: iroha_data_model::sorafs::pin_registry::StorageClass::Hot,
        retention_epoch: 42,
    }
}

pub(super) fn second_digest() -> ManifestDigest {
    manifest_digest_for_seed(0xBB)
}

fn third_digest() -> ManifestDigest {
    manifest_digest_for_seed(0xCC)
}

pub(super) fn alias_binding_for(
    digest: ManifestDigest,
    namespace: &str,
    name: &str,
    bound_at: u64,
    expiry_epoch: u64,
) -> ManifestAliasBinding {
    let binding_payload = AliasBindingV1 {
        alias: format!("{namespace}/{name}"),
        manifest_cid: root_cid_for_manifest(digest).as_bytes().to_vec(),
        bound_at,
        expiry_epoch,
    };
    let mut bundle = AliasProofBundleV1 {
        binding: binding_payload,
        registry_root: [0u8; 32],
        registry_height: 1,
        generated_at_unix: bound_at,
        expires_at_unix: bound_at.checked_add(600).expect("alias proof expiry"),
        merkle_path: Vec::new(),
        council_signatures: Vec::new(),
    };
    let root =
        alias_merkle_root(&bundle.binding, &bundle.merkle_path).expect("compute alias proof root");
    bundle.registry_root = root;
    let digest_bytes = alias_proof_signature_digest(&bundle);
    let private = PrivateKey::from_bytes(Algorithm::Ed25519, &[0x22; 32]).expect("seeded key");
    let keypair = KeyPair::from_private_key(private).expect("derive keypair");
    let signature = Signature::try_new(keypair.private_key(), digest_bytes.as_ref())
        .expect("alias proof fixture should sign");
    let (_, signer_bytes) = keypair
        .public_key()
        .try_to_bytes()
        .expect("fixture public key must be valid");
    let signer: [u8; 32] = signer_bytes
        .try_into()
        .expect("ed25519 public key must be 32 bytes");
    bundle
        .council_signatures
        .push(sorafs_manifest::CouncilSignature {
            signer,
            signature: signature.payload().to_vec(),
        });
    let proof = to_bytes(&bundle).expect("encode alias proof bundle");
    ManifestAliasBinding {
        name: name.to_owned(),
        namespace: namespace.to_owned(),
        proof,
    }
}

fn sample_alias_binding() -> ManifestAliasBinding {
    alias_binding_for(default_digest(), "sora", "docs", 8, 16)
}

#[test]
fn register_pin_manifest_allows_public_submission() {
    let mut state = make_state();
    seed_sorafs_permissions(&mut state, &bob());
    let mut block = state.block(block_header());
    let mut stx = block.sorafs_test_transaction();
    if let Some(perms) = stx.world.account_permissions.get_mut(&alice()) {
        perms.clear();
    }
    let alice_balance_before = pin_fee_balance(&stx, &alice());
    let treasury_account = stx.gov.sorafs_pin_fee_treasury_account.clone();
    let treasury_balance_before = pin_fee_balance(&stx, &treasury_account);

    let register = RegisterPinManifest {
        manifest_payload: default_manifest_payload(),
        submitted_epoch: 5,
        alias: None,
        successor_of: None,
    };
    let expected_amount = stx
        .world
        .sorafs_pricing
        .get()
        .public_pin_fee(
            default_policy().storage_class,
            default_content_length(),
            default_policy().min_replicas,
            register.submitted_epoch,
            default_policy().retention_epoch,
        )
        .expect("default public pin fee");

    register
        .execute(&alice(), &mut stx)
        .expect("public register must succeed");

    let record = stx.default_pin_manifest().expect("manifest stored");
    assert_eq!(record.submitted_by, alice());
    assert_eq!(record.status, PinStatus::Approved(5));
    assert_eq!(record.content_length, default_content_length());
    assert_eq!(record.digest, default_digest());
    assert_eq!(record.root_cid, default_root_cid());
    assert_eq!(record.chunker, default_chunker());
    assert_eq!(record.por_root, por_root_for_manifest(default_digest()));
    assert_eq!(record.policy, default_policy());
    let payment = record
        .pin_fee_payment
        .as_ref()
        .expect("fee payment recorded");
    assert_eq!(payment.paid_by, alice());
    assert_eq!(payment.fee_asset_id, stx.gov.sorafs_pin_fee_asset_id);
    assert_eq!(
        payment.treasury_account_id,
        stx.gov.sorafs_pin_fee_treasury_account
    );
    assert_eq!(payment.amount, expected_amount);
    assert_eq!(
        pin_fee_balance(&stx, &alice()),
        alice_balance_before
            .checked_sub(&expected_amount)
            .expect("alice has enough fee balance")
    );
    assert_eq!(
        pin_fee_balance(&stx, &treasury_account),
        treasury_balance_before
            .checked_add(&expected_amount)
            .expect("treasury balance remains representable")
    );
}

#[test]
fn public_pin_cannot_reserve_alias_without_alias_permission() {
    let mut state = make_state();
    seed_sorafs_permissions(&mut state, &bob());
    let mut block = state.block(block_header());
    let mut stx = block.sorafs_test_transaction();
    remove_permission(&mut stx, "CanBindSorafsAlias");
    let fee_before = PinFeeSnapshot::capture(&stx, alice());
    let alias = default_alias_binding();

    let error = RegisterPinManifest {
        manifest_payload: default_manifest_payload(),
        submitted_epoch: 5,
        alias: Some(alias.clone()),
        successor_of: None,
    }
    .execute(&alice(), &mut stx)
    .expect_err("permissionless public pins must not reserve governed aliases");
    assert!(matches!(
        error,
        InstructionExecutionError::InvalidParameter(
            InvalidParameterError::SmartContract(message)
        ) if message.contains("CanBindSorafsAlias")
    ));
    assert!(stx.world.pin_manifests.get(&default_digest()).is_none());
    assert!(
        stx.world
            .manifest_aliases
            .get(&ManifestAliasId::from(&alias))
            .is_none()
    );
    fee_before.assert_unchanged(&stx);
}

#[test]
fn register_pin_manifest_rejects_unfunded_public_submission_without_side_effects() {
    let mut state = make_state();
    seed_sorafs_permissions(&mut state, &bob());
    let mut block = state.block(block_header());
    let mut stx = block.sorafs_test_transaction();
    if let Some(perms) = stx.world.account_permissions.get_mut(&alice()) {
        perms.clear();
    }

    let alice_fee_asset = AssetId::new(stx.gov.sorafs_pin_fee_asset_id.clone(), alice());
    stx.world.assets.remove(alice_fee_asset);
    let treasury_account = stx.gov.sorafs_pin_fee_treasury_account.clone();
    let treasury_balance_before = pin_fee_balance(&stx, &treasury_account);

    let register = RegisterPinManifest {
        manifest_payload: default_manifest_payload(),
        submitted_epoch: 5,
        alias: None,
        successor_of: None,
    };
    register
        .execute(&alice(), &mut stx)
        .expect_err("unfunded public pin registration must fail");

    assert!(
        stx.world.pin_manifests.get(&default_digest()).is_none(),
        "failed paid registration must not leave a manifest record"
    );
    assert_eq!(pin_fee_balance(&stx, &alice()), Quantity::zero());
    assert_eq!(
        pin_fee_balance(&stx, &treasury_account),
        treasury_balance_before,
        "failed paid registration must not credit treasury"
    );
}

#[test]
fn register_pin_manifest_rejects_insufficient_public_fee_without_side_effects() {
    let mut state = make_state();
    seed_sorafs_permissions(&mut state, &bob());
    let mut block = state.block(block_header());
    let mut stx = block.sorafs_test_transaction();
    if let Some(perms) = stx.world.account_permissions.get_mut(&alice()) {
        perms.clear();
    }

    let alice_fee_asset = AssetId::new(stx.gov.sorafs_pin_fee_asset_id.clone(), alice());
    let low_balance: Quantity = "0.000000001".parse().expect("non-negative low balance");
    let (asset_id, asset_value) = Asset::new(alice_fee_asset, low_balance.clone()).into_key_value();
    stx.world.assets.insert(asset_id, asset_value);
    let fee_before = PinFeeSnapshot::capture(&stx, alice());

    let register = RegisterPinManifest {
        manifest_payload: default_manifest_payload(),
        submitted_epoch: 5,
        alias: None,
        successor_of: None,
    };
    register
        .execute(&alice(), &mut stx)
        .expect_err("underfunded public pin registration must fail");

    assert!(
        stx.world.pin_manifests.get(&default_digest()).is_none(),
        "failed paid registration must not leave a manifest record"
    );
    fee_before.assert_unchanged(&stx);
}

#[test]
fn approve_pin_manifest_requires_permission() {
    let mut state = make_state();
    seed_sorafs_permissions(&mut state, &bob());
    let mut block = state.block(block_header());
    let mut stx = block.sorafs_test_transaction();
    remove_permission(&mut stx, "CanApproveSorafsPin");

    let approve = ApprovePinManifest {
        digest: default_digest(),
        approved_epoch: 1,
        council_envelope: None,
        council_envelope_digest: None,
    };

    let error = approve
        .execute(&alice(), &mut stx)
        .expect_err("permissionless approve must fail");
    assert!(matches!(
        error,
        InstructionExecutionError::InvalidParameter(
            InvalidParameterError::SmartContract(message)
        ) if message.contains("CanApproveSorafsPin")
    ));
}

#[test]
fn retire_pin_manifest_requires_permission() {
    let mut state = make_state();
    seed_sorafs_permissions(&mut state, &bob());
    let mut block = state.block(block_header());
    let mut stx = block.sorafs_test_transaction();
    remove_permission(&mut stx, "CanRetireSorafsPin");

    let retire = RetirePinManifest {
        digest: default_digest(),
        retired_epoch: 5,
        reason: None,
    };

    let error = retire
        .execute(&alice(), &mut stx)
        .expect_err("permissionless retire must fail");
    assert!(matches!(
        error,
        InstructionExecutionError::InvalidParameter(
            InvalidParameterError::SmartContract(message)
        ) if message.contains("CanRetireSorafsPin")
    ));
}

#[test]
fn bind_manifest_alias_requires_permission() {
    let mut state = make_state();
    seed_sorafs_permissions(&mut state, &bob());
    let mut block = state.block(block_header());
    let mut stx = block.sorafs_test_transaction();
    remove_permission(&mut stx, "CanBindSorafsAlias");

    let bind = BindManifestAlias {
        digest: default_digest(),
        binding: sample_alias_binding(),
        bound_epoch: 8,
        expiry_epoch: 12,
    };

    let error = bind
        .execute(&alice(), &mut stx)
        .expect_err("permissionless bind must fail");
    assert!(matches!(
        error,
        InstructionExecutionError::InvalidParameter(
            InvalidParameterError::SmartContract(message)
        ) if message.contains("CanBindSorafsAlias")
    ));
}

pub(super) fn register_and_approve_manifest(
    stx: &mut crate::state::StateTransaction<'_, '_>,
    digest: ManifestDigest,
    chunk_digest: [u8; 32],
) {
    let submitted_epoch = 5;
    let seed = fixture_seed_for_digest(digest);
    let manifest = manifest_fixture_with_chunk_digest(seed, chunk_digest);
    assert_eq!(
        ManifestDigest::from_manifest(&manifest).expect("digest registration fixture"),
        digest,
        "registration helper chunk digest must match the fixture digest"
    );
    let register = RegisterPinManifest {
        manifest_payload: manifest.encode().expect("encode registration fixture"),
        submitted_epoch,
        alias: None,
        successor_of: None,
    };
    register.execute(&alice(), stx).expect("register manifest");

    let stored_record = stx
        .world
        .pin_manifests
        .get(&digest)
        .expect("manifest stored")
        .clone();
    let council_key = checked_ed25519_keypair();
    set_council_approval_policy(
        stx,
        1,
        vec![council_approval_signer("council-a", &council_key, 0, None)],
    );
    let (envelope, _) = build_envelope(&stored_record, &council_key);

    let approve = ApprovePinManifest {
        digest,
        approved_epoch: submitted_epoch,
        council_envelope: Some(envelope),
        council_envelope_digest: None,
    };
    approve.execute(&alice(), stx).expect("approve manifest");
}

fn register_default_manifest(
    stx: &mut StateTransaction<'_, '_>,
    submitted_epoch: u64,
) -> PinManifestRecord {
    RegisterPinManifest {
        manifest_payload: default_manifest_payload(),
        submitted_epoch,
        alias: None,
        successor_of: None,
    }
    .execute(&alice(), stx)
    .expect("register manifest");
    stx.world
        .pin_manifests
        .get(&default_digest())
        .expect("manifest stored")
        .clone()
}

fn insert_manifest_with_status(
    stx: &mut crate::state::StateTransaction<'_, '_>,
    digest: ManifestDigest,
    chunk_digest: [u8; 32],
    successor_of: Option<ManifestDigest>,
    status: PinStatus,
) {
    let policy = default_policy();
    let content_length = default_content_length();
    let mut record = PinManifestRecord::new(
        digest,
        root_cid_for_manifest(digest),
        default_chunker(),
        chunk_digest,
        por_root_for_manifest(digest),
        content_length,
        policy,
        alice(),
        5,
        None,
        successor_of,
        Metadata::default(),
    );
    match status {
        PinStatus::Pending => {}
        PinStatus::Approved(epoch) => {
            let amount = stx
                .world
                .sorafs_pricing
                .get()
                .public_pin_fee(
                    policy.storage_class,
                    content_length,
                    policy.min_replicas,
                    5,
                    policy.retention_epoch,
                )
                .expect("fixture public pin fee");
            record.record_pin_fee_payment(PinFeePayment {
                paid_by: alice(),
                fee_asset_id: stx.gov.sorafs_pin_fee_asset_id.clone(),
                treasury_account_id: stx.gov.sorafs_pin_fee_treasury_account.clone(),
                amount,
            });
            record.approve(epoch, None);
        }
        PinStatus::Retired(epoch) => record.retire(epoch, None),
    }
    stx.world.pin_manifests.insert(digest, record);
}

fn insert_pending_manifest(
    stx: &mut crate::state::StateTransaction<'_, '_>,
    digest: ManifestDigest,
    chunk_digest: [u8; 32],
) {
    insert_manifest_with_status(stx, digest, chunk_digest, None, PinStatus::Pending);
}

fn insert_pending_manifest_with_alias(
    stx: &mut crate::state::StateTransaction<'_, '_>,
    digest: ManifestDigest,
    chunk_digest: [u8; 32],
    alias: ManifestAliasBinding,
) -> PinManifestRecord {
    let record = PinManifestRecord::new(
        digest,
        root_cid_for_manifest(digest),
        default_chunker(),
        chunk_digest,
        por_root_for_manifest(digest),
        default_content_length(),
        default_policy(),
        alice(),
        5,
        Some(alias),
        None,
        Metadata::default(),
    );
    stx.world.pin_manifests.insert(digest, record.clone());
    record
}

fn default_alias_binding() -> ManifestAliasBinding {
    alias_binding_for(
        default_digest(),
        "sora",
        "docs",
        5,
        default_policy().retention_epoch,
    )
}

fn assert_alias_registration_rejected_without_fee(
    alias: ManifestAliasBinding,
    expected_message: &str,
) {
    let state = make_state();
    let mut block = state.block(block_header());
    let mut stx = block.sorafs_test_transaction();
    let fee_before = PinFeeSnapshot::capture(&stx, alice());
    let instruction = RegisterPinManifest {
        manifest_payload: default_manifest_payload(),
        submitted_epoch: 5,
        alias: Some(alias),
        successor_of: None,
    };

    let err = instruction
        .execute(&alice(), &mut stx)
        .expect_err("registration must reject adversarial alias");

    match err {
        InstructionExecutionError::InvalidParameter(InvalidParameterError::SmartContract(
            message,
        )) => assert!(
            message.contains(expected_message),
            "expected error containing `{expected_message}`, got: {message}"
        ),
        other => panic!("unexpected error: {other:?}"),
    }
    assert!(
        stx.world.pin_manifests.get(&default_digest()).is_none(),
        "rejected alias registration must not store a pin manifest"
    );
    fee_before.assert_unchanged(&stx);
}

pub(super) fn replication_order_struct(
    order_id: ReplicationOrderId,
    manifest: ManifestDigest,
    providers: &[ProviderId],
    target_replicas: u16,
) -> ReplicationOrderV1 {
    let assignments = providers
        .iter()
        .map(|provider| ReplicationAssignmentV1 {
            provider_id: *provider.as_bytes(),
            slice_gib: 512,
            lane: None,
        })
        .collect();
    ReplicationOrderV1 {
        version: REPLICATION_ORDER_VERSION_V1,
        order_id: *order_id.as_bytes(),
        manifest_cid: root_cid_for_manifest(manifest).as_bytes().to_vec(),
        manifest_digest: *manifest.as_bytes(),
        chunking_profile: canonical_profile(&default_chunker()),
        target_replicas,
        assignments,
        issued_at: 1_700_000_000,
        deadline_at: 1_700_086_400,
        sla: ReplicationOrderSlaV1 {
            ingest_deadline_secs: 86_400,
            min_availability_percent_milli: 99_500,
            min_por_success_percent_milli: 98_000,
        },
        metadata: Vec::new(),
    }
}

pub(super) fn encode_replication_order(order: &ReplicationOrderV1) -> Vec<u8> {
    norito::encode_canonical(order).expect("serialize canonical replication order")
}

fn sample_capacity_declaration() -> CapacityDeclarationV1 {
    CapacityDeclarationV1 {
        version: CAPACITY_DECLARATION_VERSION_V1,
        provider_id: [0x11; 32],
        stake: StakePointer {
            pool_id: [0x22; 32],
            stake_amount: "1".parse().expect("canonical XOR stake"),
        },
        committed_capacity_gib: 1_024,
        chunker_commitments: vec![ChunkerCommitmentV1 {
            profile_id: "sorafs.sf1@1.0.0".to_string(),
            profile_aliases: None,
            committed_gib: 1_024,
            capability_refs: vec![CapabilityType::ToriiGateway],
        }],
        lane_commitments: Vec::new(),
        pricing: None,
        valid_from: 1_700_000_000,
        valid_until: 1_700_086_400,
        metadata: vec![CapacityMetadataEntry {
            key: PROVIDER_OWNER_METADATA_KEY.to_owned(),
            value: account_literal(&alice()),
        }],
    }
}

fn capacity_record_from_declaration(
    declaration: CapacityDeclarationV1,
) -> (ProviderId, CapacityDeclarationRecord) {
    let canonical_bytes =
        norito::encode_canonical(&declaration).expect("serialize canonical declaration");
    let provider = ProviderId::new(declaration.provider_id);
    let record = CapacityDeclarationRecord::new(
        provider,
        canonical_bytes,
        declaration.committed_capacity_gib,
        9,
        10,
        20,
        iroha_data_model::metadata::Metadata::default(),
    );
    (provider, record)
}

fn sample_capacity_record() -> (ProviderId, CapacityDeclarationRecord) {
    capacity_record_from_declaration(sample_capacity_declaration())
}

fn capacity_record_with_owner(owner: &AccountId) -> (ProviderId, CapacityDeclarationRecord) {
    let mut declaration = sample_capacity_declaration();
    declaration.metadata = vec![CapacityMetadataEntry {
        key: PROVIDER_OWNER_METADATA_KEY.to_owned(),
        value: account_literal(owner),
    }];
    capacity_record_from_declaration(declaration)
}

fn register_sample_capacity(stx: &mut StateTransaction<'_, '_>) -> ProviderId {
    let (provider, record) = sample_capacity_record();
    RegisterCapacityDeclaration { record }
        .execute(&alice(), stx)
        .expect("register capacity declaration");
    provider
}

fn install_pricing_schedule(stx: &mut StateTransaction<'_, '_>, schedule: PricingScheduleRecord) {
    SetPricingSchedule { schedule }
        .execute(&alice(), stx)
        .expect("set pricing schedule");
}

fn install_provider_credit(stx: &mut StateTransaction<'_, '_>, record: ProviderCreditRecord) {
    UpsertProviderCredit { record }
        .execute(&alice(), stx)
        .expect("seed provider credit");
}

fn capacity_fee_entry<'a>(
    stx: &'a StateTransaction<'_, '_>,
    provider: &ProviderId,
) -> &'a CapacityFeeLedgerEntry {
    stx.world
        .capacity_fee_ledger
        .get(provider)
        .expect("capacity fee ledger stored")
}

fn provider_credit_entry<'a>(
    stx: &'a StateTransaction<'_, '_>,
    provider: &ProviderId,
) -> &'a ProviderCreditRecord {
    stx.world
        .provider_credit_ledger
        .get(provider)
        .expect("provider credit stored")
}

#[allow(clippy::too_many_arguments)]
fn capacity_window_record(
    provider: ProviderId,
    start_epoch: u64,
    end_epoch: u64,
    declared_gib: u64,
    effective_gib: u64,
    utilised_gib: u64,
    uptime_bps: u32,
    por_success_bps: u32,
    egress_bytes: u64,
    proof: ProofWindowCounters,
) -> CapacityTelemetryRecord {
    CapacityTelemetryRecord::new(
        provider,
        start_epoch,
        end_epoch,
        declared_gib,
        effective_gib,
        utilised_gib,
        1,
        1,
        uptime_bps,
        por_success_bps,
        egress_bytes,
        proof.pdp_challenges,
        proof.pdp_failures,
        proof.potr_windows,
        proof.potr_breaches,
    )
    .with_nonce(end_epoch)
}

fn proof_penalty_policy(
    strike_threshold: u32,
    penalty_bond_bps: u16,
    cooldown_windows: u32,
    max_pdp_failures: u32,
    max_potr_breaches: u32,
) -> iroha_config::parameters::actual::SorafsPenaltyPolicy {
    iroha_config::parameters::actual::SorafsPenaltyPolicy {
        utilisation_floor_bps: 7_500,
        uptime_floor_bps: 9_000,
        por_success_floor_bps: 9_000,
        strike_threshold,
        penalty_bond_bps,
        cooldown_windows,
        max_pdp_failures,
        max_potr_breaches,
    }
}

fn seed_proof_penalty_fixture(
    stx: &mut StateTransaction<'_, '_>,
    policy: iroha_config::parameters::actual::SorafsPenaltyPolicy,
    bonded_nanos: u128,
) -> ProviderId {
    stx.gov.sorafs_penalty = policy;
    let provider = register_sample_capacity(stx);
    let mut schedule = PricingScheduleRecord::launch_default();
    schedule.credit = CreditPolicy {
        settlement_window_secs: SECONDS_PER_BILLING_MONTH,
        settlement_grace_secs: 0,
        low_balance_alert_bps: 1_000,
    };
    schedule.collateral = CollateralPolicy {
        multiplier_bps: 20_000,
        onboarding_discount_bps: 1,
        onboarding_period_secs: 1,
    };
    install_pricing_schedule(stx, schedule);
    install_provider_credit(
        stx,
        provider_credit_nanos(provider, 1_000_000_000_000, bonded_nanos),
    );
    provider
}

#[derive(Clone, Copy, Default)]
struct ProofWindowCounters {
    pdp_challenges: u32,
    pdp_failures: u32,
    potr_windows: u32,
    potr_breaches: u32,
}

#[allow(clippy::too_many_arguments)]
fn record_capacity_window(
    stx: &mut StateTransaction<'_, '_>,
    provider: ProviderId,
    start_epoch: u64,
    end_epoch: u64,
    declared_gib: u64,
    effective_gib: u64,
    utilised_gib: u64,
    uptime_bps: u32,
    por_success_bps: u32,
    egress_bytes: u64,
) {
    record_capacity_window_with_proofs(
        stx,
        provider,
        start_epoch,
        end_epoch,
        declared_gib,
        effective_gib,
        utilised_gib,
        uptime_bps,
        por_success_bps,
        egress_bytes,
        ProofWindowCounters::default(),
    );
}

#[allow(clippy::too_many_arguments)]
fn record_capacity_window_with_proofs(
    stx: &mut StateTransaction<'_, '_>,
    provider: ProviderId,
    start_epoch: u64,
    end_epoch: u64,
    declared_gib: u64,
    effective_gib: u64,
    utilised_gib: u64,
    uptime_bps: u32,
    por_success_bps: u32,
    egress_bytes: u64,
    proof: ProofWindowCounters,
) {
    let telemetry = capacity_window_record(
        provider,
        start_epoch,
        end_epoch,
        declared_gib,
        effective_gib,
        utilised_gib,
        uptime_bps,
        por_success_bps,
        egress_bytes,
        proof,
    );
    RecordCapacityTelemetry { record: telemetry }
        .execute(&alice(), stx)
        .expect("record telemetry");
}

#[allow(clippy::too_many_arguments)]
fn issue_replication_order_fixture(
    stx: &mut StateTransaction<'_, '_>,
    order_id: ReplicationOrderId,
    providers: &[ProviderId],
    owner: &AccountId,
    target_replicas: u16,
    issued_epoch: u64,
    deadline_epoch: u64,
) -> Vec<u8> {
    seed_provider_owners(stx, providers, owner);
    let payload = encode_replication_order(&replication_order_struct(
        order_id,
        default_digest(),
        providers,
        target_replicas,
    ));
    IssueReplicationOrder {
        order_id,
        order_payload: payload.clone(),
        issued_epoch,
        deadline_epoch,
    }
    .execute(&alice(), stx)
    .expect("issue replication order");
    payload
}

fn sample_capacity_dispute(provider: ProviderId) -> (CapacityDisputeRecord, CapacityDisputeId) {
    let dispute = CapacityDisputeV1 {
        version: CAPACITY_DISPUTE_VERSION_V1,
        provider_id: provider.as_bytes().to_owned(),
        complainant_id: [0x44; 32],
        replication_order_id: None,
        kind: CapacityDisputeKind::UptimeBreach,
        evidence: sorafs_manifest::capacity::CapacityDisputeEvidenceV1 {
            evidence_digest: [0xAA; 32],
            media_type: Some("application/zip".into()),
            uri: Some("https://evidence.example/dispute.zip".into()),
            size_bytes: Some(1_024),
        },
        submitted_epoch: 1_700_000_128,
        description: "provider uptime dipped below SLA".into(),
        requested_remedy: Some("slash stake".into()),
    };
    let payload = norito::encode_canonical(&dispute).expect("encode canonical dispute payload");
    let dispute_id = CapacityDisputeId::new(*blake3_hash(&payload).as_bytes());
    let evidence = CapacityDisputeEvidence {
        digest: dispute.evidence.evidence_digest,
        media_type: dispute.evidence.media_type.clone(),
        uri: dispute.evidence.uri.clone(),
        size_bytes: dispute.evidence.size_bytes,
    };
    let record = CapacityDisputeRecord::new_pending(
        dispute_id,
        provider,
        dispute.complainant_id,
        dispute.replication_order_id,
        dispute.kind as u8,
        dispute.submitted_epoch,
        dispute.description.clone(),
        dispute.requested_remedy.clone(),
        evidence,
        payload,
    );
    (record, dispute_id)
}

#[test]
#[allow(clippy::too_many_lines)]
fn v1_norito_boundaries_ignore_ambient_layout() {
    let declaration = sample_capacity_declaration();
    let declaration_bytes =
        norito::encode_canonical(&declaration).expect("encode canonical declaration");
    let provider = ProviderId::new(declaration.provider_id);
    let (dispute_record, _) = sample_capacity_dispute(provider);
    let dispute = decode_capacity_dispute_payload(&dispute_record.dispute_payload)
        .expect("decode canonical dispute fixture");
    let report = repair_report(
        "REP-CANONICAL-AMBIENT",
        provider,
        [0x45; 32],
        &alice(),
        4_000,
    );
    let report_bytes = norito::encode_canonical(&report).expect("encode canonical repair report");
    let action_digest =
        repair_action_digest(&alice(), &report).expect("derive canonical action digest");

    let digest = default_digest();
    let manifest_record = PinManifestRecord::new(
        digest,
        default_root_cid(),
        default_chunker(),
        default_chunk_digest(),
        por_root_for_manifest(digest),
        default_content_length(),
        default_policy(),
        alice(),
        5,
        None,
        None,
        Metadata::default(),
    );
    let providers = [
        ProviderId::new([0x46; 32]),
        ProviderId::new([0x47; 32]),
        ProviderId::new([0x48; 32]),
    ];
    let automatic = build_auto_replication_order(&manifest_record, &alice(), 7, &providers)
        .expect("build canonical automatic order")
        .expect("enough providers for automatic order");
    let alias = default_alias_binding();

    let alternate_flags =
        norito::core::default_encode_flags() ^ norito::core::header_flags::COMPACT_LEN;
    let _ambient = norito::core::DecodeFlagsGuard::enter(alternate_flags);
    let ambient_report = norito::to_bytes(&report).expect("encode alternate-layout ambient report");
    assert_ne!(ambient_report, report_bytes);

    assert_eq!(
        decode_capacity_declaration_payload(&declaration_bytes)
            .expect("decode declaration under alternate ambient layout"),
        declaration
    );
    assert_eq!(
        decode_capacity_dispute_payload(&dispute_record.dispute_payload)
            .expect("decode dispute under alternate ambient layout"),
        dispute
    );
    assert_eq!(
        encode_repair_state(&report, "ambient repair report")
            .expect("encode repair state under alternate ambient layout"),
        report_bytes
    );
    assert_eq!(
        decode_repair_state::<RepairReportV1>(&report_bytes, "ambient repair report")
            .expect("decode repair state under alternate ambient layout"),
        report
    );
    assert_eq!(
        decode_repair_payload::<RepairReportV1>(&report_bytes, "ambient repair report")
            .expect("decode repair payload under alternate ambient layout"),
        report
    );
    assert_eq!(
        repair_action_digest(&alice(), &report)
            .expect("derive action digest under alternate ambient layout"),
        action_digest
    );
    ensure_repair_query_encoded_budget(&report, report_bytes.len(), "ambient repair report")
        .expect("canonical query budget ignores alternate ambient layout");

    let automatic_under_ambient =
        build_auto_replication_order(&manifest_record, &alice(), 7, &providers)
            .expect("build automatic order under alternate ambient layout")
            .expect("enough providers for automatic order");
    assert_eq!(automatic_under_ambient, automatic);
    let validated_order = validate_stored_replication_order(&automatic, "canonical-ambient-order")
        .expect("validate stored order under alternate ambient layout");
    assert_eq!(
        norito::encode_canonical(&validated_order).expect("encode validated order"),
        automatic.canonical_order
    );
    assert_eq!(
        validate_manifest_alias_binding(
            &alias,
            &digest,
            &default_root_cid(),
            Some((5, default_policy().retention_epoch)),
        )
        .expect("validate alias under alternate ambient layout"),
        alias.proof
    );
    assert_eq!(
        norito::to_bytes(&report).expect("encode ambient report after canonical operations"),
        ambient_report,
        "canonical helpers must restore the caller's ambient layout"
    );
}

#[test]
fn v1_norito_decoders_reject_advertised_alternate_layouts() {
    let provider = ProviderId::new([0x49; 32]);
    let report = repair_report(
        "REP-ALTERNATE-LAYOUT",
        provider,
        [0x4A; 32],
        &alice(),
        4_000,
    );
    let canonical = norito::encode_canonical(&report).expect("encode canonical repair report");
    let alternate_flags =
        norito::core::default_encode_flags() ^ norito::core::header_flags::COMPACT_LEN;
    let alternate = {
        let _alternate = norito::core::DecodeFlagsGuard::enter(alternate_flags);
        norito::to_bytes(&report).expect("encode alternate-layout repair report")
    };
    assert_ne!(alternate, canonical);
    assert_eq!(
        norito::decode_from_bytes::<RepairReportV1>(&alternate)
            .expect("ordinary Norito accepts the advertised alternate layout"),
        report
    );

    let payload_error = decode_repair_payload::<RepairReportV1>(&alternate, "repair report")
        .expect_err("admitted repair payload must reject alternate layout");
    assert!(
        smart_contract_error_message(&payload_error)
            .contains("repair report is not exact canonical Norito")
    );
    for error in [
        decode_repair_state::<RepairReportV1>(&alternate, "repair report")
            .expect_err("persisted repair state must reject alternate layout"),
        decode_stored_repair_payload::<RepairReportV1>(&alternate, "repair report")
            .expect_err("stored repair payload must reject alternate layout"),
    ] {
        assert!(matches!(
            error,
            InstructionExecutionError::InvariantViolation(message)
                if message.contains("repair report is not exact canonical Norito")
        ));
    }

    let mut alias = default_alias_binding();
    let bundle = decode_alias_proof(&alias.proof).expect("decode canonical alias fixture");
    alias.proof = {
        let _alternate = norito::core::DecodeFlagsGuard::enter(alternate_flags);
        norito::to_bytes(&bundle).expect("encode alternate-layout alias proof")
    };
    let alias_error = validate_manifest_alias_binding(
        &alias,
        &default_digest(),
        &default_root_cid(),
        Some((5, default_policy().retention_epoch)),
    )
    .expect_err("alias proof must reject alternate layout");
    assert!(
        smart_contract_error_message(&alias_error).contains("not canonical Norito"),
        "unexpected alias rejection: {alias_error:?}"
    );
}

pub(super) fn alice() -> AccountId {
    AccountId::new(
        "ed0120BDF918243253B1E731FA096194C8928DA37C4D3226F97EEBD18CF5523D758D6C"
            .parse()
            .expect("public key"),
    )
}

fn account_literal(account: &AccountId) -> String {
    account.to_string()
}

pub(super) fn bob() -> AccountId {
    iroha_test_samples::BOB_ID.clone()
}

#[test]
fn sorafs_account_fixtures_are_distinct_valid_ed25519_identities() {
    assert_eq!(
        alice().expect_single_signatory().algorithm(),
        Algorithm::Ed25519
    );
    assert_eq!(
        bob().expect_single_signatory().algorithm(),
        Algorithm::Ed25519
    );
    assert_ne!(alice(), bob());
}

#[test]
fn register_capacity_dispute_inserts_record() {
    let state = make_state();
    let mut block = state.block(capacity_dispute_block_header());
    let mut stx = block.sorafs_test_transaction();
    let (provider, declaration) = sample_capacity_record();
    RegisterCapacityDeclaration {
        record: declaration.clone(),
    }
    .execute(&alice(), &mut stx)
    .expect("register declaration");
    activate_reputation_policy(&mut stx, &alice());

    let (record, dispute_id) = sample_capacity_dispute(provider);
    let decoded: CapacityDisputeV1 =
        norito::decode_from_bytes(&record.dispute_payload).expect("decode stored dispute payload");
    assert_eq!(decoded.provider_id, *record.provider_id.as_bytes());

    RegisterCapacityDispute {
        record: record.clone(),
    }
    .execute(&alice(), &mut stx)
    .expect("register capacity dispute");

    let stored = stx
        .world
        .capacity_disputes
        .get(&dispute_id)
        .expect("dispute stored");
    assert_eq!(stored.description, record.description);
    assert!(matches!(stored.status, CapacityDisputeStatus::Pending));
    let journal_event = stx
            .world
            .internal_event_buf
            .iter()
            .find_map(|event| match event.as_ref() {
                DataEvent::Sorafs(SorafsGatewayEvent::ReputationJournal(
                    iroha_data_model::events::data::sorafs::SorafsReputationJournalEvent::EntryCommitted(
                        committed,
                    ),
                )) => Some(committed),
                _ => None,
            })
            .expect("capacity dispute must append one typed reputation event");
    assert_eq!(journal_event.provider_id, provider);
    assert_eq!(journal_event.source_revision, 1);
    assert_eq!(
        journal_event.source_kind,
        iroha_data_model::sorafs::reputation::ReputationJournalSourceKindV1::ProviderDispute
    );
}

#[test]
fn register_capacity_dispute_rejects_noncanonical_and_resource_bomb_payloads() {
    let state = make_state();
    let mut block = state.block(block_header());
    let mut stx = block.sorafs_test_transaction();
    let (provider, declaration) = sample_capacity_record();
    RegisterCapacityDeclaration {
        record: declaration,
    }
    .execute(&alice(), &mut stx)
    .expect("register declaration");

    let (base_record, _) = sample_capacity_dispute(provider);
    let dispute: CapacityDisputeV1 =
        norito::decode_from_bytes(&base_record.dispute_payload).expect("decode dispute fixture");
    let alternate = {
        let _guard = norito::core::DecodeFlagsGuard::enter(0);
        norito::to_bytes(&dispute).expect("encode alternate-layout capacity dispute")
    };
    assert_ne!(alternate, base_record.dispute_payload);
    let mut bomb = dispute;
    bomb.description = "x".repeat(2_049);
    let allocation_bomb = norito::to_bytes(&bomb).expect("encode dispute allocation bomb");
    assert!(allocation_bomb.len() <= MAX_CAPACITY_DISPUTE_PAYLOAD_BYTES);

    for (payload, expected) in [
        (Vec::new(), "invalid capacity dispute payload"),
        (vec![0xFF], "invalid capacity dispute payload"),
        (
            vec![0xA5; MAX_CAPACITY_DISPUTE_PAYLOAD_BYTES + 1],
            "invalid capacity dispute payload",
        ),
        (alternate, "invalid capacity dispute payload"),
        (allocation_bomb, "description must be"),
    ] {
        let mut record = base_record.clone();
        record.dispute_payload = payload;
        let dispute_id = record.dispute_id;
        let err = RegisterCapacityDispute { record }
            .execute(&alice(), &mut stx)
            .expect_err("invalid capacity dispute payload must be rejected");
        assert!(matches!(
            err,
            InstructionExecutionError::InvalidParameter(
                InvalidParameterError::SmartContract(message)
            ) if message.contains(expected)
        ));
        assert!(stx.world.capacity_disputes.get(&dispute_id).is_none());
    }
}

#[test]
fn capacity_declaration_is_permissionless_for_provider_owner() {
    let state = make_state();
    let mut block = state.block(block_header());
    let mut stx = block.sorafs_test_transaction();
    if let Some(perms) = stx.world.account_permissions.get_mut(&alice()) {
        perms.clear();
    }
    let (_provider, declaration) = sample_capacity_record();

    let err = RegisterCapacityDeclaration {
        record: declaration,
    }
    .execute(&alice(), &mut stx);
    assert!(err.is_ok(), "ordinary provider owner should be allowed");
}

#[test]
fn capacity_telemetry_is_permissionless_for_provider_owner() {
    let state = make_state();
    let mut block = state.block(block_header());
    let mut stx = block.sorafs_test_transaction();
    remove_permission(&mut stx, "CanSubmitSorafsTelemetry");
    let (provider, declaration) = sample_capacity_record();
    RegisterCapacityDeclaration {
        record: declaration,
    }
    .execute(&alice(), &mut stx)
    .expect("register capacity declaration");

    let telemetry =
        CapacityTelemetryRecord::new(provider, 0, 1, 1, 1, 1, 0, 0, 10_000, 10_000, 0, 0, 0, 0, 0)
            .with_nonce(1);

    RecordCapacityTelemetry { record: telemetry }
        .execute(&alice(), &mut stx)
        .expect("ordinary provider owner should be allowed");
}

#[test]
fn capacity_dispute_requires_permission() {
    let state = make_state();
    let mut block = state.block(block_header());
    let mut stx = block.sorafs_test_transaction();
    remove_permission(&mut stx, "CanFileSorafsCapacityDispute");

    let record = CapacityDisputeRecord::new_pending(
        CapacityDisputeId::new([0x11; 32]),
        ProviderId::new([0x22; 32]),
        [0x33; 32],
        None,
        0,
        0,
        "dispute".to_string(),
        None,
        CapacityDisputeEvidence {
            digest: [0u8; 32],
            media_type: None,
            uri: None,
            size_bytes: None,
        },
        Vec::new(),
    );

    let err = RegisterCapacityDispute { record }
        .execute(&alice(), &mut stx)
        .expect_err("permissionless dispute must fail");
    assert!(matches!(
        err,
        InstructionExecutionError::InvalidParameter(
            InvalidParameterError::SmartContract(message)
        ) if message.contains("CanFileSorafsCapacityDispute")
    ));
}

#[test]
fn capacity_declaration_registers_owner_binding() {
    let state = make_state();
    let mut block = state.block(block_header());
    let mut stx = block.sorafs_test_transaction();
    let (provider, declaration) = capacity_record_with_owner(&alice());

    RegisterCapacityDeclaration {
        record: declaration,
    }
    .execute(&alice(), &mut stx)
    .expect("register declaration");

    let owner = stx
        .world
        .provider_owners
        .get(&provider)
        .expect("owner binding recorded");
    assert_eq!(owner, &alice());
    let permission = AccountPermission::from(CanOperateSorafsRepair {
        provider_id: provider,
    });
    let perms = stx
        .world
        .account_permissions
        .get(&alice())
        .expect("permissions should be present");
    assert!(
        perms.contains(&permission),
        "repair worker permission should be granted"
    );
}

#[test]
fn instruction_box_dispatches_capacity_declaration() {
    let state = make_state();
    let mut block = state.block(block_header());
    let mut stx = block.sorafs_test_transaction();
    let (provider, declaration) = capacity_record_with_owner(&alice());

    let instruction = InstructionBox::from(RegisterCapacityDeclaration {
        record: declaration,
    });
    instruction
        .execute(&alice(), &mut stx)
        .expect("instruction box should dispatch SoraFS declaration");

    assert_eq!(
        stx.world.provider_owners.get(&provider),
        Some(&alice()),
        "instruction box execution should record the provider owner"
    );
}

#[test]
fn capacity_declaration_rejects_rebinding_to_new_owner() {
    let mut state = make_state();
    seed_sorafs_permissions(&mut state, &bob());
    let mut block = state.block(block_header());
    let mut stx = block.sorafs_test_transaction();
    let (_provider, declaration) = capacity_record_with_owner(&alice());
    RegisterCapacityDeclaration {
        record: declaration,
    }
    .execute(&alice(), &mut stx)
    .expect("initial declaration");

    let (_provider, second) = capacity_record_with_owner(&bob());
    let err = RegisterCapacityDeclaration { record: second }
        .execute(&bob(), &mut stx)
        .expect_err("rebind to different owner must fail");
    assert!(matches!(
        err,
        InstructionExecutionError::InvalidParameter(
            InvalidParameterError::SmartContract(message)
        ) if message.contains("already owned")
    ));
}

#[test]
fn capacity_telemetry_enforces_owner_metadata() {
    let mut state = make_state();
    seed_sorafs_permissions(&mut state, &bob());
    let mut block = state.block(block_header());
    let mut stx = block.sorafs_test_transaction();
    let (provider, declaration) = sample_capacity_record();
    RegisterCapacityDeclaration {
        record: declaration,
    }
    .execute(&alice(), &mut stx)
    .expect("register declaration");

    stx.gov.sorafs_telemetry.require_submitter = true;
    stx.gov.sorafs_telemetry.submitters = vec![alice(), bob()];

    let telemetry = CapacityTelemetryRecord::new(
        provider, 1, 2, 512, 512, 512, 0, 0, 1_000, 1_000, 0, 0, 0, 0, 0,
    )
    .with_nonce(1);
    let err = RecordCapacityTelemetry { record: telemetry }
        .execute(&bob(), &mut stx)
        .expect_err("non-owner telemetry must fail");
    assert!(matches!(
        err,
        InstructionExecutionError::InvalidParameter(
            InvalidParameterError::SmartContract(message)
        ) if message.contains(PROVIDER_OWNER_METADATA_KEY)
    ));

    RecordCapacityTelemetry { record: telemetry }
        .execute(&alice(), &mut stx)
        .expect("owner telemetry succeeds");
}

#[test]
fn capacity_dispute_requires_governed_recorder_authority() {
    let mut state = make_state();
    seed_sorafs_permissions(&mut state, &bob());
    let mut block = state.block(capacity_dispute_block_header());
    let mut stx = block.sorafs_test_transaction();
    let (provider, declaration) = sample_capacity_record();
    RegisterCapacityDeclaration {
        record: declaration,
    }
    .execute(&alice(), &mut stx)
    .expect("register declaration");
    activate_reputation_policy(&mut stx, &alice());

    let (record, _dispute_id) = sample_capacity_dispute(provider);
    let err = RegisterCapacityDispute { record }
        .execute(&bob(), &mut stx)
        .expect_err("non-governed dispute recorder must fail");
    assert!(matches!(
        err,
        InstructionExecutionError::InvalidParameter(
            InvalidParameterError::SmartContract(message)
        ) if message.contains("governed dispute recorder")
    ));
}

#[test]
fn provider_credit_requires_owner() {
    let mut state = make_state();
    seed_sorafs_permissions(&mut state, &bob());
    let mut block = state.block(block_header());
    let mut stx = block.sorafs_test_transaction();
    let (provider, declaration) = sample_capacity_record();
    RegisterCapacityDeclaration {
        record: declaration,
    }
    .execute(&alice(), &mut stx)
    .expect("register declaration");

    let credit = ProviderCreditRecord::new(
        provider,
        xor_quantity_nanos(1),
        Quantity::zero(),
        Quantity::zero(),
        Quantity::zero(),
        1,
        1,
        Metadata::default(),
    );

    let err = UpsertProviderCredit {
        record: credit.clone(),
    }
    .execute(&bob(), &mut stx)
    .expect_err("non-owner upsert must fail");
    assert!(matches!(
        err,
        InstructionExecutionError::InvalidParameter(
            InvalidParameterError::SmartContract(message)
        ) if message.contains("provider")
    ));

    UpsertProviderCredit { record: credit }
        .execute(&alice(), &mut stx)
        .expect("owner upsert succeeds");
}

#[test]
fn capacity_declaration_enforces_owner_metadata_when_present() {
    let state = make_state();
    let mut block = state.block(block_header());
    let mut stx = block.sorafs_test_transaction();
    let (provider, mut declaration) = sample_capacity_record();

    let key = Name::from_str(PROVIDER_OWNER_METADATA_KEY).expect("metadata key");
    declaration
        .metadata
        .insert(key.clone(), Json::new(account_literal(&bob())));

    let err = RegisterCapacityDeclaration {
        record: declaration.clone(),
    }
    .execute(&alice(), &mut stx)
    .expect_err("owner mismatch must fail");
    assert!(matches!(
        err,
        InstructionExecutionError::InvalidParameter(
            InvalidParameterError::SmartContract(message)
        ) if message.contains(PROVIDER_OWNER_METADATA_KEY)
    ));

    // Align owner with authority and succeed
    declaration
        .metadata
        .insert(key, Json::new(account_literal(&alice())));
    RegisterCapacityDeclaration {
        record: declaration,
    }
    .execute(&alice(), &mut stx)
    .expect("owner-aligned declaration must succeed");

    assert!(stx.world.capacity_declarations.get(&provider).is_some());
}

#[test]
fn register_capacity_dispute_exact_replay_is_idempotent() {
    let state = make_state();
    let mut block = state.block(capacity_dispute_block_header());
    let mut stx = block.sorafs_test_transaction();
    let (provider, declaration) = sample_capacity_record();
    RegisterCapacityDeclaration {
        record: declaration.clone(),
    }
    .execute(&alice(), &mut stx)
    .expect("register declaration");
    activate_reputation_policy(&mut stx, &alice());

    let (record, _dispute_id) = sample_capacity_dispute(provider);
    RegisterCapacityDispute {
        record: record.clone(),
    }
    .execute(&alice(), &mut stx)
    .expect("register capacity dispute");

    RegisterCapacityDispute { record }
        .execute(&alice(), &mut stx)
        .expect("exact duplicate dispute must be idempotent");
    assert_eq!(stx.world.capacity_disputes.iter().count(), 1);
}

#[test]
fn register_capacity_dispute_rejects_unknown_replication_order() {
    let state = make_state();
    let mut block = state.block(block_header());
    let mut stx = block.sorafs_test_transaction();
    let (provider, declaration) = sample_capacity_record();
    RegisterCapacityDeclaration {
        record: declaration.clone(),
    }
    .execute(&alice(), &mut stx)
    .expect("register declaration");

    let replication_order_id = ReplicationOrderId::new([0xAB; 32]);
    let dispute = CapacityDisputeV1 {
        version: CAPACITY_DISPUTE_VERSION_V1,
        provider_id: provider.as_bytes().to_owned(),
        complainant_id: [0x99; 32],
        replication_order_id: Some(*replication_order_id.as_bytes()),
        kind: CapacityDisputeKind::ReplicationShortfall,
        evidence: sorafs_manifest::capacity::CapacityDisputeEvidenceV1 {
            evidence_digest: [0xCD; 32],
            media_type: Some("application/json".into()),
            uri: Some("https://evidence.example/dispute.json".into()),
            size_bytes: Some(512),
        },
        submitted_epoch: 1_700_000_256,
        description: "replication order not ingested".into(),
        requested_remedy: Some("slash bond".into()),
    };
    let payload = norito::to_bytes(&dispute).expect("encode dispute payload");
    let dispute_id = CapacityDisputeId::new(*blake3_hash(&payload).as_bytes());
    let evidence = CapacityDisputeEvidence {
        digest: dispute.evidence.evidence_digest,
        media_type: dispute.evidence.media_type.clone(),
        uri: dispute.evidence.uri.clone(),
        size_bytes: dispute.evidence.size_bytes,
    };
    let record = CapacityDisputeRecord::new_pending(
        dispute_id,
        provider,
        dispute.complainant_id,
        Some(*replication_order_id.as_bytes()),
        dispute.kind as u8,
        dispute.submitted_epoch,
        dispute.description.clone(),
        dispute.requested_remedy.clone(),
        evidence,
        payload,
    );

    let err = RegisterCapacityDispute { record }
        .execute(&alice(), &mut stx)
        .expect_err("replication order reference must exist");
    assert!(matches!(
        err,
        InstructionExecutionError::InvalidParameter(InvalidParameterError::SmartContract(
            message
        )) if message.contains("replication order")
    ));
}

#[test]
fn register_manifest_activates_record_immediately() {
    let state = make_state();
    let mut block = state.block(block_header());
    let mut stx = block.sorafs_test_transaction();
    let instruction = RegisterPinManifest {
        manifest_payload: default_manifest_payload(),
        submitted_epoch: 5,
        alias: None,
        successor_of: None,
    };

    instruction
        .execute(&alice(), &mut stx)
        .expect("register manifest");

    let stored = stx.default_pin_manifest().expect("manifest stored");
    assert_eq!(stored.status, PinStatus::Approved(5));
    assert_eq!(stored.chunk_digest_sha3_256, default_chunk_digest());
    assert!(stored.council_envelope_digest.is_none());
    assert_eq!(stx.world.replication_orders.iter().count(), 0);
}

#[test]
fn governed_registration_stays_pending_until_verified_approval() {
    let state = make_state();
    let mut block = state.block(block_header());
    let mut stx = block.sorafs_test_transaction();
    stx.gov.sorafs_pin_policy.require_council_signatures = true;

    let (provider, mut declaration) = capacity_record_with_owner(&alice());
    declaration.valid_from_epoch = 4;
    declaration.valid_until_epoch = 20;
    seed_provider_owners(&mut stx, &[provider], &alice());
    stx.world
        .capacity_declarations
        .insert(provider, declaration);

    let alias = default_alias_binding();
    let mut manifest = manifest_fixture(0xAA);
    manifest.pin_policy.min_replicas = 1;
    let manifest_digest =
        ManifestDigest::from_manifest(&manifest).expect("derive governed manifest digest");
    RegisterPinManifest {
        manifest_payload: manifest.encode().expect("encode manifest"),
        submitted_epoch: 5,
        alias: Some(alias.clone()),
        successor_of: None,
    }
    .execute(&alice(), &mut stx)
    .expect("governed registration");

    let pending = stx
        .world
        .pin_manifests
        .get(&manifest_digest)
        .expect("pending manifest stored")
        .clone();
    assert_eq!(pending.status, PinStatus::Pending);
    assert!(pending.pin_fee_payment.is_some());
    assert!(
        stx.world
            .manifest_aliases
            .get(&ManifestAliasId::from(&alias))
            .is_none(),
        "pending manifests must not publish aliases"
    );
    assert_eq!(stx.world.replication_orders.iter().count(), 0);

    let council_key = checked_ed25519_keypair();
    set_council_approval_policy(
        &mut stx,
        1,
        vec![council_approval_signer("council-a", &council_key, 0, None)],
    );
    let (envelope, _) = build_envelope(&pending, &council_key);
    ApprovePinManifest {
        digest: manifest_digest,
        approved_epoch: 6,
        council_envelope: Some(envelope),
        council_envelope_digest: None,
    }
    .execute(&alice(), &mut stx)
    .expect("verified governed approval");

    let approved = stx
        .world
        .pin_manifests
        .get(&manifest_digest)
        .expect("approved manifest stored");
    assert_eq!(approved.status, PinStatus::Approved(6));
    assert!(approved.council_envelope_digest.is_some());
    assert!(
        stx.world
            .manifest_aliases
            .get(&ManifestAliasId::from(&alias))
            .is_some(),
        "approval publishes the reserved alias"
    );
    let (_, order) = stx
        .world
        .replication_orders
        .iter()
        .next()
        .expect("approval issues deferred replication order");
    assert_eq!(order.issued_epoch, 6);
}

#[test]
fn governed_pending_approval_requires_payload_and_nonstale_epoch() {
    let state = make_state();
    let mut block = state.block(block_header());
    let mut stx = block.sorafs_test_transaction();
    insert_pending_manifest(&mut stx, default_digest(), default_chunk_digest());

    let digest_only = ApprovePinManifest {
        digest: default_digest(),
        approved_epoch: 5,
        council_envelope: None,
        council_envelope_digest: Some([0x66; 32]),
    }
    .execute(&alice(), &mut stx)
    .expect_err("first approval must not trust a digest without its envelope");
    assert!(matches!(
        digest_only,
        InstructionExecutionError::InvalidParameter(
            InvalidParameterError::SmartContract(message)
        ) if message.contains("requires council envelope payload")
    ));

    let record = stx.default_pin_manifest().expect("pending record").clone();
    let (envelope, _) = build_envelope(&record, &checked_ed25519_keypair());
    let stale = ApprovePinManifest {
        digest: default_digest(),
        approved_epoch: record.submitted_epoch - 1,
        council_envelope: Some(envelope),
        council_envelope_digest: None,
    }
    .execute(&alice(), &mut stx)
    .expect_err("approval must not predate submission");
    assert!(matches!(
        stale,
        InstructionExecutionError::InvalidParameter(
            InvalidParameterError::SmartContract(message)
        ) if message.contains("predates submission")
    ));
    assert_eq!(
        stx.world
            .pin_manifests
            .get(&default_digest())
            .expect("record remains")
            .status,
        PinStatus::Pending
    );

    let (envelope, _) = build_envelope(&record, &checked_ed25519_keypair());
    let expired = ApprovePinManifest {
        digest: default_digest(),
        approved_epoch: record.policy.retention_epoch,
        council_envelope: Some(envelope),
        council_envelope_digest: None,
    }
    .execute(&alice(), &mut stx)
    .expect_err("approval at retention expiry must be rejected");
    assert!(matches!(
        expired,
        InstructionExecutionError::InvalidParameter(
            InvalidParameterError::SmartContract(message)
        ) if message.contains("earlier than retention epoch")
    ));
    assert_eq!(
        stx.world
            .pin_manifests
            .get(&default_digest())
            .expect("record remains")
            .status,
        PinStatus::Pending
    );
}

#[test]
fn register_manifest_rejects_unknown_chunker_profile() {
    let state = make_state();
    let mut block = state.block(block_header());
    let mut stx = block.sorafs_test_transaction();
    let fee_before = PinFeeSnapshot::capture(&stx, alice());
    let mut manifest = manifest_fixture(0xAA);
    manifest.chunking.profile_id = ProfileId(u32::MAX);
    let instruction = RegisterPinManifest {
        manifest_payload: manifest.encode().expect("encode invalid manifest fixture"),
        submitted_epoch: 5,
        alias: None,
        successor_of: None,
    };
    let err = instruction
        .execute(&alice(), &mut stx)
        .expect_err("registration must reject unknown chunker profile");

    assert!(matches!(
        err,
        InstructionExecutionError::InvalidParameter(InvalidParameterError::SmartContract(
            message
        )) if message.contains("manifest payload failed validation")
    ));
    fee_before.assert_unchanged(&stx);
}

#[test]
fn register_manifest_rejects_inert_commitments_and_expired_retention_before_fee() {
    let state = make_state();
    let mut block = state.block(block_header());
    let mut stx = block.sorafs_test_transaction();
    let fee_before = PinFeeSnapshot::capture(&stx, alice());
    let base = RegisterPinManifest {
        manifest_payload: default_manifest_payload(),
        submitted_epoch: 5,
        alias: None,
        successor_of: None,
    };

    let mut inert_manifest_payload = manifest_fixture(0xAA);
    inert_manifest_payload.root_cid[4..].fill(0);
    let mut zero_manifest = base.clone();
    zero_manifest.manifest_payload = inert_manifest_payload
        .encode()
        .expect("encode inert manifest fixture");
    let mut inert_chunk_digest_manifest = manifest_fixture(0xAA);
    inert_chunk_digest_manifest.chunk_digest_sha3_256 = [0; 32];
    let mut zero_chunks = base.clone();
    zero_chunks.manifest_payload = inert_chunk_digest_manifest
        .encode()
        .expect("encode inert chunk-digest fixture");
    let mut zero_retention_payload = manifest_fixture(0xAA);
    zero_retention_payload.pin_policy.retention_epoch = 0;
    let mut zero_retention = base.clone();
    zero_retention.manifest_payload = zero_retention_payload
        .encode()
        .expect("encode zero-retention fixture");
    let mut zero_successor = base.clone();
    zero_successor.successor_of = Some(ManifestDigest::new([0; 32]));
    let mut expired = base;
    expired.submitted_epoch = default_policy().retention_epoch;

    for (instruction, expected) in [
        (zero_manifest, "root CID digest must not be all zero"),
        (
            zero_chunks,
            "manifest chunk-plan SHA3-256 digest must not be zero",
        ),
        (zero_retention, "pin retention epoch must be positive"),
        (zero_successor, "successor manifest digest must not be zero"),
        (expired, "must be greater than submission epoch"),
    ] {
        let err = instruction
            .execute(&alice(), &mut stx)
            .expect_err("inert manifest commitment must be rejected");
        assert!(matches!(
            err,
            InstructionExecutionError::InvalidParameter(
                InvalidParameterError::SmartContract(message)
            ) if message.contains(expected)
        ));
    }

    assert_eq!(stx.world.pin_manifests.iter().count(), 0);
    fee_before.assert_unchanged(&stx);
}

#[test]
fn register_manifest_rejects_malformed_noncanonical_and_oversized_payloads_atomically() {
    let state = make_state();
    let mut block = state.block(block_header());
    let mut stx = block.sorafs_test_transaction();
    let fee_before = PinFeeSnapshot::capture(&stx, alice());

    let canonical = default_manifest_payload();
    let alternate = {
        let _guard = norito::core::DecodeFlagsGuard::enter(0);
        norito::to_bytes(&manifest_fixture(0xAA)).expect("encode alternate layout")
    };
    assert_ne!(alternate, canonical, "test requires a non-canonical layout");
    let mut trailing = canonical;
    trailing.push(0);
    let mut allocation_bomb = manifest_fixture(0xAA);
    allocation_bomb
        .alias_claims
        .push(sorafs_manifest::AliasClaim {
            name: "bomb".to_owned(),
            namespace: "adversarial".to_owned(),
            proof: vec![0xA5; sorafs_manifest::MAX_MANIFEST_ALIAS_PROOF_BYTES + 1],
        });
    let allocation_bomb = allocation_bomb
        .encode()
        .expect("encode allocation-bomb manifest fixture");
    assert!(
        allocation_bomb.len() <= sorafs_manifest::MAX_MANIFEST_ENCODED_BYTES,
        "resource-limit fixture must pass the outer byte ceiling"
    );

    for (payload, expected) in [
        (Vec::new(), "manifest payload has"),
        (vec![0xFF, 0x00, 0x81], "invalid canonical ManifestV1"),
        (
            vec![0xA5; sorafs_manifest::MAX_MANIFEST_ENCODED_BYTES + 1],
            "manifest payload has",
        ),
        (alternate, "canonical Norito encoding"),
        (trailing, "ManifestV1"),
        (allocation_bomb, "invalid canonical ManifestV1"),
    ] {
        let error = RegisterPinManifest {
            manifest_payload: payload,
            submitted_epoch: 5,
            alias: None,
            successor_of: None,
        }
        .execute(&alice(), &mut stx)
        .expect_err("invalid manifest payload must fail");
        assert!(matches!(
            error,
            InstructionExecutionError::InvalidParameter(
                InvalidParameterError::SmartContract(message)
            ) if message.contains(expected)
        ));
        assert_eq!(stx.world.pin_manifests.iter().count(), 0);
        assert_eq!(stx.world.replication_orders.iter().count(), 0);
    }

    fee_before.assert_unchanged(&stx);
}

#[test]
fn register_manifest_rejects_invalid_policy() {
    let state = make_state();
    let mut block = state.block(block_header());
    let mut stx = block.sorafs_test_transaction();
    let fee_before = PinFeeSnapshot::capture(&stx, alice());
    let mut manifest = manifest_fixture(0xAA);
    manifest.pin_policy.min_replicas = 0;
    let instruction = RegisterPinManifest {
        manifest_payload: manifest.encode().expect("encode invalid policy fixture"),
        submitted_epoch: 5,
        alias: None,
        successor_of: None,
    };
    let err = instruction
        .execute(&alice(), &mut stx)
        .expect_err("registration must reject invalid policy");

    assert!(matches!(
        err,
        InstructionExecutionError::InvalidParameter(InvalidParameterError::SmartContract(
            message
        )) if message.contains("manifest payload failed validation")
    ));
    fee_before.assert_unchanged(&stx);
}
