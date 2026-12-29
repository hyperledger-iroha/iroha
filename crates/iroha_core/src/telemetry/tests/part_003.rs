#[test]
fn nexus_lane_metrics_reset_when_disabled() {
    let (metrics, telemetry) = test_state_telemetry(true);

    metrics
        .nexus_lane_block_height
        .with_label_values(&["0", "global"])
        .set(5);
    metrics
        .nexus_scheduler_lane_teu_capacity
        .with_label_values(&["0"])
        .set(10);
    metrics
        .nexus_public_lane_validator_total
        .with_label_values(&["0", "active"])
        .set(2);

    telemetry.set_nexus_enabled(false);

    assert_eq!(metrics.nexus_lane_configured_total.get(), 0);
    let lane_block_height = metrics.nexus_lane_block_height.collect();
    assert!(
        lane_block_height
            .iter()
            .all(|family| family.get_metric().is_empty()),
        "lane block height metrics should reset when Nexus is disabled"
    );
    let lane_teu_capacity = metrics.nexus_scheduler_lane_teu_capacity.collect();
    assert!(
        lane_teu_capacity
            .iter()
            .all(|family| family.get_metric().is_empty()),
        "scheduler lane metrics should reset when Nexus is disabled"
    );
    let public_lane_validators = metrics.nexus_public_lane_validator_total.collect();
    assert!(
        public_lane_validators
            .iter()
            .all(|family| family.get_metric().is_empty()),
        "public-lane validator metrics should reset when Nexus is disabled"
    );
    assert!(
        telemetry
            .lane_metadata
            .read()
            .expect("lane metadata lock")
            .is_empty()
    );
    assert!(
        telemetry
            .dataspace_metadata
            .read()
            .expect("dataspace metadata lock")
            .is_empty()
    );
    assert!(
        telemetry
            .metrics
            .nexus_lane_governance_sealed_aliases
            .read()
            .expect("lane alias cache lock")
            .is_empty()
    );
    assert!(
        telemetry
            .metrics
            .nexus_scheduler_lane_teu_status
            .read()
            .expect("lane TEU status cache lock")
            .is_empty()
    );
}

#[test]
fn settlement_event_counters_track_outcomes() {
    let (metrics, telemetry) = test_state_telemetry(true);
    telemetry.note_settlement_success("dvp");
    assert_eq!(
        metrics
            .settlement_events_total
            .with_label_values(&["dvp", "success", "-"])
            .get(),
        1
    );
    telemetry.note_settlement_failure("pvp", "insufficient_funds");
    assert_eq!(
        metrics
            .settlement_events_total
            .with_label_values(&["pvp", "failure", "insufficient_funds"])
            .get(),
        1
    );
    telemetry.disable();
    telemetry.note_settlement_success("dvp");
    telemetry.note_settlement_failure("pvp", "insufficient_funds");
    assert_eq!(
        metrics
            .settlement_events_total
            .with_label_values(&["dvp", "success", "-"])
            .get(),
        1,
        "disabled telemetry must not record additional successes"
    );
    assert_eq!(
        metrics
            .settlement_events_total
            .with_label_values(&["pvp", "failure", "insufficient_funds"])
            .get(),
        1,
        "disabled telemetry must not record additional failures"
    );
}

