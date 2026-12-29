use super::*;
use std::sync::{
    Barrier,
    atomic::{AtomicBool, AtomicU8, AtomicU64, AtomicUsize, Ordering},
};

fn xor(value: &str) -> sorafs_manifest::deal::XorQuantity {
    value.parse().expect("canonical XOR quantity")
}

const VALID_PROOF_TOKEN_SIGNER_HEX: &str =
    "f4bfda67d38a409557e4a910dbdf0a862ee5aa6cf6c2284aa38b0b82c4f16532";
const VALID_PROOF_TOKEN_B64: &str = "U0ZHVAEBAgAAAABrSdIeAAAAAGtLI55hYWFhYWFhYWFhYWFhYWFhAAIAD2RlbnlsaXN0L2dsb2JhbAANZ2FyL3BvbGljeS80MmRkZGRkZGRkZGRkZGRkZGRkZGRkZGRkZGRkZGRkZGRkAEDHmshANx2cvkpmh1mCkrE94PJ6hL0A0qX4vQ-T3rWyTUKZG6uGoYM2sXbL36cYTahpsgcQ35z4R9bb1owinokB";

fn transparency_source_entry(
    event_id: &str,
    occurred_at_unix: u64,
    kind: ModerationLedgerEntryKindV1,
    subject: &str,
    seed: u8,
) -> TransparencyLedgerSourceEntry {
    TransparencyLedgerSourceEntry {
        event_id: event_id.to_string(),
        occurred_at_unix,
        kind,
        subject: subject.to_string(),
        subject_digest: [seed; 32],
        payload_digest: [seed.wrapping_add(1); 32],
        summary_digest: [seed.wrapping_add(2); 32],
        policy_digest: Some([seed.wrapping_add(3); 32]),
        evidence_uris: vec![format!("sora://transparency/{event_id}")],
        metadata: vec![
            ModerationLedgerMetadataV1 {
                key: "pipeline".to_string(),
                value: "sfm4c".to_string(),
            },
            ModerationLedgerMetadataV1 {
                key: "source".to_string(),
                value: "unit-test".to_string(),
            },
        ],
    }
}

fn valid_signer_key() -> [u8; 32] {
    hex::decode(VALID_PROOF_TOKEN_SIGNER_HEX)
        .expect("valid signer hex")
        .try_into()
        .expect("signer key length")
}

fn gar_operator_account() -> iroha_data_model::account::AccountId {
    iroha_data_model::account::AccountId::parse_encoded(
        "sorauﾛ1NﾗhBUd2BﾂｦﾄiﾔﾆﾂﾇKSﾃaﾘﾒﾓQﾗrﾒoﾘﾅnｳﾘbQｳQJﾆLJ5HSE",
    )
    .map(iroha_data_model::account::ParsedAccountId::into_account_id)
    .expect("account id")
}

#[derive(Clone, norito::derive::Encode)]
struct ReserveLedgerEventWireFixture {
    kind: SorafsReserveLedgerEventKind,
    provider_id: Option<iroha_data_model::sorafs::capacity::ProviderId>,
    operation_id: Option<[u8; 32]>,
    policy_digest: [u8; 32],
    provider_revision: u64,
    resulting_lifecycle_stage: Option<ReserveLifecycleStage>,
    authority: iroha_data_model::account::AccountId,
    occurred_at_unix_ms: u64,
}

fn reserve_ledger_event_wire_fixture(
    kind: SorafsReserveLedgerEventKind,
) -> ReserveLedgerEventWireFixture {
    let policy_activation = kind == SorafsReserveLedgerEventKind::PolicyActivated;
    let operation = matches!(
        kind,
        SorafsReserveLedgerEventKind::MovementRequested
            | SorafsReserveLedgerEventKind::MovementApproved
            | SorafsReserveLedgerEventKind::MovementRejected
            | SorafsReserveLedgerEventKind::AppealSubmitted
            | SorafsReserveLedgerEventKind::AppealAccepted
            | SorafsReserveLedgerEventKind::AppealRejected
    );
    ReserveLedgerEventWireFixture {
        kind,
        provider_id: (!policy_activation)
            .then(|| iroha_data_model::sorafs::capacity::ProviderId::new([0xB2; 32])),
        operation_id: operation.then_some([0xC3; 32]),
        policy_digest: [0xD4; 32],
        provider_revision: if policy_activation { 0 } else { 9 },
        resulting_lifecycle_stage: (!policy_activation).then_some(ReserveLifecycleStage::Grace),
        authority: gar_operator_account(),
        occurred_at_unix_ms: 1_800_000_123_000,
    }
}

fn decode_reserve_ledger_event_fixture(
    fixture: &ReserveLedgerEventWireFixture,
) -> iroha_data_model::events::data::sorafs::SorafsReserveLedgerEvent {
    let encoded = fixture.encode();
    let mut input = encoded.as_slice();
    let event = <iroha_data_model::events::data::sorafs::SorafsReserveLedgerEvent as norito::codec::Decode>::decode(
            &mut input,
        )
        .expect("reserve-ledger wire fixture decodes");
    assert_eq!(
        event.encode(),
        encoded,
        "reserve-ledger mirror must remain byte-identical to canonical event encoding"
    );
    event
}

fn reserve_finalized_event_from_wire_fixture(
    fixture: &ReserveLedgerEventWireFixture,
) -> ReserveFinalizedEventV1 {
    ReserveFinalizedEventV1 {
        sequence: 17,
        block_height: 43,
        block_hash: [0xA1; 32],
        event_index: 2,
        event: decode_reserve_ledger_event_fixture(fixture),
    }
}

fn reserve_finalized_event_fixture(kind: SorafsReserveLedgerEventKind) -> ReserveFinalizedEventV1 {
    reserve_finalized_event_from_wire_fixture(&reserve_ledger_event_wire_fixture(kind))
}

fn gar_receipt_fixture(action: GarEnforcementActionV1) -> GarEnforcementReceiptV1 {
    GarEnforcementReceiptV1 {
        receipt_id: *b"gar-receipt-0001",
        gar_name: "docs.sora".to_string(),
        canonical_host: "docs.gateway.sora.net".to_string(),
        action,
        triggered_at_unix: 1_800_000_010,
        expires_at_unix: Some(1_800_086_410),
        policy_version: Some("2026-q2".to_string()),
        policy_digest: Some([0xAB; 32]),
        operator: gar_operator_account(),
        reason: "Guardian freeze window".to_string(),
        notes: Some("Escalated during SFM-4c drill".to_string()),
        evidence_uris: vec!["sora://gar/receipts/docs/0001".to_string()],
        labels: vec!["guardian-freeze".to_string(), "sfm4c".to_string()],
    }
}

fn moderation_governance_event_fixture() -> SoraFsModerationBallotGovernanceEventV1 {
    use sorafs_manifest::{
        SORAFS_MODERATION_BALLOT_GOVERNANCE_EVENT_VERSION_V1,
        SoraFsModerationBallotGovernanceEventKindV1, SoraFsModerationBallotGovernanceTallyV1,
        SoraFsModerationVoteChoiceV1, SoraFsModerationVoteCountsV1,
    };

    SoraFsModerationBallotGovernanceEventV1 {
        version: SORAFS_MODERATION_BALLOT_GOVERNANCE_EVENT_VERSION_V1,
        sequence: 7,
        kind: SoraFsModerationBallotGovernanceEventKindV1::BallotTallied,
        generated_at_unix_ms: 1_800_000_030_000,
        case_id: "case-42".to_string(),
        round_id: "round-1".to_string(),
        juror_id: None,
        committed_count: 3,
        revealed_count: 3,
        challenge_count: 0,
        tally: Some(SoraFsModerationBallotGovernanceTallyV1 {
            case_id: "case-42".to_string(),
            round_id: "round-1".to_string(),
            counts: SoraFsModerationVoteCountsV1 {
                uphold: 1,
                overturn: 2,
                modify: 0,
                escalate: 0,
            },
            votes_total: 3,
            quorum: 2,
            winning_choice: Some(SoraFsModerationVoteChoiceV1::Overturn),
            contested: false,
            tallied_at_unix_ms: 1_800_000_030_000,
        }),
        challenge: None,
    }
}

fn appeal_finance_report_fixture() -> SoraFsAppealFinanceReportV1 {
    use sorafs_manifest::{
        SORAFS_APPEAL_FINANCE_REPORT_VERSION_V1, SoraFsAppealFinanceAccountFlowV1,
        SoraFsAppealFinanceJurorPayoutV1, SoraFsAppealFinanceOutcomeV1,
    };

    SoraFsAppealFinanceReportV1 {
        version: SORAFS_APPEAL_FINANCE_REPORT_VERSION_V1,
        report_id: [0x42; 16],
        case_id: "case-42".to_string(),
        round_id: Some("round-1".to_string()),
        generated_at_unix_ms: 1_800_000_031_000,
        appeal_finance_config_version: "baseline-v1".to_string(),
        evidence_bundle_digest: Some([0xA7; 32]),
        outcome: SoraFsAppealFinanceOutcomeV1::Overturn,
        deposit_xor: xor("420"),
        refund: SoraFsAppealFinanceAccountFlowV1 {
            account_id: "refund-account".to_string(),
            amount_xor: xor("420"),
        },
        treasury: SoraFsAppealFinanceAccountFlowV1 {
            account_id: "treasury-account".to_string(),
            amount_xor: xor("50"),
        },
        held: SoraFsAppealFinanceAccountFlowV1 {
            account_id: "escrow-account".to_string(),
            amount_xor: xor("0"),
        },
        panel_size: 3,
        panel_reward_total_xor: xor("85"),
        rewards_paid_total_xor: xor("60"),
        rewards_forfeited_treasury_xor: xor("25"),
        juror_payouts: vec![
            SoraFsAppealFinanceJurorPayoutV1 {
                juror_id: "juror-a".to_string(),
                stipend_xor: xor("25"),
                bonus_xor: xor("5"),
                total_xor: xor("30"),
            },
            SoraFsAppealFinanceJurorPayoutV1 {
                juror_id: "juror-b".to_string(),
                stipend_xor: xor("25"),
                bonus_xor: xor("5"),
                total_xor: xor("30"),
            },
        ],
        no_show_juror_ids: vec!["juror-c".to_string()],
    }
}

fn appeal_finance_settlement_receipt_fixture() -> SoraFsAppealFinanceSettlementReceiptV1 {
    use sorafs_manifest::{
        SORAFS_APPEAL_FINANCE_SETTLEMENT_RECEIPT_VERSION_V1, SoraFsAppealFinanceOutcomeV1,
    };

    SoraFsAppealFinanceSettlementReceiptV1 {
        version: SORAFS_APPEAL_FINANCE_SETTLEMENT_RECEIPT_VERSION_V1,
        receipt_id: [0x52; 16],
        case_id: "case-42".to_string(),
        round_id: Some("round-1".to_string()),
        generated_at_unix_ms: 1_800_000_032_000,
        finalized_block_height: 42,
        finalized_block_hash: [0x43; 32],
        appeal_finance_config_version: "baseline-v1".to_string(),
        appeal_finance_policy_digest: [0x44; 32],
        outcome: SoraFsAppealFinanceOutcomeV1::Frivolous,
        escrow_id_hex: "11".repeat(32),
        payer_account: "payer-account".to_string(),
        destination_account: "escrow-account".to_string(),
        release_authority_account: Some("release-authority".to_string()),
        submitted_step: "drawdown_non_refund".to_string(),
        required_authority: "release-authority".to_string(),
        amount_xor: xor("420"),
        tx_hash_hex: "22".repeat(32),
        reconciliation_digest_hex: "33".repeat(32),
        reconciliation_status: "settled".to_string(),
        observed_lifecycle_status: "drawn_down".to_string(),
        observed_remaining_xor: xor("0"),
        deposit_xor: xor("420"),
        refund_xor: xor("0"),
        treasury_xor: xor("25"),
        held_xor: xor("395"),
        panel_size: 3,
        configured_signer_count: 2,
    }
}

fn privacy_config() -> PrivacyAggregateCycleConfig {
    PrivacyAggregateCycleConfig {
        query_id: [0xB0; 32],
        first_cycle_start_unix: 100,
        cycle_seconds: 100,
        aggregate_id_prefix: "sfm4c-cycle".to_string(),
        populations: vec![PrivacyAggregatePopulationV1 {
            label: "jurisdiction-a".to_string(),
            digest: [0xA0; 32],
        }],
        metrics: vec![PrivacyAggregateMetricSchemaV1 {
            key: "moderation_actions".to_string(),
            unit: "count".to_string(),
        }],
        privacy: ModerationPrivacyParametersV1 {
            version:
                iroha_data_model::sorafs::transparency::MODERATION_PRIVACY_PARAMETERS_VERSION_V1,
            mode: ModerationPrivacyModeV1::DifferentialPrivacyWithSuppression,
            epsilon_numerator: Some(4),
            epsilon_denominator: Some(5),
            delta_ppb: Some(0),
            per_subject_metric_cap: Some(1),
            suppression_threshold: Some(2),
        },
        policy_digest: [0xC0; 32],
        metadata: vec![ModerationLedgerMetadataV1 {
            key: "publisher".to_string(),
            value: "sfm4c-worker".to_string(),
        }],
    }
}

fn privacy_prf_input(output: [u8; 32]) -> PrivacyCyclePrfInputV1 {
    let config = privacy_config();
    let request = privacy_prf_request(&config);
    PrivacyCyclePrfInputV1::new(
        request,
        PrivacyCyclePrfOutputV1::new(output).expect("valid test PRF output"),
    )
}

fn privacy_prf_request(config: &PrivacyAggregateCycleConfig) -> PrivacyCyclePrfRequestV1 {
    PrivacyCyclePrfRequestV1::new(
        config.query_id,
        [0xC0; 32],
        privacy_population_inventory_digest(&config.populations),
        privacy_metric_schema_digest(&config.metrics),
        PrivacyAggregateCycleWindow {
            cycle_start_unix: 100,
            cycle_end_unix: 200,
            due_at_unix: 200,
        },
    )
    .expect("canonical test PRF request")
}

const TEST_PRF_PROVIDER_HANDLE: &str = "threshold-prf:transparency:primary";
const TEST_RELEASE_ANCHOR_HANDLE: &str = "governance-dag:transparency:primary";
const TEST_LEADER_LEASE_PROVIDER_HANDLE: &str = "sealed-cas:transparency:primary";
const TEST_LEADER_LEASE_PROVIDER_POLICY_DIGEST: [u8; 32] = [0xE7; 32];

fn test_prf_provider_binding() -> TransparencyRuntimeProviderBindingV1 {
    TransparencyRuntimeProviderBindingV1::try_new(TEST_PRF_PROVIDER_HANDLE, 1, [0xC7; 32])
        .expect("valid threshold-PRF provider binding")
}

fn test_release_anchor_binding() -> TransparencyRuntimeProviderBindingV1 {
    TransparencyRuntimeProviderBindingV1::try_new(TEST_RELEASE_ANCHOR_HANDLE, 1, [0xD7; 32])
        .expect("valid release-anchor provider binding")
}

fn test_leader_lease_binding(revision: u64) -> TransparencyRuntimeProviderBindingV1 {
    TransparencyRuntimeProviderBindingV1::try_new(
        TEST_LEADER_LEASE_PROVIDER_HANDLE,
        revision,
        TEST_LEADER_LEASE_PROVIDER_POLICY_DIGEST,
    )
    .expect("valid leader-lease provider binding")
}

fn test_leader_lease_scope(holder_seed: u8) -> TransparencyLeaderLeaseScopeV1 {
    TransparencyLeaderLeaseScopeV1::try_new(
        privacy_config().query_id,
        PrivacyAggregateCycleWindow {
            cycle_start_unix: 100,
            cycle_end_unix: 200,
            due_at_unix: 210,
        },
        [holder_seed; 32],
    )
    .expect("valid leader-lease scope")
}

fn qualify_test_leader_lease_provider(
    provider: &Arc<QualifiedTestLeaderLeaseProvider>,
    revision: u64,
    fencing_floor: u64,
) -> QualifiedTransparencyLeaderLeaseProviderV1 {
    let injected: Arc<dyn ProductionTransparencyLeaderLeaseProviderV1> = provider.clone();
    QualifiedTransparencyLeaderLeaseProviderV1::try_new(
        test_leader_lease_binding(revision),
        Some(injected),
        fencing_floor,
    )
    .expect("qualify test leader-lease provider")
}

#[derive(Default)]
struct TestLeaderLeaseProviderState {
    next_fencing_token: u64,
    active: Option<TransparencyLeaderLeaseGrantV1>,
}

struct QualifiedTestLeaderLeaseProvider {
    handle: &'static str,
    substituted: AtomicBool,
    revision: AtomicU64,
    qualification_error: AtomicBool,
    qualification_calls: AtomicUsize,
    acquire_calls: AtomicUsize,
    renew_calls: AtomicUsize,
    release_calls: AtomicUsize,
    drift_during_operation: AtomicBool,
    ambiguous_operation: AtomicU8,
    invalid_response_operation: AtomicU8,
    forced_fencing_token: AtomicU64,
    state: Mutex<TestLeaderLeaseProviderState>,
}

impl QualifiedTestLeaderLeaseProvider {
    fn new(handle: &'static str) -> Self {
        Self {
            handle,
            substituted: AtomicBool::new(false),
            revision: AtomicU64::new(1),
            qualification_error: AtomicBool::new(false),
            qualification_calls: AtomicUsize::new(0),
            acquire_calls: AtomicUsize::new(0),
            renew_calls: AtomicUsize::new(0),
            release_calls: AtomicUsize::new(0),
            drift_during_operation: AtomicBool::new(false),
            ambiguous_operation: AtomicU8::new(0),
            invalid_response_operation: AtomicU8::new(0),
            forced_fencing_token: AtomicU64::new(0),
            state: Mutex::new(TestLeaderLeaseProviderState::default()),
        }
    }

    fn provider_binding(&self) -> TransparencyRuntimeProviderBindingV1 {
        TransparencyRuntimeProviderBindingV1::try_new(
            self.handle,
            self.revision.load(Ordering::SeqCst),
            TEST_LEADER_LEASE_PROVIDER_POLICY_DIGEST,
        )
        .expect("test provider exposes a valid production-style binding")
    }

    fn next_fencing_token(
        &self,
        state: &mut TestLeaderLeaseProviderState,
        fencing_floor: u64,
    ) -> u64 {
        let forced = self.forced_fencing_token.swap(0, Ordering::SeqCst);
        if forced != 0 {
            return forced;
        }
        state.next_fencing_token = state
            .next_fencing_token
            .max(fencing_floor)
            .checked_add(1)
            .expect("test fencing token");
        state.next_fencing_token
    }

    fn lease_id(fencing_token: u64) -> [u8; 32] {
        let mut lease_id = [0xA5; 32];
        lease_id[..8].copy_from_slice(&fencing_token.to_le_bytes());
        lease_id
    }

    fn maybe_drift(&self) {
        if self.drift_during_operation.swap(false, Ordering::SeqCst) {
            self.revision.fetch_add(1, Ordering::SeqCst);
        }
    }

    fn finish_grant_operation(
        &self,
        operation: u8,
        mut grant: TransparencyLeaderLeaseGrantV1,
    ) -> Result<TransparencyLeaderLeaseGrantV1, TransparencyLeaderLeaseProviderErrorV1> {
        if self.invalid_response_operation.swap(0, Ordering::SeqCst) == operation {
            grant.scope.query_id = [0xF1; 32];
        }
        self.maybe_drift();
        if self.ambiguous_operation.swap(0, Ordering::SeqCst) == operation {
            return Err(TransparencyLeaderLeaseProviderErrorV1::Ambiguous);
        }
        Ok(grant)
    }
}

impl ProductionTransparencyRuntimeProviderV1 for QualifiedTestLeaderLeaseProvider {
    fn handle(&self) -> &str {
        if self.substituted.load(Ordering::SeqCst) {
            "sealed-cas:transparency:secondary"
        } else {
            self.handle
        }
    }

    fn qualification(&self) -> Result<TransparencyRuntimeProviderQualificationV1, String> {
        self.qualification_calls.fetch_add(1, Ordering::SeqCst);
        if self.qualification_error.load(Ordering::SeqCst) {
            return Err("must-never-escape: protected lease-provider diagnostic".to_string());
        }
        Ok(TransparencyRuntimeProviderQualificationV1::new(
            self.revision.load(Ordering::SeqCst),
            TEST_LEADER_LEASE_PROVIDER_POLICY_DIGEST,
        ))
    }
}

impl TransparencyLeaderLeaseProviderV1 for QualifiedTestLeaderLeaseProvider {
    fn acquire(
        &self,
        request: &TransparencyLeaderLeaseAcquireRequestV1,
    ) -> Result<TransparencyLeaderLeaseGrantV1, TransparencyLeaderLeaseProviderErrorV1> {
        self.acquire_calls.fetch_add(1, Ordering::SeqCst);
        assert_eq!(request.provider_binding(), &self.provider_binding());
        let mut state = self.state.lock().expect("test lease-provider state");
        if state
            .active
            .as_ref()
            .is_some_and(|active| request.acquire_at_unix() < active.expires_at_unix())
        {
            return Err(TransparencyLeaderLeaseProviderErrorV1::Conflict);
        }
        state.active = None;
        let fencing_token = self.next_fencing_token(&mut state, request.fencing_floor());
        let grant = TransparencyLeaderLeaseGrantV1::try_new(
            Self::lease_id(fencing_token),
            request.scope(),
            fencing_token,
            request.acquire_at_unix(),
            request.expires_at_unix(),
            self.provider_binding(),
        )
        .expect("test provider acquire grant");
        state.active = Some(grant.clone());
        drop(state);
        self.finish_grant_operation(1, grant)
    }

    fn renew(
        &self,
        request: &TransparencyLeaderLeaseRenewRequestV1,
    ) -> Result<TransparencyLeaderLeaseGrantV1, TransparencyLeaderLeaseProviderErrorV1> {
        self.renew_calls.fetch_add(1, Ordering::SeqCst);
        let mut state = self.state.lock().expect("test lease-provider state");
        let Some(active) = state.active.as_ref() else {
            return Err(TransparencyLeaderLeaseProviderErrorV1::Conflict);
        };
        if active.lease_id() != request.current_grant().lease_id()
            || active.scope() != request.current_grant().scope()
            || active.fencing_token() != request.current_grant().fencing_token()
            || request.renew_at_unix() >= active.expires_at_unix()
        {
            return Err(TransparencyLeaderLeaseProviderErrorV1::Conflict);
        }
        let lease_id = active.lease_id();
        let scope = active.scope();
        let fencing_token = self.next_fencing_token(&mut state, request.fencing_floor());
        let grant = TransparencyLeaderLeaseGrantV1::try_new(
            lease_id,
            scope,
            fencing_token,
            request.renew_at_unix(),
            request.expires_at_unix(),
            self.provider_binding(),
        )
        .expect("test provider renewal grant");
        state.active = Some(grant.clone());
        drop(state);
        self.finish_grant_operation(2, grant)
    }

    fn release(
        &self,
        request: &TransparencyLeaderLeaseReleaseRequestV1,
    ) -> Result<TransparencyLeaderLeaseReleaseReceiptV1, TransparencyLeaderLeaseProviderErrorV1>
    {
        self.release_calls.fetch_add(1, Ordering::SeqCst);
        let mut state = self.state.lock().expect("test lease-provider state");
        let Some(active) = state.active.as_ref() else {
            return Err(TransparencyLeaderLeaseProviderErrorV1::Conflict);
        };
        if active.lease_id() != request.current_grant().lease_id()
            || active.scope() != request.current_grant().scope()
            || active.fencing_token() != request.current_grant().fencing_token()
            || request.release_at_unix() >= active.expires_at_unix()
        {
            return Err(TransparencyLeaderLeaseProviderErrorV1::Conflict);
        }
        let receipt = TransparencyLeaderLeaseReleaseReceiptV1::try_new(
            active.lease_id(),
            active.scope(),
            active.fencing_token(),
            request.release_at_unix(),
            self.provider_binding(),
        )
        .expect("test provider release receipt");
        state.active = None;
        drop(state);
        let operation = self.invalid_response_operation.swap(0, Ordering::SeqCst);
        let mut receipt = receipt;
        if operation == 3 {
            receipt.fencing_token = receipt.fencing_token.wrapping_add(1);
        }
        self.maybe_drift();
        if self.ambiguous_operation.swap(0, Ordering::SeqCst) == 3 {
            return Err(TransparencyLeaderLeaseProviderErrorV1::Ambiguous);
        }
        Ok(receipt)
    }
}

struct QualifiedTestPrfProvider {
    handle: &'static str,
    substituted: AtomicBool,
    revision: AtomicU64,
    qualification_error: AtomicBool,
    qualification_calls: AtomicUsize,
    derive_calls: AtomicUsize,
    drift_during_derive: AtomicBool,
}

impl QualifiedTestPrfProvider {
    fn new(handle: &'static str) -> Self {
        Self {
            handle,
            substituted: AtomicBool::new(false),
            revision: AtomicU64::new(1),
            qualification_error: AtomicBool::new(false),
            qualification_calls: AtomicUsize::new(0),
            derive_calls: AtomicUsize::new(0),
            drift_during_derive: AtomicBool::new(false),
        }
    }
}

impl PrivacyCyclePrfProviderV1 for QualifiedTestPrfProvider {
    fn derive_cycle_output(
        &self,
        _request: &PrivacyCyclePrfRequestV1,
    ) -> Result<PrivacyCyclePrfOutputV1, PrivacyCyclePrfProviderErrorV1> {
        self.derive_calls.fetch_add(1, Ordering::SeqCst);
        if self.drift_during_derive.swap(false, Ordering::SeqCst) {
            self.revision.fetch_add(1, Ordering::SeqCst);
        }
        PrivacyCyclePrfOutputV1::new([0xA5; 32])
            .map_err(|_| PrivacyCyclePrfProviderErrorV1::Internal)
    }
}