#[test]
fn settlement_finality_updates_metrics_and_status() {
    crate::sumeragi::status::settlement_status_reset_for_tests();
    let (metrics, telemetry) = test_state_telemetry(true);
    let dvp_id: SettlementId = "trade-1".parse().expect("settlement id");
    let dvp_plan = SettlementPlan::new(
        SettlementExecutionOrder::DeliveryThenPayment,
        SettlementAtomicity::CommitFirstLeg,
    );
    telemetry.record_dvp_finality(
        &dvp_id,
        dvp_plan,
        SettlementOutcomeKind::Success,
        None,
        true,
        false,
    );
    assert_eq!(
        metrics
            .settlement_finality_events_total
            .with_label_values(&["dvp", "success", "delivery_only"])
            .get(),
        1
    );

    let pvp_id: SettlementId = "fx-1".parse().expect("settlement id");
    let pvp_plan = SettlementPlan::new(
        SettlementExecutionOrder::DeliveryThenPayment,
        SettlementAtomicity::CommitFirstLeg,
    );
    telemetry.record_pvp_finality(
        &pvp_id,
        pvp_plan,
        SettlementOutcomeKind::Failure,
        Some("insufficient_funds"),
        true,
        false,
        Some(42),
    );
    assert_eq!(
        metrics
            .settlement_finality_events_total
            .with_label_values(&["pvp", "failure", "primary_only"])
            .get(),
        1
    );
    assert_eq!(
        metrics
            .settlement_fx_window_ms
            .with_label_values(&["pvp", "delivery_then_payment", "commit_first_leg"])
            .get_sample_count(),
        1
    );

    let snapshot = crate::sumeragi::status::settlement_snapshot();
    assert_eq!(snapshot.dvp.success_total, 1);
    let dvp_event = snapshot.dvp.last_event.expect("dvp last event");
    assert_eq!(dvp_event.final_state_label, "delivery_only");
    assert_eq!(dvp_event.outcome, SettlementOutcomeKind::Success);
    assert!(dvp_event.delivery_committed);
    assert!(!dvp_event.payment_committed);

    assert_eq!(snapshot.pvp.failure_total, 1);
    let pvp_event = snapshot.pvp.last_event.expect("pvp last event");
    assert_eq!(pvp_event.final_state_label, "primary_only");
    assert_eq!(pvp_event.outcome, SettlementOutcomeKind::Failure);
    assert!(pvp_event.primary_committed);
    assert!(!pvp_event.counter_committed);
    assert_eq!(pvp_event.fx_window_ms, Some(42));
    assert_eq!(
        pvp_event.failure_reason.as_deref(),
        Some("insufficient_funds")
    );
}

#[test]
#[cfg(feature = "telemetry")]
fn lane_settlement_backlog_updates_metrics() {
    let (metrics, telemetry) = test_state_telemetry(true);
    let lane_catalog = LaneCatalog::new(
        nonzero!(1_u32),
        vec![LaneConfig {
            id: LaneId::new(0),
            dataspace_id: DataSpaceId::new(5),
            alias: "exec".to_string(),
            visibility: LaneVisibility::Public,
            storage: LaneStorageProfile::FullReplica,
            ..LaneConfig::default()
        }],
    )
    .expect("lane catalog");
    telemetry.set_nexus_catalogs(&lane_catalog, &DataSpaceCatalog::default());
    telemetry.record_lane_settlement_snapshot_metrics(
        LaneId::new(0),
        DataSpaceId::new(5),
        1_500_000,
        0,
        0,
        None,
        None,
    );
    let lane_label = LaneId::new(0).as_u32().to_string();
    let dataspace_label = DataSpaceId::new(5).as_u64().to_string();
    let backlog = metrics
        .nexus_lane_settlement_backlog_xor
        .with_label_values(&[lane_label.as_str(), dataspace_label.as_str()])
        .get();
    assert!(
        (backlog - 1_500_000.0).abs() < f64::EPSILON,
        "expected backlog gauge to track XOR micro value"
    );
    let guard = metrics
        .nexus_scheduler_lane_teu_status
        .read()
        .expect("lane TEU cache");
    let snapshot = guard
        .get(&LaneId::new(0).as_u32())
        .expect("lane snapshot missing");
    assert_eq!(snapshot.settlement_backlog_xor_micro, 1_500_000);
}