impl ProductionTransparencyRuntimeProviderV1 for QualifiedTestPrfProvider {
    fn handle(&self) -> &str {
        if self.substituted.load(Ordering::SeqCst) {
            "threshold-prf:transparency:substituted"
        } else {
            self.handle
        }
    }

    fn qualification(&self) -> Result<TransparencyRuntimeProviderQualificationV1, String> {
        self.qualification_calls.fetch_add(1, Ordering::SeqCst);
        if self.qualification_error.load(Ordering::SeqCst) {
            return Err("bearer_token=must-never-escape".to_owned());
        }
        Ok(TransparencyRuntimeProviderQualificationV1::new(
            self.revision.load(Ordering::SeqCst),
            [0xC7; 32],
        ))
    }
}

struct QualifiedTestReleaseAnchor {
    handle: &'static str,
    substituted: AtomicBool,
    revision: AtomicU64,
    qualification_error: AtomicBool,
    qualification_calls: AtomicUsize,
    head_calls: AtomicUsize,
    compare_and_set_calls: AtomicUsize,
    drift_during_operation: AtomicBool,
}

impl QualifiedTestReleaseAnchor {
    fn new(handle: &'static str) -> Self {
        Self {
            handle,
            substituted: AtomicBool::new(false),
            revision: AtomicU64::new(1),
            qualification_error: AtomicBool::new(false),
            qualification_calls: AtomicUsize::new(0),
            head_calls: AtomicUsize::new(0),
            compare_and_set_calls: AtomicUsize::new(0),
            drift_during_operation: AtomicBool::new(false),
        }
    }

    fn maybe_drift(&self) {
        if self.drift_during_operation.swap(false, Ordering::SeqCst) {
            self.revision.fetch_add(1, Ordering::SeqCst);
        }
    }
}

impl PrivacyReleaseAnchorV1 for QualifiedTestReleaseAnchor {
    fn finalized_head(
        &self,
        query_id: [u8; 32],
    ) -> Result<PrivacyReleaseAnchorHeadV1, PrivacyReleaseAnchorErrorV1> {
        self.head_calls.fetch_add(1, Ordering::SeqCst);
        self.maybe_drift();
        Ok(PrivacyReleaseAnchorHeadV1::genesis(query_id))
    }

    fn compare_and_set_finalized_head(
        &self,
        _expected: PrivacyReleaseAnchorHeadV1,
        _next: PrivacyReleaseAnchorHeadV1,
        _lease: &TransparencyLeaderLeaseGrantV1,
    ) -> Result<(), PrivacyReleaseAnchorErrorV1> {
        self.compare_and_set_calls.fetch_add(1, Ordering::SeqCst);
        self.maybe_drift();
        Ok(())
    }
}

impl ProductionTransparencyRuntimeProviderV1 for QualifiedTestReleaseAnchor {
    fn handle(&self) -> &str {
        if self.substituted.load(Ordering::SeqCst) {
            "governance-dag:transparency:substituted"
        } else {
            self.handle
        }
    }

    fn qualification(&self) -> Result<TransparencyRuntimeProviderQualificationV1, String> {
        self.qualification_calls.fetch_add(1, Ordering::SeqCst);
        if self.qualification_error.load(Ordering::SeqCst) {
            return Err("kubo_authorization=must-never-escape".to_owned());
        }
        Ok(TransparencyRuntimeProviderQualificationV1::new(
            self.revision.load(Ordering::SeqCst),
            [0xD7; 32],
        ))
    }
}

fn privacy_event(event_id: &str, occurred_at_unix: u64) -> PrivacyAggregateSourceEvent {
    PrivacyAggregateSourceEvent {
        event_id: event_id.to_string(),
        occurred_at_unix,
        population_label: "jurisdiction-a".to_string(),
        population_digest: [0xA0; 32],
        subject_digest: *blake3::hash(event_id.as_bytes()).as_bytes(),
        metrics: vec![PrivacyAggregateSourceMetric {
            key: "moderation_actions".to_string(),
            value: 1,
            unit: "count".to_string(),
        }],
        policy_digest: [0xC0; 32],
    }
}

#[test]
fn qualified_prf_provider_rejects_missing_substituted_test_and_stale_adapters() {
    let error = QualifiedPrivacyCyclePrfProviderV1::try_new(test_prf_provider_binding(), None)
        .expect_err("enabled production PRF must reject a missing provider");
    assert_eq!(
        error,
        TransparencyRuntimeProviderQualificationErrorV1::MissingProvider
    );

    let substituted = Arc::new(QualifiedTestPrfProvider::new(
        "threshold-prf:transparency:secondary",
    ));
    let injected: Arc<dyn ProductionPrivacyCyclePrfProviderV1> = substituted.clone();
    let error =
        QualifiedPrivacyCyclePrfProviderV1::try_new(test_prf_provider_binding(), Some(injected))
            .expect_err("a substituted PRF provider must fail before qualification");
    assert_eq!(
        error,
        TransparencyRuntimeProviderQualificationErrorV1::SubstitutedProvider
    );
    assert_eq!(substituted.qualification_calls.load(Ordering::SeqCst), 0);
    assert_eq!(substituted.derive_calls.load(Ordering::SeqCst), 0);

    let test_marked = Arc::new(QualifiedTestPrfProvider::new("test:threshold-prf:primary"));
    let injected: Arc<dyn ProductionPrivacyCyclePrfProviderV1> = test_marked.clone();
    let error =
        QualifiedPrivacyCyclePrfProviderV1::try_new(test_prf_provider_binding(), Some(injected))
            .expect_err("test-marked PRF provider must fail before qualification");
    assert_eq!(
        error,
        TransparencyRuntimeProviderQualificationErrorV1::TestMarkedProviderHandle
    );
    assert_eq!(test_marked.qualification_calls.load(Ordering::SeqCst), 0);
    assert_eq!(test_marked.derive_calls.load(Ordering::SeqCst), 0);

    let stale = Arc::new(QualifiedTestPrfProvider::new(TEST_PRF_PROVIDER_HANDLE));
    stale.qualification_error.store(true, Ordering::SeqCst);
    let injected: Arc<dyn ProductionPrivacyCyclePrfProviderV1> = stale.clone();
    let error =
        QualifiedPrivacyCyclePrfProviderV1::try_new(test_prf_provider_binding(), Some(injected))
            .expect_err("stale PRF provider must fail startup qualification");
    assert_eq!(
        error,
        TransparencyRuntimeProviderQualificationErrorV1::UnavailableOrStale
    );
    assert!(!error.to_string().contains("must-never-escape"));
    assert!(!format!("{error:?}").contains("must-never-escape"));
    assert_eq!(stale.derive_calls.load(Ordering::SeqCst), 0);

    let invalid = Arc::new(QualifiedTestPrfProvider::new(TEST_PRF_PROVIDER_HANDLE));
    invalid.revision.store(0, Ordering::SeqCst);
    let injected: Arc<dyn ProductionPrivacyCyclePrfProviderV1> = invalid.clone();
    let error =
        QualifiedPrivacyCyclePrfProviderV1::try_new(test_prf_provider_binding(), Some(injected))
            .expect_err("zero PRF qualification revision must fail closed");
    assert_eq!(
        error,
        TransparencyRuntimeProviderQualificationErrorV1::InvalidQualification
    );
    assert!(!TransparencyRuntimeProviderQualificationV1::new(1, [0; 32]).is_valid());

    let mismatched = Arc::new(QualifiedTestPrfProvider::new(TEST_PRF_PROVIDER_HANDLE));
    mismatched.revision.store(2, Ordering::SeqCst);
    let injected: Arc<dyn ProductionPrivacyCyclePrfProviderV1> = mismatched.clone();
    let error =
        QualifiedPrivacyCyclePrfProviderV1::try_new(test_prf_provider_binding(), Some(injected))
            .expect_err("a valid but unconfigured PRF revision must fail startup");
    assert_eq!(
        error,
        TransparencyRuntimeProviderQualificationErrorV1::ConfiguredQualificationMismatch
    );
    assert_eq!(mismatched.derive_calls.load(Ordering::SeqCst), 0);
}

#[test]
fn qualified_prf_provider_revalidates_before_and_after_every_derivation() {
    let provider = Arc::new(QualifiedTestPrfProvider::new(TEST_PRF_PROVIDER_HANDLE));
    let injected: Arc<dyn ProductionPrivacyCyclePrfProviderV1> = provider.clone();
    let qualified =
        QualifiedPrivacyCyclePrfProviderV1::try_new(test_prf_provider_binding(), Some(injected))
            .expect("qualify production PRF provider");
    assert_eq!(qualified.handle(), TEST_PRF_PROVIDER_HANDLE);
    assert_eq!(qualified.qualification().revision(), 1);
    assert_eq!(provider.qualification_calls.load(Ordering::SeqCst), 1);

    let request = privacy_prf_request(&privacy_config());
    let output = qualified
        .derive_cycle_output(&request)
        .expect("qualified PRF derivation");
    assert_eq!(format!("{output:?}"), "PrivacyCyclePrfOutputV1(<redacted>)");
    assert_eq!(provider.derive_calls.load(Ordering::SeqCst), 1);
    assert_eq!(provider.qualification_calls.load(Ordering::SeqCst), 3);

    provider.revision.store(2, Ordering::SeqCst);
    let error = qualified
        .derive_cycle_output(&request)
        .expect_err("policy drift before use must fail closed");
    assert_eq!(error, PrivacyCyclePrfProviderErrorV1::Unavailable);
    assert_eq!(provider.derive_calls.load(Ordering::SeqCst), 1);
    assert_eq!(
        qualified.revalidate(),
        Err(TransparencyRuntimeProviderQualificationErrorV1::IdentityOrPolicyChanged)
    );

    let provider = Arc::new(QualifiedTestPrfProvider::new(TEST_PRF_PROVIDER_HANDLE));
    let injected: Arc<dyn ProductionPrivacyCyclePrfProviderV1> = provider.clone();
    let qualified =
        QualifiedPrivacyCyclePrfProviderV1::try_new(test_prf_provider_binding(), Some(injected))
            .expect("qualify stable PRF provider");
    provider.drift_during_derive.store(true, Ordering::SeqCst);
    let error = qualified
        .derive_cycle_output(&request)
        .expect_err("policy drift during derivation must discard output");
    assert_eq!(error, PrivacyCyclePrfProviderErrorV1::Unavailable);
    assert_eq!(provider.derive_calls.load(Ordering::SeqCst), 1);
    assert_eq!(provider.qualification_calls.load(Ordering::SeqCst), 3);
    let debug = format!("{qualified:?}");
    assert!(debug.contains("provider: \"<runtime-only>\""));
    assert!(!debug.contains("must-never-escape"));
}

#[test]
fn qualified_release_anchor_rejects_invalid_adapters_before_state_access() {
    let error = QualifiedPrivacyReleaseAnchorV1::try_new(test_release_anchor_binding(), None)
        .expect_err("enabled finalized anchor must reject a missing provider");
    assert_eq!(
        error,
        TransparencyRuntimeProviderQualificationErrorV1::MissingProvider
    );

    let test_marked = Arc::new(QualifiedTestReleaseAnchor::new(
        "mock:governance-dag:primary",
    ));
    let injected: Arc<dyn ProductionPrivacyReleaseAnchorV1> = test_marked.clone();
    let error =
        QualifiedPrivacyReleaseAnchorV1::try_new(test_release_anchor_binding(), Some(injected))
            .expect_err("test-marked finalized anchor must fail before state access");
    assert_eq!(
        error,
        TransparencyRuntimeProviderQualificationErrorV1::TestMarkedProviderHandle
    );
    assert_eq!(test_marked.qualification_calls.load(Ordering::SeqCst), 0);
    assert_eq!(test_marked.head_calls.load(Ordering::SeqCst), 0);
    assert_eq!(test_marked.compare_and_set_calls.load(Ordering::SeqCst), 0);

    let stale = Arc::new(QualifiedTestReleaseAnchor::new(TEST_RELEASE_ANCHOR_HANDLE));
    stale.qualification_error.store(true, Ordering::SeqCst);
    let injected: Arc<dyn ProductionPrivacyReleaseAnchorV1> = stale.clone();
    let error =
        QualifiedPrivacyReleaseAnchorV1::try_new(test_release_anchor_binding(), Some(injected))
            .expect_err("stale finalized anchor must fail startup qualification");
    assert_eq!(
        error,
        TransparencyRuntimeProviderQualificationErrorV1::UnavailableOrStale
    );
    assert!(!error.to_string().contains("must-never-escape"));
    assert!(!format!("{error:?}").contains("must-never-escape"));
    assert_eq!(stale.head_calls.load(Ordering::SeqCst), 0);

    let mismatched = Arc::new(QualifiedTestReleaseAnchor::new(TEST_RELEASE_ANCHOR_HANDLE));
    mismatched.revision.store(2, Ordering::SeqCst);
    let injected: Arc<dyn ProductionPrivacyReleaseAnchorV1> = mismatched.clone();
    let error =
        QualifiedPrivacyReleaseAnchorV1::try_new(test_release_anchor_binding(), Some(injected))
            .expect_err("a valid but unconfigured anchor revision must fail startup");
    assert_eq!(
        error,
        TransparencyRuntimeProviderQualificationErrorV1::ConfiguredQualificationMismatch
    );
    assert_eq!(mismatched.head_calls.load(Ordering::SeqCst), 0);
}

#[test]
fn qualified_release_anchor_revalidates_head_and_cas_operations() {
    let query_id = [0xB0; 32];
    let provider = Arc::new(QualifiedTestReleaseAnchor::new(TEST_RELEASE_ANCHOR_HANDLE));
    let injected: Arc<dyn ProductionPrivacyReleaseAnchorV1> = provider.clone();
    let qualified =
        QualifiedPrivacyReleaseAnchorV1::try_new(test_release_anchor_binding(), Some(injected))
            .expect("qualify finalized anchor");
    let genesis = qualified
        .finalized_head(query_id)
        .expect("read qualified finalized head");
    assert_eq!(genesis, PrivacyReleaseAnchorHeadV1::genesis(query_id));
    assert_eq!(provider.head_calls.load(Ordering::SeqCst), 1);
    assert_eq!(provider.qualification_calls.load(Ordering::SeqCst), 3);

    let lease = TransparencyLeaderLeaseGrantV1::try_new(
        [0x21; 32],
        test_leader_lease_scope(0xE1),
        1,
        211,
        300,
        test_leader_lease_binding(1),
    )
    .expect("valid external lease grant");
    let next = PrivacyReleaseAnchorHeadV1::try_from_parts(
        query_id,
        1,
        lease.scope().cycle_id(),
        [0x41; 32],
        Some([0x51; 32]),
    )
    .expect("valid direct successor");
    qualified
        .compare_and_set_finalized_head(genesis, next, &lease)
        .expect("qualified finalized-head CAS");
    assert_eq!(provider.compare_and_set_calls.load(Ordering::SeqCst), 1);
    assert_eq!(provider.qualification_calls.load(Ordering::SeqCst), 5);

    provider.substituted.store(true, Ordering::SeqCst);
    let error = qualified
        .finalized_head(query_id)
        .expect_err("substitution before head read must fail closed");
    assert_eq!(error, PrivacyReleaseAnchorErrorV1::Unavailable);
    assert_eq!(provider.head_calls.load(Ordering::SeqCst), 1);

    let provider = Arc::new(QualifiedTestReleaseAnchor::new(TEST_RELEASE_ANCHOR_HANDLE));
    let injected: Arc<dyn ProductionPrivacyReleaseAnchorV1> = provider.clone();
    let qualified =
        QualifiedPrivacyReleaseAnchorV1::try_new(test_release_anchor_binding(), Some(injected))
            .expect("qualify stable finalized anchor");
    provider
        .drift_during_operation
        .store(true, Ordering::SeqCst);
    let error = qualified
        .compare_and_set_finalized_head(genesis, next, &lease)
        .expect_err("policy drift during CAS must fail closed");
    assert_eq!(error, PrivacyReleaseAnchorErrorV1::Unavailable);
    assert_eq!(provider.compare_and_set_calls.load(Ordering::SeqCst), 1);
    assert_eq!(provider.qualification_calls.load(Ordering::SeqCst), 3);
    assert_eq!(
        qualified.revalidate(),
        Err(TransparencyRuntimeProviderQualificationErrorV1::IdentityOrPolicyChanged)
    );
}

#[test]
fn transparency_runtime_provider_handles_are_bounded_and_not_test_marked() {
    assert_eq!(
        TransparencyRuntimeProviderBindingV1::try_new(TEST_PRF_PROVIDER_HANDLE, 0, [0xC7; 32],),
        Err(TransparencyRuntimeProviderQualificationErrorV1::InvalidConfiguredQualification)
    );
    assert_eq!(
        TransparencyRuntimeProviderBindingV1::try_new(TEST_PRF_PROVIDER_HANDLE, 1, [0; 32],),
        Err(TransparencyRuntimeProviderQualificationErrorV1::InvalidConfiguredQualification)
    );
    assert_eq!(
        validate_transparency_runtime_provider_handle("", true),
        Err(TransparencyRuntimeProviderQualificationErrorV1::InvalidConfiguredHandle)
    );
    assert_eq!(
        validate_transparency_runtime_provider_handle("kms:test:transparency", true),
        Err(TransparencyRuntimeProviderQualificationErrorV1::TestMarkedConfiguredHandle)
    );
    assert_eq!(
        validate_transparency_runtime_provider_handle(
            "https://operator:secret@lease.example?token=credential",
            true,
        ),
        Err(TransparencyRuntimeProviderQualificationErrorV1::InvalidConfiguredHandle)
    );
    for invalid in [
        "https://lease.example/source?token=credential",
        "https://lease.example/source#fragment",
        "https://lease.example/%73ource",
    ] {
        assert_eq!(
            validate_transparency_runtime_provider_handle(invalid, true),
            Err(TransparencyRuntimeProviderQualificationErrorV1::InvalidConfiguredHandle)
        );
    }
    assert_eq!(
        validate_transparency_runtime_provider_handle("sealed://sorafs/transparency/dummy", true,),
        Err(TransparencyRuntimeProviderQualificationErrorV1::TestMarkedConfiguredHandle)
    );
    assert_eq!(
        validate_transparency_runtime_provider_handle(
            &"a".repeat(iroha_config::parameters::PRODUCTION_RUNTIME_HANDLE_MAX_BYTES + 1),
            false,
        ),
        Err(TransparencyRuntimeProviderQualificationErrorV1::InvalidProviderHandle)
    );
    validate_transparency_runtime_provider_handle(
        "sealed://sorafs/contest/transparency-production",
        true,
    )
    .expect("test markers are matched as exact handle components");
}

#[test]
fn qualified_leader_lease_provider_rejects_absent_substituted_and_test_marked_adapters() {
    let error =
        QualifiedTransparencyLeaderLeaseProviderV1::try_new(test_leader_lease_binding(1), None, 0)
            .expect_err("enabled leader leasing must reject a missing provider");
    assert_eq!(
        error,
        TransparencyLeaderLeaseErrorV1::ProviderQualification(
            TransparencyRuntimeProviderQualificationErrorV1::MissingProvider
        )
    );

    let substituted = Arc::new(QualifiedTestLeaderLeaseProvider::new(
        "sealed-cas:transparency:secondary",
    ));
    let injected: Arc<dyn ProductionTransparencyLeaderLeaseProviderV1> = substituted.clone();
    let error = QualifiedTransparencyLeaderLeaseProviderV1::try_new(
        test_leader_lease_binding(1),
        Some(injected),
        0,
    )
    .expect_err("substituted leader-lease provider must fail before qualification");
    assert_eq!(
        error,
        TransparencyLeaderLeaseErrorV1::ProviderQualification(
            TransparencyRuntimeProviderQualificationErrorV1::SubstitutedProvider
        )
    );
    assert_eq!(substituted.qualification_calls.load(Ordering::SeqCst), 0);
    assert_eq!(substituted.acquire_calls.load(Ordering::SeqCst), 0);

    let test_marked = Arc::new(QualifiedTestLeaderLeaseProvider::new(
        "mock:sealed-cas:transparency",
    ));
    let injected: Arc<dyn ProductionTransparencyLeaderLeaseProviderV1> = test_marked.clone();
    let error = QualifiedTransparencyLeaderLeaseProviderV1::try_new(
        test_leader_lease_binding(1),
        Some(injected),
        0,
    )
    .expect_err("test-marked leader-lease provider must fail before qualification");
    assert_eq!(
        error,
        TransparencyLeaderLeaseErrorV1::ProviderQualification(
            TransparencyRuntimeProviderQualificationErrorV1::TestMarkedProviderHandle
        )
    );
    assert_eq!(test_marked.qualification_calls.load(Ordering::SeqCst), 0);
    assert_eq!(test_marked.acquire_calls.load(Ordering::SeqCst), 0);
}

#[test]
fn qualified_leader_lease_provider_rejects_stale_or_mismatched_qualification() {
    let stale = Arc::new(QualifiedTestLeaderLeaseProvider::new(
        TEST_LEADER_LEASE_PROVIDER_HANDLE,
    ));
    stale.qualification_error.store(true, Ordering::SeqCst);
    let injected: Arc<dyn ProductionTransparencyLeaderLeaseProviderV1> = stale.clone();
    let error = QualifiedTransparencyLeaderLeaseProviderV1::try_new(
        test_leader_lease_binding(1),
        Some(injected),
        0,
    )
    .expect_err("stale leader-lease provider must fail startup qualification");
    assert_eq!(
        error,
        TransparencyLeaderLeaseErrorV1::ProviderQualification(
            TransparencyRuntimeProviderQualificationErrorV1::UnavailableOrStale
        )
    );
    assert!(!error.to_string().contains("must-never-escape"));
    assert!(!format!("{error:?}").contains("must-never-escape"));
    assert_eq!(stale.acquire_calls.load(Ordering::SeqCst), 0);

    let mismatched = Arc::new(QualifiedTestLeaderLeaseProvider::new(
        TEST_LEADER_LEASE_PROVIDER_HANDLE,
    ));
    mismatched.revision.store(2, Ordering::SeqCst);
    let injected: Arc<dyn ProductionTransparencyLeaderLeaseProviderV1> = mismatched.clone();
    let error = QualifiedTransparencyLeaderLeaseProviderV1::try_new(
        test_leader_lease_binding(1),
        Some(injected),
        0,
    )
    .expect_err("unconfigured leader-lease revision must fail startup");
    assert_eq!(
        error,
        TransparencyLeaderLeaseErrorV1::ProviderQualification(
            TransparencyRuntimeProviderQualificationErrorV1::ConfiguredQualificationMismatch
        )
    );
    assert_eq!(mismatched.acquire_calls.load(Ordering::SeqCst), 0);
}

#[test]
fn qualified_leader_lease_provider_exposes_only_public_binding_and_fencing_floor() {
    let provider = Arc::new(QualifiedTestLeaderLeaseProvider::new(
        TEST_LEADER_LEASE_PROVIDER_HANDLE,
    ));
    let qualified = qualify_test_leader_lease_provider(&provider, 1, 41);
    assert_eq!(qualified.handle(), TEST_LEADER_LEASE_PROVIDER_HANDLE);
    assert_eq!(qualified.qualification().revision(), 1);
    assert_eq!(qualified.binding(), &test_leader_lease_binding(1));
    assert_eq!(qualified.fencing_floor().expect("fencing floor"), 41);
    let debug = format!("{qualified:?}");
    assert!(debug.contains("provider: \"<runtime-only>\""));
    assert!(debug.contains("state: \"<runtime-only>\""));
    assert!(!debug.contains("must-never-escape"));
    assert_eq!(provider.acquire_calls.load(Ordering::SeqCst), 0);
}

#[test]
fn qualified_leader_lease_provider_restores_floor_only_before_first_use() {
    let provider = Arc::new(QualifiedTestLeaderLeaseProvider::new(
        TEST_LEADER_LEASE_PROVIDER_HANDLE,
    ));
    let qualified = qualify_test_leader_lease_provider(&provider, 1, 0);

    qualified
        .restore_fencing_floor(41)
        .expect("restore durable fencing floor before first use");
    assert_eq!(qualified.fencing_floor().expect("fencing floor"), 41);
    let grant = qualified
        .acquire(test_leader_lease_scope(0xE2), 220, 260)
        .expect("acquire above the restored floor");
    assert_eq!(grant.fencing_token(), 42);
    assert_eq!(
        qualified
            .restore_fencing_floor(42)
            .expect_err("a live wrapper cannot be reseeded"),
        TransparencyLeaderLeaseErrorV1::NonMonotonicFencingToken
    );
}

#[test]
fn qualified_leader_lease_provider_rejects_an_unadvanceable_fencing_floor() {
    let provider = Arc::new(QualifiedTestLeaderLeaseProvider::new(
        TEST_LEADER_LEASE_PROVIDER_HANDLE,
    ));
    let injected: Arc<dyn ProductionTransparencyLeaderLeaseProviderV1> = provider.clone();
    let error = QualifiedTransparencyLeaderLeaseProviderV1::try_new(
        test_leader_lease_binding(1),
        Some(injected),
        u64::MAX,
    )
    .expect_err("maximum fencing floor cannot issue a strictly greater token");
    assert_eq!(
        error,
        TransparencyLeaderLeaseErrorV1::NonMonotonicFencingToken
    );
    assert_eq!(provider.qualification_calls.load(Ordering::SeqCst), 0);
}