#[test]
#[cfg(feature = "telemetry")]
fn public_lane_metrics_track_validator_and_amounts() {
    let (metrics, telemetry) = test_state_telemetry(true);
    let lane = LaneId::new(5);

    telemetry.record_public_lane_validator_status(
        lane,
        None,
        &PublicLaneValidatorStatus::PendingActivation(0),
    );
    assert_eq!(
        metrics
            .nexus_public_lane_validator_total
            .with_label_values(&["5", "pending"])
            .get(),
        1
    );
    telemetry.record_public_lane_validator_status(
        lane,
        Some(&PublicLaneValidatorStatus::PendingActivation(0)),
        &PublicLaneValidatorStatus::Active,
    );
    assert_eq!(
        metrics
            .nexus_public_lane_validator_total
            .with_label_values(&["5", "pending"])
            .get(),
        0
    );
    assert_eq!(
        metrics
            .nexus_public_lane_validator_total
            .with_label_values(&["5", "active"])
            .get(),
        1
    );

    telemetry.increase_public_lane_bonded(lane, &Quantity::from(1_000_u32));
    telemetry.decrease_public_lane_bonded(lane, &Quantity::from(250_u32));
    let bonded = metrics
        .nexus_public_lane_stake_bonded
        .with_label_values(&["5"])
        .get();
    assert!(
        (bonded - 750.0).abs() < f64::EPSILON,
        "bonded stake gauge should track deltas"
    );

    telemetry.increase_public_lane_pending_unbond(lane, &Quantity::from(400_u32));
    telemetry.decrease_public_lane_pending_unbond(lane, &Quantity::from(150_u32));
    let pending = metrics
        .nexus_public_lane_unbond_pending
        .with_label_values(&["5"])
        .get();
    assert!(
        (pending - 250.0).abs() < f64::EPSILON,
        "pending unbond gauge should track deltas"
    );

    telemetry.record_public_lane_reward(lane, &Quantity::from(100_u32));
    telemetry.record_public_lane_reward(lane, &Quantity::from(50_u32));
    let rewards = metrics
        .nexus_public_lane_reward_total
        .with_label_values(&["5"])
        .get();
    assert!(
        (rewards - 150.0).abs() < f64::EPSILON,
        "reward gauge should accumulate"
    );

    telemetry.record_public_lane_slash(lane);
    assert_eq!(
        metrics
            .nexus_public_lane_slash_total
            .with_label_values(&["5"])
            .get(),
        1
    );
}

#[test]
fn torii_request_scheme_metrics_capture_latency_and_failures() {
    let (metrics, telemetry) = test_telemetry(true);

    telemetry.observe_torii_request_by_scheme(
        "norito_rpc",
        StatusCode::OK,
        Duration::from_millis(25),
    );
    assert_eq!(
        metrics
            .torii_request_duration_seconds
            .with_label_values(&["norito_rpc"])
            .get_sample_count(),
        1,
        "latency histogram should capture successful request"
    );
    assert_eq!(
        metrics
            .torii_request_failures_total
            .with_label_values(&["norito_rpc", "500"])
            .get(),
        0,
        "successes should not increment failure counters"
    );

    telemetry.observe_torii_request_by_scheme(
        "norito_rpc",
        StatusCode::INTERNAL_SERVER_ERROR,
        Duration::from_millis(10),
    );
    assert_eq!(
        metrics
            .torii_request_duration_seconds
            .with_label_values(&["norito_rpc"])
            .get_sample_count(),
        2,
        "latency histogram should record every observation"
    );
    assert_eq!(
        metrics
            .torii_request_failures_total
            .with_label_values(&["norito_rpc", "500"])
            .get(),
        1,
        "5xx responses must increment failure counters"
    );
}

#[test]
fn torii_explorer_metrics_are_recorded_via_telemetry_wrapper() {
    let (metrics, telemetry) = test_telemetry(true);

    telemetry.record_torii_explorer_request(
        "/v1/explorer/transactions",
        "ok",
        Duration::from_millis(25),
    );

    assert_eq!(
        metrics
            .torii_explorer_requests_total
            .with_label_values(&["/v1/explorer/transactions", "ok"])
            .get(),
        1,
        "explorer request counter should increment for each wrapper call"
    );
    assert_eq!(
        metrics
            .torii_explorer_request_duration_seconds
            .with_label_values(&["/v1/explorer/transactions", "ok"])
            .get_sample_count(),
        1,
        "explorer request latency histogram should record wrapper observations"
    );
}

include!("../genesis_commit_time_test.rs");