#[test]
fn leader_lease_binds_query_window_cycle_and_holder_exactly() {
    let provider = Arc::new(QualifiedTestLeaderLeaseProvider::new(
        TEST_LEADER_LEASE_PROVIDER_HANDLE,
    ));
    let qualified = qualify_test_leader_lease_provider(&provider, 1, 7);
    let scope = test_leader_lease_scope(0x11);

    let acquired = qualified
        .acquire(scope, 220, 260)
        .expect("acquire exact leader lease");
    assert_eq!(acquired.version(), TRANSPARENCY_LEADER_LEASE_VERSION_V1);
    assert_eq!(acquired.scope(), scope);
    assert_eq!(
        acquired.scope().cycle_id(),
        privacy_aggregate_cycle_id(
            scope.query_id(),
            scope.window().cycle_start_unix,
            scope.window().cycle_end_unix,
        )
    );
    assert_eq!(acquired.fencing_token(), 8);
    assert_eq!(acquired.issued_at_unix(), 220);
    assert_eq!(acquired.expires_at_unix(), 260);
    assert_eq!(acquired.provider_binding(), &test_leader_lease_binding(1));
    assert_eq!(
        qualified.acquire(scope, 221, 270),
        Err(TransparencyLeaderLeaseErrorV1::ActiveLeaseExists)
    );
    assert_eq!(provider.acquire_calls.load(Ordering::SeqCst), 1);

    let wrong_holder = test_leader_lease_scope(0x12);
    assert_eq!(
        qualified.validate_for_use(wrong_holder, 222),
        Err(TransparencyLeaderLeaseErrorV1::ScopeMismatch)
    );
    let mut wrong_cycle_id = scope;
    wrong_cycle_id.cycle_id = [0xF2; 16];
    assert_eq!(
        qualified.validate_for_use(wrong_cycle_id, 222),
        Err(TransparencyLeaderLeaseErrorV1::InvalidScope)
    );
    let wrong_query = TransparencyLeaderLeaseScopeV1::try_new(
        [0xB1; 32],
        scope.window(),
        scope.holder_identity(),
    )
    .expect("valid distinct query scope");
    assert_eq!(
        qualified.validate_for_use(wrong_query, 223),
        Err(TransparencyLeaderLeaseErrorV1::ScopeMismatch)
    );
    let wrong_window = TransparencyLeaderLeaseScopeV1::try_new(
        scope.query_id(),
        PrivacyAggregateCycleWindow {
            cycle_start_unix: 200,
            cycle_end_unix: 300,
            due_at_unix: 310,
        },
        scope.holder_identity(),
    )
    .expect("valid distinct cycle scope");
    assert_eq!(
        qualified.validate_for_use(wrong_window, 224),
        Err(TransparencyLeaderLeaseErrorV1::ScopeMismatch)
    );
    assert_eq!(
        qualified
            .validate_for_use(scope, 225)
            .expect("validate exact active lease"),
        acquired
    );
    assert_eq!(
        qualified.validate_for_use(scope, 224),
        Err(TransparencyLeaderLeaseErrorV1::ObservationTimeRollback)
    );
}

#[test]
fn leader_lease_renews_monotonically_and_releases_exactly() {
    let provider = Arc::new(QualifiedTestLeaderLeaseProvider::new(
        TEST_LEADER_LEASE_PROVIDER_HANDLE,
    ));
    let qualified = qualify_test_leader_lease_provider(&provider, 1, 7);
    let scope = test_leader_lease_scope(0x11);
    let acquired = qualified
        .acquire(scope, 220, 260)
        .expect("acquire exact leader lease");
    assert_eq!(
        qualified.renew(scope, 230, 250),
        Err(TransparencyLeaderLeaseErrorV1::LeaseValidityRollback)
    );
    assert_eq!(provider.renew_calls.load(Ordering::SeqCst), 0);
    let renewed = qualified
        .renew(scope, 230, 300)
        .expect("renew exact leader lease");
    assert_eq!(renewed.lease_id(), acquired.lease_id());
    assert_eq!(renewed.fencing_token(), 9);
    assert_eq!(renewed.issued_at_unix(), 230);
    assert_eq!(renewed.expires_at_unix(), 300);
    assert_eq!(qualified.fencing_floor().expect("renewed floor"), 9);

    let wrong_holder = test_leader_lease_scope(0x12);
    assert_eq!(
        qualified.release(wrong_holder, 240),
        Err(TransparencyLeaderLeaseErrorV1::ScopeMismatch)
    );
    let receipt = qualified
        .release(scope, 240)
        .expect("release exact leader lease");
    assert_eq!(receipt.version(), TRANSPARENCY_LEADER_LEASE_VERSION_V1);
    assert_eq!(receipt.lease_id(), renewed.lease_id());
    assert_eq!(receipt.scope(), scope);
    assert_eq!(receipt.fencing_token(), renewed.fencing_token());
    assert_eq!(receipt.released_at_unix(), 240);
    assert_eq!(receipt.provider_binding(), &test_leader_lease_binding(1));
    assert_eq!(
        qualified.validate_for_use(scope, 241),
        Err(TransparencyLeaderLeaseErrorV1::NoActiveLease)
    );
    assert_eq!(
        qualified.release(scope, 242),
        Err(TransparencyLeaderLeaseErrorV1::NoActiveLease)
    );
    assert_eq!(provider.release_calls.load(Ordering::SeqCst), 1);
}

#[test]
fn leader_lease_expiry_and_fencing_replay_fail_closed() {
    let provider = Arc::new(QualifiedTestLeaderLeaseProvider::new(
        TEST_LEADER_LEASE_PROVIDER_HANDLE,
    ));
    let qualified = qualify_test_leader_lease_provider(&provider, 1, 0);
    let scope = test_leader_lease_scope(0x21);

    let first = qualified.acquire(scope, 220, 250).expect("first lease");
    assert_eq!(
        qualified.validate_for_use(scope, 250),
        Err(TransparencyLeaderLeaseErrorV1::LeaseExpired)
    );
    let second = qualified
        .acquire(scope, 250, 280)
        .expect("replace expired lease");
    assert!(second.fencing_token() > first.fencing_token());
    let renewed = qualified
        .renew(scope, 260, 300)
        .expect("first monotonic renewal");
    provider
        .forced_fencing_token
        .store(renewed.fencing_token(), Ordering::SeqCst);
    assert_eq!(
        qualified.renew(scope, 270, 330),
        Err(TransparencyLeaderLeaseErrorV1::NonMonotonicFencingToken)
    );
    assert_eq!(
        qualified.validate_for_use(scope, 271),
        Err(TransparencyLeaderLeaseErrorV1::IndeterminateState)
    );
    assert_eq!(
        qualified.acquire(scope, 329, 360),
        Err(TransparencyLeaderLeaseErrorV1::IndeterminateState)
    );
    let recovered = qualified
        .acquire(scope, 330, 360)
        .expect("recover only after the rejected replay grant expires");
    assert!(recovered.fencing_token() > renewed.fencing_token());
}

#[test]
fn leader_lease_ambiguous_and_malformed_results_quarantine_until_expiry() {
    let provider = Arc::new(QualifiedTestLeaderLeaseProvider::new(
        TEST_LEADER_LEASE_PROVIDER_HANDLE,
    ));
    let qualified = qualify_test_leader_lease_provider(&provider, 1, 0);
    let scope = test_leader_lease_scope(0x31);

    provider.ambiguous_operation.store(1, Ordering::SeqCst);
    assert_eq!(
        qualified.acquire(scope, 220, 260),
        Err(TransparencyLeaderLeaseErrorV1::Provider(
            TransparencyLeaderLeaseProviderErrorV1::Ambiguous
        ))
    );
    assert_eq!(
        qualified.validate_for_use(scope, 230),
        Err(TransparencyLeaderLeaseErrorV1::IndeterminateState)
    );
    assert_eq!(
        qualified.acquire(scope, 259, 280),
        Err(TransparencyLeaderLeaseErrorV1::IndeterminateState)
    );
    let after_ambiguous = qualified
        .acquire(scope, 260, 300)
        .expect("recover after ambiguous acquisition expiry");

    provider
        .invalid_response_operation
        .store(2, Ordering::SeqCst);
    assert_eq!(
        qualified.renew(scope, 270, 320),
        Err(TransparencyLeaderLeaseErrorV1::InvalidGrant)
    );
    assert_eq!(
        qualified.validate_for_use(scope, 271),
        Err(TransparencyLeaderLeaseErrorV1::IndeterminateState)
    );
    let after_malformed = qualified
        .acquire(scope, 320, 350)
        .expect("recover after malformed renewal response expiry");
    assert!(after_malformed.fencing_token() > after_ambiguous.fencing_token());
}

#[test]
fn leader_lease_provider_rotation_terminally_poisons_the_old_lineage() {
    let provider = Arc::new(QualifiedTestLeaderLeaseProvider::new(
        TEST_LEADER_LEASE_PROVIDER_HANDLE,
    ));
    let qualified = qualify_test_leader_lease_provider(&provider, 1, 0);
    let scope = test_leader_lease_scope(0x32);
    let original = qualified
        .acquire(scope, 220, 260)
        .expect("acquire original provider-revision lease");
    provider.revision.store(2, Ordering::SeqCst);
    assert_eq!(
        qualified.validate_for_use(scope, 230),
        Err(TransparencyRuntimeProviderQualificationErrorV1::IdentityOrPolicyChanged.into())
    );
    provider.revision.store(1, Ordering::SeqCst);
    assert_eq!(
        qualified.validate_for_use(scope, 231),
        Err(TransparencyLeaderLeaseErrorV1::ProviderLineagePoisoned)
    );
    provider.revision.store(2, Ordering::SeqCst);

    let rotated = qualify_test_leader_lease_provider(&provider, 2, original.fencing_token());
    assert_eq!(
        rotated.acquire(scope, 231, 270),
        Err(TransparencyLeaderLeaseErrorV1::Provider(
            TransparencyLeaderLeaseProviderErrorV1::Conflict
        ))
    );
    let post_rotation = rotated
        .acquire(scope, 260, 300)
        .expect("fail over after prior-revision lease expiry");
    assert!(post_rotation.fencing_token() > original.fencing_token());
}

#[test]
fn leader_lease_ambiguous_or_malformed_release_quarantines_use() {
    let provider = Arc::new(QualifiedTestLeaderLeaseProvider::new(
        TEST_LEADER_LEASE_PROVIDER_HANDLE,
    ));
    let qualified = qualify_test_leader_lease_provider(&provider, 1, 0);
    let scope = test_leader_lease_scope(0x33);
    assert_eq!(
        TransparencyLeaderLeaseReleaseReceiptV1::try_new(
            [0xA1; 32],
            scope,
            1,
            scope.window().due_at_unix - 1,
            test_leader_lease_binding(1),
        ),
        Err(TransparencyLeaderLeaseErrorV1::InvalidReleaseReceipt)
    );
    let original = qualified
        .acquire(scope, 220, 260)
        .expect("acquire lease for release checks");
    provider.ambiguous_operation.store(3, Ordering::SeqCst);
    assert_eq!(
        qualified.release(scope, 230),
        Err(TransparencyLeaderLeaseErrorV1::Provider(
            TransparencyLeaderLeaseProviderErrorV1::Ambiguous
        ))
    );
    assert_eq!(
        qualified.validate_for_use(scope, 231),
        Err(TransparencyLeaderLeaseErrorV1::IndeterminateState)
    );
    let after_ambiguous_release = qualified
        .acquire(scope, 260, 300)
        .expect("recover only after an ambiguously released lease expires");
    assert!(after_ambiguous_release.fencing_token() > original.fencing_token());

    provider
        .invalid_response_operation
        .store(3, Ordering::SeqCst);
    assert_eq!(
        qualified.release(scope, 270),
        Err(TransparencyLeaderLeaseErrorV1::InvalidReleaseReceipt)
    );
    assert_eq!(
        qualified.validate_for_use(scope, 271),
        Err(TransparencyLeaderLeaseErrorV1::IndeterminateState)
    );
    let recovered = qualified
        .acquire(scope, 300, 340)
        .expect("recover after malformed release receipt expiry");
    assert!(recovered.fencing_token() > after_ambiguous_release.fencing_token());
}

#[test]
fn leader_lease_drift_during_operation_terminally_poisons_the_wrapper() {
    let provider = Arc::new(QualifiedTestLeaderLeaseProvider::new(
        TEST_LEADER_LEASE_PROVIDER_HANDLE,
    ));
    let qualified = qualify_test_leader_lease_provider(&provider, 1, 0);
    let scope = test_leader_lease_scope(0x34);
    qualified
        .acquire(scope, 220, 260)
        .expect("acquire lease before provider drift");
    provider
        .drift_during_operation
        .store(true, Ordering::SeqCst);
    assert_eq!(
        qualified.renew(scope, 230, 300),
        Err(TransparencyRuntimeProviderQualificationErrorV1::IdentityOrPolicyChanged.into())
    );
    assert_eq!(
        qualified.validate_for_use(scope, 231),
        Err(TransparencyLeaderLeaseErrorV1::ProviderLineagePoisoned)
    );
}

#[test]
fn leader_lease_two_replica_race_and_failover_are_fenced() {
    let provider = Arc::new(QualifiedTestLeaderLeaseProvider::new(
        TEST_LEADER_LEASE_PROVIDER_HANDLE,
    ));
    let provider_a: Arc<dyn ProductionTransparencyLeaderLeaseProviderV1> = provider.clone();
    let provider_b: Arc<dyn ProductionTransparencyLeaderLeaseProviderV1> = provider.clone();
    let replica_a = Arc::new(
        QualifiedTransparencyLeaderLeaseProviderV1::try_new(
            test_leader_lease_binding(1),
            Some(provider_a),
            0,
        )
        .expect("qualify replica A lease boundary"),
    );
    let replica_b = Arc::new(
        QualifiedTransparencyLeaderLeaseProviderV1::try_new(
            test_leader_lease_binding(1),
            Some(provider_b),
            0,
        )
        .expect("qualify replica B lease boundary"),
    );
    let scope_a = test_leader_lease_scope(0x41);
    let scope_b = test_leader_lease_scope(0x42);
    let barrier = Arc::new(Barrier::new(2));

    let barrier_a = barrier.clone();
    let replica_a_thread = replica_a.clone();
    let attempt_a = std::thread::spawn(move || {
        barrier_a.wait();
        replica_a_thread.acquire(scope_a, 220, 260)
    });
    let barrier_b = barrier;
    let replica_b_thread = replica_b.clone();
    let attempt_b = std::thread::spawn(move || {
        barrier_b.wait();
        replica_b_thread.acquire(scope_b, 220, 260)
    });
    let result_a = attempt_a.join().expect("replica A join");
    let result_b = attempt_b.join().expect("replica B join");

    let (winner, winner_scope, winner_grant, loser, loser_scope) = match (result_a, result_b) {
        (Ok(grant), Err(error)) => {
            assert_eq!(
                error,
                TransparencyLeaderLeaseErrorV1::Provider(
                    TransparencyLeaderLeaseProviderErrorV1::Conflict
                )
            );
            (replica_a, scope_a, grant, replica_b, scope_b)
        }
        (Err(error), Ok(grant)) => {
            assert_eq!(
                error,
                TransparencyLeaderLeaseErrorV1::Provider(
                    TransparencyLeaderLeaseProviderErrorV1::Conflict
                )
            );
            (replica_b, scope_b, grant, replica_a, scope_a)
        }
        outcome => panic!("exactly one replica must acquire the lease: {outcome:?}"),
    };
    assert_eq!(provider.acquire_calls.load(Ordering::SeqCst), 2);
    winner
        .release(winner_scope, 230)
        .expect("winner releases exact lease");
    let failover = loser
        .acquire(loser_scope, 231, 270)
        .expect("losing replica acquires after explicit release");
    assert!(failover.fencing_token() > winner_grant.fencing_token());
    assert_ne!(
        failover.scope().holder_identity(),
        winner_scope.holder_identity()
    );
}

#[test]
fn exact_discrete_laplace_is_deterministic_and_context_bound() {
    fn sample(context: &[u8]) -> i128 {
        let mut hasher = blake3::Hasher::new_keyed(&[0x5A; 32]);
        hasher.update(DISCRETE_LAPLACE_NOISE_DOMAIN_V1);
        hasher.update(context);
        let center = u64::MAX / 2;
        i128::from(
            ExactNoiseSampler::new(hasher.finalize_xof())
                .apply_discrete_laplace(center, 4, 5, 1)
                .expect("exact sample"),
        ) - i128::from(center)
    }

    let sample_a = sample(b"aggregate-a/metric-a");
    assert_eq!(sample_a, sample(b"aggregate-a/metric-a"));
    assert_ne!(
        (sample_a, sample(b"aggregate-a/metric-b")),
        (
            sample(b"aggregate-b/metric-a"),
            sample(b"aggregate-b/metric-b")
        ),
        "independent contexts must not collapse to one repeated sample pair"
    );
}

#[test]
fn exact_discrete_laplace_normalizes_zero_before_sampling_sign() {
    let law = exact_discrete_laplace_law(1, 1, 1).expect("representable exact law");

    // q = 1/2 gives P(0) = (1-q)/(1+q) = 1/3, followed by a
    // conditional fair sign and P(|Z|=k | Z!=0) = (1-q)q^(k-1).
    // Sampling a sign after a geometric magnitude starting at zero would
    // instead assign P(0)=1-q=1/2 and is not this distribution.
    assert_eq!(law.continuation_numerator, 1);
    assert_eq!(law.continuation_denominator, 2);
    assert_eq!(law.zero_numerator, 1);
    assert_eq!(law.zero_denominator, 3);
    assert_ne!(
        (law.zero_numerator, law.zero_denominator,),
        (
            law.continuation_denominator - law.continuation_numerator,
            law.continuation_denominator,
        )
    );
}

#[test]
fn exact_discrete_laplace_has_symmetric_geometric_tail_structure() {
    let mut zero = 0_u64;
    let mut positive = 0_u64;
    let mut negative = 0_u64;
    let mut tail_one = 0_u64;
    let mut tail_two = 0_u64;
    let mut tail_three = 0_u64;
    let mut signed_sum = 0_i128;
    const SAMPLE_COUNT: u64 = 8_192;

    for sample_index in 0..SAMPLE_COUNT {
        let mut hasher = blake3::Hasher::new_keyed(&[0xA5; 32]);
        hasher.update(DISCRETE_LAPLACE_NOISE_DOMAIN_V1);
        hasher.update(&sample_index.to_le_bytes());
        let center = u64::MAX / 2;
        let sample = i128::from(
            ExactNoiseSampler::new(hasher.finalize_xof())
                .apply_discrete_laplace(center, 1, 1, 1)
                .expect("exact sample"),
        ) - i128::from(center);
        signed_sum += sample;
        match sample.cmp(&0) {
            std::cmp::Ordering::Less => negative += 1,
            std::cmp::Ordering::Equal => zero += 1,
            std::cmp::Ordering::Greater => positive += 1,
        }
        let magnitude = sample.unsigned_abs();
        tail_one += u64::from(magnitude >= 1);
        tail_two += u64::from(magnitude >= 2);
        tail_three += u64::from(magnitude >= 3);
    }

    assert_eq!(zero + positive + negative, SAMPLE_COUNT);
    assert!((2_000..=3_500).contains(&zero));
    assert!((2_000..=3_500).contains(&positive));
    assert!((2_000..=3_500).contains(&negative));
    assert!(positive.abs_diff(negative) < 500);
    assert!(tail_one > tail_two && tail_two > tail_three && tail_three > 0);
    assert!(signed_sum.unsigned_abs() < u128::from(SAMPLE_COUNT / 4));
}

#[test]
fn exact_discrete_laplace_folds_only_at_the_public_integer_boundary() {
    fn sample(sample_index: u64, value: u64) -> u64 {
        let mut hasher = blake3::Hasher::new_keyed(&[0x3C; 32]);
        hasher.update(DISCRETE_LAPLACE_NOISE_DOMAIN_V1);
        hasher.update(&sample_index.to_le_bytes());
        ExactNoiseSampler::new(hasher.finalize_xof())
            .apply_discrete_laplace(value, 1, 1, 1)
            .expect("exact sample")
    }

    let center = u64::MAX / 2;
    let positive_context = (0..1_024)
        .find(|index| sample(*index, center) > center)
        .expect("deterministic corpus contains positive noise");
    let negative_context = (0..1_024)
        .find(|index| sample(*index, center) < center)
        .expect("deterministic corpus contains negative noise");

    assert_eq!(sample(positive_context, u64::MAX), u64::MAX);
    assert_eq!(sample(negative_context, 0), 0);
    let law = exact_discrete_laplace_law(1, 1, 1).expect("representable exact law");
    assert!(
        law.continuation_numerator > 0 && law.continuation_numerator < law.continuation_denominator,
        "every finite latent tail length has nonzero probability"
    );
}

#[test]
fn privacy_release_noise_complexity_is_globally_bounded() {
    fn dimensioned_config(dimension: usize) -> PrivacyAggregateCycleConfig {
        let mut config = privacy_config();
        config.populations = (0..dimension)
            .map(|index| PrivacyAggregatePopulationV1 {
                label: format!("population-{index:03}"),
                digest: [u8::try_from(index + 1).expect("bounded test dimension"); 32],
            })
            .collect();
        config.metrics = (0..dimension)
            .map(|index| PrivacyAggregateMetricSchemaV1 {
                key: format!("metric-{index:03}"),
                unit: "count".to_string(),
            })
            .collect();
        config
    }

    dimensioned_config(32)
        .validate()
        .expect("bounded whole-release sampler workload");
    assert!(matches!(
        dimensioned_config(40).validate(),
        Err(PrivacyAggregateWorkerError::NoiseReleaseComplexityExceedsResourceLimit { .. })
    ));
}

#[test]
fn privacy_metrics_clip_each_subject_before_population_sum() {
    let mut first = privacy_event("event-a", 110);
    first.metrics[0].value = 9;
    let mut repeated_subject = privacy_event("event-b", 120);
    repeated_subject.subject_digest = first.subject_digest;
    repeated_subject.metrics[0].value = 8;
    let mut second_subject = privacy_event("event-c", 130);
    second_subject.metrics[0].value = 7;

    let metrics = clipped_population_metrics(
        &[first, repeated_subject, second_subject],
        &privacy_config().metrics,
        Some(10),
    )
    .expect("clip contributions");
    assert_eq!(
        metrics.get("moderation_actions"),
        Some(&("count".to_string(), 17))
    );
}

#[test]
fn dp_k_emits_fixed_bucket_when_distinct_subjects_are_below_threshold() {
    let first = privacy_event("event-a", 110);
    let mut replayed_subject = privacy_event("event-b", 120);
    replayed_subject.subject_digest = first.subject_digest;
    let aggregates = build_privacy_aggregates_from_source_events(
        100,
        200,
        &privacy_config(),
        Some(privacy_prf_input([0x5A; 32])),
        &[first, replayed_subject],
    )
    .expect("DP+k must publish a noised zero vector below k");
    assert_eq!(aggregates.len(), 1);
    assert_eq!(aggregates[0].population_label, "jurisdiction-a");
    assert_eq!(aggregates[0].metrics.len(), 1);
}

#[test]
fn dp_k_emits_the_same_fixed_bucket_schema_for_an_empty_cycle() {
    let config = privacy_config();
    let aggregates = build_privacy_aggregates_from_source_events(
        100,
        200,
        &config,
        Some(privacy_prf_input([0x5A; 32])),
        &[],
    )
    .expect("DP+k must publish every governed bucket for an empty cycle");

    assert_eq!(aggregates.len(), config.populations.len());
    assert_eq!(aggregates[0].population_label, "jurisdiction-a");
    assert_eq!(
        aggregates[0]
            .metrics
            .iter()
            .map(|metric| (metric.key.as_str(), metric.unit.as_str()))
            .collect::<Vec<_>>(),
        vec![("moderation_actions", "count")]
    );
}

#[test]
fn privacy_cycle_rejects_replay_overlap_and_metric_schema_differencing() {
    let event = privacy_event("event-a", 110);
    assert!(matches!(
        build_privacy_aggregates_from_source_events(
            100,
            200,
            &privacy_config(),
            Some(privacy_prf_input([0x5A; 32])),
            &[event.clone(), event.clone()],
        ),
        Err(PrivacyAggregateWorkerError::DuplicateSourceEvent)
    ));

    let mut overlap_config = privacy_config();
    overlap_config
        .populations
        .push(PrivacyAggregatePopulationV1 {
            label: "jurisdiction-b".to_string(),
            digest: [0xB0; 32],
        });
    let mut other_population = privacy_event("event-b", 120);
    other_population.subject_digest = event.subject_digest;
    other_population.population_label = "jurisdiction-b".to_string();
    other_population.population_digest = [0xB0; 32];
    assert!(matches!(
        build_privacy_aggregates_from_source_events(
            100,
            200,
            &overlap_config,
            Some({
                let request = PrivacyCyclePrfRequestV1::new(
                    overlap_config.query_id,
                    overlap_config.policy_digest,
                    privacy_population_inventory_digest(&overlap_config.populations),
                    privacy_metric_schema_digest(&overlap_config.metrics),
                    PrivacyAggregateCycleWindow {
                        cycle_start_unix: 100,
                        cycle_end_unix: 200,
                        due_at_unix: 200,
                    },
                )
                .expect("overlap config request");
                PrivacyCyclePrfInputV1::new(
                    request,
                    PrivacyCyclePrfOutputV1::new([0x5A; 32]).expect("valid overlap PRF output"),
                )
            }),
            &[event.clone(), other_population],
        ),
        Err(PrivacyAggregateWorkerError::SubjectPopulationOverlap)
    ));

    let mut mismatched_schema = privacy_event("event-b", 120);
    mismatched_schema
        .metrics
        .push(PrivacyAggregateSourceMetric {
            key: "proof_failures".to_string(),
            value: 1,
            unit: "count".to_string(),
        });
    assert!(matches!(
        build_privacy_aggregates_from_source_events(
            100,
            200,
            &privacy_config(),
            Some(privacy_prf_input([0x5A; 32])),
            &[event, mismatched_schema],
        ),
        Err(PrivacyAggregateWorkerError::MetricSchemaMismatch)
    ));
}

#[test]
fn privacy_cycle_bounds_source_events_before_grouping() {
    let events = (0..=PRIVACY_AGGREGATE_MAX_SOURCE_EVENTS_V1)
        .map(|index| privacy_event(&format!("event-{index:04}"), 110))
        .collect::<Vec<_>>();
    assert_eq!(
        build_privacy_aggregates_from_source_events(
            100,
            200,
            &privacy_config(),
            Some(privacy_prf_input([0x5A; 32])),
            &events,
        ),
        Err(PrivacyAggregateWorkerError::TooManySourceEvents {
            count: PRIVACY_AGGREGATE_MAX_SOURCE_EVENTS_V1 + 1,
            max: PRIVACY_AGGREGATE_MAX_SOURCE_EVENTS_V1,
        })
    );
}