#[test]
fn block_payload_detects_transaction_blocks() {
    let block = block_with_transactions(2);
    assert!(block_counts_as_non_empty(&block));
}

#[test]
fn block_payload_flags_genesis_without_transactions() {
    let block = empty_block(1);
    assert!(block_counts_as_non_empty(&block));
}

#[test]
fn block_payload_rejects_non_genesis_empty_block() {
    let block = empty_block(2);
    assert!(!block_counts_as_non_empty(&block));
}

fn checked_block_signature(
    private_key: &PrivateKey,
    header: &iroha_data_model::block::BlockHeader,
) -> SignatureOf<iroha_data_model::block::BlockHeader> {
    SignatureOf::try_new(private_key, header).expect("test block signing should succeed")
}

#[test]
fn block_payload_detects_da_commitment_blocks() {
    let block = block_with_da_commitments(2);
    assert!(block_counts_as_non_empty(&block));
}

fn empty_block(height: u64) -> iroha_data_model::block::SignedBlock {
    use std::num::NonZeroU64;

    use iroha_data_model::block::{BlockHeader, BlockSignature};

    let header = BlockHeader::new(
        NonZeroU64::new(height).expect("height must be > 0"),
        None,
        None,
        None,
        0,
        0,
    );
    let signer = checked_keypair();
    let signature = BlockSignature::new(0, checked_block_signature(signer.private_key(), &header));

    iroha_data_model::block::SignedBlock::presigned(signature, header, Vec::new())
}

fn block_with_da_commitments(height: u64) -> iroha_data_model::block::SignedBlock {
    use std::num::NonZeroU64;

    use iroha_crypto::{Hash, Signature};
    use iroha_data_model::{
        block::{BlockHeader, BlockSignature},
        da::{
            commitment::{DaCommitmentBundle, DaCommitmentRecord, DaProofScheme},
            types::{BlobDigest, RetentionPolicy, StorageTicketId},
        },
        nexus::LaneId,
        sorafs::pin_registry::ManifestDigest,
    };

    let header = BlockHeader::new(
        NonZeroU64::new(height).expect("height must be > 0"),
        None,
        None,
        None,
        0,
        0,
    );
    let signer = checked_keypair();
    let signature = BlockSignature::new(0, checked_block_signature(signer.private_key(), &header));
    let mut block = iroha_data_model::block::SignedBlock::presigned(signature, header, Vec::new());

    let record = DaCommitmentRecord::new(
        LaneId::new(0),
        1,
        1,
        BlobDigest::new([0x11; 32]),
        ManifestDigest::new([0x22; 32]),
        DaProofScheme::MerkleSha256,
        Hash::prehashed([0x33; 32]),
        Some(Hash::prehashed([0x55; 32])),
        RetentionPolicy::default(),
        StorageTicketId::new([0x66; 32]),
        Signature::try_from_bytes(&[0x77; 64])
            .expect("checked telemetry DA acknowledgement signature fixture"),
    );
    let bundle = DaCommitmentBundle::new(vec![record]);
    block.set_da_commitments(Some(bundle));

    block
}

fn block_with_transactions(height: u64) -> iroha_data_model::block::SignedBlock {
    use std::num::NonZeroU64;

    use iroha_data_model::{
        ChainId,
        block::{BlockHeader, BlockSignature},
        transaction::signed::SignedTransaction,
    };

    fn dummy_transaction() -> SignedTransaction {
        let chain_id: ChainId = "test-chain".parse().expect("chain id");
        let key_pair = checked_keypair();
        let authority = AccountId::new(key_pair.public_key().clone());
        TransactionBuilder::new(
            chain_id,
            authority,
            iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
        )
        .sign(key_pair.private_key())
    }

    let header = BlockHeader::new(
        NonZeroU64::new(height).expect("height must be > 0"),
        None,
        None,
        None,
        0,
        0,
    );
    let signer = checked_keypair();
    let signature = BlockSignature::new(0, checked_block_signature(signer.private_key(), &header));
    let tx = dummy_transaction();

    iroha_data_model::block::SignedBlock::presigned(signature, header, vec![tx])
}