#[test]
fn privacy_source_event_requires_subject_digest() {
    let mut event = privacy_event("event-a", 110);
    event.subject_digest = [0; 32];
    assert_eq!(
        event.validate(),
        Err(PrivacyAggregateWorkerError::MissingDigest {
            field: "subject_digest",
        })
    );
}

#[test]
fn privacy_source_event_enforces_text_and_metric_bounds() {
    let mut event = privacy_event("event-a", 110);
    event.event_id = "x".repeat(MODERATION_LEDGER_MAX_PUBLIC_TEXT_BYTES_V1 + 1);
    assert_eq!(
        event.validate(),
        Err(PrivacyAggregateWorkerError::TextTooLong {
            field: "event_id",
            max: MODERATION_LEDGER_MAX_PUBLIC_TEXT_BYTES_V1,
        })
    );

    let mut event = privacy_event("event-a", 110);
    event.metrics = (0..=MODERATION_PRIVACY_MAX_METRICS_V1)
        .map(|index| PrivacyAggregateSourceMetric {
            key: format!("metric-{index:04}"),
            value: 1,
            unit: "count".to_string(),
        })
        .collect();
    assert_eq!(
        event.validate(),
        Err(PrivacyAggregateWorkerError::TooManySourceMetrics {
            count: MODERATION_PRIVACY_MAX_METRICS_V1 + 1,
            max: MODERATION_PRIVACY_MAX_METRICS_V1,
        })
    );
}

#[test]
fn privacy_metric_overflow_fails_closed() {
    let mut config = privacy_config();
    config.privacy = ModerationPrivacyParametersV1 {
        version: iroha_data_model::sorafs::transparency::MODERATION_PRIVACY_PARAMETERS_VERSION_V1,
        mode: ModerationPrivacyModeV1::Suppression,
        epsilon_numerator: None,
        epsilon_denominator: None,
        delta_ppb: None,
        per_subject_metric_cap: None,
        suppression_threshold: Some(1),
    };
    let mut first = privacy_event("event-a", 110);
    first.metrics[0].value = u64::MAX;
    let mut second = privacy_event("event-b", 120);
    second.metrics[0].value = u64::MAX;

    assert_eq!(
        build_privacy_aggregates_from_source_events(100, 200, &config, None, &[first, second],),
        Err(PrivacyAggregateWorkerError::MetricArithmeticOverflow)
    );
}

#[test]
fn privacy_noise_uses_joint_metric_vector_sensitivity() {
    let mut config = privacy_config();
    config.privacy.epsilon_numerator = Some(1);
    config.privacy.epsilon_denominator = Some(300);
    config.privacy.per_subject_metric_cap = Some(10);
    config.metrics.insert(
        0,
        PrivacyAggregateMetricSchemaV1 {
            key: "appeals".to_string(),
            unit: "count".to_string(),
        },
    );
    let mut first = privacy_event("event-a", 110);
    first.metrics.insert(
        0,
        PrivacyAggregateSourceMetric {
            key: "appeals".to_string(),
            value: 1,
            unit: "count".to_string(),
        },
    );
    let mut second = privacy_event("event-b", 120);
    second.metrics.insert(
        0,
        PrivacyAggregateSourceMetric {
            key: "appeals".to_string(),
            value: 1,
            unit: "count".to_string(),
        },
    );

    assert_eq!(
        build_privacy_aggregates_from_source_events(
            100,
            200,
            &config,
            Some(privacy_prf_input([0x5A; 32])),
            &[first, second],
        ),
        Err(
            PrivacyAggregateWorkerError::NoiseParametersExceedResourceLimit {
                epsilon_numerator: 1,
                epsilon_denominator: 300,
                sensitivity: 40,
            }
        )
    );
}

#[test]
fn privacy_noise_clamps_wide_internal_sums_before_integer_post_processing() {
    let config = privacy_config();
    let sensitivity = privacy_vector_sensitivity(&config).expect("valid sensitivity");
    let private_source_digest = [0x44; 32];
    let at_u64_max = apply_metric_noise(
        u128::from(u64::MAX),
        &config,
        Some(&privacy_prf_input([0x5A; 32])),
        sensitivity,
        "aggregate-a",
        "moderation_actions",
        &private_source_digest,
    )
    .expect("noise at the public integer bound");
    let above_u64_max = apply_metric_noise(
        u128::MAX,
        &config,
        Some(&privacy_prf_input([0x5A; 32])),
        sensitivity,
        "aggregate-a",
        "moderation_actions",
        &private_source_digest,
    )
    .expect("wide sum is deterministically clamped");

    assert_eq!(above_u64_max, at_u64_max);
}

fn privacy_budget_policy() -> PrivacyCompositionBudgetPolicyV1 {
    PrivacyCompositionBudgetPolicyV1 {
        budget_id: [0xD0; 32],
        epsilon_limit_numerator: 1,
        epsilon_limit_denominator: 1,
        max_publications: 4,
    }
}

#[test]
fn privacy_composition_budget_is_durable_hash_chained_and_fail_closed() {
    let mut ledger = PrivacyCompositionBudgetLedgerV1::default();
    let first = ledger
        .charge(privacy_budget_policy(), [0x01; 16], 200, 1, 2)
        .expect("first budget charge");
    let second = ledger
        .charge(privacy_budget_policy(), [0x02; 16], 201, 1, 2)
        .expect("second budget charge");
    assert_eq!(first.sequence, 1);
    assert_eq!(second.sequence, 2);
    assert_eq!(second.previous_charge_digest, Some(first.charge_digest));
    assert_eq!(
        (
            second.cumulative_epsilon_numerator,
            second.cumulative_epsilon_denominator
        ),
        (1, 1)
    );
    ledger.validate().expect("ledger validates");

    let encoded = norito::to_bytes(&ledger).expect("budget ledger encodes");
    let decoded: PrivacyCompositionBudgetLedgerV1 =
        norito::decode_from_bytes(&encoded).expect("budget ledger decodes");
    assert_eq!(decoded, ledger);
    decoded.validate().expect("restored ledger validates");

    let before = ledger.clone();
    assert_eq!(
        ledger.charge(privacy_budget_policy(), [0x03; 16], 202, 1, 2),
        Err(PrivacyCompositionBudgetError::BudgetExhausted)
    );
    assert_eq!(ledger, before, "failed charges must be atomic");
}

#[test]
fn privacy_composition_budget_rejects_replay_conflict_and_tampering() {
    let mut ledger = PrivacyCompositionBudgetLedgerV1::default();
    ledger
        .charge(privacy_budget_policy(), [0x01; 16], 200, 1, 4)
        .expect("budget charge");
    let before = ledger.clone();
    assert_eq!(
        ledger.charge(privacy_budget_policy(), [0x01; 16], 201, 1, 4),
        Err(PrivacyCompositionBudgetError::DuplicateCycle)
    );
    assert_eq!(ledger, before);

    let mut conflicting_policy = privacy_budget_policy();
    conflicting_policy.max_publications = 3;
    assert_eq!(
        ledger.charge(conflicting_policy, [0x02; 16], 201, 1, 4),
        Err(PrivacyCompositionBudgetError::PolicyConflict)
    );
    assert_eq!(ledger, before);

    let mut tampered = ledger.clone();
    tampered.chains[0].charges[0].cumulative_epsilon_numerator = 2;
    assert_eq!(
        tampered.validate(),
        Err(PrivacyCompositionBudgetError::InvalidChargeChain)
    );
    let mut tampered = ledger;
    tampered.chains[0].charges[0].charge_digest[0] ^= 1;
    assert_eq!(
        tampered.validate(),
        Err(PrivacyCompositionBudgetError::InvalidChargeChain)
    );

    let mut truncated = norito::to_bytes(&before).expect("encode valid privacy budget checkpoint");
    truncated.pop();
    assert!(
        norito::decode_from_bytes::<PrivacyCompositionBudgetLedgerV1>(&truncated).is_err(),
        "truncated privacy budget checkpoint must fail closed"
    );
}

fn privacy_release_record(
    cycle_start_unix: u64,
    cycle_end_unix: u64,
    seed: u8,
    previous_publication_block_hash: Option<[u8; 32]>,
) -> PrivacyReleaseRecordV1 {
    let config = privacy_config();
    let request = PrivacyCyclePrfRequestV1::new(
        config.query_id,
        config.policy_digest,
        privacy_population_inventory_digest(&config.populations),
        privacy_metric_schema_digest(&config.metrics),
        PrivacyAggregateCycleWindow {
            cycle_start_unix,
            cycle_end_unix,
            due_at_unix: cycle_end_unix,
        },
    )
    .expect("release PRF request");
    PrivacyReleaseRecordV1 {
        sequence: 0,
        release_id: privacy_aggregate_cycle_id(config.query_id, cycle_start_unix, cycle_end_unix),
        query_id: config.query_id,
        first_cycle_start_unix: config.first_cycle_start_unix,
        cycle_seconds: config.cycle_seconds,
        publish_delay_seconds: 0,
        cycle_start_unix,
        cycle_end_unix,
        due_at_unix: cycle_end_unix,
        private_source_digest: [seed; 32],
        policy_digest: config.policy_digest,
        population_inventory_digest: privacy_population_inventory_digest(&config.populations),
        metric_schema_digest: privacy_metric_schema_digest(&config.metrics),
        privacy: config.privacy,
        prf_request_binding: Some(request.binding_digest()),
        prf_commitment: Some([seed.wrapping_add(2); 32]),
        budget_charge_digest: Some([seed.wrapping_add(3); 32]),
        publication_payload_digest: Some([seed.wrapping_add(4); 32]),
        published_aggregate_inventory_digest: Some([seed.wrapping_add(6); 32]),
        previous_publication_block_hash,
        publication_block_hash: Some([seed.wrapping_add(5); 32]),
        status: PrivacyReleaseStatusV1::Published,
        previous_record_digest: None,
        record_digest: [0; 32],
    }
}

#[test]
fn privacy_release_ledger_is_append_only_hash_chained_and_redacts_private_input() {
    let mut ledger = PrivacyReleaseLedgerV1::default();
    let first = ledger
        .append(privacy_release_record(100, 200, 0x41, None))
        .expect("append first release");
    let second = ledger
        .append(privacy_release_record(
            200,
            300,
            0x51,
            first.publication_block_hash,
        ))
        .expect("append second release");

    assert_eq!(first.sequence, 1);
    assert_eq!(second.sequence, 2);
    assert_eq!(second.previous_record_digest, Some(first.record_digest));
    assert_eq!(ledger.head([0xB0; 32]).expect("release head").sequence(), 2);
    ledger.validate().expect("release ledger validates");
    let restored: PrivacyReleaseLedgerV1 =
        norito::decode_from_bytes(&norito::to_bytes(&ledger).expect("encode release ledger"))
            .expect("decode release ledger");
    assert_eq!(restored, ledger);
    assert!(!format!("{:?}", ledger.records[0]).contains(&hex::encode([0x41; 32])));

    let mut delay_ledger = PrivacyReleaseLedgerV1::default();
    let delay_first = delay_ledger
        .append(privacy_release_record(100, 200, 0x41, None))
        .expect("append first delay-lineage release");
    let mut changed_delay =
        privacy_release_record(200, 300, 0x61, delay_first.publication_block_hash);
    changed_delay.publish_delay_seconds = 10;
    changed_delay.due_at_unix = 310;
    assert_eq!(
        delay_ledger
            .append(changed_delay)
            .expect_err("publish delay is immutable for a query lineage"),
        PrivacyReleaseLedgerErrorV1::InvalidRecord
    );

    let mut tampered = ledger;
    tampered.records[0].private_source_digest[0] ^= 1;
    assert_eq!(
        tampered.validate(),
        Err(PrivacyReleaseLedgerErrorV1::InvalidRecord)
    );
}

#[test]
fn privacy_cycle_prf_request_binds_policy_and_exact_window() {
    let config = privacy_config();
    let population_inventory_digest = privacy_population_inventory_digest(&config.populations);
    let metric_schema_digest = privacy_metric_schema_digest(&config.metrics);
    let window = PrivacyAggregateCycleWindow {
        cycle_start_unix: 100,
        cycle_end_unix: 200,
        due_at_unix: 210,
    };
    let request = PrivacyCyclePrfRequestV1::new(
        config.query_id,
        [0xC0; 32],
        population_inventory_digest,
        metric_schema_digest,
        window,
    )
    .expect("canonical PRF request");

    assert_eq!(request.version(), PRIVACY_CYCLE_PRF_REQUEST_VERSION_V1);
    assert_eq!(request.query_id(), config.query_id);
    assert_eq!(request.policy_digest(), [0xC0; 32]);
    assert_eq!(
        request.cycle_id(),
        privacy_aggregate_cycle_id(config.query_id, 100, 200)
    );
    assert_eq!(request.cycle_start_unix(), 100);
    assert_eq!(request.cycle_end_unix(), 200);

    let other_policy = PrivacyCyclePrfRequestV1::new(
        config.query_id,
        [0xC1; 32],
        population_inventory_digest,
        metric_schema_digest,
        window,
    )
    .expect("other policy request");
    let other_window = PrivacyCyclePrfRequestV1::new(
        config.query_id,
        [0xC0; 32],
        population_inventory_digest,
        metric_schema_digest,
        PrivacyAggregateCycleWindow {
            cycle_start_unix: 200,
            cycle_end_unix: 300,
            due_at_unix: 310,
        },
    )
    .expect("other window request");
    assert_ne!(request.binding_digest(), other_policy.binding_digest());
    assert_eq!(request.cycle_id(), other_policy.cycle_id());
    assert_ne!(request.cycle_id(), other_window.cycle_id());
    assert_ne!(request.binding_digest(), other_window.binding_digest());
    let changed_due = PrivacyCyclePrfRequestV1::new(
        config.query_id,
        [0xC0; 32],
        population_inventory_digest,
        metric_schema_digest,
        PrivacyAggregateCycleWindow {
            due_at_unix: 999,
            ..window
        },
    )
    .expect("changed operational due time");
    assert_eq!(request, changed_due);
    assert_eq!(
        PrivacyCyclePrfRequestV1::new(
            [0; 32],
            [0xC0; 32],
            population_inventory_digest,
            metric_schema_digest,
            window,
        ),
        Err(PrivacyCyclePrfRequestErrorV1::MissingQueryId)
    );
}

#[test]
fn privacy_aggregate_publishes_commitment_not_runtime_noise_material() {
    let events = vec![privacy_event("event-a", 110), privacy_event("event-b", 120)];
    let config = privacy_config();

    let first = build_privacy_aggregates_from_source_events(
        100,
        200,
        &config,
        Some(privacy_prf_input([0x5A; 32])),
        &events,
    )
    .expect("build aggregate");
    let second = build_privacy_aggregates_from_source_events(
        100,
        200,
        &config,
        Some(privacy_prf_input([0x5A; 32])),
        &events,
    )
    .expect("rebuild aggregate");

    assert_eq!(first, second);
    assert_eq!(first.len(), 1);
    let aggregate = &first[0];
    let expected_commitment = privacy_prf_input([0x5A; 32]).commitment();
    assert_eq!(
        aggregate.noise_source,
        ModerationPrivacyNoiseSourceV1::ThresholdPrf(expected_commitment)
    );
    assert!(
        aggregate
            .metadata
            .iter()
            .all(|item| item.value != hex::encode([0x5A; 32]))
    );
    let encoded = norito::to_bytes(aggregate).expect("encode aggregate");
    assert!(
        !encoded
            .windows(32)
            .any(|window| window == [0x5A; 32].as_slice()),
        "runtime threshold-PRF output must not enter the public aggregate"
    );

    let changed = build_privacy_aggregates_from_source_events(
        100,
        200,
        &privacy_config(),
        Some(privacy_prf_input([0x5B; 32])),
        &events,
    )
    .expect("build with changed runtime output");
    assert_ne!(
        changed[0].noise_source, aggregate.noise_source,
        "the opaque public commitment must bind the runtime PRF output"
    );
}

#[test]
fn privacy_cycle_rejects_wrong_prf_binding_and_commitment_without_logging_output() {
    let events = vec![privacy_event("event-a", 110), privacy_event("event-b", 120)];
    let config = privacy_config();
    let wrong_request = PrivacyCyclePrfRequestV1::new(
        config.query_id,
        [0xC1; 32],
        privacy_population_inventory_digest(&config.populations),
        privacy_metric_schema_digest(&config.metrics),
        PrivacyAggregateCycleWindow {
            cycle_start_unix: 100,
            cycle_end_unix: 200,
            due_at_unix: 200,
        },
    )
    .expect("canonical wrong-policy request");
    let wrong_binding = PrivacyCyclePrfInputV1::new(
        wrong_request,
        PrivacyCyclePrfOutputV1::new([0x5A; 32]).expect("valid provider output"),
    );
    assert_eq!(
        build_privacy_aggregates_from_source_events(
            100,
            200,
            &privacy_config(),
            Some(wrong_binding),
            &events,
        ),
        Err(PrivacyAggregateWorkerError::CyclePrfBindingMismatch)
    );

    let mut wrong_commitment = privacy_prf_input([0x5A; 32]);
    wrong_commitment.commitment.commitment[0] ^= 1;
    assert_eq!(
        build_privacy_aggregates_from_source_events(
            100,
            200,
            &privacy_config(),
            Some(wrong_commitment),
            &events,
        ),
        Err(PrivacyAggregateWorkerError::CyclePrfCommitmentMismatch)
    );

    let input = privacy_prf_input([0x5A; 32]);
    let debug = format!("{input:?}");
    assert!(debug.contains("output: \"<redacted>\""));
    assert!(
        !debug.contains(&format!("{:?}", [0x5A; 32])),
        "runtime threshold-PRF output must not enter Debug/log output"
    );
}

#[test]
fn privacy_aggregate_is_byte_identical_across_input_orderings() {
    let events = vec![
        privacy_event("event-a", 110),
        privacy_event("event-b", 120),
        privacy_event("event-c", 130),
    ];
    let mut reversed = events.clone();
    reversed.reverse();
    let first = build_privacy_aggregates_from_source_events(
        100,
        200,
        &privacy_config(),
        Some(privacy_prf_input([0x5A; 32])),
        &events,
    )
    .expect("build first replica output");
    let second = build_privacy_aggregates_from_source_events(
        100,
        200,
        &privacy_config(),
        Some(privacy_prf_input([0x5A; 32])),
        &reversed,
    )
    .expect("build second replica output");

    assert_eq!(first, second);
    assert_eq!(
        norito::to_bytes(&first).expect("encode first replica output"),
        norito::to_bytes(&second).expect("encode second replica output")
    );
}

#[test]
fn suppression_only_release_has_no_randomness_commitment() {
    let mut config = privacy_config();
    config.privacy = ModerationPrivacyParametersV1 {
        version: iroha_data_model::sorafs::transparency::MODERATION_PRIVACY_PARAMETERS_VERSION_V1,
        mode: ModerationPrivacyModeV1::Suppression,
        epsilon_numerator: None,
        epsilon_denominator: None,
        delta_ppb: None,
        per_subject_metric_cap: None,
        suppression_threshold: Some(2),
    };
    let aggregates = build_privacy_aggregates_from_source_events(
        100,
        200,
        &config,
        None,
        &[privacy_event("event-a", 110), privacy_event("event-b", 120)],
    )
    .expect("build suppression-only aggregate");
    assert_eq!(aggregates.len(), 1);
    assert_eq!(
        aggregates[0].noise_source,
        ModerationPrivacyNoiseSourceV1::SuppressionOnly
    );
}

#[test]
fn privacy_aggregate_rejects_sampler_resource_exhaustion_policy() {
    let mut config = privacy_config();
    config.privacy.epsilon_numerator = Some(1);
    config.privacy.epsilon_denominator = Some(10_000);

    let error = build_privacy_aggregates_from_source_events(
        100,
        200,
        &config,
        Some(privacy_prf_input([0x5A; 32])),
        &[privacy_event("event-a", 110), privacy_event("event-b", 120)],
    )
    .expect_err("unbounded expected sampler work must fail");

    assert_eq!(
        error,
        PrivacyAggregateWorkerError::NoiseParametersExceedResourceLimit {
            epsilon_numerator: 1,
            epsilon_denominator: 10_000,
            sensitivity: 2,
        }
    );
}

#[test]
fn privacy_aggregate_rejects_caller_supplied_randomness_commitment() {
    let mut config = privacy_config();
    config.metadata = vec![ModerationLedgerMetadataV1 {
        key: MODERATION_PRIVACY_RANDOMNESS_COMMITMENT_METADATA_KEY_V1.to_string(),
        value: hex::encode([0x11; 32]),
    }];

    let error = config
        .validate()
        .expect_err("worker-owned commitment key must be reserved");
    assert_eq!(
        error,
        PrivacyAggregateWorkerError::ReservedMetadataKey {
            key: MODERATION_PRIVACY_RANDOMNESS_COMMITMENT_METADATA_KEY_V1,
        }
    );

    let mut missing_policy = privacy_config();
    missing_policy.policy_digest = [0; 32];
    assert_eq!(
        missing_policy.validate(),
        Err(PrivacyAggregateWorkerError::MissingDigest {
            field: "policy_digest",
        })
    );
}

#[test]
fn concrete_source_entry_adapters_derive_valid_entries() {
    let gar_receipt = gar_receipt_fixture(GarEnforcementActionV1::LegalHold);
    let gar_entry = gar_enforcement_receipt_source_entry(&gar_receipt).expect("gar source entry");
    assert_eq!(gar_entry.kind, ModerationLedgerEntryKindV1::LegalHold);
    assert_eq!(gar_entry.event_id, "gar:6761722d726563656970742d30303031");
    assert_eq!(gar_entry.occurred_at_unix, 1_800_000_010);
    assert_eq!(gar_entry.policy_digest, Some([0xAB; 32]));
    assert_eq!(
        gar_entry.payload_digest,
        *blake3::hash(&norito::to_bytes(&gar_receipt).expect("encode gar")).as_bytes()
    );
    gar_entry.validate().expect("gar entry validates");

    let moderation_event = moderation_governance_event_fixture();
    let moderation_entry = moderation_ballot_governance_event_source_entry(&moderation_event)
        .expect("moderation source entry");
    assert_eq!(
        moderation_entry.kind,
        ModerationLedgerEntryKindV1::ModerationAction
    );
    assert_eq!(moderation_entry.occurred_at_unix, 1_800_000_030);
    assert!(
        moderation_entry
            .metadata
            .iter()
            .any(|item| item.key == "winning_choice" && item.value == "overturn")
    );
    moderation_entry
        .validate()
        .expect("moderation entry validates");

    let report = appeal_finance_report_fixture();
    let report_entry =
        appeal_finance_report_source_entry(&report).expect("appeal report source entry");
    assert_eq!(
        report_entry.kind,
        ModerationLedgerEntryKindV1::AppealOutcome
    );
    assert_eq!(report_entry.policy_digest, Some([0xA7; 32]));
    assert_eq!(report_entry.subject, "case-42");
    report_entry
        .validate()
        .expect("appeal report entry validates");

    let receipt = appeal_finance_settlement_receipt_fixture();
    let receipt_entry = appeal_finance_settlement_receipt_source_entry(&receipt)
        .expect("appeal settlement source entry");
    assert_eq!(
        receipt_entry.kind,
        ModerationLedgerEntryKindV1::AppealOutcome
    );
    assert_eq!(receipt_entry.policy_digest, Some([0x44; 32]));
    assert_eq!(receipt_entry.subject, "case-42:drawdown_non_refund");
    assert_eq!(
        receipt_entry.event_id,
        format!(
            "appeal-finance-settlement:{}:{}:{}",
            hex::encode(receipt.receipt_id),
            receipt.finalized_block_height,
            hex::encode(receipt.finalized_block_hash)
        )
    );
    assert!(receipt_entry.metadata.iter().any(|item| {
        item.key == "appeal_finance_policy_digest_hex"
            && item.value == hex::encode(receipt.appeal_finance_policy_digest)
    }));
    assert!(receipt_entry.metadata.iter().any(|item| {
        item.key == "finalized_block_height"
            && item.value == receipt.finalized_block_height.to_string()
    }));
    assert!(receipt_entry.metadata.iter().any(|item| {
        item.key == "finalized_block_hash_hex"
            && item.value == hex::encode(receipt.finalized_block_hash)
    }));
    receipt_entry
        .validate()
        .expect("appeal settlement entry validates");

    let mut tampered_receipt = receipt.clone();
    tampered_receipt.appeal_finance_policy_digest[0] ^= 0x01;
    let tampered_entry = appeal_finance_settlement_receipt_source_entry(&tampered_receipt)
        .expect("non-zero tampered policy digest remains structurally valid");
    assert_ne!(tampered_entry.policy_digest, receipt_entry.policy_digest);
    assert_ne!(tampered_entry.payload_digest, receipt_entry.payload_digest);
    assert_ne!(tampered_entry.summary_digest, receipt_entry.summary_digest);

    let mut changed_height_receipt = receipt.clone();
    changed_height_receipt.finalized_block_height += 1;
    let changed_height_entry =
        appeal_finance_settlement_receipt_source_entry(&changed_height_receipt)
            .expect("changed finalized height remains structurally valid");
    assert_ne!(changed_height_entry.event_id, receipt_entry.event_id);
    assert_ne!(
        changed_height_entry.payload_digest,
        receipt_entry.payload_digest
    );
    assert_ne!(
        changed_height_entry.summary_digest,
        receipt_entry.summary_digest
    );

    let mut changed_hash_receipt = receipt;
    changed_hash_receipt.finalized_block_hash[0] ^= 0x01;
    let changed_hash_entry = appeal_finance_settlement_receipt_source_entry(&changed_hash_receipt)
        .expect("changed finalized hash remains structurally valid");
    assert_ne!(changed_hash_entry.event_id, receipt_entry.event_id);
    assert_ne!(
        changed_hash_entry.payload_digest,
        receipt_entry.payload_digest
    );
    assert_ne!(
        changed_hash_entry.summary_digest,
        receipt_entry.summary_digest
    );
}
